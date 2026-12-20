//! `nexus status | diff | push | reset` over the shared workspace
//! classification. `nexus pull` stays the only
//! command that materializes the workspace; `reset` only restores the named
//! (or listed) files to what the backend / next pull wants.

use std::fs;
use std::path::Path;

use console::style;
use nexus_core::api::NexusClient;
use nexus_core::auth::resolve_token;
use nexus_core::config;
use nexus_core::hash::sha256_hex;

use super::enc_env;
use super::env_filter::{self, EnvFilter};
use super::machine::{
    exit_code, exit_error, Decision, JsonOut, Report, EXIT_NOT_LINKED, EXIT_UNEXPECTED,
    EXIT_UNREACHABLE,
};
use super::preflight::CheckResult;
use super::start_gate::Answer;
use super::workspace_state::{self, Entry, FileClass, Kind, State, WorkspaceState};

/// Resolve workspace, project and client for the linked project.
fn connect(
    api_url: &str,
    cli_project_id: Option<&str>,
) -> anyhow::Result<(std::path::PathBuf, String, NexusClient)> {
    let workspace = std::env::current_dir()?;
    let project_id = config::resolve_project_id(cli_project_id, Some(&workspace))?;
    let token = resolve_token().ok_or_else(|| {
        anyhow::anyhow!("No authentication token found. Run 'nexus login' first.")
    })?;
    Ok((
        workspace,
        project_id,
        NexusClient::new(api_url, Some(token))?,
    ))
}

fn label(text: &str, state: State) -> console::StyledObject<String> {
    let text = format!("{text:<9}");
    match state {
        State::Update | State::Create | State::New | State::Adopt => style(text).green(),
        State::Stale | State::Retired => style(text).dim(),
        _ => style(text).yellow(),
    }
}

fn state_label(state: State) -> String {
    serde_json::to_value(state)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn class_label(class: FileClass) -> &'static str {
    match class {
        FileClass::Content => "content",
        FileClass::Projection => "projection",
    }
}

// ---------------------------------------------------------------------------
// nexus status
// ---------------------------------------------------------------------------

/// `nexus status`: auth/project (as before), then executioner and run
/// target, git identity, and every non-clean file with its class, state and
/// next action. Returns the fixed exit code (see `machine`): 0 ready, 11
/// pending changes, 10 refused by the start gate, 20 not linked or not
/// logged in, 30 Nexus not reachable.
pub async fn status(api_url: &str, api_url_source: &str, json: bool) -> anyhow::Result<i32> {
    let out = json.then(|| JsonOut::capture("nexus.cli.status.v1"));
    let mut report = Report::new("nexus.cli.status.v1");
    report
        .extra
        .insert("api_url".into(), serde_json::json!(api_url));
    if !json {
        super::auth::status(api_url, api_url_source).await?;
    }

    let linked = config::load_linked_project(None).ok().flatten();
    let authenticated = resolve_token().is_some();
    report.project_id = linked.as_ref().map(|p| p.id.clone());
    report
        .extra
        .insert("authenticated".into(), serde_json::json!(authenticated));
    report
        .extra
        .insert("pending".into(), serde_json::json!(false));
    if linked.is_none() || !authenticated {
        report.check(
            "project",
            &if linked.is_some() {
                CheckResult::Pass("linked".into())
            } else {
                CheckResult::Fail("not linked to a project; run 'nexus link'".into())
            },
        );
        report.check(
            "credentials",
            &if authenticated {
                CheckResult::Pass("logged in".into())
            } else {
                CheckResult::Fail("not logged in; run 'nexus login'".into())
            },
        );
        report.exit_code = EXIT_NOT_LINKED;
        if let Some(out) = out {
            out.finish(&report);
        }
        return Ok(EXIT_NOT_LINKED);
    }
    let (workspace, project_id, client) = connect(api_url, None)?;
    let state = match workspace_state::load(&client, &project_id, &workspace).await {
        Ok(s) => s,
        Err(e) => {
            let code = match e.downcast_ref::<nexus_core::Error>() {
                Some(err) if err.is_unreachable() => EXIT_UNREACHABLE,
                Some(nexus_core::Error::Unauthorized(_)) => EXIT_NOT_LINKED,
                _ => EXIT_UNEXPECTED,
            };
            if let Some(out) = out {
                out.fail(report, &exit_error(code, format!("{e:#}")));
            }
            println!();
            println!(
                "  Files:    {} could not classify the workspace: {}",
                style("!").bold().yellow(),
                e
            );
            return Ok(code);
        }
    };
    let pending = state.pending().count();
    let classification = super::classification::try_fetch(&client, &project_id).await;
    let answer = Answer::Fresh(
        state.export.start_gate.clone(),
        state.export.export_warnings.clone().unwrap_or_default(),
    );
    report.gate(&answer);
    let gate_row = super::start_gate::gate_check(&answer);
    report.check("start-gate", &gate_row);
    report.check(
        "files",
        &if pending > 0 {
            CheckResult::Fail(format!("{pending} pending change(s); see nexus diff"))
        } else {
            CheckResult::Pass("no pending changes".into())
        },
    );
    let env_filter = EnvFilter::load(&workspace);
    let secrets = enc_env::Setting::parse(state.export.env_secrets.as_deref());
    let env_report = env_filter.inspect(&workspace, &state.export.plugin_env, secrets.encrypted());
    report
        .extra
        .insert("env_filter".into(), env_report.json(env_filter::MODE));
    if let Some(row) = env_report.check(env_filter::MODE) {
        report.check("env-allow-list", &row);
    }
    let encrypted_env = match enc_env::inspect(&workspace, secrets) {
        Ok(None) => enc_env::unused_note(&workspace, secrets).map(CheckResult::Info),
        Ok(Some(enc)) => {
            if let Some(row) = enc_env::not_allowed(&env_filter, &enc) {
                report.check("encrypted-env-allow-list", &row);
            }
            report.extra.insert(
                "encrypted_env".into(),
                serde_json::json!({ "file": enc_env::FILE, "names": enc.names }),
            );
            let names: Vec<_> = enc.names.into_iter().collect();
            Some(CheckResult::Pass(format!(
                "{} ({}), values not checked",
                enc_env::FILE,
                names.join(", ")
            )))
        }
        Err(e) => Some(CheckResult::Fail(format!("{e:#}"))),
    };
    if let Some(row) = &encrypted_env {
        report.check("encrypted-env", row);
    }
    report.exit_code = exit_code(
        false,
        false,
        report.decision == Decision::Refuse,
        pending > 0,
    );

    if let Some(out) = out {
        let files: Vec<_> = state
            .entries
            .iter()
            .map(|e| {
                serde_json::json!({
                    "path": e.path,
                    "class": class_label(e.class),
                    "state": state_label(e.state),
                    "next": e.next_action(),
                })
            })
            .collect();
        let extra = serde_json::json!({
            "executioner": state.export.agent_owner,
            "run_target": state.export.run_target,
            "environment": state.environment_label(),
            "devbox_shell": super::auth::DevboxShell::detect(&workspace).as_str(),
            "claude_code": state.is_claude.then(|| super::claude_cmd::runtime_details(
                &workspace,
                &super::claude_render::read_claude_settings(&workspace),
                state.export.ccx.as_ref().and_then(|c| c.compatibility.claude_code.as_deref()),
                false,
            )),
            "classification": classification.as_ref().map(|c| serde_json::json!({
                "effective_level": c.effective_level,
                "gateway_classification": c.gateway_classification,
                "effective_source": c.effective_source,
            })),
            "files": files,
            "pending": pending > 0,
        });
        if let serde_json::Value::Object(map) = extra {
            report.extra.extend(map);
        }
        out.finish(&report);
    }

    println!();
    super::display::status_line(
        "Environment:",
        format_args!(
            "{} (start with {})",
            style(state.environment_label()).bold(),
            style("nexus run").bold()
        ),
    );
    if let Some(row) = &encrypted_env {
        super::display::status_line("Encrypted env:", row.message());
    }
    if let Some(c) = &classification {
        super::display::status_line("Classification:", super::classification::summary_line(c));
    }
    println!();

    let compat = state
        .export
        .ccx
        .as_ref()
        .and_then(|c| c.compatibility.claude_code.as_deref());
    if state.is_claude {
        super::claude_cmd::runtime_details(
            &workspace,
            &super::claude_render::read_claude_settings(&workspace),
            compat,
            true,
        );
    }

    if let Ok(detail) = client.get_project(&project_id).await {
        let git_config = detail.project.git_config.as_ref();
        let gh = detail.project.gh_effective.as_ref();
        if git_config.is_some() || gh.is_some() {
            super::git::run_verify(&workspace, git_config, gh);
            println!();
        }
    }

    super::display::status_line("Start gate:", format_args!("{}", gate_row.message()));
    println!();
    print_entries(&state);
    Ok(report.exit_code)
}

fn print_entries(state: &WorkspaceState) {
    if state.entries.is_empty() {
        println!("{} Workspace is clean.", style("OK").bold().green());
        return;
    }
    println!("{}", style("Workspace files").bold());
    println!();
    for e in &state.entries {
        println!(
            "  {} {:<10} {}",
            label(&state_label(e.state), e.state),
            class_label(e.class),
            e.path
        );
        println!("  {:<9} {:<10} {}", "", "", style(e.next_action()).dim());
    }
    println!();
    let pending = state.pending().count();
    if pending == 0 {
        println!(
            "{} No pending changes (see the notes above).",
            style("OK").bold().green()
        );
    } else {
        println!(
            "{} {} pending change(s). Details: {}",
            style("!").bold().yellow(),
            pending,
            style("nexus diff [path]").bold()
        );
    }
}

// ---------------------------------------------------------------------------
// nexus diff
// ---------------------------------------------------------------------------

/// `nexus diff [path]`: unified diffs (local vs backend / desired) for every
/// non-clean entry, or the ones at or below `path`. Read-only. Returns the
/// exit code (1 when differences exist).
pub async fn diff(api_url: &str, path: Option<&str>) -> anyhow::Result<i32> {
    let (workspace, project_id, client) = connect(api_url, None)?;
    let state = workspace_state::load(&client, &project_id, &workspace).await?;
    let entries: Vec<&Entry> = match path {
        Some(p) => state.matching(p).collect(),
        None => state.entries.iter().collect(),
    };

    let mut shown = 0;
    for e in entries.iter().filter(|e| !e.state.is_note()) {
        print!("{}", entry_diff(e));
        shown += 1;
    }
    if shown == 0 {
        println!("{} No differences.", style("OK").bold().green());
    }
    Ok(i32::from(shown > 0))
}

/// Diff for one entry. Content: the backend version is the base, so local
/// edits show as `+`. Projection: local is the base, and `+` is what the
/// next pull writes.
fn entry_diff(e: &Entry) -> String {
    // A workspace file compared with its record only: the backend version
    // could not be fetched, so there is nothing to diff against (an empty
    // body would show the whole file as added).
    if matches!(e.kind, Kind::Workspace)
        && e.desired.is_none()
        && matches!(e.state, State::Modified | State::Drifted)
    {
        return format!(
            "--- {} (backend)\n(backend version unavailable; changed locally since the last pull)\n",
            e.path
        );
    }
    let local = e.local.as_deref().unwrap_or("");
    let desired = e.desired.as_deref().unwrap_or("");
    let local_label = format!(
        "{} (local, {} {})",
        e.path,
        class_label(e.class),
        state_label(e.state)
    );
    match e.class {
        FileClass::Content => unified_diff(
            desired,
            local,
            &format!("{} (backend)", e.path),
            &local_label,
        ),
        FileClass::Projection => {
            unified_diff(local, desired, &local_label, &format!("{} (nexus)", e.path))
        }
    }
}

pub(crate) fn unified_diff(old: &str, new: &str, old_label: &str, new_label: &str) -> String {
    let diff = similar::TextDiff::from_lines(old, new);
    let out = diff
        .unified_diff()
        .context_radius(3)
        .header(old_label, new_label)
        .to_string();
    if out.is_empty() {
        // Identical content with a pending lock-only change (ADOPT).
        format!("--- {old_label}\n+++ {new_label}\n(content identical)\n")
    } else {
        out
    }
}

// ---------------------------------------------------------------------------
// nexus push
// ---------------------------------------------------------------------------

/// Why a path cannot be pushed, if it is a projection file.
fn refuse_projection(e: &Entry) -> Option<String> {
    if e.class != FileClass::Projection {
        return None;
    }
    let setting = workspace_state::projection_setting(&e.path, &e.kind);
    Some(match setting {
        Some(key) => format!(
            "{} is generated from project settings ({key}); change it with nexus env set {key} <value>, or discard the local edit with nexus reset {}",
            e.path, e.path
        ),
        None => format!(
            "{} is generated by Nexus and cannot be pushed; discard the local edit with nexus reset {}{}",
            e.path,
            e.path,
            if e.kind == Kind::Generated && e.path.contains("/skills/") {
                " (skills are managed in the Nexus dashboard)"
            } else if e.path.ends_with(".local.kdl") {
                " (the workspace layout is your personal preference in the Nexus dashboard)"
            } else if e.kind == Kind::Workspace {
                " (put local changes into scripts/devbox/init/os_<os>/override.sh or an own script)"
            } else {
                ""
            }
        ),
    })
}

/// `nexus push [path]`: content only. Agent files go through the agent-file
/// sync (`af_sync` push); devbox changes become a workspace fork (as before,
/// including `--name`, `--dry-run`, `--adopt-local`). Projection files are
/// refused with the setting to change instead.
#[allow(clippy::too_many_arguments)]
pub async fn push(
    api_url: &str,
    cli_project_id: Option<&str>,
    path: Option<&str>,
    fork_name: Option<&str>,
    dry_run: bool,
    adopt_local: bool,
    force: bool,
    assume_yes: bool,
) -> anyhow::Result<()> {
    if adopt_local {
        return super::push::run(
            api_url,
            cli_project_id,
            fork_name,
            dry_run,
            true,
            &[],
            None,
            false,
            force,
            assume_yes,
        )
        .await;
    }
    let (workspace, project_id, client) = connect(api_url, cli_project_id)?;
    // One lock for the whole push: the state is checked, the agent files
    // are uploaded and the workspace is pushed without another command
    // (a reset, say) changing those files in between. A dry run takes none.
    let _workspace_lock = if dry_run {
        None
    } else {
        Some(super::pull::lock_workspace(&workspace)?)
    };
    let state = workspace_state::load(&client, &project_id, &workspace).await?;

    let selected: Vec<&Entry> = match path {
        Some(p) => {
            let matched: Vec<&Entry> = state.matching(p).collect();
            if let Some(reason) = matched.iter().find_map(|e| refuse_projection(e)) {
                anyhow::bail!(reason);
            }
            matched
        }
        None => state
            .pending()
            .filter(|e| e.class == FileClass::Content)
            .collect(),
    };

    let agent_files: Vec<(&Entry, &str)> = selected
        .iter()
        .filter(|e| matches!(e.state, State::Modified))
        .filter_map(|e| match &e.kind {
            Kind::AgentFile { file_key } => Some((*e, file_key.as_str())),
            _ => None,
        })
        .collect();
    // Workspace files the fork no longer contains, and new local scripts,
    // are only pushed when named explicitly.
    let include_named: Vec<String> = selected
        .iter()
        .filter(|_| path.is_some())
        .filter(|e| {
            e.kind == Kind::Workspace
                && matches!(e.state, State::Dropped | State::Orphaned | State::New)
        })
        .map(|e| e.path.clone())
        .collect();
    // A named path pushes only the workspace files it selects; the others
    // keep their fork version.
    let selection: Option<Vec<String>> = path.map(|_| {
        selected
            .iter()
            .filter(|e| e.kind == Kind::Workspace)
            .map(|e| e.path.clone())
            .collect()
    });
    let workspace_changes = !include_named.is_empty()
        || selected.iter().any(|e| {
            e.kind == Kind::Workspace
                && matches!(e.state, State::Modified | State::New | State::Deleted)
        });
    for e in selected.iter().filter(|e| e.state == State::Conflict) {
        println!(
            "   {} {} changed locally and in the backend; run nexus diff {}, then edit or nexus reset it",
            style("!").bold().yellow(),
            e.path,
            e.path
        );
    }

    // `--force` replaces a changed fork; it never settles a file changed
    // locally and in the backend, also not next to other changes.
    if force && selected.iter().any(|e| e.state == State::Conflict) {
        anyhow::bail!(
            "push stopped: --force does not apply to files changed locally and in the backend; resolve them first (nexus diff, then edit, nexus reset or nexus pull --force); nothing was pushed"
        );
    }
    if agent_files.is_empty() && !workspace_changes {
        println!("{} Nothing to push.", style("OK").bold().green());
        return Ok(());
    }

    let mut failed = 0usize;
    for (e, file_key) in agent_files {
        if dry_run {
            println!(
                "   {} would push {} ({})",
                style("~").cyan(),
                e.path,
                file_key
            );
        } else if let Err(err) =
            super::sync::push(api_url, Some(&project_id), file_key, &e.path).await
        {
            println!("   {} {err}", style("!").bold().red());
            failed += 1;
        }
    }
    if workspace_changes {
        super::push::run(
            api_url,
            Some(&project_id),
            fork_name,
            dry_run,
            false,
            &include_named,
            selection.as_deref(),
            true,
            force,
            assume_yes,
        )
        .await?;
    }
    if failed > 0 {
        anyhow::bail!("{failed} agent file push(es) failed");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// nexus reset
// ---------------------------------------------------------------------------

/// `nexus reset [path]`: discard local changes. Content returns to the
/// backend version; projection files are restored to what the next pull
/// writes (a targeted `pull --force`). Without a path, every pending entry
/// is reset after one confirmation (`-y` skips it).
pub async fn reset(
    api_url: &str,
    cli_project_id: Option<&str>,
    path: Option<&str>,
    assume_yes: bool,
) -> anyhow::Result<()> {
    let (workspace, project_id, client) = connect(api_url, cli_project_id)?;
    // The state is read and restored under the workspace lock, so no
    // other command changes a file or record between the two.
    let _workspace_lock = super::pull::lock_workspace(&workspace)?;
    let state = workspace_state::load(&client, &project_id, &workspace).await?;
    let selected: Vec<&Entry> = match path {
        Some(p) => state.matching(p).collect(),
        None => state.pending().collect(),
    };
    let selected: Vec<&Entry> = selected
        .into_iter()
        .filter(|e| !matches!(e.state, State::Stale | State::Retired | State::Adopt))
        .collect();

    if selected.is_empty() {
        println!("{} Nothing to reset.", style("OK").bold().green());
        return Ok(());
    }
    if path.is_none() && !assume_yes {
        println!("   The following local changes will be discarded:");
        for e in &selected {
            println!("      {} {}", state_label(e.state), e.path);
        }
        print!("   {} Continue? [y/N] ", style("?").bold().cyan());
        use std::io::Write as _;
        std::io::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
            println!("   {} Reset cancelled.", style("--").yellow());
            return Ok(());
        }
    }

    // Executable content needs consent like in nexus pull; -y only skips
    // the confirmation above. Content without executables resets as before.
    let targets: Vec<(String, Option<String>)> = selected
        .iter()
        .map(|e| (e.path.clone(), e.desired.clone()))
        .collect();
    let mut consent = super::consent::Gate::open(&workspace, false);
    let held = consent.reset(
        &workspace,
        &state.export,
        state.is_claude,
        &state.agentic_root,
        &targets,
    );
    consent.finish();

    for e in selected {
        if held.contains(&e.path) {
            println!(
                "   {} {}: executable content not approved; left as is (review it with nexus pull)",
                style("--").yellow(),
                e.path
            );
            continue;
        }
        match reset_entry(&state, e)? {
            Some(note) => println!("   {} {}: {}", style("--").yellow(), e.path, note),
            None => println!("   {} {} restored", style("~").bold().blue(), e.path),
        }
    }
    Ok(())
}

/// Restore one entry. Returns a note when it could not be reset.
fn reset_entry(state: &WorkspaceState, e: &Entry) -> anyhow::Result<Option<String>> {
    let ws = &state.workspace;
    let root = &state.agentic_root;
    match (&e.kind, e.state) {
        (_, State::Unmanaged) => Ok(Some(
            "not managed by Nexus; left as is (nexus pull --force-unmanaged replaces it)".into(),
        )),
        (Kind::Workspace, State::Orphaned | State::Dropped) => Ok(Some(
            "no longer in the workspace; nexus pull removes it if unchanged, otherwise delete it manually".into(),
        )),
        (Kind::Generated, State::Orphaned | State::Dropped) => Ok(Some(
            "skill no longer exported; nexus pull removes it if unchanged, otherwise delete it manually".into(),
        )),
        (_, State::Retired) => Ok(Some(
            "Nexus never delivers or accepts it; remove it with git rm".into(),
        )),
        (Kind::Workspace, State::New) => Ok(Some(
            "not known to the backend; push it with nexus push, or delete it manually".into(),
        )),
        (Kind::AgentFile { file_key }, _) => {
            let body = e.desired.as_deref().unwrap_or_default();
            write_file(ws, &e.path, body)?;
            super::sync::update_manifest_after_pull(
                ws,
                file_key,
                &e.path,
                &nexus_core::hash::sha256_hex_normalized(body),
            )?;
            Ok(None)
        }
        (Kind::Workspace, _) => match e.desired.as_deref() {
            Some(body) => {
                // Same on-disk form as nexus pull: exactly one final newline.
                write_file(
                    ws,
                    &e.path,
                    &nexus_core::hash::with_single_trailing_newline(body),
                )?;
                // As nexus pull writes it: a script the backend delivers
                // as executable is executable again.
                #[cfg(unix)]
                if state.executable_scripts.contains(&e.path) {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(ws.join(&e.path), fs::Permissions::from_mode(0o755))?;
                }
                super::sync::update_workspace_manifest_after_pull(ws, &e.path, &sha256_hex(body))?;
                Ok(None)
            }
            None => Ok(Some(
                "the backend workspace export is unavailable; run nexus pull --force".into(),
            )),
        },
        (Kind::Ccx, _) => match e.desired.as_deref() {
            Some(body) => {
                write_file(ws, &e.path, body)?;
                let file_key = state
                    .export
                    .agent_files
                    .iter()
                    .find(|af| af.target_path == e.path)
                    .map(|af| af.file_key.clone())
                    .unwrap_or_default();
                super::ccx::set_lock_file_entry(
                    ws,
                    root,
                    &e.path,
                    Some(super::ccx::CcxLockFileEntry {
                        file_key,
                        sha256: sha256_hex(body),
                    }),
                )?;
                Ok(None)
            }
            None => {
                // The lock entry records ownership: drop it only once the
                // file is gone.
                super::pull::validate_agent_file_target_path(ws, &e.path)?;
                match fs::remove_file(ws.join(&e.path)) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => {
                        return Ok(Some(format!(
                            "could not be removed ({err}); left as is and still owned by Nexus"
                        )))
                    }
                }
                super::ccx::set_lock_file_entry(ws, root, &e.path, None)?;
                Ok(None)
            }
        },
        (Kind::Generated, _) => {
            let files = [(e.path.clone(), e.desired.clone().unwrap_or_default())];
            super::pull::sync_generated_files(ws, root, &files, true)?;
            Ok(None)
        }
        (Kind::ClaudeMdBlock, _) => {
            let outcome = super::claude_render::merge_claude_md_managed_block(
                ws,
                state.export.claude_md_managed_block.as_deref(),
                None,
                true,
            )?;
            if let super::claude_render::ClaudeMdOutcome::Written(sha)
            | super::claude_render::ClaudeMdOutcome::Unchanged(sha) = outcome
            {
                super::ccx::record_claude_md_block_in_lock(ws, root, &sha)?;
            }
            Ok(None)
        }
        (Kind::SettingsKey(key), _) => {
            let mut settings = super::claude_render::read_claude_settings(ws);
            match super::ccx::json_get_path(&state.settings_after, key).cloned() {
                Some(v) => super::ccx::json_set_path(&mut settings, key, v),
                None => super::ccx::json_remove_path(&mut settings, key),
            }
            write_file(
                ws,
                ".claude/settings.json",
                &(serde_json::to_string_pretty(&settings)? + "\n"),
            )?;
            Ok(None)
        }
        (Kind::Stale, _) => Ok(Some(
            "stale projection of the unused runtime; run nexus pull to remove it".into(),
        )),
    }
}

fn write_file(workspace: &Path, rel: &str, content: &str) -> anyhow::Result<()> {
    super::pull::validate_agent_file_target_path(workspace, rel)?;
    let target = workspace.join(rel);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(target, content)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, class: FileClass, state: State, kind: Kind) -> Entry {
        Entry {
            error: None,
            path: path.into(),
            class,
            state,
            kind,
            local: Some("local\n".into()),
            desired: Some("desired\n".into()),
        }
    }

    #[test]
    fn test_entry_diff_direction() {
        // Content: local additions appear as `+` against the backend base.
        let e = Entry {
            error: None,
            path: "devbox.json".into(),
            class: FileClass::Content,
            state: State::Modified,
            kind: Kind::Workspace,
            local: Some("a\nmine\n".into()),
            desired: Some("a\n".into()),
        };
        let out = entry_diff(&e);
        assert!(out.starts_with("--- devbox.json (backend)"), "{out}");
        assert!(out.contains("\n+mine"), "{out}");
        // Projection: the next pull's content appears as `+`.
        let e = Entry {
            class: FileClass::Projection,
            state: State::Drifted,
            kind: Kind::Ccx,
            ..e
        };
        let out = entry_diff(&e);
        assert!(out.contains("+++ devbox.json (nexus)"), "{out}");
        assert!(out.contains("\n-mine"), "{out}");
    }

    #[test]
    fn test_entry_diff_without_backend_version() {
        // Compared with the record only: no diff against an empty body.
        let e = Entry {
            error: None,
            path: "scripts/devbox/setup.sh".into(),
            class: FileClass::Content,
            state: State::Modified,
            kind: Kind::Workspace,
            local: Some("echo mine\n".into()),
            desired: None,
        };
        let out = entry_diff(&e);
        assert!(out.contains("backend version unavailable"), "{out}");
        assert!(!out.contains("+echo mine"), "{out}");
        // A real removal (the export dropped the file) still diffs.
        let e = Entry {
            state: State::Dropped,
            ..e
        };
        assert!(!entry_diff(&e).contains("unavailable"));
    }

    #[test]
    fn test_push_refuses_projection_with_setting() {
        let e = entry(
            ".claude/statusline/nexus-hud.mjs",
            FileClass::Projection,
            State::Drifted,
            Kind::Ccx,
        );
        let msg = refuse_projection(&e).unwrap();
        assert!(msg.contains("nexus env set claude.hud"), "{msg}");
        let e = entry(
            ".nexus/skills/nx-a/SKILL.md",
            FileClass::Projection,
            State::Drifted,
            Kind::Generated,
        );
        assert!(refuse_projection(&e).unwrap().contains("nexus reset"));
        let e = entry(
            "scripts/devbox/dbx_init.sh",
            FileClass::Projection,
            State::Drifted,
            Kind::Workspace,
        );
        let msg = refuse_projection(&e).unwrap();
        assert!(msg.contains("init/os_<os>/override.sh"), "{msg}");
        let e = entry(
            ".nexus/AGENTS.md",
            FileClass::Content,
            State::Modified,
            Kind::Workspace,
        );
        assert!(refuse_projection(&e).is_none());
    }

    fn state_with(entries: Vec<Entry>, dir: &Path) -> WorkspaceState {
        WorkspaceState {
            workspace: dir.to_path_buf(),
            agentic_root: ".nexus".into(),
            is_claude: true,
            export: serde_json::from_value(serde_json::json!({
                "project_id": "p", "project_name": "n", "count": 1,
                "agent_files": [{
                    "file_key": "AGENTS.md", "target_path": ".nexus/AGENTS.md", "name": "a",
                    "category": "general", "version": 1, "body": "desired\n",
                    "content_hash": "h-from-server"
                }]
            }))
            .unwrap(),
            entries,
            settings_after: serde_json::json!({"statusLine": {"command": "hud"}}),
            executable_scripts: Default::default(),
        }
    }

    fn tmp(suffix: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nexus-state-cmd-{}-{suffix}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_reset_content_agent_file_restores_backend_and_manifest() {
        let dir = tmp("reset-af");
        fs::create_dir_all(dir.join(".nexus")).unwrap();
        fs::write(dir.join(".nexus/AGENTS.md"), "local\n").unwrap();
        let e = entry(
            ".nexus/AGENTS.md",
            FileClass::Content,
            State::Modified,
            Kind::AgentFile {
                file_key: "AGENTS.md".into(),
            },
        );
        let state = state_with(vec![e.clone()], &dir);
        assert!(reset_entry(&state, &e).unwrap().is_none());
        assert_eq!(
            fs::read_to_string(dir.join(".nexus/AGENTS.md")).unwrap(),
            "desired\n"
        );
        let manifest = super::super::sync::load_manifest_pub(&dir);
        assert_eq!(manifest["AGENTS.md"]["hash"], sha256_hex("desired\n"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_reset_ccx_file_updates_lock() {
        let dir = tmp("reset-ccx");
        let e = entry(
            ".claude/rules/10.md",
            FileClass::Projection,
            State::Drifted,
            Kind::Ccx,
        );
        let state = state_with(vec![e.clone()], &dir);
        reset_entry(&state, &e).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(".claude/rules/10.md")).unwrap(),
            "desired\n"
        );
        let lock = super::super::ccx::load_lock(&dir, ".nexus").unwrap();
        assert_eq!(
            lock.files[".claude/rules/10.md"].sha256,
            sha256_hex("desired\n")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_reset_recreates_an_executable_script_as_executable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmp("reset-exec");
        let mut e = entry(
            "scripts/devbox/run.sh",
            FileClass::Content,
            State::Deleted,
            Kind::Workspace,
        );
        e.local = None;
        let mut plain = e.clone();
        plain.path = "scripts/devbox/data.txt".into();
        let mut state = state_with(vec![e.clone(), plain.clone()], &dir);
        state.executable_scripts.insert(e.path.clone());
        assert!(reset_entry(&state, &e).unwrap().is_none());
        assert!(reset_entry(&state, &plain).unwrap().is_none());
        let mode = |p: &str| fs::metadata(dir.join(p)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode("scripts/devbox/run.sh"), 0o755);
        assert_eq!(mode("scripts/devbox/data.txt") & 0o111, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_reset_keeps_the_lock_entry_when_removal_fails() {
        let dir = tmp("reset-ccx-remove");
        let path = ".claude/rules/old.md";
        super::super::ccx::set_lock_file_entry(
            &dir,
            ".nexus",
            path,
            Some(super::super::ccx::CcxLockFileEntry {
                file_key: "old".into(),
                sha256: sha256_hex("x"),
            }),
        )
        .unwrap();
        // A directory in its place: remove_file fails with another error
        // than NotFound.
        fs::create_dir_all(dir.join(path).join("child")).unwrap();
        let mut e = entry(path, FileClass::Projection, State::Orphaned, Kind::Ccx);
        e.desired = None;
        let state = state_with(vec![e.clone()], &dir);
        let note = reset_entry(&state, &e).unwrap();
        assert!(note.is_some_and(|n| n.contains("could not be removed")));
        let lock = super::super::ccx::load_lock(&dir, ".nexus").unwrap();
        assert!(lock.files.contains_key(path));

        // Already gone counts as removed: the entry is dropped.
        fs::remove_dir_all(dir.join(path)).unwrap();
        assert!(reset_entry(&state, &e).unwrap().is_none());
        let lock = super::super::ccx::load_lock(&dir, ".nexus").unwrap();
        assert!(!lock.files.contains_key(path));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_reset_settings_key_applies_desired_value_only() {
        let dir = tmp("reset-settings");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            r#"{"statusLine": {"command": "mine"}, "model": "keep"}"#,
        )
        .unwrap();
        let e = entry(
            ".claude/settings.json#statusLine",
            FileClass::Projection,
            State::Drifted,
            Kind::SettingsKey("statusLine".into()),
        );
        let state = state_with(vec![e.clone()], &dir);
        reset_entry(&state, &e).unwrap();
        let settings = super::super::claude_render::read_claude_settings(&dir);
        assert_eq!(settings["statusLine"]["command"], "hud");
        assert_eq!(settings["model"], "keep");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_reset_new_workspace_file_is_not_deleted() {
        let dir = tmp("reset-new");
        let e = entry(
            "scripts/devbox/new.sh",
            FileClass::Content,
            State::New,
            Kind::Workspace,
        );
        let state = state_with(vec![e.clone()], &dir);
        assert!(reset_entry(&state, &e).unwrap().is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_reset_rejects_traversal() {
        let dir = tmp("reset-traversal");
        let e = entry(
            "../escape.md",
            FileClass::Content,
            State::Modified,
            Kind::AgentFile {
                file_key: "x".into(),
            },
        );
        let state = state_with(vec![e.clone()], &dir);
        assert!(reset_entry(&state, &e).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
