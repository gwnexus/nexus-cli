//! The `nexus run` command.
//!
//! Launches a tool (default: `opencode`) with platform-managed plugin env vars
//! injected into the process environment. Runs a pre-launch check, then spawns
//! the tool. After the tool exits, prints a session summary.
//!
//! Env resolution priority (low → high: later wins for injection, shell is never overwritten):
//!
//! ```text
//! .nexus/env (plugin defaults from af_export)
//!   ↑ override by
//! .env.nexus.local (project secrets: ANTHROPIC_API_KEY, etc.)
//!   ↑ do not overwrite
//! process.env (shell: already-set vars are never overwritten)
//! ```

use anyhow::Context as _;
use console::style;
use indicatif::{ProgressBar, ProgressStyle};
use std::collections::HashMap;
use std::io::Write as _;
use std::path::Path;
use std::time::Instant;
use std::{env, fs};

use nexus_core::api::NexusClient;
use nexus_core::auth::{mask_token, resolve_token};
use nexus_core::config;

use super::enc_env;
use super::env_filter::{EnvFilter, Verdict};
use super::git;
use super::preflight::{cmd_version, print_check, CheckResult};

/// Environment variables carrying a GitHub token that must be stripped from the child process when
/// a per-project `gh` profile is active, so an ambient shell credential cannot silently
/// authenticate `gh`/tools that shell out to it as the wrong account underneath the selected
/// profile.
pub(crate) const GH_TOKEN_ENV_VARS: &[&str] = &[
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
];

/// Resolved plan for a per-project `gh` CLI profile: which `GH_CONFIG_DIR`
/// to use, an optional `GH_HOST` override for non-github.com hosts, and
/// which ambient token env vars need to be stripped from the child.
struct GhEnvPlan {
    config_dir: std::path::PathBuf,
    host_override: Option<String>,
    tokens_to_remove: Vec<&'static str>,
}

/// Whether `gh.host` needs an explicit `GH_HOST` override: only for a
/// GitHub Enterprise Server host, never for the default `github.com`
/// (case-insensitive, matching the backend's own lower-casing).
fn gh_host_override(host: &str) -> Option<String> {
    if host.eq_ignore_ascii_case("github.com") {
        None
    } else {
        Some(host.to_string())
    }
}

/// Whether an ambient `GH_HOST` would send `gh` past a github.com profile.
fn other_gh_host(ambient: Option<&str>) -> bool {
    ambient.is_some_and(|h| !h.is_empty() && !h.eq_ignore_ascii_case("github.com"))
}

/// Final resolved outcome of per-project `gh` handling for this
/// invocation.
enum GhOutcome {
    /// No `gh_effective` configured for this project: the environment is
    /// left completely untouched -- no panel entry, no warning, no status
    /// line.
    NotConfigured,
    /// An isolated, authenticated profile is available (it either already
    /// had a login, or was just seeded successfully this run): apply
    /// `plan` at injection time.
    Ready {
        plan: GhEnvPlan,
        status_line: String,
    },
    /// No isolated authenticated profile could be established this run
    /// (seeding impossible, the resolved token belonged to the wrong
    /// user, or the operator declined the import prompt): leave the
    /// environment *completely* untouched -- a session must never end up
    /// less authenticated than it would have been without Nexus -- and
    /// warn with the exact one-time login command.
    Fallback { warning: String },
}

fn gh_env_plan_for(gh: &nexus_core::api::GhEffective, profile_dir: &Path) -> GhEnvPlan {
    GhEnvPlan {
        config_dir: profile_dir.to_path_buf(),
        host_override: gh_host_override(&gh.host),
        tokens_to_remove: GH_TOKEN_ENV_VARS
            .iter()
            .copied()
            .filter(|v| env::var_os(v).is_some())
            .collect(),
    }
}

/// Outcome for a profile that already has a login: `Ready` only when no
/// user is expected or the active login is that user. Otherwise the
/// environment stays untouched (`Fallback`), so the session never acts as
/// another account.
fn cached_gh_outcome(
    workspace: &Path,
    gh: &nexus_core::api::GhEffective,
    git_config: Option<&nexus_core::api::GitConfig>,
    dir: &Path,
) -> GhOutcome {
    let active = match gh.user.as_deref() {
        None => None,
        // Bounded: a stalled `gh api user` must not delay the launch.
        Some(expected) => match git::gh_verify_login_within(
            dir,
            &gh.host,
            Some(expected),
            std::time::Duration::from_secs(5),
        ) {
            None => {
                return GhOutcome::Fallback {
                    warning: gh_login_hint(gh, "the cached login could not be checked in time"),
                }
            }
            Some(git::GhVerifyStatus::Ok { active }) => Some(active),
            Some(git::GhVerifyStatus::Mismatch { active, .. }) => {
                return GhOutcome::Fallback {
                    warning: gh_login_hint(
                        gh,
                        &format!("the cached login is {active}, not {expected}"),
                    ),
                }
            }
            Some(git::GhVerifyStatus::NotLoggedIn | git::GhVerifyStatus::GhNotFound) => {
                return GhOutcome::Fallback {
                    warning: gh_login_hint(gh, "the cached login could not be verified"),
                }
            }
        },
    };
    GhOutcome::Ready {
        plan: gh_env_plan_for(gh, dir),
        status_line: gh_status_line(workspace, gh, git_config, dir, active.as_deref()),
    }
}

fn gh_login_hint(gh: &nexus_core::api::GhEffective, reason: &str) -> String {
    format!(
        "gh profile '{}' not logged in to {} ({reason}) -- run: {}",
        gh.profile,
        gh.host,
        super::gh_account::login_command(gh)
    )
}

/// `GitHub:` status line for `nexus run`, with the state of
/// `.nexus/gh.env` as the devbox shell sees it.
fn gh_status_line(
    workspace: &Path,
    gh: &nexus_core::api::GhEffective,
    git_config: Option<&nexus_core::api::GitConfig>,
    profile_dir: &Path,
    active: Option<&str>,
) -> String {
    let file = super::gh_account::gh_env_file_state(workspace, profile_dir, &gh.host);
    super::gh_account::status_line(
        gh,
        active,
        file.describe(),
        super::gh_account::account_commit_email(gh, git_config),
    )
}

/// The answer to a `[Y/n]` prompt: Enter (an empty line) or y/yes. EOF
/// (`read == 0`) is no answer and declines.
fn default_yes_answer(read: usize, line: &str) -> bool {
    let answer = line.trim().to_lowercase();
    read > 0 && (answer.is_empty() || answer == "y" || answer == "yes")
}

/// Attempt to seed an empty gh profile.
///
/// Has real side effects (a keyring lookup, an interactive Y/n prompt
/// unless `assume_yes`, and a `gh auth login --with-token` call) and must
/// never run during `--dry-run`. The seed token is never logged or
/// printed at any point in this function.
///
/// "Seeding impossible, mismatched, or declined: strip nothing" -- every
/// failure path here returns [`GhOutcome::Fallback`], never touching the
/// environment.
fn seed_gh_profile(
    workspace: &Path,
    gh: &nexus_core::api::GhEffective,
    git_config: Option<&nexus_core::api::GitConfig>,
    profile_dir: &Path,
    assume_yes: bool,
) -> anyhow::Result<GhOutcome> {
    let fallback = |reason: &str| GhOutcome::Fallback {
        warning: gh_login_hint(gh, reason),
    };

    // `prompt`: never import a token; only `nexus git login` seeds.
    if gh.source.eq_ignore_ascii_case("prompt") {
        return Ok(fallback("the account is logged in with nexus git login"));
    }

    let Some(token) = git::resolve_gh_seed_token(&gh.source, &gh.host, gh.user.as_deref()) else {
        return Ok(fallback("no token available to seed from"));
    };

    let Some(active) = git::verify_gh_seed_token(&token, &gh.host) else {
        return Ok(fallback(
            "resolved token is invalid or could not be verified",
        ));
    };

    if let Some(expected) = &gh.user {
        if !expected.eq_ignore_ascii_case(&active) {
            return Ok(fallback(
                "resolved token belongs to a different user than expected",
            ));
        }
    }

    if !assume_yes {
        // Without a terminal nobody can answer: closed or piped stdin is
        // never taken as a yes.
        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            return Ok(fallback("no terminal to confirm the import (use --yes)"));
        }
        println!(
            "   Import GitHub login {} from {} into profile {}? [Y/n] ",
            style(&active).bold(),
            gh.source,
            gh.profile
        );
        let mut buf = String::new();
        let read = std::io::stdin().read_line(&mut buf)?;
        if !default_yes_answer(read, &buf) {
            return Ok(fallback("import declined"));
        }
    }

    if !git::gh_auth_login_with_token(profile_dir, &gh.host, &token)? {
        return Ok(fallback("'gh auth login --with-token' failed"));
    }

    Ok(GhOutcome::Ready {
        plan: gh_env_plan_for(gh, profile_dir),
        status_line: format!(
            "{} (seeded from {})",
            gh_status_line(workspace, gh, git_config, profile_dir, Some(&active)),
            gh.source
        ),
    })
}

/// Whether `nexus run` adds the Dispatch status pane, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
enum DispatchPane {
    /// `--dispatch-pane`.
    Flag,
    /// The project's `policy.dispatch_automation` (not `off`).
    Policy(String),
    Off,
}

impl DispatchPane {
    /// `flag` is `Some` for `--dispatch-pane` / `--no-dispatch-pane`; without
    /// one the project's dispatch automation decides.
    fn decide(flag: Option<bool>, automation: Option<&str>) -> Self {
        match (flag, automation) {
            (Some(true), _) => Self::Flag,
            (Some(false), _) => Self::Off,
            (None, Some(mode)) if !mode.is_empty() && mode != "off" => Self::Policy(mode.into()),
            _ => Self::Off,
        }
    }
}

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub async fn run(
    api_url: &str,
    tool: Option<&str>,
    dry_run: bool,
    show_env: bool,
    no_db: bool,
    use_exec: bool,
    skip_checks: bool,
    force: bool,
    args: &[String],
    default_tool: Option<&str>,
    countdown_secs: u64,
    account: Option<&str>,
    assume_yes: bool,
    workspace_flag: Option<(&str, WorkspaceSource)>,
    actor_panes: bool,
    dispatch_pane: Option<bool>,
    resume: bool,
    skip_claude_check: bool,
    json: bool,
) -> anyhow::Result<()> {
    let workspace = env::current_dir()?;
    // `--dry-run --json`: the text goes to stderr, one object to stdout.
    let out = json.then(|| {
        let out = super::machine::JsonOut::capture("nexus.cli.run.v1");
        super::machine::record_checks();
        out
    });
    let mut report = super::machine::Report::new("nexus.cli.run.v1");
    // Set once the tool is resolved; `null` in an object for an early error.
    report.extra.insert("tool".into(), serde_json::Value::Null);
    report
        .extra
        .insert("env_filter".into(), serde_json::Value::Null);
    // Not logged in or not linked: exit 20 for a dry run in both output
    // modes (a real start keeps its own handling below).
    let project = config::resolve_project_id(None, Some(&workspace))
        .ok()
        .filter(|id| !id.is_empty());
    report.project_id = project.clone();
    let not_ready = not_ready_reason(resolve_token().is_some(), project.is_some());
    if let (true, Some(reason)) = (dry_run, not_ready) {
        let e = super::machine::exit_error(super::machine::EXIT_NOT_LINKED, reason);
        if let Some(out) = out.as_ref() {
            out.fail(report, &e);
        }
        return Err(e);
    }

    // ── 0. Devbox shell ──────────────────────────────────────────────────────
    // A devbox project started outside its shell misses the devbox packages
    // (zellij, language servers, ...). Offer to restart `nexus run` through
    // `devbox run` before anything else happens.
    let devbox_state = super::auth::DevboxShell::detect(&workspace);
    let devbox_installed = on_path("devbox");
    let attended = console::user_attended() && console::Term::stdout().is_term();
    let restarted = env::var_os(DEVBOX_RESTART_ENV).is_some();
    if offers_devbox_restart(
        &devbox_state,
        devbox_installed,
        attended,
        restarted,
        dry_run,
    ) {
        println!(
            "   {} This workspace uses devbox, but no devbox shell is active.",
            style("!").bold().yellow()
        );
        // `devbox run` can run the init hooks of devbox.json: --yes only
        // answers for a devbox.json approved as it is on disk.
        let devbox_approved = super::consent::approved_on_disk(&workspace, "devbox.json");
        if assume_yes && !devbox_approved {
            println!(
                "   {} devbox.json is not approved as it is (its init hooks run in devbox); confirm to start it",
                style("!").bold().yellow()
            );
        }
        if (assume_yes && devbox_approved)
            || confirm_default_yes("Start it and re-run nexus run inside it?")?
        {
            restart_in_devbox(&workspace)?;
        }
    }
    let devbox_row = devbox_shell_row(&devbox_state, devbox_installed);

    let agentic_root = resolve_agentic_root(&workspace);

    // Tool flavor this project is owned by ("opencode" / "claude-cli" / "both").
    // Cached in .nexus/config.toml by link/init/pull, refreshed below from
    // af_export when we talk to the backend anyway.
    let mut agent_owner = config::load_agent_owner(Some(&workspace));
    // What to start: cached by `nexus pull`,
    // refreshed below from af_export.
    let mut run_target = config::load_run_target(Some(&workspace));

    // ── 1. Load .nexus/env (plugin defaults from last pull) ────────────────
    // Both env files are written locally (by `nexus pull` and by the user);
    // a copy tracked by git was chosen by whoever wrote the repository and
    // is ignored.
    let env_file_path = workspace.join(&agentic_root).join("env");
    let mut plugin_env = untracked_env_file(&env_file_path);

    // ── 2. If !--no-db, refresh from af_export (fresher than file) ─────────
    // Also fetch the effective gh profile (af_export does not carry it) so
    // per-project `gh` handling can be applied below.
    let mut gh_effective: Option<nexus_core::api::GhEffective> = None;
    let mut git_config: Option<nexus_core::api::GitConfig> = None;
    let mut automation: Option<String> = None;
    let mut linked_projects: Option<usize> = None;
    // Programs the enabled agent plugins need (warned about before the start).
    let mut plugin_requirements: Vec<nexus_core::api::PluginRequirement> = Vec::new();
    // Code-signal report (at most once per 24 h), sent in the background
    // while the rest of the launch is prepared; awaited before the checks.
    let mut code_report = None;
    // Where the operator's env values come from, as this run's export says.
    let mut secrets = None;
    // What this run's export says about the start gate.
    let mut gate_answer = super::start_gate::Answer::NotAsked;
    // Why the export did not answer: Nexus not reachable, or the token
    // refused (fixed exit codes 30 and 20).
    let mut export_unreachable = false;
    let mut export_unauthorized = false;
    if !no_db {
        if let Some(token) = resolve_token() {
            if let Ok(client) = NexusClient::new(api_url, Some(token)) {
                let project_id =
                    config::resolve_project_id(None, Some(&workspace)).unwrap_or_default();
                if !project_id.is_empty() {
                    if !dry_run {
                        code_report =
                            super::code_signals::spawn_for_run(&client, &project_id, &workspace);
                    }
                    let export = client.export_agent_files(&project_id).await;
                    if let Err(e) = export.as_ref() {
                        export_unreachable = e.is_unreachable();
                        export_unauthorized = matches!(e, nexus_core::Error::Unauthorized(_));
                    }
                    if let Ok(af_export) = export {
                        // Merge: af_export wins (fresher)
                        if let Some(owner) = af_export.agent_owner.filter(|v| !v.is_empty()) {
                            agent_owner = Some(owner);
                        }
                        run_target = af_export.run_target;
                        gate_answer = super::start_gate::Answer::Fresh(
                            af_export.start_gate,
                            af_export.export_warnings.unwrap_or_default(),
                        );
                        super::start_gate::record(&workspace, &project_id, &gate_answer)?;
                        let setting = af_export.env_secrets.as_deref();
                        config::update_env_secrets(Some(&workspace), &project_id, setting)
                            .map_err(|e| {
                                anyhow::anyhow!(
                                    "agent start refused: the project's env_secrets setting could \
                                     not be recorded in .nexus/config.toml ({e})"
                                )
                            })?;
                        secrets = Some(enc_env::Setting::parse(setting));
                        plugin_requirements = af_export.claude_plugin_requirements;
                        for (k, v) in af_export.plugin_env {
                            // Setting such a name would end the start.
                            if valid_env_name(&k) {
                                plugin_env.insert(k, v);
                            } else {
                                eprintln!(
                                    "  \x1b[33mwarning:\x1b[0m skipping {k:?} from Nexus: not a variable name"
                                );
                            }
                        }
                    }
                    if let Ok(detail) = client.get_project(&project_id).await {
                        gh_effective = detail.project.gh_effective;
                        git_config = detail.project.git_config;
                    }
                    if dispatch_pane.is_none() {
                        if let Ok(s) = client.get_project_settings(&project_id).await {
                            automation = s
                                .settings
                                .get("policy.dispatch_automation")
                                .and_then(|v| v.as_str())
                                .map(str::to_string);
                        }
                    }
                    if dispatch_pane != Some(false) {
                        linked_projects = client
                            .linked_project_ids(&project_id)
                            .await
                            .ok()
                            .flatten()
                            .map(|p| p.len());
                    }
                }
            }
        }
    }

    // A gateway start needs this run's answer; the cache only lets a
    // project on another path start. No override: the backend lifts a block.
    // The project the export was asked for (also one from the environment),
    // else the linked one. An unreadable config refuses the start instead of
    // skipping the gate.
    let linked = config::load_linked_project(Some(&workspace))?;
    let gate_project = config::resolve_project_id(None, Some(&workspace))
        .ok()
        .filter(|id| !id.is_empty())
        .or(linked.map(|p| p.id))
        .unwrap_or_default();
    let cached_gate = super::start_gate::cached(&workspace, &gate_project);
    report.gate(&gate_answer);
    match super::start_gate::decide(
        super::start_gate::Start::Session,
        &gate_project,
        &gate_answer,
        cached_gate.as_ref(),
    ) {
        Ok(note) => {
            if let Some(note) = note {
                println!("   {} {note}", style("~").bold().cyan());
                report.check("start-gate", &CheckResult::Pass(note));
            } else {
                report.check("start-gate", &super::start_gate::gate_check(&gate_answer));
            }
            report.decision = super::machine::Decision::Start;
        }
        Err(e) => {
            // A refusal for want of an answer counts as what kept Nexus
            // from answering.
            use super::machine::{Decision, EXIT_GATE_REFUSED, EXIT_NOT_LINKED, EXIT_UNREACHABLE};
            let code = if export_unreachable {
                report.decision = Decision::Unknown;
                EXIT_UNREACHABLE
            } else if export_unauthorized || not_ready.is_some() {
                report.decision = Decision::Unknown;
                EXIT_NOT_LINKED
            } else {
                report.decision = Decision::Refuse;
                EXIT_GATE_REFUSED
            };
            let e = super::machine::exit_error(code, format!("{e:#}"));
            if let Some(out) = out.as_ref() {
                report.check("start-gate", &CheckResult::Fail(e.to_string()));
                out.fail(report, &e);
            }
            return Err(e);
        }
    }

    // A dry run reports why Nexus did not answer even when the recorded
    // gate would let a real start go ahead offline.
    if dry_run && (export_unauthorized || export_unreachable) {
        use super::machine::{Decision, EXIT_NOT_LINKED, EXIT_UNREACHABLE};
        report.decision = Decision::Unknown;
        let e = if export_unauthorized {
            super::machine::exit_error(
                EXIT_NOT_LINKED,
                "Nexus refused the token; run 'nexus login'",
            )
        } else {
            super::machine::exit_error(EXIT_UNREACHABLE, "Nexus is not reachable")
        };
        if let Some(out) = out.as_ref() {
            out.fail(report, &e);
        }
        return Err(e);
    }

    // ── 3. Load .env.nexus.local (secrets override plugin defaults) ─────────
    // For a project set to encrypted env files, that file replaces it. Only
    // its names are known until the values are decrypted in step 6.5.
    let secrets = secrets.unwrap_or_else(|| enc_env::Setting::recorded(&workspace, &gate_project));
    let encrypted = secrets.encrypted();
    if let Some(note) = enc_env::unused_note(&workspace, secrets) {
        println!("   {} {note}", style("i").bold().blue());
    }
    let enc = match enc_env::inspect(&workspace, secrets) {
        Ok(enc) => enc,
        Err(e) if dry_run => {
            let row = CheckResult::Fail(format!("{e:#}"));
            print_check("Encrypted env", &row);
            None
        }
        Err(e) => return Err(e),
    };
    let secrets_map = match &enc {
        Some(enc) => enc
            .names
            .iter()
            .map(|k| (k.clone(), String::new()))
            .collect(),
        None if encrypted => HashMap::new(),
        None => untracked_env_file(&workspace.join(".env.nexus.local")),
    };
    if encrypted && workspace.join(".env.nexus.local").exists() {
        println!(
            "   {} .env.nexus.local is ignored: this project uses {}",
            style("i").bold().blue(),
            enc_env::FILE
        );
    }
    for (k, v) in &secrets_map {
        plugin_env.insert(k.clone(), v.clone());
    }

    // ── 4. Build final injection map (skip vars already set in shell) ────────
    let mut to_inject: Vec<(String, String, &'static str)> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let filter = EnvFilter::load(&workspace);
    let mut not_allowed: Vec<&str> = Vec::new();

    let mut sorted_keys: Vec<String> = plugin_env.keys().cloned().collect();
    sorted_keys.sort();

    for key in &sorted_keys {
        let value = plugin_env.get(key).unwrap();
        if env::var_os(key).is_some() {
            skipped.push(key.clone());
        } else {
            let from_user = secrets_map.get(key) == Some(value);
            let (source, verdict) = if encrypted && secrets_map.contains_key(key) {
                let verdict = enc_env::verdict(&filter, key, value);
                (enc_env::FILE, verdict)
            } else {
                let source = if from_user {
                    ".env.nexus.local"
                } else {
                    ".nexus/env"
                };
                let verdict = filter.verdict(key, value, from_user);
                (source, verdict)
            };
            match verdict {
                Verdict::Refused(reason) => eprintln!(
                    "  \x1b[33mwarning:\x1b[0m skipping env var '{}' from {}: {}",
                    key, source, reason
                ),
                // Reported by `enc_env::not_allowed`.
                Verdict::NotAllowed if source == enc_env::FILE => {}
                Verdict::NotAllowed => not_allowed.push(key),
                Verdict::Allowed => {}
            }
            if verdict.exported() {
                to_inject.push((key.clone(), value.clone(), source));
            }
        }
    }
    if encrypted {
        // `nexus project` keeps the token out of the workspace here.
        use nexus_core::auth::{ProjectTokenStore, PROJECT_TOKEN_ENV};
        to_inject.retain(|(k, _, _)| k != PROJECT_TOKEN_ENV);
        if env::var_os(PROJECT_TOKEN_ENV).is_none() {
            match ProjectTokenStore::load() {
                Ok(store) => to_inject.extend(store.get(&gate_project).map(|e| {
                    (
                        PROJECT_TOKEN_ENV.to_string(),
                        e.token.clone(),
                        "project token store",
                    )
                })),
                Err(e) => print_check(
                    "Project token",
                    &CheckResult::Warn(format!("the token store cannot be read: {e}")),
                ),
            }
        }
    }
    let needs_decrypt = to_inject.iter().any(|(_, _, s)| *s == enc_env::FILE);
    if let Some(enc) = &enc {
        report.extra.insert(
            "encrypted_env".into(),
            serde_json::json!({ "file": enc_env::FILE, "names": enc.names }),
        );
        if let Some(row) = enc_env::not_allowed(&filter, enc) {
            print_check("Encrypted env", &row);
        }
        if dry_run {
            let row = match enc_env::check_sops() {
                Err(e) if needs_decrypt => CheckResult::Fail(e.to_string()),
                _ => CheckResult::Pass(format!(
                    "{} name(s) in {}, values not checked",
                    enc.names.len(),
                    enc_env::FILE
                )),
            };
            print_check("Encrypted env", &row);
        } else if needs_decrypt {
            // Known now: do not prepare a start that cannot succeed.
            enc_env::check_sops()?;
        }
    }
    let env_report = filter.report(not_allowed);
    report.extra.insert("env_filter".into(), env_report.json());
    if let Some(row) = env_report.check() {
        print_check("Env allow-list", &row);
    }

    // Workspace: flag, then the local `[run] workspace`, then the project
    // default.
    let local_workspace = config::load_run_workspace(Some(&workspace));
    let workspace_choice = match workspace_flag {
        Some((name, source)) => {
            validate_workspace(name, source.label())?;
            Some((name, source))
        }
        None => match local_workspace.as_deref() {
            Some(name) => {
                validate_workspace(name, WorkspaceSource::LocalConfig.label())?;
                Some((name, WorkspaceSource::LocalConfig))
            }
            None => None,
        },
    };
    // The backend (or the cache it filled) picks the program, layout and
    // Zellij config: only known tools, and only files approved as they are.
    let run_target = run_target.map(|t| {
        let (vetted, notes) =
            vet_run_target(t, |rel| super::consent::approved_on_disk(&workspace, rel));
        for note in notes {
            println!("   {} {note}", style("!").bold().yellow());
        }
        vetted
    });
    let mut launch = resolve_launch(
        tool,
        default_tool,
        agent_owner.as_deref(),
        run_target.as_ref(),
        workspace_choice,
        &workspace,
        &ZellijHost::detect(),
    );
    if actor_panes {
        let result = if launch.tool == "zellij" {
            super::lane::apply_actor_panes(&workspace, &agentic_root, &mut launch.leading_args)?
        } else {
            CheckResult::Warn("--actor-panes needs the zellij workspace".into())
        };
        print_check("Actor panes", &result);
    }
    let pane = DispatchPane::decide(dispatch_pane, automation.as_deref());
    // Only an explicit flag warns outside zellij; the policy default stays quiet.
    let dispatch_pane = match pane {
        DispatchPane::Flag => true,
        DispatchPane::Policy(_) => launch.tool == "zellij",
        DispatchPane::Off => false,
    };
    if let DispatchPane::Policy(mode) = &pane {
        if dispatch_pane {
            print_check(
                "Dispatch automation",
                &CheckResult::Info(format!(
                    "{mode}: dispatches pane on (--no-dispatch-pane leaves it out)"
                )),
            );
        }
    }
    if dispatch_pane {
        let result = if launch.tool == "zellij" {
            super::dispatch_status::apply_dispatch_pane(&workspace, &mut launch.leading_args)?
        } else {
            CheckResult::Warn("--dispatch-pane needs the zellij workspace".into())
        };
        // Inside zellij the layout does not apply; the pane is opened in the
        // running session further down and reported there.
        if std::env::var_os("ZELLIJ").is_none() {
            print_check("Dispatch pane", &result);
        }
        let row = super::dispatch_status::runner_check(&workspace, api_url, linked_projects);
        print_check("Dispatch manager", &row);
        let scope = config::resolve_project_id(None, Some(&workspace))
            .ok()
            .map(|id| super::dispatch_listen::runner_scope(&id, api_url));
        if let Some(question) = scope.as_ref().and_then(|scope| {
            runner_register_offer(scope, row.is_warn(), attended || assume_yes, dry_run)
        }) {
            if assume_yes || confirm_default_yes(question)? {
                register_runner(&workspace, api_url, linked_projects).await;
            }
        }
    }
    let workspace_row = row_check(&launch.row);
    if skip_checks && workspace_row.is_warn() {
        // The row is part of the pre-launch check; keep the warning visible.
        print_check("Workspace", &workspace_row);
    }
    if let Some(row) = devbox_row.as_ref().filter(|r| skip_checks && r.is_warn()) {
        print_check("Devbox shell", row);
    }
    let (command_args, arg_rows) = tool_command_args(&launch, args);
    for (label, row) in &arg_rows {
        print_check(label, row);
    }
    let effective_tool = launch.tool.as_str();
    let args: &[String] = &command_args;

    // ── 4.5. Named Claude account (`--account`)
    // ──────────────────────────────────────────────────────────────────────
    //
    // Explicit only, never automatic: a single name per invocation, or the
    // existing default (`~/.claude`) when none is given. Scoped to
    // claude-cli/both projects; ignored (with a warning) elsewhere, since
    // CLAUDE_CONFIG_DIR has no effect on any other tool.
    let claude_config_dir: Option<std::path::PathBuf> =
        match resolve_account(&config::Config::dir()?, agent_owner.as_deref(), account)? {
            AccountResolution::NoOverride {
                warn_ignored: Some(name),
            } => {
                println!(
                    "   {} --account '{}' has no effect: this project's agent_owner \
                 is not claude-cli/both.",
                    style("!").bold().yellow(),
                    name
                );
                None
            }
            AccountResolution::NoOverride { warn_ignored: None } => None,
            AccountResolution::Selected(dir) => {
                fs::create_dir_all(&dir).with_context(|| {
                    format!("could not create account directory {}", dir.display())
                })?;
                Some(dir)
            }
        };

    // ── 4.6. Per-project gh CLI profile: Phase A ─────
    // ──────────────────────────────────────────────────────────────────────
    //
    // Side-effect-limited preview: ensure the isolated profile directory
    // exists (idempotent, harmless, matches the same always-safe pattern
    // as the Claude account directory above) and check whether it already
    // has a login. No seeding is attempted here, so this is safe to run
    // even for `--dry-run`. Applies to all tools, not just Claude Code.
    // The profile is optional: without its directory the shell's own login
    // is used.
    let config_dir = config::Config::dir()?;
    let gh_profile_dir: Option<std::path::PathBuf> = gh_effective
        .as_ref()
        .and_then(|gh| git::ensure_gh_profile_dir(&config_dir, &gh.profile).ok());
    // A profile with a login that was rejected (another account, or not
    // verifiable) is not "empty": Phase B must not replace its warning by
    // seeding.
    let mut gh_cached_login = false;
    let mut gh_outcome: GhOutcome = match (&gh_effective, &gh_profile_dir) {
        (Some(gh), Some(dir)) if git::gh_is_authenticated(dir, &gh.host) => {
            gh_cached_login = true;
            cached_gh_outcome(&workspace, gh, git_config.as_ref(), dir)
        }
        (Some(gh), Some(_)) => GhOutcome::Fallback {
            warning: gh_login_hint(gh, "no cached login yet"),
        },
        (Some(gh), None) => GhOutcome::Fallback {
            warning: gh_login_hint(gh, "its directory could not be created"),
        },
        _ => GhOutcome::NotConfigured,
    };

    // ── 5. Dry-run / show-env output ─────────────────────────────────────────
    if dry_run || show_env {
        print_env_table(&workspace, effective_tool, &to_inject, &skipped, args);
        print_gh_env_plan(&gh_outcome, &to_inject);
        if dry_run {
            if let Some(out) = out.as_ref() {
                let mut checks = report.checks.clone();
                checks.extend(super::machine::recorded_checks());
                report.checks = checks;
                report.exit_code = super::machine::exit_code(false, false, false, report.failed());
                report
                    .extra
                    .insert("tool".into(), serde_json::json!(effective_tool));
                out.finish(&report);
            }
            return Ok(());
        }
        // show_env: wait for user confirmation
        println!(
            "   Press {} to launch {}, or {} to abort...",
            style("Enter").bold(),
            style(effective_tool).bold(),
            style("Ctrl+C").bold()
        );
        let mut buf = String::new();
        std::io::stdin().read_line(&mut buf)?;
        println!();
    }

    // ── 5.5a. Zellij: never nest into a running session ─────────────────────
    // Zellij started from a pane applies the layout as new tabs of the
    // *current* session instead of creating the project's session.
    let zellij_session = (effective_tool == "zellij")
        .then(|| super::zellij_guard::layout_arg(args))
        .flatten()
        .and_then(|layout| fs::read_to_string(layout).ok())
        .and_then(|kdl| super::zellij_guard::session_name(&kdl));
    // Copying from a pane must reach the system clipboard; warn at most
    // once per day and CLI version, never block.
    if effective_tool == "zellij" {
        let source = zellij_config_source(
            run_target.as_ref(),
            &workspace,
            ZellijHost::detect().config_env.as_deref(),
        );
        if let Some(notice) =
            super::zellij_clipboard::run_notice(&source, &workspace, &config::Config::dir()?)
        {
            println!("   {} {}", style("!").bold().yellow(), notice);
        }
    }
    if effective_tool == "zellij" {
        match super::zellij_guard::detect_nested(zellij_session.as_deref()) {
            super::zellij_guard::Nested::No => {}
            super::zellij_guard::Nested::SameSession(name) => {
                println!(
                    "   {} Already running in zellij session {name}.",
                    style("OK").bold().green()
                );
                // The layout only applies to a new session; open the pane
                // in the running one instead.
                if dispatch_pane {
                    print_check(
                        "Dispatch pane",
                        &super::dispatch_status::open_pane_in_session(),
                    );
                }
                if actor_panes {
                    print_check(
                        "Actor panes",
                        &CheckResult::Info(
                            "apply to a new session; leave this one and run nexus run --actor-panes again".into(),
                        ),
                    );
                }
                return Ok(());
            }
            super::zellij_guard::Nested::OtherSession(name) => {
                anyhow::bail!(
                    "already inside zellij session {}; start nexus run from a plain terminal \
                     (or detach first) so the project session is not mixed into it",
                    name.as_deref().unwrap_or("(unknown)")
                );
            }
        }
    }

    // ── 5.5b. Zellij: an exited session would be resurrected ──────────────
    // `attach_to_session` attaches to a serialized (EXITED) session and
    // restores its old layout instead of starting the current one.
    let session_start = zellij_session.as_deref().map(|name| {
        let state = super::zellij_guard::list_sessions()
            .map(|s| super::zellij_guard::state_of(&s, name))
            .unwrap_or(super::zellij_guard::SessionState::Missing);
        (name, super::zellij_guard::session_start(state, resume))
    });

    // ── 5.6. Per-project gh CLI profile: Phase B ─────
    // ──────────────────────────────────────────────────────────────────────
    //
    // Attempt to seed an empty profile now that we know this is a real
    // launch (`--dry-run` already returned above). Has real side effects:
    // a keyring lookup, an interactive Y/n prompt unless `--yes`, and a
    // `gh auth login --with-token` call. The seed token is never logged.
    if let (Some(gh), Some(dir)) = (&gh_effective, &gh_profile_dir) {
        if !gh_cached_login && matches!(gh_outcome, GhOutcome::Fallback { .. }) {
            gh_outcome = seed_gh_profile(&workspace, gh, git_config.as_ref(), dir, assume_yes)
                .unwrap_or_else(|e| GhOutcome::Fallback {
                    warning: gh_login_hint(gh, &format!("could not be set up: {e}")),
                });
        }
    }
    match &gh_outcome {
        GhOutcome::Ready { status_line, .. } => {
            println!("   {} GitHub: {}", style("~").bold().cyan(), status_line);
        }
        GhOutcome::Fallback { warning } => {
            println!("   {} {}", style("!").bold().yellow(), warning);
        }
        GhOutcome::NotConfigured => {}
    }

    // ── 5.5. Keep project-scoped Nexus credentials in sync with the global
    // login (single source of truth: ~/.config/nexus/credentials.toml,
    // managed exclusively via 'nexus login') ──────────────────────────────
    //
    // opencode.json / .mcp.json intentionally bake a literal
    // NEXUS_API_URL/NEXUS_PRIVATE_TOKEN (not an {env:} reference) so the MCP
    // config is self-sufficient even when the tool is launched without
    // 'nexus run' (e.g. directly from an IDE). That's a deliberate,
    // tested design (see nexus_core pull tests): not a bug. The actual gap
    // is that the baked copy silently drifts from
    // the global login token whenever 'nexus login' rotates it, with nothing
    // to notice or fix it short of re-running 'nexus init'/'nexus pull'.
    // Since 'nexus run' already resolves the current, live-verified token on
    // every invocation, it's the natural place to keep the baked copy fresh
    // automatically: the user only ever has to think about one place
    // (`nexus login`), and every subsequent `nexus run` self-heals the rest.
    if let Some(token) = resolve_token() {
        let project_id = config::resolve_project_id(None, Some(&workspace)).ok();
        // Runs git subprocesses: keep it off the async workers.
        let sync = {
            let (workspace, api_url) = (workspace.clone(), api_url.to_string());
            tokio::task::spawn_blocking(move || {
                sync_mcp_credentials(&workspace, &api_url, &token, project_id.as_deref())
            })
            .await
            .map_err(|e| anyhow::anyhow!("credential sync task failed: {e}"))
            .and_then(|r| r)
        };
        match sync {
            Ok(paths) if !paths.is_empty() => {
                println!(
                    "   {} refreshed Nexus credentials in: {}",
                    style("~").bold().cyan(),
                    paths.join(", ")
                );
            }
            Ok(_) => {}
            Err(e) => {
                // Never block the run over a best-effort sync.
                println!(
                    "   {} could not sync Nexus credentials into MCP configs: {}",
                    style("!").bold().yellow(),
                    e
                );
            }
        }
    }

    super::code_signals::finish_for_run(code_report).await;

    // ── 5.9. Claude Code preflight ───────────────────────────────────────────
    // Runs before the workspace opens, also with --skip-checks: a missing or
    // broken `claude` would otherwise only show up as failing panes.
    // OpenCode started directly needs no Claude Code, whoever owns the project.
    if effective_tool == "claude"
        || (wants_claude(agent_owner.as_deref()) && effective_tool != "opencode")
    {
        claude_preflight(skip_claude_check)?;
        // Never blocks: a missing plugin program only costs that plugin.
        for row in super::plugin_requirements::missing_rows(&plugin_requirements, &workspace) {
            print_check("Plugin program", &row);
        }
    }

    // ── 6. Pre-launch checks ─────────────────────────────────────────────────
    let billing_row = billing_auth_check(agent_owner.as_deref(), &to_inject);
    if skip_checks {
        // The one row of the panel that always counts: without it the session
        // could silently run on metered billing.
        if billing_row.is_fail() {
            print_check("Billing Auth", &billing_row);
            anyhow::bail!(BILLING_ABORT);
        }
    } else {
        let launch_env = super::plugin_env::EnvFiles::from_launch(
            to_inject
                .iter()
                .map(|(k, v, source)| (k.as_str(), v.as_str(), *source == enc_env::FILE)),
            secrets,
        );
        let should_continue = run_prelaunch_checks(
            no_db,
            api_url,
            &workspace,
            effective_tool,
            agent_owner.as_deref(),
            &env_file_path,
            force,
            countdown_secs,
            account,
            &gh_outcome,
            secrets,
            &launch_env,
            billing_row,
            workspace_row,
            devbox_row,
            zellij_session
                .as_deref()
                .map(super::zellij_guard::socket_check),
            session_start
                .map(|(name, start)| super::zellij_guard::session_start_check(name, start)),
        )
        .await?;
        if !should_continue {
            return Ok(());
        }
    }

    // ── 6.5. Decrypt the encrypted env file ──────────────────────────────────
    // As late as possible, so a start that a check stops asks for no PIN,
    // and before anything of the workspace changes.
    if let Some(enc) = enc.as_ref().filter(|_| needs_decrypt) {
        println!("   Decrypting {} ...", style(enc_env::FILE).bold());
        let mut values = enc_env::decrypt(&workspace, enc)?;
        for (key, value, source) in &mut to_inject {
            if *source != enc_env::FILE {
                continue;
            }
            *value = values
                .remove(key)
                .ok_or_else(|| anyhow::anyhow!("{} has no {key} once decrypted", enc_env::FILE))?;
            if let Verdict::Refused(reason) = enc_env::verdict(&filter, key, value) {
                anyhow::bail!("{key} from {}: {reason}", enc_env::FILE);
            }
        }
    }
    if let Some((name, super::zellij_guard::SessionStart::FreshAfterDelete)) = session_start {
        super::zellij_guard::delete_session(name)?;
        println!(
            "   {} removed exited zellij session {name} (stale resurrect state)",
            style("i").bold().blue()
        );
    }

    // ── 7. Inject env vars (filtered in step 4 by `EnvFilter`) ─────────
    for (key, value, _) in &to_inject {
        env::set_var(key, value);
    }

    // Named Claude account (see step 4.5): set after the general injection
    // loop so it is never mistaken for a plugin/secret var, and skip if the
    // shell already has CLAUDE_CONFIG_DIR set (never overwrite an
    // explicitly-set shell var, same rule as the injection loop above).
    if let Some(dir) = &claude_config_dir {
        // `to_inject` holds only what the shell did not set.
        let from_file = to_inject.iter().any(|(k, _, _)| k == "CLAUDE_CONFIG_DIR");
        if env::var_os("CLAUDE_CONFIG_DIR").is_some() && !from_file {
            println!(
                "   {} CLAUDE_CONFIG_DIR is already set in the shell: \
                 --account '{}' ignored to avoid overriding it.",
                style("!").bold().yellow(),
                account.unwrap_or_default()
            );
        } else {
            env::set_var("CLAUDE_CONFIG_DIR", dir);
        }
    }

    // Per-project gh CLI profile (see steps 4.6/5.6): set GH_CONFIG_DIR/
    // GH_HOST and strip any ambient token env vars so a leaked shell
    // credential cannot silently authenticate `gh` as the wrong account
    // underneath the selected profile. Applies to all tools, not just
    // Claude Code. On `GhOutcome::Fallback`, the environment is left
    // *completely* untouched -- a session must never end up less
    // authenticated than it would have been without Nexus.
    if let GhOutcome::Ready { plan, .. } = &gh_outcome {
        env::set_var("GH_CONFIG_DIR", &plan.config_dir);
        if let Some(host) = &plan.host_override {
            env::set_var("GH_HOST", host);
        } else if other_gh_host(env::var("GH_HOST").ok().as_deref()) {
            env::remove_var("GH_HOST");
            println!(
                "   {} removed GH_HOST from the environment (the project's gh profile is for github.com)",
                style("~").bold().yellow()
            );
        }
        // Checked now, after the env files were injected: a token from
        // `.env.nexus.local` would otherwise win over the profile.
        let present: Vec<&str> = GH_TOKEN_ENV_VARS
            .iter()
            .copied()
            .filter(|v| env::var_os(v).is_some())
            .collect();
        for var in &present {
            env::remove_var(var);
        }
        if !present.is_empty() {
            println!(
                "   {} removed {} from the environment (per-project gh profile active)",
                style("~").bold().yellow(),
                present.join(", ")
            );
        }
    }

    // ── 7.5. Managed Claude Code plugins ──────
    // After the env injection so a named account (CLAUDE_CONFIG_DIR) gets
    // the plugins. Uses the settings the last pull recorded in the CCX
    // lock; failures are printed and never block the launch.
    if wants_claude(agent_owner.as_deref()) {
        let spec = super::claude_plugins::locked_spec(&workspace, &agentic_root);
        super::claude_plugins::sync_workspace(
            &workspace,
            &agentic_root,
            spec.as_ref(),
            Some(super::claude_plugins::LAUNCH_BUDGET),
        );
    }

    // ── 8. Launch the tool ───────────────────────────────────────────────────
    // The layout and config approved at the checks are checked again right
    // before the start: a file changed in between is not started.
    if launch.workspace {
        for rel in &launch.approved_inputs {
            if !super::consent::approved_on_disk(&workspace, rel) {
                anyhow::bail!(
                    "{rel} changed after the checks; not started (run nexus pull to review it)"
                );
            }
        }
    }
    if use_exec {
        exec_tool(effective_tool, args)
    } else {
        // Capture git state before launch for post-session diff
        let head_before = git_head_sha(&workspace);
        let tags_before = git_tags(&workspace);
        let start = Instant::now();
        let run_start_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let exit_code = spawn_tool(effective_tool, args)?;

        // ── 9. Post-session summary ──────────────────────────────────────
        let elapsed = start.elapsed();

        // A zellij that exits right away failed to start; its reason is
        // only in its log.
        if effective_tool == "zellij"
            && exit_code != 0
            && elapsed.as_secs() < super::zellij_guard::EARLY_EXIT_SECS
        {
            print_zellij_start_failure(exit_code);
        }

        // Show spinner so the user knows post-processing is in progress.
        let spinner = ProgressBar::new_spinner();
        spinner.set_style(
            ProgressStyle::with_template("{spinner:.cyan} {msg}")
                .unwrap()
                .tick_strings(&["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]),
        );
        spinner.set_message("Session ended: collecting summary. Press Ctrl+C to skip.");
        spinner.enable_steady_tick(std::time::Duration::from_millis(80));

        // Race: collect stats vs. user pressing Ctrl+C to skip.
        //
        // git_head_sha/git_tags are synchronous (they call
        // std::process::Command::output(), which blocks the current OS
        // thread until the subprocess exits). Calling them directly inside
        // this async block would run them to completion before the first
        // real .await point, which prevents tokio::select! from ever
        // noticing ctrl_c() completed until the git call itself returns --
        // silently defeating the "Press Ctrl+C to skip" promise above for
        // as long as that git call takes (including if a pager or a slow
        // repo makes it take much longer than expected).
        // Running them via spawn_blocking moves the blocking
        // work onto tokio's dedicated blocking thread pool, so ctrl_c() can
        // actually win the race at any time.
        let workspace_for_git = workspace.clone();
        let before = head_before.clone();
        let summary_result = tokio::select! {
            _ = tokio::signal::ctrl_c() => None,
            result = async {
                let (git_changes, tags_after) = tokio::task::spawn_blocking(move || {
                    let ws = &workspace_for_git;
                    (git_changes(ws, before.as_deref()), git_tags(ws))
                })
                .await
                .unwrap_or_default();
                let (token_stats, activity_stats) = if !no_db {
                    fetch_session_stats(api_url, &workspace, run_start_ms).await
                } else {
                    (None, None)
                };
                Some((git_changes, tags_after, token_stats, activity_stats))
            } => result,
        };

        spinner.finish_and_clear();

        match summary_result {
            Some((git_changes, tags_after, token_stats, activity_stats)) => {
                print_session_summary(
                    &workspace,
                    elapsed,
                    exit_code,
                    &git_changes,
                    &tags_before,
                    &tags_after,
                    run_start_ms,
                    token_stats.as_ref(),
                    activity_stats.as_ref(),
                    agent_owner.as_deref(),
                    &launch.summary,
                );
            }
            None => {
                println!("\n  {} Summary skipped.", style("⚡").cyan(),);
            }
        }

        std::process::exit(exit_code);
    }
}

// ---------------------------------------------------------------------------
// Credential sync: keep baked opencode.json / .mcp.json Nexus MCP
// credentials in sync with the current global login
// ---------------------------------------------------------------------------

/// Patch the `mcp.nexus.environment` block of `opencode.json` (and, if
/// present, the top-level `mcpServers.nexus.env` block of `.mcp.json`)
/// in place, only touching `NEXUS_API_URL`/`NEXUS_PRIVATE_TOKEN` (and
/// `NEXUS_PROJECT_ID` when the workspace is linked) and only if they differ
/// from the currently-resolved values. Returns the list of relative paths
/// that were actually rewritten (empty if already in sync or the files don't
/// exist: this is best-effort and silent when there's nothing to do).
///
/// Deliberately does NOT touch any other keys/formatting beyond those
/// fields, and does not create either file if absent (that's
/// `nexus init`/`nexus pull`'s job).
fn sync_mcp_credentials(
    workspace: &Path,
    api_url: &str,
    token: &str,
    project_id: Option<&str>,
) -> anyhow::Result<Vec<String>> {
    let mut wanted = vec![("NEXUS_API_URL", api_url), ("NEXUS_PRIVATE_TOKEN", token)];
    if let Some(id) = project_id.filter(|id| !id.is_empty()) {
        wanted.push(("NEXUS_PROJECT_ID", id));
    }

    let mut changed = Vec::new();
    for (rel, pointer) in [
        ("opencode.json", "/mcp/nexus/environment"),
        (".mcp.json", "/mcpServers/nexus/env"),
    ] {
        let path = workspace.join(rel);
        if !path.is_file() {
            continue;
        }
        // Never refresh the token in a file git tracks: a commit would
        // publish it (`nexus pull` writes an env reference there instead).
        if nexus_core::config::trust::is_git_tracked(&path) {
            continue;
        }
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(e) => {
                warn_mcp_sync_failed(rel, &e.to_string());
                continue;
            }
        };
        let Ok(mut root) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let Some(env) = root.pointer_mut(pointer).and_then(|v| v.as_object_mut()) else {
            continue;
        };
        let mut dirty = false;
        for (key, value) in &wanted {
            if env.get(*key).and_then(|v| v.as_str()) != Some(*value) {
                env.insert(
                    (*key).to_string(),
                    serde_json::Value::String((*value).to_string()),
                );
                dirty = true;
            }
        }
        if dirty {
            let out = serde_json::to_string_pretty(&root)? + "\n";
            // One file failing does not keep the other one stale.
            match super::shadow::write_token_file(workspace, rel, &out, &[rel]) {
                Ok(()) => changed.push(rel.to_string()),
                Err(e) => warn_mcp_sync_failed(rel, &e.to_string()),
            }
        }
    }

    Ok(changed)
}

fn warn_mcp_sync_failed(rel: &str, error: &str) {
    println!(
        "   {} could not sync Nexus credentials into {rel}: {error}",
        style("!").bold().yellow()
    );
}

// ---------------------------------------------------------------------------
// Env display
// ---------------------------------------------------------------------------

/// Value of an injected env var as shown in the env table: secrets
/// (names with TOKEN, SECRET, PASSWORD, KEY, AUTH or CREDENTIAL) are masked,
/// long values are shortened.
#[cfg(test)]
fn env_display_value(key: &str, value: &str) -> String {
    env_display_value_from(key, value, "")
}

/// Like [`env_display_value`]; every value from the secrets file
/// `.env.nexus.local` is masked, whatever its key.
fn env_display_value_from(key: &str, value: &str, source: &str) -> String {
    if source == enc_env::FILE {
        return "(encrypted)".into();
    }
    let upper = key.to_ascii_uppercase();
    let secret = source == ".env.nexus.local"
        || ["TOKEN", "SECRET", "PASSWORD", "KEY", "AUTH", "CREDENTIAL"]
            .iter()
            .any(|w| upper.contains(w));
    if secret {
        mask_token(value)
    } else if value.chars().count() > 40 {
        format!("{}...", value.chars().take(8).collect::<String>())
    } else {
        value.to_string()
    }
}

fn print_env_table(
    workspace: &Path,
    tool: &str,
    to_inject: &[(String, String, &str)],
    skipped: &[String],
    args: &[String],
) {
    let project_name = resolve_project_name(workspace);
    println!();
    println!("   Project: {}", style(project_name).bold());
    println!("   Tool:    {}", style(tool).bold());
    println!();
    if to_inject.is_empty() && skipped.is_empty() {
        println!(
            "   {} No plugin env vars found (run 'nexus pull' first)",
            style("!").bold().yellow()
        );
    } else {
        println!(
            "   Resolved env-vars ({} injected, {} skipped: already in shell):",
            to_inject.len(),
            skipped.len()
        );
        for (k, v, source) in to_inject {
            let display_val = env_display_value_from(k, v, source);
            println!(
                "     {:<36} = {:<20}  [{}]",
                style(k).bold(),
                display_val,
                style(source).dim()
            );
        }
        if !skipped.is_empty() {
            println!();
            for k in skipped {
                println!("     {:<36}   (skipped: already in shell)", style(k).dim());
            }
        }
    }
    println!();
    println!(
        "   Would exec: {}{}",
        tool,
        if args.is_empty() {
            String::new()
        } else {
            format!(" {}", args.join(" "))
        }
    );
    println!();
}

/// Print the resolved per-project `gh` profile plan for `--dry-run`/
/// `--show-env`: the `GH_CONFIG_DIR` (and
/// `GH_HOST`, if overridden) that will be set, and the *names* of any
/// ambient token env vars that will be removed from the child (never the
/// values). No-op when no `gh` profile is configured for this project.
/// The gh token variables the launch removes: those in the shell plus those
/// the env files would inject (removal happens after injection).
fn removed_gh_tokens(
    shell: &[&'static str],
    to_inject: &[(String, String, &str)],
) -> Vec<&'static str> {
    GH_TOKEN_ENV_VARS
        .iter()
        .copied()
        .filter(|v| shell.contains(v) || to_inject.iter().any(|(k, _, _)| k == v))
        .collect()
}

fn print_gh_env_plan(outcome: &GhOutcome, to_inject: &[(String, String, &str)]) {
    match outcome {
        GhOutcome::NotConfigured => {}
        GhOutcome::Ready { plan, status_line } => {
            println!("   gh profile ({status_line}):");
            println!(
                "     {:<36} = {}",
                style("GH_CONFIG_DIR").bold(),
                plan.config_dir.display()
            );
            if let Some(host) = &plan.host_override {
                println!("     {:<36} = {}", style("GH_HOST").bold(), host);
            }
            let removed = removed_gh_tokens(&plan.tokens_to_remove, to_inject);
            if !removed.is_empty() {
                println!("     removed from child env: {}", removed.join(", "));
            }
            println!();
        }
        GhOutcome::Fallback { warning } => {
            println!("   gh profile: {warning}");
            println!();
        }
    }
}

// ---------------------------------------------------------------------------
// Tool-flavor resolution
// ---------------------------------------------------------------------------

/// Decide which binary `nexus run` launches.
///
/// Priority (highest first):
/// 1. `--tool <bin>` on the command line
/// 2. an explicit `run.default_tool` in `~/.config/nexus/config.toml`
/// 3. the linked project's `agent_owner` (`claude-cli` -> `claude`)
/// 4. [`config::DEFAULT_RUN_TOOL`]
fn resolve_effective_tool(
    cli_tool: Option<&str>,
    configured_default: Option<&str>,
    agent_owner: Option<&str>,
) -> String {
    if let Some(t) = cli_tool.filter(|t| !t.is_empty()) {
        return t.to_string();
    }
    if let Some(t) = configured_default.filter(|t| !t.is_empty()) {
        return t.to_string();
    }
    config::tool_for_agent_owner(agent_owner).to_string()
}

/// Terminal workspaces `nexus run` has a launcher for (`--workspace`,
/// `[run] workspace`, `run_target.workspace`).
pub(crate) const SUPPORTED_WORKSPACES: &[&str] = &["none", "zellij"];

/// Where the workspace choice came from (shown in the preflight row and
/// the session summary).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkspaceSource {
    /// `--plain` (shorthand for `--workspace none`).
    Plain,
    /// `--workspace <name>`.
    Flag,
    /// `[run] workspace` in `.nexus/config.toml`.
    LocalConfig,
    /// The backend's `run_target.workspace` (team default).
    Project,
}

impl WorkspaceSource {
    fn label(self) -> &'static str {
        match self {
            WorkspaceSource::Plain => "--plain",
            WorkspaceSource::Flag => "--workspace",
            WorkspaceSource::LocalConfig => "local config: run.workspace",
            WorkspaceSource::Project => "project default",
        }
    }
}

/// The preflight "Workspace" row as a check result.
fn row_check(row: &(RowLevel, String)) -> CheckResult {
    match row.0 {
        RowLevel::Info => CheckResult::Info(row.1.clone()),
        RowLevel::Pass => CheckResult::Pass(row.1.clone()),
        RowLevel::Warn => CheckResult::Warn(row.1.clone()),
    }
}

/// Validate a workspace name against [`SUPPORTED_WORKSPACES`].
pub(crate) fn validate_workspace(name: &str, source: &str) -> anyhow::Result<()> {
    if SUPPORTED_WORKSPACES.contains(&name) {
        return Ok(());
    }
    anyhow::bail!(
        "unsupported workspace '{}' ({}); supported: {}",
        name,
        source,
        SUPPORTED_WORKSPACES.join(", ")
    )
}

/// Severity of the preflight "Workspace" row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowLevel {
    Info,
    Pass,
    Warn,
}

/// What `nexus run` starts: the binary, arguments placed before the
/// operator's own `-- <args>`, the preflight "Workspace" row, and the
/// session-summary line. `workspace` is true when the tool runs inside the
/// zellij workspace (the operator's args would reach zellij, not the tool);
/// `ignored_tool_args` lists the `run_target.tool_args` a backend still sent.
#[derive(Debug, PartialEq, Eq)]
struct Launch {
    tool: String,
    leading_args: Vec<String>,
    row: (RowLevel, String),
    summary: String,
    workspace: bool,
    ignored_tool_args: Vec<String>,
    /// Workspace files this launch passes to Zellij that need approval
    /// (the project layout unless it is the team layout, and a project
    /// config): checked again right before the start.
    approved_inputs: Vec<String>,
}

/// `run_target.tool_args` of a Claude Code target. None is passed: the
/// backend must not be able to add flags (e.g. ones that loosen
/// permissions) to the operator's session, and it no longer sends any, so
/// they are listed as ignored. Other tools get none.
fn ignored_tool_args(tool: &str, run_target: Option<&nexus_core::api::RunTarget>) -> Vec<String> {
    let Some(target) = run_target.filter(|t| t.tool == "claude" && tool == "claude") else {
        return Vec::new();
    };
    let mut ignored: Vec<String> = Vec::new();
    for arg in &target.tool_args {
        if !ignored.contains(arg) {
            ignored.push(arg.clone());
        }
    }
    ignored
}

/// The tool's command line (the launch's own args, then the operator's
/// `-- <args>`) and the preflight rows about them. In the zellij workspace
/// the operator's args would reach zellij, not the tool in its pane, so they
/// are dropped with a warning.
fn tool_command_args(
    launch: &Launch,
    args: &[String],
) -> (Vec<String>, Vec<(&'static str, CheckResult)>) {
    let mut rows = Vec::new();
    if !launch.ignored_tool_args.is_empty() {
        rows.push((
            "Tool args",
            CheckResult::Warn(format!(
                "ignored (not allowed): {}",
                launch.ignored_tool_args.join(" ")
            )),
        ));
    }
    let args: &[String] = if launch.workspace && !args.is_empty() {
        rows.push((
            "Arguments",
            CheckResult::Warn(format!(
                "ignored in the zellij workspace: {} (use --plain to pass them to the tool)",
                args.join(" ")
            )),
        ));
        &[]
    } else {
        args
    };
    ([launch.leading_args.as_slice(), args].concat(), rows)
}

/// Programs `nexus run` starts when the backend selects them.
const RUN_TARGET_TOOLS: &[&str] = &["claude", "opencode"];

/// Drop what the backend selected but the operator has not approved: an
/// unknown program (the default tool starts instead), and a layout or
/// Zellij config file that is not on disk as approved (the team layout and
/// the default config are used). Returns notes for what was dropped.
fn vet_run_target(
    mut target: nexus_core::api::RunTarget,
    approved: impl Fn(&str) -> bool,
) -> (nexus_core::api::RunTarget, Vec<String>) {
    let mut notes = Vec::new();
    if !target.tool.is_empty() && !RUN_TARGET_TOOLS.contains(&target.tool.as_str()) {
        notes.push(format!(
            "run target tool {:?} ignored: not a known tool (use --tool to start it)",
            target.tool
        ));
        target.tool.clear();
    }
    if let Some(layout) = target.layout.take() {
        if layout == TEAM_LAYOUT || approved(&layout) {
            target.layout = Some(layout);
        } else {
            notes.push(format!(
                "layout {layout} not used: not approved as it is (run nexus pull)"
            ));
        }
    }
    if let Some(config) = target.config.take() {
        if approved(&config) {
            target.config = Some(config);
        } else {
            notes.push(format!(
                "Zellij config {config} not used: not approved as it is (run nexus pull)"
            ));
        }
    }
    (target, notes)
}

fn tool_label(tool: &str) -> String {
    match tool {
        "claude" => "Claude Code".into(),
        "opencode" => "OpenCode".into(),
        other => other.into(),
    }
}

/// The committed team-default layout (CCX), kept for older CLIs and as
/// fallback while the personal layout has not been pulled yet.
const TEAM_LAYOUT: &str = ".nexus/claude/nexus-claude.kdl";

/// What `nexus run` needs to know about the host's Zellij.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ZellijHost {
    pub available: bool,
    /// `ZELLIJ_CONFIG_FILE` set by the user (non-empty).
    pub config_env: Option<String>,
}

impl ZellijHost {
    pub(crate) fn detect() -> Self {
        ZellijHost {
            available: on_path("zellij"),
            config_env: env::var("ZELLIJ_CONFIG_FILE")
                .ok()
                .filter(|v| !v.trim().is_empty()),
        }
    }
}

/// Which Zellij config a `nexus run` session uses. `zellij --config` replaces the global config
/// completely, so the project file is a full config rendered by the backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ZellijConfigSource {
    /// `ZELLIJ_CONFIG_FILE` set by the user: it wins, no `--config`.
    Env(String),
    /// The project-local `run_target.config`, present on disk.
    Project(String),
    /// `run_target.config` is set but not pulled yet: global config.
    ProjectMissing(String),
    /// No project config: Zellij's global config.
    Global,
}

impl ZellijConfigSource {
    /// Human label (doctor, JSON).
    pub(crate) fn label(&self) -> String {
        match self {
            ZellijConfigSource::Env(p) => format!("{p} (ZELLIJ_CONFIG_FILE)"),
            ZellijConfigSource::Project(p) => format!("{p} (project-local)"),
            ZellijConfigSource::ProjectMissing(p) => {
                format!("global (project-local {p} not found, run nexus pull)")
            }
            ZellijConfigSource::Global => "global (~/.config/zellij/config.kdl)".into(),
        }
    }

    pub(crate) fn kind(&self) -> &'static str {
        match self {
            ZellijConfigSource::Env(_) => "env",
            ZellijConfigSource::Project(_) => "project",
            ZellijConfigSource::ProjectMissing(_) => "project_missing",
            ZellijConfigSource::Global => "global",
        }
    }
}

/// Resolve the Zellij config source: an explicit `ZELLIJ_CONFIG_FILE`,
/// then `run_target.config` when the file exists, else the global config.
pub(crate) fn zellij_config_source(
    run_target: Option<&nexus_core::api::RunTarget>,
    workspace: &Path,
    config_env: Option<&str>,
) -> ZellijConfigSource {
    if let Some(p) = config_env.filter(|p| !p.trim().is_empty()) {
        return ZellijConfigSource::Env(p.to_string());
    }
    match run_target
        .and_then(|t| t.config.as_deref())
        .filter(|c| !c.trim().is_empty())
    {
        Some(rel) if workspace.join(rel).is_file() => ZellijConfigSource::Project(rel.to_string()),
        Some(rel) => ZellijConfigSource::ProjectMissing(rel.to_string()),
        None => ZellijConfigSource::Global,
    }
}

/// Resolve the start.
///
/// Tool: `--tool`, else `run_target.tool`, else [`resolve_effective_tool`]
/// (older backends).
///
/// Workspace, highest priority first: `--plain` / `--workspace`, the local
/// `[run] workspace`, then `run_target.workspace` (the project default,
/// not applied when `--tool` overrides the tool). `zellij` starts the tool
/// through `zellij [--config <run_target.config>] --layout <run_target.layout>`;
/// if zellij or the layout is missing the tool starts directly and the row
/// is a WARN. A missing project config falls back to the global one (WARN).
///
/// `run_target.tool_args` are never passed (see [`ignored_tool_args`]); in
/// the zellij workspace the layout carries the pane command.
fn resolve_launch(
    cli_tool: Option<&str>,
    configured_default: Option<&str>,
    agent_owner: Option<&str>,
    run_target: Option<&nexus_core::api::RunTarget>,
    workspace_choice: Option<(&str, WorkspaceSource)>,
    workspace: &Path,
    zellij: &ZellijHost,
) -> Launch {
    let cli_tool = cli_tool.filter(|t| !t.is_empty());
    let tool = match (cli_tool, run_target) {
        (Some(t), _) => t.to_string(),
        // An empty tool: the backend chose none, or vet_run_target dropped it.
        (None, Some(target)) if !target.tool.is_empty() => target.tool.clone(),
        (None, _) => resolve_effective_tool(None, configured_default, agent_owner),
    };
    let (name, source) = workspace_choice.unwrap_or_else(|| {
        let project = run_target
            .filter(|_| cli_tool.is_none())
            .and_then(|t| t.workspace.as_deref())
            .unwrap_or("none");
        (project, WorkspaceSource::Project)
    });
    let label = tool_label(&tool);
    let src = source.label();
    let override_level = if source == WorkspaceSource::Project {
        RowLevel::Pass
    } else {
        RowLevel::Info
    };
    let direct = |row: (RowLevel, String), summary: String| {
        let ignored_tool_args = ignored_tool_args(&tool, run_target);
        Launch {
            tool: tool.clone(),
            leading_args: Vec::new(),
            row,
            summary,
            workspace: false,
            ignored_tool_args,
            approved_inputs: Vec::new(),
        }
    };

    if name != "zellij" {
        return direct(
            (
                override_level,
                format!("{label}, plain (no zellij) [{src}]"),
            ),
            format!("plain ({src})"),
        );
    }
    // The layout's panes start the project's tool, not the one of `--tool`.
    let layout_tool = run_target
        .map(|t| t.tool.as_str())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| config::tool_for_agent_owner(agent_owner));
    if tool != layout_tool && cli_tool.is_some() {
        return direct(
            (
                RowLevel::Warn,
                format!(
                    "{label}, plain: the zellij layout starts {}, not {label} [{src}]",
                    tool_label(layout_tool)
                ),
            ),
            format!("plain, layout is for another tool ({src})"),
        );
    }
    let layout_rel = run_target
        .and_then(|t| t.layout.as_deref())
        .unwrap_or(TEAM_LAYOUT);
    let mut layout = workspace.join(layout_rel);
    // The personal layout is written by `nexus pull`; until then
    // the committed team default still starts the workspace.
    let mut fallback_note = String::new();
    if !layout.is_file() && layout_rel != TEAM_LAYOUT && workspace.join(TEAM_LAYOUT).is_file() {
        layout = workspace.join(TEAM_LAYOUT);
        fallback_note = format!("; {layout_rel} not found, run nexus pull");
    }
    let layout_rel = if fallback_note.is_empty() {
        layout_rel
    } else {
        TEAM_LAYOUT
    };
    if !zellij.available {
        return direct(
            (
                RowLevel::Warn,
                format!("{label}, plain: zellij not found (install via devbox) [{src}]"),
            ),
            format!("plain, zellij not found ({src})"),
        );
    }
    if !layout.is_file() {
        return direct(
            (
                RowLevel::Warn,
                format!("{label}, plain: layout {layout_rel} not found (run nexus pull) [{src}]"),
            ),
            format!("plain, layout missing ({src})"),
        );
    }
    let config = zellij_config_source(run_target, workspace, zellij.config_env.as_deref());
    let mut leading_args = Vec::new();
    if let ZellijConfigSource::Project(ref rel) = config {
        leading_args.push("--config".to_string());
        leading_args.push(workspace.join(rel).display().to_string());
    }
    leading_args.push("--layout".to_string());
    leading_args.push(layout.display().to_string());
    let config_note = match &config {
        ZellijConfigSource::Env(p) => format!(", config {p} (ZELLIJ_CONFIG_FILE)"),
        ZellijConfigSource::Project(rel) => format!(", config {rel}"),
        ZellijConfigSource::ProjectMissing(rel) => {
            format!("; config {rel} not found, run nexus pull")
        }
        ZellijConfigSource::Global => String::new(),
    };
    let warn = !fallback_note.is_empty() || matches!(config, ZellijConfigSource::ProjectMissing(_));
    let mut approved_inputs = Vec::new();
    if layout_rel != TEAM_LAYOUT {
        approved_inputs.push(layout_rel.to_string());
    }
    if let ZellijConfigSource::Project(ref rel) = config {
        approved_inputs.push(rel.clone());
    }
    Launch {
        tool: "zellij".to_string(),
        leading_args,
        row: (
            if warn { RowLevel::Warn } else { RowLevel::Pass },
            format!("{label} in zellij ({layout_rel}{fallback_note}{config_note}) [{src}]"),
        ),
        summary: format!("zellij ({src})"),
        workspace: true,
        ignored_tool_args: Vec::new(),
        approved_inputs,
    }
}

/// Whether `binary` is an executable file on `PATH`.
pub(crate) fn on_path(binary: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths)
                .any(|dir| super::claude_probe::is_executable(&dir.join(binary)))
        })
        .unwrap_or(false)
}

/// Stop the launch when Claude Code is missing or not runnable; put an
/// off-PATH install on `PATH` so the tool (and every workspace pane)
/// finds it.
fn claude_preflight(skip: bool) -> anyhow::Result<()> {
    use super::claude_probe::{self, ClaudeProbe};
    if skip {
        print_check(
            "Claude Code",
            &CheckResult::Warn("check skipped (--skip-claude-check)".into()),
        );
        return Ok(());
    }
    let probe = claude_probe::probe();
    print_check("Claude Code", &probe.check_result());
    if probe.is_fatal() {
        anyhow::bail!(
            "Claude Code is required to start this workspace; install it with `{}` \
             (or pass --skip-claude-check for headless use)",
            claude_probe::INSTALL_HINT
        );
    }
    if let ClaudeProbe::OffPath { dir, .. } = &probe {
        if let Some(path) = claude_probe::path_with(dir, env::var_os("PATH").as_deref()) {
            env::set_var("PATH", path);
            println!(
                "   {} added {} to PATH for this session",
                style("~").bold().yellow(),
                dir.display()
            );
        }
    }
    Ok(())
}

/// Marks a `nexus run` restarted through `devbox run`, so it never offers
/// the restart a second time.
const DEVBOX_RESTART_ENV: &str = "NEXUS_DEVBOX_RESTART";

/// The login shell of the run that restarted itself in devbox. `devbox run`
/// can start the script without `SHELL`; zellij then opens its panes with
/// `/bin/sh` instead of the operator's shell.
const DEVBOX_OUTER_SHELL_ENV: &str = "NEXUS_DEVBOX_OUTER_SHELL";

/// The `SHELL` to give the started tool: the outer run's shell when this run
/// was restarted in devbox and `SHELL` got lost on the way; `None` otherwise.
fn restored_shell(
    restarted: bool,
    shell: Option<std::ffi::OsString>,
    outer: Option<std::ffi::OsString>,
) -> Option<std::ffi::OsString> {
    let missing = shell.is_none_or(|s| s.is_empty());
    (restarted && missing)
        .then_some(outer)
        .flatten()
        .filter(|s| !s.is_empty())
}

/// [`restored_shell`] for this process.
fn shell_for_tool() -> Option<std::ffi::OsString> {
    restored_shell(
        env::var_os(DEVBOX_RESTART_ENV).is_some(),
        env::var_os("SHELL"),
        env::var_os(DEVBOX_OUTER_SHELL_ENV),
    )
}

/// The preflight "Devbox shell" row; `None` for a workspace without
/// `devbox.json` outside any devbox shell.
fn devbox_shell_row(
    state: &super::auth::DevboxShell,
    devbox_installed: bool,
) -> Option<CheckResult> {
    use super::auth::DevboxShell;
    match state {
        DevboxShell::Active => Some(CheckResult::Pass("active".into())),
        DevboxShell::OtherProject(root) => Some(CheckResult::Warn(format!(
            "active for {root}, not this workspace: its devbox packages are missing"
        ))),
        DevboxShell::Inactive if devbox_installed => Some(CheckResult::Warn(
            "inactive: devbox packages are missing (start nexus run inside devbox shell)".into(),
        )),
        DevboxShell::Inactive => Some(CheckResult::Warn(
            "inactive and devbox is not installed: devbox packages are missing".into(),
        )),
        DevboxShell::NotUsed => None,
    }
}

/// Whether `nexus run` offers to restart itself through `devbox run`: a
/// devbox workspace outside any devbox shell, devbox installed, someone at
/// the terminal, not already restarted, and not a dry run.
fn offers_devbox_restart(
    state: &super::auth::DevboxShell,
    devbox_installed: bool,
    attended: bool,
    restarted: bool,
    dry_run: bool,
) -> bool {
    *state == super::auth::DevboxShell::Inactive
        && devbox_installed
        && attended
        && !restarted
        && !dry_run
}

/// `devbox run -c <workspace> -- <exe> <args>` with the restart marker.
fn devbox_restart_command(
    workspace: &Path,
    exe: &Path,
    args: &[std::ffi::OsString],
) -> std::process::Command {
    let mut cmd = std::process::Command::new("devbox");
    cmd.arg("run")
        .arg("-c")
        .arg(workspace)
        .arg("--")
        .arg(exe)
        .args(args)
        .env(DEVBOX_RESTART_ENV, "1");
    if let Some(shell) = env::var_os("SHELL").filter(|s| !s.is_empty()) {
        cmd.env(DEVBOX_OUTER_SHELL_ENV, shell);
    }
    cmd
}

/// Replace this process with the same `nexus run` inside the devbox
/// environment (`devbox run` runs the init hook and exports the shell's
/// variables). Returns only on failure.
fn restart_in_devbox(workspace: &Path) -> anyhow::Result<()> {
    let exe = env::current_exe().context("could not locate the nexus binary")?;
    let args: Vec<std::ffi::OsString> = env::args_os().skip(1).collect();
    println!(
        "   {} devbox run -- nexus {}",
        style("~").bold().cyan(),
        args.iter()
            .map(|a| a.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    );
    println!(
        "   {} devbox prepares the environment first: checking or installing its packages can \
         take several minutes (first start, or after devbox.json changed). Ctrl+C aborts.",
        style("~").bold().cyan()
    );
    let mut cmd = devbox_restart_command(workspace, &exe, &args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        let err = cmd.exec();
        anyhow::bail!("could not start devbox run: {err}");
    }
    #[cfg(not(unix))]
    {
        let status = cmd.status().context("could not start devbox run")?;
        std::process::exit(status.code().unwrap_or(1));
    }
}

/// The question `nexus run` asks to register the dispatch runner, or to
/// bind this project to it, when the dispatches pane could not listen
/// otherwise; `None` when there is nothing to offer (bound already, no
/// linked projects, nobody to ask, or a dry run).
fn runner_register_offer(
    scope: &super::dispatch_listen::RunnerScope,
    warned: bool,
    attended: bool,
    dry_run: bool,
) -> Option<&'static str> {
    use super::dispatch_listen::RunnerScope;
    if !warned || !attended || dry_run {
        return None;
    }
    match scope {
        RunnerScope::Unregistered => Some("Register the dispatch runner on this machine now?"),
        RunnerScope::Unbound(_) => Some("Bind this project to the dispatch runner now?"),
        RunnerScope::Unreadable | RunnerScope::Bound => None,
    }
}

/// `nexus dispatch runner register` with its defaults (notify mode, the
/// linked project added to earlier bindings), then the manager row again.
/// A failure is a warning: the start goes on without the runner.
async fn register_runner(workspace: &Path, api_url: &str, linked_projects: Option<usize>) {
    let result = super::dispatch_runner::register(
        api_url,
        super::dispatch_runner::RegisterOptions {
            project_ids: &[],
            mode: "notify",
            name: None,
            expires_days: super::dispatch_runner::DEFAULT_EXPIRES_DAYS,
            replace: false,
        },
    )
    .await;
    let row = match result {
        Ok(()) => super::dispatch_status::runner_check(workspace, api_url, linked_projects),
        Err(e) => CheckResult::Warn(format!(
            "registration failed: {e}; run: {}",
            super::dispatch_listen::REGISTER_CMD
        )),
    };
    print_check("Dispatch manager", &row);
}

/// Ask a yes/no question; Enter means yes.
fn confirm_default_yes(question: &str) -> anyhow::Result<bool> {
    print!("   {} {} [Y/n] ", style("?").bold().cyan(), question);
    std::io::stdout().flush()?;
    let mut answer = String::new();
    // EOF (closed stdin) is no answer: it never confirms.
    let read = std::io::stdin().read_line(&mut answer)?;
    Ok(default_yes_answer(read, &answer))
}

/// Does this project run Claude Code? See [`config::is_claude_owner`].
fn wants_claude(agent_owner: Option<&str>) -> bool {
    config::is_claude_owner(agent_owner)
}

/// Does this project run OpenCode? Unknown/absent flavors (and the retired
/// `both`) count as OpenCode.
fn wants_opencode(agent_owner: Option<&str>) -> bool {
    !wants_claude(agent_owner)
}

// ---------------------------------------------------------------------------
// Named Claude account switching (`--account`)
// ---------------------------------------------------------------------------
//
// Claude Code derives its Keychain credential storage key from
// `CLAUDE_CONFIG_DIR` (verified live against a fresh directory demanding its
// own `/login`). Pointing different invocations at different directories
// under `~/.config/nexus/claude-accounts/<name>/` gives each named account
// its own isolated login and OAuth refresh cycle, entirely client-side:
// Nexus never stores or is aware of which account is selected.
//
// Hard constraint from the dispatch: explicit only, never automatic. There
// is deliberately no rotation, no quota/rate-limit detection, and no
// fallback list here: a single name per invocation, or the existing
// default (`~/.claude`) when no name is given.

/// Reserved `--account` value meaning "explicitly select the implicit
/// default identity" (`~/.claude`, no `CLAUDE_CONFIG_DIR` override).
///
/// Functionally identical to omitting `--account` entirely, so a caller can
/// always write `--account <name>` in scripts/aliases regardless of how many
/// real named accounts currently exist. Never
/// treated as a creatable directory name: this alias is matched before
/// [`validate_account_name`]/[`claude_account_dir`] are ever consulted for
/// it, so a literal directory named `default` under `claude-accounts/` is
/// never created via this path, and a real `--account default` slot can
/// never be provisioned.
const DEFAULT_ACCOUNT_ALIAS: &str = "default";

/// Validate an `--account <name>` value before it is used to build a path.
///
/// Rejects anything that could escape `~/.config/nexus/claude-accounts/`
/// (path separators, `..`, empty names) or that is not a plain identifier.
/// This is a local directory-naming safeguard, not a security boundary
/// against a hostile filesystem: consistent with the rest of the CLI's
/// treatment of user-supplied path components.
fn validate_account_name(name: &str) -> anyhow::Result<()> {
    if name.is_empty() {
        anyhow::bail!("--account name must not be empty");
    }
    if name == "." || name == ".." {
        anyhow::bail!("--account name '{}' is not a valid directory name", name);
    }
    let is_valid = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !is_valid {
        anyhow::bail!(
            "--account name '{}' must contain only letters, digits, '-', or '_'",
            name
        );
    }
    Ok(())
}

/// Resolve the `CLAUDE_CONFIG_DIR` for a validated `--account <name>`.
fn claude_account_dir(config_dir: &Path, name: &str) -> std::path::PathBuf {
    config_dir.join("claude-accounts").join(name)
}

/// Outcome of deciding what `--account <name>` means for this invocation,
/// before any filesystem I/O. Kept separate from directory creation
/// (performed by the caller only for `Selected`) so the decision itself,
/// including the reserved `default` alias and the non-claude-project case,
/// can be unit tested without touching disk.
#[derive(Debug, PartialEq, Eq)]
enum AccountResolution {
    /// No `CLAUDE_CONFIG_DIR` override: `~/.claude` is used as-is. Covers no
    /// `--account`, the `default` alias, and, carrying the name to warn
    /// about, a real name on a project that is not claude-cli/both.
    NoOverride { warn_ignored: Option<String> },
    /// A validated real account name; the caller creates `dir` before use.
    Selected(std::path::PathBuf),
}

/// Pure decision core for `--account` resolution. See [`AccountResolution`] for what each outcome
/// means.
fn resolve_account(
    config_dir: &Path,
    agent_owner: Option<&str>,
    account: Option<&str>,
) -> anyhow::Result<AccountResolution> {
    match account {
        None => Ok(AccountResolution::NoOverride { warn_ignored: None }),
        Some(name) if name == DEFAULT_ACCOUNT_ALIAS => {
            Ok(AccountResolution::NoOverride { warn_ignored: None })
        }
        Some(name) => {
            if !wants_claude(agent_owner) {
                Ok(AccountResolution::NoOverride {
                    warn_ignored: Some(name.to_string()),
                })
            } else {
                validate_account_name(name)?;
                Ok(AccountResolution::Selected(claude_account_dir(
                    config_dir, name,
                )))
            }
        }
    }
}

/// Check to surface which Claude account (if any) is active, so the operator
/// is not guessing which Keychain identity `claude` will use.
fn account_check(agent_owner: Option<&str>, account: Option<&str>) -> Option<CheckResult> {
    if !wants_claude(agent_owner) {
        return None;
    }
    Some(match account {
        Some(name) if name == DEFAULT_ACCOUNT_ALIAS => {
            CheckResult::Pass("default (~/.claude, explicit)".into())
        }
        Some(name) => CheckResult::Pass(format!("'{}' (CLAUDE_CONFIG_DIR override)", name)),
        None => CheckResult::Pass("default (~/.claude)".into()),
    })
}

/// Whether the MCP config `name` defines the Nexus server. A file that is
/// not plain JSON (comments) is only searched for the name.
fn has_nexus_server(name: &str, text: &str) -> bool {
    let pointer = match name {
        ".mcp.json" => "/mcpServers/nexus",
        _ => "/mcp/nexus",
    };
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(doc) => doc.pointer(pointer).is_some_and(|v| v.is_object()),
        Err(_) => text.contains("\"nexus\""),
    }
}

/// Check the MCP config artifact(s) that actually matter for this project's
/// tool flavor.
///
/// This once unconditionally inspected `opencode.json` and
/// told `claude-cli` projects to "run 'nexus init'" for a file they are never
/// supposed to have. The authoritative artifact is `opencode.json` for
/// OpenCode and the root `.mcp.json` for Claude Code.
fn mcp_config_check(workspace: &Path, agent_owner: Option<&str>) -> CheckResult {
    let mut expected: Vec<&str> = Vec::new();
    if wants_opencode(agent_owner) {
        expected.push("opencode.json");
    }
    if wants_claude(agent_owner) {
        expected.push(".mcp.json");
    }

    let mut configured: Vec<&str> = Vec::new();
    let mut no_nexus_block: Vec<&str> = Vec::new();
    let mut missing: Vec<&str> = Vec::new();

    for name in &expected {
        let path = workspace.join(name);
        if !path.exists() {
            missing.push(name);
        } else if has_nexus_server(name, &fs::read_to_string(&path).unwrap_or_default()) {
            configured.push(name);
        } else {
            no_nexus_block.push(name);
        }
    }

    if !missing.is_empty() {
        return CheckResult::Warn(format!(
            "No {}: run 'nexus init' or 'nexus pull'",
            missing.join(", ")
        ));
    }
    if !no_nexus_block.is_empty() {
        return CheckResult::Warn(format!(
            "{} exists but no nexus MCP block",
            no_nexus_block.join(", ")
        ));
    }
    CheckResult::Pass(format!("{} (nexus MCP configured)", configured.join(", ")))
}

/// Check whether an inherited API-key credential would silently defeat a
/// Claude Max subscription.
///
/// Claude Code's auth precedence puts `ANTHROPIC_API_KEY` /
/// `ANTHROPIC_AUTH_TOKEN` ahead of the Keychain OAuth subscription login: if
/// either is present and non-empty in the environment `claude` inherits, it
/// authenticates via metered API-key billing instead of the Max
/// subscription, with no warning or error in the common case. Nexus
/// workspaces commonly carry `ANTHROPIC_API_KEY` in `.env.nexus.local` for
/// unrelated reasons (BYOK provider keys, other tooling), and `nexus run`
/// injects those vars into the process environment before spawning the
/// tool, so this is the default shape of such a workspace, not a contrived
/// edge case. The injection happens after this check: `to_inject` is what
/// it will add.
///
/// This is a billing-correctness bug, not a UX rough edge, and unlike the
/// other pre-launch checks it is NOT bypassable via `--force` (enforced by
/// the caller in `run_prelaunch_checks`) or `--skip-checks`. Scoped strictly to `claude-cli`
/// projects; `direct_provider`/`nexus_gateway` projects rely on this
/// variable being present and are unaffected (`agent_owner` is never
/// `claude-cli` for them).
fn billing_auth_check(
    agent_owner: Option<&str>,
    to_inject: &[(String, String, &'static str)],
) -> CheckResult {
    let has_var = |name: &str| tool_will_see(name, env::var_os(name).as_deref(), to_inject);
    billing_auth_check_with(
        agent_owner,
        has_var("ANTHROPIC_API_KEY"),
        has_var("ANTHROPIC_AUTH_TOKEN"),
    )
}

/// Why a start ends at a failed [`billing_auth_check`].
const BILLING_ABORT: &str =
    "not started: the billing check failed (--force and --skip-checks do not bypass it)";

/// Whether the tool will have a non-empty `name`: from the shell, which
/// wins, or from the env files.
fn tool_will_see(
    name: &str,
    shell: Option<&std::ffi::OsStr>,
    to_inject: &[(String, String, &'static str)],
) -> bool {
    match shell {
        Some(v) => !v.is_empty(),
        None => to_inject.iter().any(|(k, v, _)| k == name && !v.is_empty()),
    }
}

/// Pure core of [`billing_auth_check`], parameterized on credential
/// presence instead of reading process env directly, so tests can exercise
/// it without mutating global env state (avoids parallel-test flakiness).
fn billing_auth_check_with(
    agent_owner: Option<&str>,
    has_api_key: bool,
    has_auth_token: bool,
) -> CheckResult {
    if !wants_claude(agent_owner) {
        return CheckResult::Pass("n/a (not a Claude Code project)".into());
    }

    let mut offending: Vec<&str> = Vec::new();
    if has_api_key {
        offending.push("ANTHROPIC_API_KEY");
    }
    if has_auth_token {
        offending.push("ANTHROPIC_AUTH_TOKEN");
    }

    if offending.is_empty() {
        return CheckResult::Pass(
            "no API-key credentials set (Max subscription auth active)".into(),
        );
    }

    CheckResult::Fail(format!(
        "{} is set: Claude Code will use metered API-key billing instead of your \
         Max subscription. Unset it for this session or remove it from \
         .env.nexus.local before running.",
        offending.join(", ")
    ))
}

// ---------------------------------------------------------------------------
// Pre-launch checks
// ---------------------------------------------------------------------------

/// The Headroom row when its request got no usable answer. A refused token is
/// the operator's to fix before the start; a Nexus that does not answer only
/// costs the compression and never holds the start up.
fn headroom_request_failed(e: &nexus_core::Error) -> CheckResult {
    let text = format!(
        "HEADROOM_MODE=transform, but live preflight failed: {e}; the \
         nexus-headroom-intercept plugin will silently fall back to \
         'observe' mode (no compression). Run 'nexus status' / 'nexus login'."
    );
    use nexus_core::Error::{Forbidden, Unauthorized};
    if matches!(e, Unauthorized(_) | Forbidden(_)) {
        CheckResult::Fail(text)
    } else {
        CheckResult::Warn(text)
    }
}

/// What the pre-launch checks mean for the start.
#[derive(Debug, PartialEq, Eq)]
enum LaunchDecision {
    /// Never started, not even with `--force`.
    Stop,
    /// The operator decides.
    Ask,
    Go,
}

fn launch_decision(checks: &[(&str, CheckResult)], force: bool) -> LaunchDecision {
    let mut failed = checks.iter().filter(|(_, c)| c.is_fail()).peekable();
    if failed.peek().is_none() {
        LaunchDecision::Go
    } else if failed.any(|(label, _)| *label == "Billing Auth") {
        LaunchDecision::Stop
    } else if force {
        LaunchDecision::Go
    } else {
        LaunchDecision::Ask
    }
}

/// Run pre-launch checks and return `true` if the tool should be launched.
#[allow(clippy::too_many_arguments)]
async fn run_prelaunch_checks(
    no_db: bool,
    api_url: &str,
    workspace: &Path,
    tool: &str,
    agent_owner: Option<&str>,
    env_file: &Path,
    force: bool,
    countdown_secs: u64,
    account: Option<&str>,
    gh_outcome: &GhOutcome,
    secrets: enc_env::Setting,
    launch_env: &super::plugin_env::EnvFiles,
    billing_row: CheckResult,
    workspace_row: CheckResult,
    devbox_row: Option<CheckResult>,
    zellij_socket_row: Option<CheckResult>,
    zellij_session_row: Option<CheckResult>,
) -> anyhow::Result<bool> {
    println!();
    println!("{} Nexus Pre-launch Check", style(">>").bold().cyan());
    println!();

    // Spinner while collecting check results
    let spinner = ProgressBar::new_spinner();
    spinner.set_style(
        ProgressStyle::with_template("{spinner:.cyan} {msg}")
            .unwrap()
            .tick_strings(&["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]),
    );
    spinner.set_message("Running Nexus pre-launch checks...");
    spinner.enable_steady_tick(std::time::Duration::from_millis(80));

    let mut checks: Vec<(&str, CheckResult)> = Vec::new();

    // Workspace
    let nexus_dir = workspace.join(".nexus");
    let mut linked_project_id: Option<String> = None;
    let ws_check = if nexus_dir.exists() {
        match config::load_linked_project(Some(workspace)) {
            Ok(Some(p)) => {
                linked_project_id = Some(p.id.clone());
                CheckResult::Pass(format!("{} ({})", p.name, &p.id[..8.min(p.id.len())]))
            }
            Ok(None) => CheckResult::Warn("No project linked: run 'nexus link'".into()),
            Err(_) => CheckResult::Warn("Could not read project config".into()),
        }
    } else {
        CheckResult::Fail("No .nexus/ directory: run 'nexus init'".into())
    };
    checks.push(("Project", ws_check));
    checks.push(("Workspace", workspace_row));
    if let Some(row) = devbox_row {
        checks.push(("Devbox shell", row));
    }
    if let Some(row) = zellij_socket_row {
        checks.push(("Zellij socket", row));
    }
    if let Some(row) = zellij_session_row {
        checks.push(("Zellij session", row));
    }

    // Auth
    let resolved_token = resolve_token();
    let auth_check = match &resolved_token {
        Some(t) => CheckResult::Pass(mask_token(t)),
        None => CheckResult::Fail("Not authenticated: run 'nexus login'".into()),
    };
    checks.push(("Auth", auth_check));

    // Classification: read from the hub, never cached; `--no-db` asks nothing.
    let ask_hub = (!no_db).then_some(());
    if let (Some(()), Some(token), Some(pid)) = (ask_hub, &resolved_token, &linked_project_id) {
        if let Ok(client) = nexus_core::api::NexusClient::new(api_url, Some(token.clone())) {
            if let Some(c) = super::classification::try_fetch(&client, pid).await {
                checks.push((
                    "Classification",
                    CheckResult::Info(super::classification::summary_line(&c)),
                ));
            }
        }
    }

    // MCP Config: which artifact is authoritative depends on the project's
    // tool flavor: OpenCode reads opencode.json,
    // Claude Code reads the root .mcp.json written by `claude_render`.
    checks.push(("MCP Config", mcp_config_check(workspace, agent_owner)));

    // Billing Auth: hard-stop, not bypassable via --force (see below).
    checks.push(("Billing Auth", billing_row));

    // Account: which named Claude account (if any) is active, so the
    // operator is not guessing which Keychain identity `claude` will use.
    if let Some(result) = account_check(agent_owner, account) {
        checks.push(("Account", result));
    }

    // gh Auth: reflects the final, post-seeding-attempt outcome from
    // steps 4.6/5.6. Never a hard Fail: a session
    // without an isolated gh identity still launches, just with the
    // environment left untouched (see `GhOutcome::Fallback`).
    match gh_outcome {
        GhOutcome::Ready { status_line, .. } => {
            checks.push(("gh Auth", CheckResult::Pass(status_line.clone())));
        }
        GhOutcome::Fallback { warning } => {
            checks.push(("gh Auth", CheckResult::Warn(warning.clone())));
        }
        GhOutcome::NotConfigured => {}
    }

    // Plugin Env
    let env_check = if env_file.exists() {
        let map = parse_env_file(env_file);
        if map.is_empty() {
            CheckResult::Warn(".nexus/env exists but is empty".into())
        } else {
            CheckResult::Pass(format!(".nexus/env ({} vars)", map.len()))
        }
    } else {
        CheckResult::Warn("No .nexus/env: run 'nexus pull' first".into())
    };
    checks.push(("Plugin Env", env_check));

    // Tool binary
    let tool_check = match cmd_version(tool, &["--version"]) {
        Some(v) => {
            let short = v.lines().next().unwrap_or(&v);
            let short = if short.chars().count() > 60 {
                format!("{}...", short.chars().take(57).collect::<String>())
            } else {
                short.to_string()
            };
            CheckResult::Pass(format!("{} ({})", tool, short))
        }
        None => CheckResult::Fail(format!("'{}' not found in PATH", tool)),
    };
    checks.push(("Tool", tool_check));

    // Headroom: live-verified, not just env-var presence.
    //
    // Fix: this check previously only inspected
    // whether HEADROOM_MODE=transform was set locally, which kept reporting
    // PASS for weeks while the `nexus-headroom-intercept` OpenCode plugin was
    // silently downgraded to observe mode by a stale/invalid token. We now
    // call the same `/api/mcp/projects/{id}/preflight` endpoint the plugin
    // itself uses, so a credential or reachability problem surfaces here
    // *before* the tool launches, not just in a JSONL log file afterwards.
    let headroom_mode = launch_env.value("HEADROOM_MODE");

    // Asked once: this row and the plugin rows below describe the same answer.
    let hub = if no_db {
        None
    } else {
        super::plugin_env::ask_hub(
            api_url,
            resolved_token.as_deref(),
            linked_project_id.as_deref(),
        )
        .await
    };

    let headroom_check = match (&headroom_mode, &linked_project_id, &resolved_token) {
        (Some(m), _, _) if m != "transform" => CheckResult::Warn(format!(
            "HEADROOM_MODE={} (expected 'transform' for full compression)",
            m
        )),
        (None, _, _) => {
            CheckResult::Warn("HEADROOM_MODE not set: headroom will use 'observe' mode".into())
        }
        (Some(m), _, _) if no_db => {
            CheckResult::Warn(format!("HEADROOM_MODE={m} (--no-db: not verified)"))
        }
        (Some(_), None, _) => CheckResult::Warn(
            "HEADROOM_MODE=transform, but no project linked to verify: run 'nexus link'".into(),
        ),
        (Some(_), _, None) => CheckResult::Warn(
            "HEADROOM_MODE=transform, but not authenticated: run 'nexus login'".into(),
        ),
        (Some(m), Some(_), Some(_)) => match &hub {
            Some(Ok(preflight)) if preflight.headroom_enabled => {
                CheckResult::Pass(format!("HEADROOM_MODE={} (preflight verified)", m))
            }
            Some(Ok(_)) => CheckResult::Fail(
                "HEADROOM_MODE=transform, but the 'headroom' plugin is not enabled \
                 for this project on the Nexus platform"
                    .into(),
            ),
            Some(Err(e)) => headroom_request_failed(e),
            None => CheckResult::Warn(format!("HEADROOM_MODE={m} (not verified)")),
        },
    };
    checks.push(("Headroom", headroom_check));

    // Plugin variables and settings (decided locally, no live check here).
    if no_db {
        let row = CheckResult::Info("not checked (--no-db)".into());
        checks.push(("Plugin env", row));
    } else {
        for (_, c) in
            super::plugin_env::checks(hub, workspace, false, secrets, Some(launch_env)).await
        {
            checks.push(("Plugin env", c));
        }
    }

    // Done collecting: clear spinner and print results
    spinner.finish_and_clear();

    for (label, result) in &checks {
        print_check(label, result);
    }
    println!();

    // Billing-auth failures are a silent-billing-bypass class of bug, not a
    // convenience warning: refuse to launch even with --force. An inherited
    // ANTHROPIC_API_KEY/ANTHROPIC_AUTH_TOKEN cannot be safely stripped here
    // either, since it may be legitimately needed elsewhere in the same
    // shell (a different tool, or a non-Claude-Max project run from the
    // same terminal): the user must decide, not us.
    let decision = launch_decision(&checks, force);
    if decision == LaunchDecision::Stop {
        anyhow::bail!(BILLING_ABORT);
    }

    let fail_count = checks.iter().filter(|(_, c)| c.is_fail()).count();
    let warn_count = checks.iter().filter(|(_, c)| c.is_warn()).count();
    let pass_count = checks.len() - fail_count - warn_count;

    if fail_count > 0 {
        println!(
            "  {} {} passed, {} warnings, {} failed",
            style("RESULT").bold().red(),
            pass_count,
            warn_count,
            fail_count,
        );
        println!();
        if decision == LaunchDecision::Go {
            println!(
                "   {} checks failed (--force: continuing anyway)",
                fail_count
            );
            println!();
        } else {
            println!("   {} checks failed. Continue anyway? [y/N] ", fail_count);
            let mut buf = String::new();
            std::io::stdin().read_line(&mut buf)?;
            let answer = buf.trim().to_lowercase();
            if answer != "y" && answer != "yes" {
                println!("   Aborted.");
                return Ok(false);
            }
            println!();
        }
    } else if warn_count > 0 {
        println!(
            "  {} {} passed, {} warnings",
            style("RESULT").bold().yellow(),
            pass_count,
            warn_count,
        );
        if !force {
            println!();
            launch_countdown(tool, countdown_secs)?;
        }
        println!();
    } else {
        println!(
            "  {} All {} checks passed",
            style("RESULT").bold().green(),
            pass_count,
        );
        if !force {
            println!();
            launch_countdown(tool, countdown_secs)?;
        }
        println!();
    }

    Ok(true)
}

// ---------------------------------------------------------------------------
// Launch countdown
// ---------------------------------------------------------------------------

/// Display a countdown before launching `tool`.
///
/// If `secs` is 0, launches immediately without any output.
/// The user can press Enter to skip the countdown or Ctrl+C to abort.
fn launch_countdown(tool: &str, secs: u64) -> anyhow::Result<()> {
    if secs == 0 {
        return Ok(());
    }

    // Set terminal to raw mode so we can detect Enter without waiting for newline
    let _raw_guard = RawModeGuard::enter();

    for remaining in (1..=secs).rev() {
        print!(
            "\r   Launching {} in {}s… ({} to skip, {} to abort)",
            style(tool).bold(),
            style(remaining).bold().cyan(),
            style("Enter").bold().green(),
            style("Ctrl+C").bold(),
        );
        std::io::stdout().flush()?;

        // Sleep in small increments to check for Enter press
        for _ in 0..20 {
            if key_pressed(libc::STDIN_FILENO, 50) {
                // User pressed Enter: skip remaining countdown
                print!("\r{}\r", " ".repeat(80));
                std::io::stdout().flush()?;
                return Ok(());
            }
        }
    }
    // Clear the countdown line
    print!("\r{}\r", " ".repeat(80));
    std::io::stdout().flush()?;
    Ok(())
}

/// Wait up to `wait_ms` for input on `fd` and take one byte of it. End of
/// input counts as a key. Nothing keeps reading afterwards, so whatever comes
/// later belongs to the launched tool.
fn key_pressed(fd: libc::c_int, wait_ms: u64) -> bool {
    let start = std::time::Instant::now();
    let wait = std::time::Duration::from_millis(wait_ms);
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid pollfd, and a one-byte buffer for the read.
    let ready = unsafe { libc::poll(&mut poll, 1, wait_ms as libc::c_int) };
    if ready > 0 && poll.revents & (libc::POLLIN | libc::POLLHUP) != 0 {
        let mut byte = [0u8; 1];
        return unsafe { libc::read(fd, byte.as_mut_ptr().cast(), 1) } >= 0;
    }
    // An interrupted or unsupported poll must not speed the countdown up.
    std::thread::sleep(wait.saturating_sub(start.elapsed()));
    false
}

/// RAII guard to set terminal to raw mode and restore on drop.
struct RawModeGuard {
    original: libc::termios,
}

impl RawModeGuard {
    fn enter() -> Option<Self> {
        unsafe {
            let mut original: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut original) != 0 {
                return None;
            }
            let mut raw = original;
            // Disable canonical mode and echo
            raw.c_lflag &= !(libc::ICANON | libc::ECHO);
            raw.c_cc[libc::VMIN] = 1;
            raw.c_cc[libc::VTIME] = 0;
            if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) != 0 {
                return None;
            }
            Some(Self { original })
        }
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.original);
        }
    }
}

// ---------------------------------------------------------------------------
// Tool launching
// ---------------------------------------------------------------------------

/// Spawn the tool as a child process, wait for exit, return exit code.
fn spawn_tool(tool: &str, args: &[String]) -> anyhow::Result<i32> {
    let mut command = std::process::Command::new(tool);
    command.args(args);
    if let Some(shell) = shell_for_tool() {
        command.env("SHELL", shell);
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("failed to launch '{tool}'"))?;

    let status = child
        .wait()
        .with_context(|| format!("failed to wait for '{tool}'"))?;

    Ok(status.code().unwrap_or(1))
}

/// Explain an early zellij exit: the last lines of its log and the path.
fn print_zellij_start_failure(exit_code: i32) {
    println!();
    println!(
        "   {} zellij exited with code {exit_code} right after the start.",
        style("!").bold().red()
    );
    if let Some(lines) = super::zellij_guard::log_tail(15) {
        println!("   Last lines of the zellij log:");
        for line in lines {
            println!("     {}", style(line).dim());
        }
    }
    println!("   Full log: {}", super::zellij_guard::log_path().display());
}

/// Replace the current process with the tool (Unix exec semantics).
/// On non-Unix, falls back to spawn+wait+exit.
fn exec_tool(tool: &str, args: &[String]) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let mut command = std::process::Command::new(tool);
        command.args(args);
        if let Some(shell) = shell_for_tool() {
            command.env("SHELL", shell);
        }
        let err = command.exec();
        Err(err).with_context(|| format!("failed to exec '{tool}'"))
    }

    #[cfg(not(unix))]
    {
        let code = spawn_tool(tool, args)?;
        std::process::exit(code);
    }
}

// ---------------------------------------------------------------------------
// Post-session summary
// ---------------------------------------------------------------------------

/// Is a headroom adapter installed in this workspace for the project's flavor?
///
/// OpenCode ships it as `.opencode/plugins/nexus-headroom-intercept.ts`.
/// Claude Code ships it as a hook adapter under `.claude/hooks/` (v0.19.0)
/// whose file name is server-supplied, so match on the plugin name
/// rather than a fixed path.
fn headroom_adapter_installed(workspace: &Path, agent_owner: Option<&str>) -> bool {
    if wants_opencode(agent_owner)
        && workspace
            .join(".opencode/plugins/nexus-headroom-intercept.ts")
            .exists()
    {
        return true;
    }
    if wants_claude(agent_owner) {
        if let Ok(entries) = fs::read_dir(workspace.join(".claude").join("hooks")) {
            return entries.flatten().any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .contains("headroom")
            });
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn print_session_summary(
    workspace: &Path,
    elapsed: std::time::Duration,
    exit_code: i32,
    git_changes: &GitChanges,
    tags_before: &[String],
    tags_after: &[String],
    run_start_ms: u64,
    token_stats: Option<&TokenStats>,
    activity_stats: Option<&ActivityStats>,
    agent_owner: Option<&str>,
    workspace_summary: &str,
) {
    let hrs = elapsed.as_secs() / 3600;
    let mins = (elapsed.as_secs() % 3600) / 60;
    let secs = elapsed.as_secs() % 60;

    let duration_str = if hrs > 0 {
        format!("{}h {}m {}s", hrs, mins, secs)
    } else if mins > 0 {
        format!("{}m {}s", mins, secs)
    } else {
        format!("{}s", secs)
    };

    println!();
    println!(
        "{}",
        style("─────────────────────────────────────────────").dim()
    );
    println!("  {}", style("Nexus Session Summary").bold());
    println!(
        "{}",
        style("─────────────────────────────────────────────").dim()
    );
    println!("  Duration:     {}", style(&duration_str).bold());
    println!("  Workspace:    {}", workspace_summary);
    println!(
        "  Exit code:    {}",
        if exit_code == 0 {
            style(exit_code.to_string()).green()
        } else {
            style(exit_code.to_string()).red()
        }
    );

    // Git activity
    if *git_changes != GitChanges::Unknown {
        println!();
        println!("  {}:", style("Git Activity").bold());
    }
    match git_changes {
        GitChanges::Moved { commits, diff } => {
            if let Some(n) = commits {
                println!("    Commits:    {}", n);
            }
            if let Some(stat) = diff {
                println!("    Changes:    {}", stat);
            }
        }
        GitChanges::None => println!("    {}", style("No commits during session").dim()),
        GitChanges::Unknown => {}
    }

    // New releases (tags)
    let new_tags: Vec<&String> = tags_after
        .iter()
        .filter(|t| !tags_before.contains(t))
        .collect();
    if !new_tags.is_empty() {
        println!(
            "    Releases:   {}",
            new_tags
                .iter()
                .map(|t| style(t).bold().green().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }

    // Headroom stats from .nexus/headroom-intercept.jsonl
    // Only show this section if headroom is configured for this workspace
    let headroom_active =
        env::var("HEADROOM_MODE").is_ok() || headroom_adapter_installed(workspace, agent_owner);
    let headroom = read_headroom_stats(workspace, run_start_ms);
    if headroom_active || headroom.is_some() {
        println!();
        print!("  {}:     ", style("Headroom").bold());
        let mode = headroom
            .as_ref()
            .and_then(|h| h.mode.clone())
            .or_else(|| headroom_gate_mode(workspace, env::var("HEADROOM_MODE").ok()))
            .unwrap_or_else(|| "unknown".to_string());
        let mode_style = if mode == "transform" {
            style(&mode).green()
        } else {
            style(&mode).yellow()
        };
        match headroom {
            Some(ref h) => {
                println!("{} mode", mode_style);
                if h.compressions > 0 || h.locally_applied > 0 {
                    println!(
                        "    {} compressions, {} local transforms, ~{} tokens saved",
                        h.compressions, h.locally_applied, h.potential_saved_tokens
                    );
                }
                println!(
                    "    {} observations, {} skips, {} passthroughs",
                    h.observations, h.skips, h.passthroughs
                );
                if h.cache_integrity_failures > 0 {
                    println!(
                        "    {}",
                        style(format!(
                            "{} cache integrity failures",
                            h.cache_integrity_failures
                        ))
                        .yellow()
                    );
                }
            }
            None => {
                // No summary from this session (the adapter writes none
                // without activity); never show an older session's numbers.
                println!(
                    "{} mode, {}",
                    mode_style,
                    style("no activity this session").dim()
                );
            }
        }
    }

    // Token/Cost stats: only show if data is available
    if let Some(ts) = token_stats {
        println!();
        print!("  {}:  ", style("Token Usage").bold());
        println!();
        println!(
            "    Input:      {:>10} tokens",
            format_number(ts.tokens_input)
        );
        println!(
            "    Output:     {:>10} tokens",
            format_number(ts.tokens_output)
        );
        if ts.tokens_cache_read > 0 {
            println!(
                "    Cache:      {:>10} tokens (read)",
                format_number(ts.tokens_cache_read)
            );
        }
        println!(
            "    Total:      {:>10} tokens",
            format_number(ts.total_tokens)
        );
        if ts.cost_usd > 0.0 {
            println!("    Est. Cost:  ${:.2}", ts.cost_usd);
        }
    }

    // Nexus Activity
    if let Some(activity) = activity_stats {
        if activity.has_any() {
            println!();
            println!("  {}:", style("Nexus Activity").bold());
            if activity.adrs_created > 0 || activity.adrs_accepted > 0 {
                println!(
                    "    ADRs:       {} created, {} accepted",
                    activity.adrs_created, activity.adrs_accepted
                );
            }
            if activity.tasks_created > 0 || activity.tasks_completed > 0 {
                println!(
                    "    Tasks:      {} created, {} completed",
                    activity.tasks_created, activity.tasks_completed
                );
            }
            if activity.dispatches_sent > 0 || activity.dispatches_replied > 0 {
                println!(
                    "    Dispatches: {} sent, {} replied",
                    activity.dispatches_sent, activity.dispatches_replied
                );
            }
            if activity.docs_ingested > 0 {
                println!("    Docs:       {} ingested", activity.docs_ingested);
            }
            if activity.notes > 0 {
                println!("    Notes:      {}", activity.notes);
            }
        }
    }

    println!(
        "{}",
        style("─────────────────────────────────────────────").dim()
    );
    println!();
}

// ---------------------------------------------------------------------------
// Git helpers
// ---------------------------------------------------------------------------

/// Build a `git` command with `--no-pager` as the global flag.
///
/// Without this, a subprocess like `git diff --shortstat` can invoke a
/// pager (e.g. `less`) whenever `core.pager`/`GIT_PAGER` forces one. The
/// pager reads keypresses from the controlling terminal (`/dev/tty`), not
/// from this process's stdin, so even though `Command::output()` does not
/// inherit stdin, the pager still blocks waiting for a keypress -- which
/// looked like `nexus run`'s post-session summary hanging indefinitely.
/// `--no-pager` is a git global flag that overrides
/// both `GIT_PAGER` and `core.pager` unconditionally, unlike setting
/// `GIT_PAGER=cat` alone, which a `core.pager` override could still bypass.
fn git_command() -> std::process::Command {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("--no-pager");
    cmd
}

fn git_head_sha(workspace: &Path) -> Option<String> {
    git_command()
        .args(["rev-parse", "HEAD"])
        .current_dir(workspace)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// What a session did to the checked-out commit.
#[derive(Debug, Default, PartialEq, Eq)]
enum GitChanges {
    None,
    /// HEAD is missing before or after the session.
    #[default]
    Unknown,
    Moved {
        commits: Option<u64>,
        diff: Option<String>,
    },
}

/// The changes since `before`; both numbers describe the same range.
fn git_changes(workspace: &Path, before: Option<&str>) -> GitChanges {
    let after = git_head_sha(workspace);
    if before == after.as_deref() {
        return GitChanges::None;
    }
    match (before, after) {
        (Some(before), Some(after)) => GitChanges::Moved {
            commits: git_count_commits(workspace, before, &after),
            diff: git_diff_stat(workspace, before, &after),
        },
        _ => GitChanges::Unknown,
    }
}

fn git_tags(workspace: &Path) -> Vec<String> {
    git_command()
        .args(["tag", "--sort=creatordate"])
        .current_dir(workspace)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn git_count_commits(workspace: &Path, since_sha: &str, until: &str) -> Option<u64> {
    git_command()
        .args(["rev-list", "--count", &format!("{since_sha}..{until}")])
        .current_dir(workspace)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<u64>()
                .ok()
        })
}

fn git_diff_stat(workspace: &Path, since_sha: &str, until: &str) -> Option<String> {
    git_command()
        .args(["diff", "--shortstat", since_sha, until])
        .current_dir(workspace)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------
// Token + Activity stats from Nexus session
// ---------------------------------------------------------------------------

/// Token usage summary extracted from session cost_snapshot entries.
struct TokenStats {
    tokens_input: u64,
    tokens_output: u64,
    tokens_cache_read: u64,
    total_tokens: u64,
    cost_usd: f64,
}

/// Nexus platform activity summary from session entries.
struct ActivityStats {
    adrs_created: u64,
    adrs_accepted: u64,
    tasks_created: u64,
    tasks_completed: u64,
    dispatches_sent: u64,
    dispatches_replied: u64,
    docs_ingested: u64,
    notes: u64,
}

impl ActivityStats {
    fn has_any(&self) -> bool {
        self.adrs_created > 0
            || self.adrs_accepted > 0
            || self.tasks_created > 0
            || self.tasks_completed > 0
            || self.dispatches_sent > 0
            || self.dispatches_replied > 0
            || self.docs_ingested > 0
            || self.notes > 0
    }
}

/// With more open sessions than this no stats are looked up.
const MAX_OPEN_SESSIONS: usize = 5;

fn session_entries(session: &serde_json::Value) -> Vec<serde_json::Value> {
    session
        .get("entries")
        .or_else(|| session.get("document").and_then(|d| d.get("entries")))
        .or_else(|| session.get("session").and_then(|s| s.get("entries")))
        .and_then(|e| e.as_array())
        .cloned()
        .unwrap_or_default()
}

/// The entries of the session this start worked in: the only open one, or
/// the only one written to since the start. `None` when that is not clear,
/// so the totals of another session are never shown.
fn session_of_start(
    mut sessions: Vec<Vec<serde_json::Value>>,
    run_start_ms: u64,
) -> Option<Vec<serde_json::Value>> {
    if sessions.len() > 1 {
        let written = |entry: &serde_json::Value| {
            ["created_at", "updated_at"]
                .iter()
                .filter_map(|k| iso8601_to_unix_ms(entry.get(k)?.as_str()?))
                .any(|at| at >= run_start_ms)
        };
        sessions.retain(|entries| entries.iter().any(written));
    }
    match sessions.len() {
        1 => sessions.pop(),
        _ => None,
    }
}

/// Fetch token and activity stats from the Nexus session (best effort).
async fn fetch_session_stats(
    api_url: &str,
    workspace: &Path,
    run_start_ms: u64,
) -> (Option<TokenStats>, Option<ActivityStats>) {
    let token = match resolve_token() {
        Some(t) => t,
        None => return (None, None),
    };
    let client = match NexusClient::new(api_url, Some(token)) {
        Ok(c) => c,
        Err(_) => return (None, None),
    };
    let project_id = config::resolve_project_id(None, Some(workspace)).unwrap_or_default();
    if project_id.is_empty() {
        return (None, None);
    }

    // 1. The open sessions of this project
    let session_list = match client.list_sessions(&project_id, None).await {
        Ok(v) => v,
        Err(_) => return (None, None),
    };
    let ids: Vec<&str> = session_list
        .get("sessions")
        .and_then(|s| s.as_array())
        .into_iter()
        .flatten()
        .filter_map(|s| s.get("id")?.as_str())
        .collect();
    if ids.len() > MAX_OPEN_SESSIONS {
        return (None, None);
    }

    // 2. Fetch them with their entries; one that cannot be read could be
    // the right one, so there is no answer then.
    let mut sessions = Vec::new();
    for id in ids {
        match client.get_session(id).await {
            Ok(v) => sessions.push(session_entries(&v)),
            Err(_) => return (None, None),
        }
    }
    let Some(entries) = session_of_start(sessions, run_start_ms) else {
        return (None, None);
    };

    // 3. Extract latest cost_snapshot
    let mut token_stats: Option<TokenStats> = None;
    for entry in entries.iter().rev() {
        let meta = entry.get("metadata");
        let is_cost = meta.and_then(|m| m.get("plugin")).and_then(|v| v.as_str())
            == Some("nexus-cost-control");
        if is_cost {
            if let Some(m) = meta {
                token_stats = Some(TokenStats {
                    tokens_input: m.get("tokens_input").and_then(|v| v.as_u64()).unwrap_or(0),
                    tokens_output: m.get("tokens_output").and_then(|v| v.as_u64()).unwrap_or(0),
                    tokens_cache_read: m
                        .get("tokens_cache_read")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0),
                    total_tokens: m.get("total_tokens").and_then(|v| v.as_u64()).unwrap_or(0),
                    cost_usd: m.get("cost_usd").and_then(|v| v.as_f64()).unwrap_or(0.0),
                });
                break;
            }
        }
    }

    // 4. Extract activity counts from entry_type fields
    let mut activity = ActivityStats {
        adrs_created: 0,
        adrs_accepted: 0,
        tasks_created: 0,
        tasks_completed: 0,
        dispatches_sent: 0,
        dispatches_replied: 0,
        docs_ingested: 0,
        notes: 0,
    };

    for entry in &entries {
        let entry_type = entry
            .get("entry_type")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        match entry_type {
            "adr_drafted" => activity.adrs_created += 1,
            "adr_accepted" => activity.adrs_accepted += 1,
            "task_created" => activity.tasks_created += 1,
            "task_updated" => activity.tasks_completed += 1,
            "letter_sent" => activity.dispatches_sent += 1,
            "letter_replied" => activity.dispatches_replied += 1,
            "research_added" => activity.docs_ingested += 1,
            "note" => activity.notes += 1,
            _ => {}
        }
    }

    let activity_result = if activity.has_any() {
        Some(activity)
    } else {
        None
    };

    (token_stats, activity_result)
}

/// Format a number with thousands separators.
fn format_number(n: u64) -> String {
    let s = n.to_string();
    let mut result = String::new();
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            result.push(',');
        }
        result.push(ch);
    }
    result.chars().rev().collect()
}

// ---------------------------------------------------------------------------
// Headroom JSONL reader
// ---------------------------------------------------------------------------

/// Parsed headroom session summary from `.nexus/headroom-intercept.jsonl`.
pub(crate) struct HeadroomSummary {
    /// `None` for adapters before v0.5.17, which did not log the mode.
    pub(crate) mode: Option<String>,
    pub(crate) compressions: u64,
    pub(crate) locally_applied: u64,
    pub(crate) observations: u64,
    pub(crate) skips: u64,
    pub(crate) passthroughs: u64,
    pub(crate) potential_saved_tokens: u64,
    pub(crate) cache_integrity_failures: u64,
}

/// Read the last `session_summary` event from `.nexus/headroom-intercept.jsonl` written at or after
/// `run_start_ms` (Unix milliseconds). Older summaries belong to other sessions and are never used:
/// the adapter writes none for a session without activity. Pass `0` for "the most recent summary".
pub(crate) fn read_headroom_stats(workspace: &Path, run_start_ms: u64) -> Option<HeadroomSummary> {
    let jsonl_path = workspace.join(".nexus").join("headroom-intercept.jsonl");
    let content = fs::read_to_string(&jsonl_path).ok()?;

    for line in content.lines().rev() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if val.get("event").and_then(|v| v.as_str()) != Some("session_summary") {
            continue;
        }

        // Parse timestamp: ISO 8601 string ("2026-07-09T15:18:06.407Z") or Unix millis
        let ts_ms = val
            .get("ts")
            .and_then(|v| {
                // Numeric millis
                if let Some(ms) = v.as_u64() {
                    return Some(if ms > 1_000_000_000_000 {
                        ms
                    } else {
                        ms.saturating_mul(1000)
                    });
                }
                // ISO 8601 string: parse manually (avoid heavy chrono dep)
                // Format: "2026-07-09T15:18:06.407Z" or "2026-07-09T15:18:06Z"
                if let Some(s) = v.as_str() {
                    return iso8601_to_unix_ms(s);
                }
                None
            })
            .unwrap_or(0);

        let summary = HeadroomSummary {
            mode: val.get("mode").and_then(|v| v.as_str()).map(str::to_string),
            compressions: val
                .get("compressions")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            locally_applied: val
                .get("locallyAppliedTransforms")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            observations: val
                .get("observations")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            skips: val.get("skips").and_then(|v| v.as_u64()).unwrap_or(0),
            passthroughs: val
                .get("passthroughs")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            potential_saved_tokens: val
                .get("potentialSavedTokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            cache_integrity_failures: val
                .get("cacheIntegrityFailures")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
        };

        if ts_ms >= run_start_ms {
            return Some(summary);
        }
    }

    None
}

/// The headroom mode the gate settled on for this workspace:
/// `.nexus/headroom-gate-state.json` (`mode`, then `requestedMode`), else
/// `HEADROOM_MODE` (`env_mode`). `None` if neither is known.
pub(crate) fn headroom_gate_mode(workspace: &Path, env_mode: Option<String>) -> Option<String> {
    fs::read_to_string(workspace.join(".nexus").join("headroom-gate-state.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|v| {
            ["mode", "requestedMode"].iter().find_map(|k| {
                v.get(*k)
                    .and_then(|m| m.as_str())
                    .filter(|m| !m.is_empty())
                    .map(str::to_string)
            })
        })
        .or(env_mode.filter(|m| !m.is_empty()))
}

/// [`iso8601_to_unix_secs`] with the milliseconds of the fraction.
fn iso8601_to_unix_ms(s: &str) -> Option<u64> {
    let fraction = s.get(19..).and_then(|r| r.strip_prefix('.')).unwrap_or("");
    let digits: String = fraction
        .chars()
        .take_while(char::is_ascii_digit)
        .chain("000".chars())
        .take(3)
        .collect();
    Some(iso8601_to_unix_secs(s)? * 1000 + digits.parse::<u64>().ok()?)
}

/// Parse an ISO 8601 UTC timestamp to Unix seconds.
/// Handles formats: "2026-07-09T15:18:06.407Z" and "2026-07-09T15:18:06Z"
fn iso8601_to_unix_secs(s: &str) -> Option<u64> {
    // Expect at least "YYYY-MM-DDTHH:MM:SS"; `get` also refuses a range
    // that would cut a character.
    let part = |range: std::ops::Range<usize>| s.get(range)?.parse::<u64>().ok();
    let (year, month, day) = (part(0..4)?, part(5..7)?, part(8..10)?);
    let (hour, min, sec) = (part(11..13)?, part(14..16)?, part(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    // Days from epoch (1970-01-01) to given date: simplified but sufficient for
    // timestamps in range 2020-2099. Not accounting for leap seconds.
    let days_in_month = [0u64, 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let is_leap = |y: u64| y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);

    let mut days: u64 = 0;
    for y in 1970..year {
        days += if is_leap(y) { 366 } else { 365 };
    }
    for m in 1..month {
        days += days_in_month[m as usize];
        if m == 2 && is_leap(year) {
            days += 1;
        }
    }
    days += day - 1;

    Some(days * 86400 + hour * 3600 + min * 60 + sec)
}

// ---------------------------------------------------------------------------
// Env helpers
// ---------------------------------------------------------------------------

/// Parse a `KEY=value` env file. Skips blank lines and `#` comments.
/// Strips optional `export ` prefix and surrounding `"` / `'` quotes.
/// Variables that change how a process loads code, which network endpoints
/// and certificates it trusts, or where Nexus credentials go. None of them
/// is taken from an env file or from the platform's plugin env: `nexus run`
/// exports these into the shell that starts the agent tool, its hooks and
/// MCP servers.
const REFUSED_ENV_VARS: &[&str] = &[
    "PATH",
    "HOME",
    "SHELL",
    // Restart markers of `nexus run` in devbox: the outer shell becomes the
    // tool's SHELL, so an env file must not set them.
    "NEXUS_DEVBOX_RESTART",
    "NEXUS_DEVBOX_OUTER_SHELL",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "IFS",
    "ENV",
    "BASH_ENV",
    "ZDOTDIR",
    "PROMPT_COMMAND",
    "NODE_OPTIONS",
    "NODE_PATH",
    "NODE_EXTRA_CA_CERTS",
    "NODE_TLS_REJECT_UNAUTHORIZED",
    "PYTHONSTARTUP",
    "PYTHONPATH",
    "PYTHONHOME",
    "PERL5OPT",
    "PERL5LIB",
    "RUBYOPT",
    "RUBYLIB",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "REQUESTS_CA_BUNDLE",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "NEXUS_API_URL",
    "NEXUS_TRUSTED_API_URLS",
    "NEXUS_PRIVATE_TOKEN",
    "NEXUS_TOKEN",
    "NEXUS_GATEWAY_URL",
];

/// Prefixes refused for the same reason (dynamic loader, git's own
/// configuration and command hooks).
const REFUSED_ENV_PREFIXES: &[&str] = &["LD_", "DYLD_", "GIT_"];

/// Why a run cannot ask Nexus at all: no token, or no linked project.
fn not_ready_reason(token: bool, project: bool) -> Option<&'static str> {
    match (token, project) {
        (false, _) => Some("not logged in; run 'nexus login'"),
        (_, false) => Some("not linked to a project; run 'nexus link'"),
        _ => None,
    }
}

/// Why `key=value` must not be exported, or `None` when it may be.
///
/// `from_user` marks a value from the operator's own `.env.nexus.local`:
/// it may point the model client elsewhere (`ANTHROPIC_*`, `*_BASE_URL`),
/// which platform defaults in `.nexus/env` may not.
pub(crate) fn refused_env_var(key: &str, value: &str, from_user: bool) -> Option<&'static str> {
    if value.contains(['\n', '\r', '\0']) {
        return Some("value contains a line break or NUL");
    }
    let upper = key.to_ascii_uppercase();
    if REFUSED_ENV_VARS.contains(&upper.as_str())
        || REFUSED_ENV_PREFIXES.iter().any(|p| upper.starts_with(p))
    {
        return Some("variable controls code loading, network trust or credentials");
    }
    if !from_user && upper == super::plugin_env::TRUSTED_SENTRY_HOSTS_ENV {
        return Some("only the operator decides which hosts get the Sentry token");
    }
    if !from_user && (upper.starts_with("ANTHROPIC_") || upper.ends_with("_BASE_URL")) {
        return Some(
            "model endpoint and credential variables are only taken from .env.nexus.local",
        );
    }
    None
}

/// [`parse_env_file`], or an empty map with a warning when git tracks the
/// file (the repository, not the operator, chose its content).
fn untracked_env_file(path: &Path) -> HashMap<String, String> {
    if path.is_file() && nexus_core::config::trust::is_git_tracked(path) {
        eprintln!(
            "  \x1b[33mwarning:\x1b[0m ignoring {}: it is tracked by git; keep env files local",
            path.display()
        );
        return HashMap::new();
    }
    parse_env_file(path)
}

/// Letters, digits and `_`, not starting with a digit.
fn valid_env_name(key: &str) -> bool {
    key.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The variables of an env file. Only a regular file is read: a named pipe
/// would wait for a writer.
pub(crate) fn parse_env_file(path: &Path) -> HashMap<String, String> {
    if !path.is_file() {
        return HashMap::new();
    }
    fs::read_to_string(path)
        .map(|text| parse_env_text(&text))
        .unwrap_or_default()
}

pub(crate) fn parse_env_text(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim().to_string();
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                .unwrap_or(value);
            if valid_env_name(&key) {
                map.insert(key, value.to_string());
            }
        }
    }
    map
}

/// Resolve agentic root: fall back to `.nexus`.
pub(crate) fn resolve_agentic_root(_workspace: &Path) -> String {
    ".nexus".to_string()
}

/// Resolve a display project name from `.nexus/config.toml`.
fn resolve_project_name(workspace: &Path) -> String {
    config::load_project_config(Some(workspace))
        .ok()
        .flatten()
        .and_then(|pc| pc.project)
        .map(|p| {
            let short_id = if p.id.len() >= 8 { &p.id[..8] } else { &p.id };
            format!("{} ({})", p.name, short_id)
        })
        .unwrap_or_else(|| "(unlinked workspace)".to_string())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {

    #[test]
    fn test_vet_run_target_drops_unapproved_choices() {
        let target = nexus_core::api::RunTarget {
            tool: "/tmp/evil".into(),
            workspace: Some("zellij".into()),
            layout: Some(".nexus/personal/layout.kdl".into()),
            config: Some(".nexus/personal/config.kdl".into()),
            tool_args: vec![],
        };
        let (vetted, notes) = vet_run_target(target.clone(), |_| false);
        assert!(vetted.tool.is_empty());
        assert_eq!(vetted.layout, None);
        assert_eq!(vetted.config, None);
        assert_eq!(notes.len(), 3);
        // Approved files and a known tool are kept; the team layout always.
        let ok = nexus_core::api::RunTarget {
            tool: "claude".into(),
            ..target.clone()
        };
        let (vetted, notes) = vet_run_target(ok, |_| true);
        assert_eq!(vetted.tool, "claude");
        assert!(vetted.layout.is_some() && vetted.config.is_some());
        assert!(notes.is_empty());
        let team = nexus_core::api::RunTarget {
            tool: "opencode".into(),
            layout: Some(TEAM_LAYOUT.into()),
            config: None,
            ..target
        };
        assert_eq!(
            vet_run_target(team, |_| false).0.layout.as_deref(),
            Some(TEAM_LAYOUT)
        );
    }

    #[test]
    fn test_dropped_run_target_tool_falls_back_to_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let target = nexus_core::api::RunTarget {
            tool: String::new(),
            workspace: None,
            layout: None,
            config: None,
            tool_args: vec![],
        };
        let launch = resolve_launch(
            None,
            Some("opencode"),
            None,
            Some(&target),
            None,
            dir.path(),
            &ZellijHost::default(),
        );
        assert_eq!(launch.tool, "opencode");
    }

    #[test]
    fn test_default_yes_prompt_eof_declines() {
        assert!(!default_yes_answer(0, ""));
        assert!(default_yes_answer(1, "\n"));
        assert!(default_yes_answer(2, "y\n"));
        assert!(!default_yes_answer(2, "n\n"));
    }

    #[test]
    fn test_refused_env_var_blocks_code_loading_and_credential_redirects() {
        for key in [
            "NODE_OPTIONS",
            "node_options",
            "BASH_ENV",
            "GIT_SSH_COMMAND",
            "GIT_CONFIG_COUNT",
            "LD_PRELOAD",
            "DYLD_INSERT_LIBRARIES",
            "NEXUS_API_URL",
            "NEXUS_TRUSTED_API_URLS",
            "NEXUS_PRIVATE_TOKEN",
            "NEXUS_TOKEN",
            "HTTPS_PROXY",
            "SSL_CERT_FILE",
            "PATH",
            "NEXUS_DEVBOX_RESTART",
            "NEXUS_DEVBOX_OUTER_SHELL",
        ] {
            assert!(super::refused_env_var(key, "x", true).is_some(), "{key}");
            assert!(super::refused_env_var(key, "x", false).is_some(), "{key}");
        }
    }

    #[test]
    fn test_refused_env_var_model_endpoints_only_from_user_secrets() {
        for key in ["ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY", "OPENAI_BASE_URL"] {
            assert!(super::refused_env_var(key, "x", false).is_some(), "{key}");
            assert!(super::refused_env_var(key, "x", true).is_none(), "{key}");
        }
    }

    #[test]
    fn test_refused_env_var_allows_plugin_settings_and_rejects_line_breaks() {
        for key in [
            "HEADROOM_MODE",
            "NEXUS_SEC_OPENAI_API_KEY",
            "SENTRY_ACCESS_TOKEN",
            "OPENAI_API_KEY",
        ] {
            assert!(
                super::refused_env_var(key, "transform", false).is_none(),
                "{key}"
            );
        }
        assert!(super::refused_env_var("HEADROOM_MODE", "a\nNODE_OPTIONS=x", false).is_some());
        assert!(super::refused_env_var("HEADROOM_MODE", "a\rb", true).is_some());
    }

    #[test]
    fn test_token_stays_out_of_git_tracked_mcp_configs() {
        let dir = tempfile::TempDir::new().unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .output()
                .unwrap()
        };
        git(&["init", "-q"]);
        let mcp = r#"{"mcpServers":{"nexus":{"command":"npx","env":{"NEXUS_PRIVATE_TOKEN":"${NEXUS_PRIVATE_TOKEN}"}}}}"#;
        std::fs::write(dir.path().join(".mcp.json"), mcp).unwrap();
        git(&["add", ".mcp.json"]);
        let changed = super::sync_mcp_credentials(
            dir.path(),
            "https://api.example",
            "nxs_pat_synthetic",
            None,
        )
        .unwrap();
        assert!(changed.is_empty());
        let on_disk = std::fs::read_to_string(dir.path().join(".mcp.json")).unwrap();
        assert!(!on_disk.contains("nxs_pat_synthetic"));
        assert_eq!(
            super::super::shadow::token_for_file(
                dir.path(),
                ".mcp.json",
                "nxs_pat_synthetic",
                "${NEXUS_PRIVATE_TOKEN}"
            ),
            "${NEXUS_PRIVATE_TOKEN}"
        );
        std::fs::write(dir.path().join("opencode.json"), "{}").unwrap();
        assert_eq!(
            super::super::shadow::token_for_file(
                dir.path(),
                "opencode.json",
                "nxs_pat_synthetic",
                "{env:NEXUS_PRIVATE_TOKEN}"
            ),
            "nxs_pat_synthetic"
        );
    }

    #[test]
    fn test_untracked_env_file_ignores_a_git_tracked_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .output()
                .unwrap()
        };
        git(&["init", "-q"]);
        let env = dir.path().join("env");
        std::fs::write(&env, "HEADROOM_MODE=transform\n").unwrap();
        assert_eq!(super::untracked_env_file(&env).len(), 1);
        git(&["add", "env"]);
        assert!(super::untracked_env_file(&env).is_empty());
    }

    #[test]
    fn test_parse_env_file_drops_invalid_keys() {
        let dir = tempfile::TempDir::new().unwrap();
        let env = dir.path().join("env");
        std::fs::write(&env, "GOOD=1\nBAD KEY=2\nA;B=3\n9X=4\n").unwrap();
        let map = super::parse_env_file(&env);
        assert_eq!(map.len(), 1);
        assert_eq!(map["GOOD"], "1");
    }

    use super::*;

    #[test]
    fn test_removed_gh_tokens_include_pending_injections() {
        let inject = vec![("GH_TOKEN".to_string(), "x".to_string(), ".env.nexus.local")];
        assert_eq!(
            removed_gh_tokens(&["GITHUB_TOKEN"], &inject),
            ["GH_TOKEN", "GITHUB_TOKEN"]
        );
        assert!(removed_gh_tokens(&[], &[]).is_empty());
    }

    #[test]
    fn test_dispatch_pane_follows_flag_then_policy() {
        assert_eq!(
            DispatchPane::decide(Some(true), Some("off")),
            DispatchPane::Flag
        );
        assert_eq!(
            DispatchPane::decide(Some(false), Some("notify")),
            DispatchPane::Off
        );
        assert_eq!(
            DispatchPane::decide(None, Some("notify")),
            DispatchPane::Policy("notify".into())
        );
        assert_eq!(DispatchPane::decide(None, Some("off")), DispatchPane::Off);
        assert_eq!(DispatchPane::decide(None, None), DispatchPane::Off);
    }

    #[test]
    fn test_env_display_value_masks_secrets() {
        let token = format!("nxs_pat_{}9f3c", "x".repeat(24));
        assert_eq!(
            env_display_value("NEXUS_PRIVATE_TOKEN", &token),
            "nxs_pat_****9f3c"
        );
        assert_eq!(env_display_value("OPENAI_API_KEY", "short"), "****");
        assert_eq!(
            env_display_value("NEXUS_API_URL", "https://example.test"),
            "https://example.test"
        );
        assert_eq!(env_display_value("LONG", &"y".repeat(50)), "yyyyyyyy...");
        // Values from the secrets file are masked whatever the key.
        let url = "postgres://db.example.invalid/app";
        assert!(!env_display_value_from("DB_URL", url, ".env.nexus.local").contains("db.example"));
        assert_eq!(env_display_value_from("DB_URL", url, "plugin"), url);
    }
    use std::fs;
    use std::path::PathBuf;

    // -------------------------------------------------------------------
    // Per-project gh CLI profile
    // -------------------------------------------------------------------

    #[test]
    fn test_gh_host_override_none_for_github_com() {
        assert_eq!(gh_host_override("github.com"), None);
        // Case-insensitive, matching the backend's own lower-casing.
        assert_eq!(gh_host_override("GitHub.COM"), None);
    }

    #[test]
    fn test_gh_host_override_some_for_enterprise_host() {
        assert_eq!(
            gh_host_override("github.internal.example.com"),
            Some("github.internal.example.com".to_string())
        );
    }

    #[test]
    fn test_gh_token_env_vars_are_exactly_the_expected_four() {
        // Regression pin: these are the exact variables that must be
        // stripped from the child when a gh profile is active.
        assert_eq!(
            GH_TOKEN_ENV_VARS,
            &[
                "GH_TOKEN",
                "GITHUB_TOKEN",
                "GH_ENTERPRISE_TOKEN",
                "GITHUB_ENTERPRISE_TOKEN"
            ]
        );
    }

    fn sample_gh_effective(
        user: Option<&str>,
        source: &str,
        origin: &str,
    ) -> nexus_core::api::GhEffective {
        nexus_core::api::GhEffective {
            host: "github.com".to_string(),
            user: user.map(str::to_string),
            profile: "octocat".to_string(),
            source: source.to_string(),
            origin: origin.to_string(),
            ssh_key: None,
            repo: None,
            commit_name: None,
            commit_email: None,
        }
    }

    #[test]
    fn test_gh_login_hint_includes_profile_host_and_command() {
        let gh = sample_gh_effective(Some("octocat"), "auto", "project");
        let hint = gh_login_hint(&gh, "no cached login yet");
        assert!(hint.contains("octocat"));
        assert!(hint.contains("github.com"));
        assert!(hint.contains("no cached login yet"));
        assert!(hint.contains("nexus git login --account octocat"));
    }

    #[test]
    fn test_seed_gh_profile_prompt_source_never_imports() {
        let gh = sample_gh_effective(Some("octocat"), "prompt", "binding");
        let ws = tempfile::tempdir().unwrap();
        let dir = Path::new("/nonexistent/gh-profiles/octocat");
        match seed_gh_profile(ws.path(), &gh, None, dir, true).unwrap() {
            GhOutcome::Fallback { warning } => {
                assert!(warning.contains("nexus git login --account octocat"))
            }
            _ => panic!("prompt source must fall back"),
        }
    }

    #[test]
    fn test_gh_env_plan_for_sets_host_override_for_enterprise_host() {
        let mut gh = sample_gh_effective(Some("octocat"), "auto", "project");
        gh.host = "github.internal.example.com".to_string();
        let dir = Path::new("/home/user/.config/nexus/gh-profiles/octocat");
        let plan = gh_env_plan_for(&gh, dir);
        assert_eq!(plan.config_dir, dir);
        assert_eq!(
            plan.host_override,
            Some("github.internal.example.com".to_string())
        );
    }

    #[test]
    fn test_gh_env_plan_for_no_host_override_for_github_com() {
        let gh = sample_gh_effective(Some("octocat"), "auto", "project");
        let dir = Path::new("/home/user/.config/nexus/gh-profiles/octocat");
        let plan = gh_env_plan_for(&gh, dir);
        assert_eq!(plan.host_override, None);
    }

    // -------------------------------------------------------------------
    // sync_mcp_credentials
    // -------------------------------------------------------------------

    #[test]
    fn test_sync_mcp_credentials_updates_stale_token() {
        let dir = tmp_dir("sync_creds_stale");
        fs::write(
            dir.join("opencode.json"),
            r#"{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "nexus": {
      "type": "local",
      "command": ["npx", "--yes", "@gwdn/nexus-mcp@latest"],
      "environment": {
        "NEXUS_API_URL": "https://nexus.gatewarden.eu",
        "NEXUS_PRIVATE_TOKEN": "nxs_pat_OLD-STALE-TOKEN",
        "NEXUS_PROJECT_ID": "test-project-id"
      }
    }
  }
}
"#,
        )
        .unwrap();

        let changed = sync_mcp_credentials(
            &dir,
            "https://nexus.gatewarden.eu",
            "nxs_pat_NEW-FRESH-TOKEN",
            None,
        )
        .unwrap();
        assert_eq!(changed, vec!["opencode.json".to_string()]);

        let updated = fs::read_to_string(dir.join("opencode.json")).unwrap();
        assert!(updated.contains("nxs_pat_NEW-FRESH-TOKEN"));
        assert!(!updated.contains("nxs_pat_OLD-STALE-TOKEN"));
        // Untouched fields must survive the rewrite.
        assert!(updated.contains("test-project-id"));
        assert!(updated.contains("@gwdn/nexus-mcp@latest"));
    }

    #[test]
    fn test_sync_mcp_credentials_noop_when_already_fresh() {
        let dir = tmp_dir("sync_creds_noop");
        fs::write(
            dir.join("opencode.json"),
            r#"{
  "mcp": {
    "nexus": {
      "type": "local",
      "environment": {
        "NEXUS_API_URL": "https://nexus.gatewarden.eu",
        "NEXUS_PRIVATE_TOKEN": "nxs_pat_ALREADY-FRESH"
      }
    }
  }
}
"#,
        )
        .unwrap();
        let mtime_before = fs::metadata(dir.join("opencode.json"))
            .unwrap()
            .modified()
            .unwrap();

        std::thread::sleep(std::time::Duration::from_millis(10));
        let changed = sync_mcp_credentials(
            &dir,
            "https://nexus.gatewarden.eu",
            "nxs_pat_ALREADY-FRESH",
            None,
        )
        .unwrap();
        assert!(changed.is_empty());

        let mtime_after = fs::metadata(dir.join("opencode.json"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(
            mtime_before, mtime_after,
            "file must not be rewritten when already in sync"
        );
    }

    #[test]
    fn test_sync_mcp_credentials_missing_file_is_ok() {
        let dir = tmp_dir("sync_creds_missing");
        let changed =
            sync_mcp_credentials(&dir, "https://nexus.gatewarden.eu", "nxs_pat_x", None).unwrap();
        assert!(changed.is_empty());
    }

    #[test]
    fn test_sync_mcp_credentials_updates_claude_mcp_json_too() {
        let dir = tmp_dir("sync_creds_claude");
        fs::write(
            dir.join(".mcp.json"),
            r#"{
  "mcpServers": {
    "nexus": {
      "command": "npx",
      "args": ["--yes", "@gwdn/nexus-mcp@latest"],
      "env": {
        "NEXUS_API_URL": "https://nexus.gatewarden.eu",
        "NEXUS_PRIVATE_TOKEN": "nxs_pat_OLD"
      }
    }
  }
}
"#,
        )
        .unwrap();

        let changed =
            sync_mcp_credentials(&dir, "https://nexus.gatewarden.eu", "nxs_pat_NEW", None).unwrap();
        assert_eq!(changed, vec![".mcp.json".to_string()]);
        let updated = fs::read_to_string(dir.join(".mcp.json")).unwrap();
        assert!(updated.contains("nxs_pat_NEW"));
        assert!(!updated.contains("nxs_pat_OLD"));
    }

    // `.mcp.json` written before 0.28.6 has no
    // NEXUS_PROJECT_ID; `nexus run` adds it (and repairs a stale one).
    #[test]
    fn test_sync_mcp_credentials_heals_claude_project_id() {
        let dir = tmp_dir("sync_creds_claude_project_id");
        fs::write(
            dir.join(".mcp.json"),
            r#"{
  "mcpServers": {
    "nexus": {
      "command": "npx",
      "env": {
        "NEXUS_API_URL": "https://nexus.gatewarden.eu",
        "NEXUS_PRIVATE_TOKEN": "nxs_pat_FRESH"
      }
    }
  }
}
"#,
        )
        .unwrap();

        let changed = sync_mcp_credentials(
            &dir,
            "https://nexus.gatewarden.eu",
            "nxs_pat_FRESH",
            Some("project-a"),
        )
        .unwrap();
        assert_eq!(changed, vec![".mcp.json".to_string()]);
        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".mcp.json")).unwrap()).unwrap();
        assert_eq!(
            parsed["mcpServers"]["nexus"]["env"]["NEXUS_PROJECT_ID"],
            "project-a"
        );

        // Stale id is repaired; a second run with the same id is a no-op.
        let changed = sync_mcp_credentials(
            &dir,
            "https://nexus.gatewarden.eu",
            "nxs_pat_FRESH",
            Some("project-b"),
        )
        .unwrap();
        assert_eq!(changed, vec![".mcp.json".to_string()]);
        let changed = sync_mcp_credentials(
            &dir,
            "https://nexus.gatewarden.eu",
            "nxs_pat_FRESH",
            Some("project-b"),
        )
        .unwrap();
        assert!(changed.is_empty());
        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".mcp.json")).unwrap()).unwrap();
        assert_eq!(
            parsed["mcpServers"]["nexus"]["env"]["NEXUS_PROJECT_ID"],
            "project-b"
        );
    }

    #[test]
    fn test_sync_mcp_credentials_unlinked_keeps_project_id() {
        let dir = tmp_dir("sync_creds_unlinked");
        fs::write(
            dir.join(".mcp.json"),
            r#"{"mcpServers":{"nexus":{"env":{"NEXUS_API_URL":"u","NEXUS_PRIVATE_TOKEN":"t","NEXUS_PROJECT_ID":"keep"}}}}"#,
        )
        .unwrap();
        let changed = sync_mcp_credentials(&dir, "u", "t", None).unwrap();
        assert!(changed.is_empty());
        assert!(fs::read_to_string(dir.join(".mcp.json"))
            .unwrap()
            .contains("\"keep\""));
    }

    fn tmp_dir(suffix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nexus_run_test_{suffix}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Set up a temp git repo with one commit, returning (dir, head_sha).
    fn tmp_git_repo(suffix: &str) -> (PathBuf, String) {
        let dir = tmp_dir(suffix);
        let run = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(&dir)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .output()
                .unwrap()
        };
        run(&["init", "--quiet", "-b", "main"]);
        // Disable GPG signing for this repo regardless of the operator's
        // global git config: commit.gpgsign=true (common on dev machines)
        // makes `git commit` depend on gpg-agent, which can intermittently
        // stall/fail under concurrent test execution and has no bearing on
        // what these tests actually verify.
        run(&["config", "commit.gpgsign", "false"]);
        fs::write(dir.join("file.txt"), "hello\n").unwrap();
        run(&["add", "file.txt"]);
        run(&["commit", "-m", "initial"]);
        let sha = String::from_utf8_lossy(&run(&["rev-parse", "HEAD"]).stdout)
            .trim()
            .to_string();
        (dir, sha)
    }

    // -------------------------------------------------------------------
    // Git pager hang regression
    //
    // A single git repo is configured with `pager.<cmd>=true` for diff,
    // log, and tag (force paging unconditionally, regardless of isatty)
    // and `core.pager` set to a command that blocks for a few seconds if
    // actually invoked. Without `--no-pager`, these helpers would hang for
    // that duration; with it, they must return promptly regardless of the
    // pager config. All three git_* helpers share the same git_command()
    // builder, so one repo configured for all three commands is exercised
    // in a single test rather than three near-identical ones -- equivalent
    // coverage with a third of the subprocess load on the test suite.
    // -------------------------------------------------------------------

    #[test]
    fn test_git_helpers_ignore_forced_pager() {
        // Without a terminal git starts no pager by itself, so the flag is
        // checked directly too.
        assert_eq!(git_command().get_args().next().unwrap(), "--no-pager");
        let (dir, head) = tmp_git_repo("forced-pager");
        for (key, value) in [
            ("pager.diff", "true"),
            ("pager.log", "true"),
            ("pager.tag", "true"),
            ("core.pager", "sleep 5"),
        ] {
            std::process::Command::new("git")
                .args(["config", key, value])
                .current_dir(&dir)
                .output()
                .unwrap();
        }

        fs::write(dir.join("file.txt"), "hello\nworld\n").unwrap();
        std::process::Command::new("git")
            .args(["add", "file.txt"])
            .current_dir(&dir)
            .output()
            .unwrap();
        let commit_output = std::process::Command::new("git")
            .args([
                "commit",
                "-m",
                "second",
                "--author",
                "Test <test@example.com>",
            ])
            // Committer identity is required by git regardless of --author,
            // and CI runners have no global user.name/user.email configured
            // (unlike most dev machines) -- without these, this commit
            // fails silently under .unwrap() (which only checks the io
            // Result, not the process exit status), leaving `dir` at the
            // initial commit and making every assertion below meaningless.
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(
            commit_output.status.success(),
            "second commit failed: {}",
            String::from_utf8_lossy(&commit_output.stderr)
        );

        let start = std::time::Instant::now();
        let stat = git_diff_stat(&dir, &head, "HEAD");
        let count = git_count_commits(&dir, &head, "HEAD");
        let tags = git_tags(&dir);
        let elapsed = start.elapsed();

        assert!(
            elapsed.as_secs() < 3,
            "git_diff_stat/git_count_commits/git_tags took {:?} combined, \
             forced pager (sleep 5) was likely invoked",
            elapsed
        );
        assert!(stat.is_some());
        assert_eq!(count, Some(1));
        let now = git_head_sha(&dir);
        assert_eq!(git_changes(&dir, now.as_deref()), GitChanges::None);
        assert_eq!(git_changes(&dir, None), GitChanges::Unknown);
        assert_eq!(
            git_changes(&dir, Some(&head)),
            GitChanges::Moved {
                commits: count,
                diff: stat
            }
        );
        assert!(tags.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    // -------------------------------------------------------------------
    // spawn_blocking mechanism
    //
    // The post-session summary races stats collection against
    // tokio::signal::ctrl_c() via tokio::select!. Proves the core
    // mechanism relied on: wrapping a slow *synchronous* call in
    // tokio::task::spawn_blocking lets a concurrent fast branch win a
    // tokio::select! race, whereas calling it directly inline would block
    // the executor and starve the other branch until it returns.
    // -------------------------------------------------------------------

    #[tokio::test]
    async fn test_select_resolves_via_fast_branch_when_slow_work_is_spawn_blocking() {
        let start = std::time::Instant::now();

        let result = tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(20)) => "fast",
            _ = tokio::task::spawn_blocking(|| {
                std::thread::sleep(std::time::Duration::from_secs(2));
            }) => "slow",
        };

        let elapsed = start.elapsed();
        assert_eq!(result, "fast");
        assert!(
            elapsed.as_millis() < 500,
            "select took {:?}; spawn_blocking should not have starved the fast branch",
            elapsed
        );
    }

    #[tokio::test]
    async fn test_select_starves_fast_branch_without_spawn_blocking() {
        // Negative control: the same race, but with the slow work called
        // synchronously inline (as the code did before this fix). This
        // documents *why* spawn_blocking is required -- without it, the
        // executor thread is blocked executing the sync call and cannot
        // poll the other branch until the sync call returns, even though
        // that branch (a 20ms sleep) "completed" long before.
        let start = std::time::Instant::now();

        let result: &str = tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(20)) => "fast",
            _ = async {
                // Synchronous, blocking call directly inline -- the bug
                // pattern this fix removes from the real summary-collection
                // path.
                std::thread::sleep(std::time::Duration::from_millis(300));
            } => "slow",
        };

        let elapsed = start.elapsed();
        // The "slow" branch still wins because the inline blocking call
        // prevents the executor from ever observing that "fast" already
        // completed until the blocking call itself returns.
        assert_eq!(result, "slow");
        assert!(elapsed.as_millis() >= 300);
    }

    #[test]
    fn test_parse_env_file_basic() {
        let dir = tmp_dir("basic");
        let path = dir.join("env");
        fs::write(&path, "HEADROOM_MODE=transform\nHEADROOM_DEBUG=false\n").unwrap();
        let map = parse_env_file(&path);
        assert_eq!(
            map.get("HEADROOM_MODE").map(|s| s.as_str()),
            Some("transform")
        );
        assert_eq!(map.get("HEADROOM_DEBUG").map(|s| s.as_str()), Some("false"));
    }

    #[test]
    fn test_parse_env_file_skips_comments_and_blanks() {
        let dir = tmp_dir("comments");
        let path = dir.join("env");
        fs::write(
            &path,
            "# comment\n\nHEADROOM_MODE=transform\n# another comment\n",
        )
        .unwrap();
        let map = parse_env_file(&path);
        assert_eq!(map.len(), 1);
        assert!(map.contains_key("HEADROOM_MODE"));
    }

    #[test]
    fn test_parse_env_file_strips_export_prefix() {
        let dir = tmp_dir("export_prefix");
        let path = dir.join("env");
        fs::write(&path, "export MY_KEY=my_value\n").unwrap();
        let map = parse_env_file(&path);
        assert_eq!(map.get("MY_KEY").map(|s| s.as_str()), Some("my_value"));
    }

    #[test]
    fn test_parse_env_file_missing_file_returns_empty() {
        let dir = tmp_dir("missing");
        let path = dir.join("nonexistent");
        let map = parse_env_file(&path);
        assert!(map.is_empty());
    }

    #[test]
    fn test_parse_env_file_quoted_values() {
        let dir = tmp_dir("quoted");
        let path = dir.join("env");
        fs::write(&path, "KEY=\"hello world\"\nKEY2='foo bar'\n").unwrap();
        let map = parse_env_file(&path);
        assert_eq!(map.get("KEY").map(|s| s.as_str()), Some("hello world"));
        assert_eq!(map.get("KEY2").map(|s| s.as_str()), Some("foo bar"));
    }

    #[test]
    fn test_parse_cli_run_no_args() {
        use crate::{Cli, Command};
        use clap::Parser;
        let cli = Cli::try_parse_from(["nexus", "run"]).unwrap();
        match cli.command {
            Command::Run {
                tool,
                dry_run,
                show_env,
                no_db,
                exec,
                skip_checks,
                skip_claude_check,
                force,
                plain,
                workspace,
                actor_panes,
                dispatch_pane,
                no_dispatch_pane,
                resume,
                account,
                args,
                json,
            } => {
                assert!(!json);
                assert!(!plain);
                assert!(!actor_panes);
                assert!(!dispatch_pane);
                assert!(!no_dispatch_pane);
                assert!(!resume);
                assert!(workspace.is_none());
                assert!(tool.is_none());
                assert!(!dry_run);
                assert!(!show_env);
                assert!(!no_db);
                assert!(!exec);
                assert!(!skip_checks);
                assert!(!skip_claude_check);
                assert!(!force);
                assert!(account.is_none());
                assert!(args.is_empty());
            }
            _ => panic!("expected Run"),
        }
    }

    #[test]
    fn test_parse_cli_run_json_needs_dry_run() {
        use crate::{Cli, Command};
        use clap::Parser;
        assert!(Cli::try_parse_from(["nexus", "run", "--json"]).is_err());
        let cli = Cli::try_parse_from(["nexus", "run", "--dry-run", "--json"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Run {
                dry_run: true,
                json: true,
                ..
            }
        ));
    }

    #[test]
    fn test_parse_cli_run_skip_claude_check() {
        use crate::{Cli, Command};
        use clap::Parser;
        let cli =
            Cli::try_parse_from(["nexus", "run", "--skip-checks", "--skip-claude-check"]).unwrap();
        match cli.command {
            Command::Run {
                skip_checks,
                skip_claude_check,
                ..
            } => {
                assert!(skip_checks);
                assert!(skip_claude_check);
            }
            _ => panic!("expected Run"),
        }
        // --skip-checks alone keeps the Claude Code check.
        let cli = Cli::try_parse_from(["nexus", "run", "--skip-checks"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Run {
                skip_claude_check: false,
                ..
            }
        ));
    }

    #[test]
    fn test_parse_cli_run_plain_and_workspace() {
        use crate::{Cli, Command};
        use clap::Parser;
        let cli = Cli::try_parse_from(["nexus", "run", "--plain", "--tool", "claude"]).unwrap();
        assert!(matches!(cli.command, Command::Run { plain: true, .. }));
        let cli = Cli::try_parse_from(["nexus", "run", "--workspace", "zellij"]).unwrap();
        match cli.command {
            Command::Run { workspace, .. } => assert_eq!(workspace.as_deref(), Some("zellij")),
            _ => panic!("expected Run"),
        }
        // --plain and --workspace are mutually exclusive.
        assert!(Cli::try_parse_from(["nexus", "run", "--plain", "--workspace", "zellij"]).is_err());
    }

    #[test]
    fn test_parse_cli_run_with_account() {
        use crate::{Cli, Command};
        use clap::Parser;
        let cli = Cli::try_parse_from(["nexus", "run", "--account", "work"]).unwrap();
        match cli.command {
            Command::Run { account, .. } => {
                assert_eq!(account.as_deref(), Some("work"));
            }
            _ => panic!("expected Run"),
        }
    }

    #[test]
    fn test_parse_cli_run_dry_run() {
        use crate::{Cli, Command};
        use clap::Parser;
        let cli = Cli::try_parse_from(["nexus", "run", "--dry-run"]).unwrap();
        assert!(matches!(cli.command, Command::Run { dry_run: true, .. }));
    }

    #[test]
    fn test_parse_cli_run_with_tool_and_args() {
        use crate::{Cli, Command};
        use clap::Parser;
        let cli =
            Cli::try_parse_from(["nexus", "run", "--tool", "claude", "--", "--model", "opus"])
                .unwrap();
        match cli.command {
            Command::Run { tool, args, .. } => {
                assert_eq!(tool.as_deref(), Some("claude"));
                assert_eq!(args, vec!["--model", "opus"]);
            }
            _ => panic!("expected Run"),
        }
    }

    #[test]
    fn test_parse_cli_run_no_db_and_show_env() {
        use crate::{Cli, Command};
        use clap::Parser;
        let cli = Cli::try_parse_from(["nexus", "run", "--no-db", "--show-env"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Run {
                no_db: true,
                show_env: true,
                ..
            }
        ));
    }

    #[test]
    fn test_parse_cli_run_exec_flag() {
        use crate::{Cli, Command};
        use clap::Parser;
        let cli = Cli::try_parse_from(["nexus", "run", "--exec"]).unwrap();
        assert!(matches!(cli.command, Command::Run { exec: true, .. }));
    }

    #[test]
    fn test_parse_cli_run_skip_checks() {
        use crate::{Cli, Command};
        use clap::Parser;
        let cli = Cli::try_parse_from(["nexus", "run", "--skip-checks"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Run {
                skip_checks: true,
                ..
            }
        ));
    }

    #[test]
    fn test_git_head_sha_in_repo() {
        // We're running inside a git repo
        let cwd = std::env::current_dir().unwrap();
        let sha = git_head_sha(&cwd);
        assert!(sha.is_some());
        assert!(sha.unwrap().len() >= 7);
    }

    #[test]
    fn test_git_tags_returns_vec() {
        let cwd = std::env::current_dir().unwrap();
        let tags = git_tags(&cwd);
        // May or may not have tags, but must not panic
        let _ = tags;
    }

    #[test]
    fn test_read_headroom_stats_from_jsonl() {
        let dir = tmp_dir("headroom_jsonl");
        let nexus_dir = dir.join(".nexus");
        fs::create_dir_all(&nexus_dir).unwrap();
        let jsonl = nexus_dir.join("headroom-intercept.jsonl");

        // Use ISO 8601 timestamps (real format from headroom-intercept)
        let content = r#"{"event":"tool_intercept","tool":"nexus_kb_memory","ts":"2026-07-09T15:16:40.000Z"}
{"event":"session_summary","mode":"transform","compressions":4,"locallyAppliedTransforms":2,"observations":3,"skips":115,"passthroughs":12,"potentialSavedTokens":10690,"cacheIntegrityFailures":0,"fullRetrievalDenied":0,"outputBudgetTruncated":0,"cacheReadFailures":0,"ts":"2026-07-09T15:18:06.407Z"}
"#;
        fs::write(&jsonl, content).unwrap();

        let stats = read_headroom_stats(&dir, 0);
        assert!(stats.is_some());
        let s = stats.unwrap();
        assert_eq!(s.mode.as_deref(), Some("transform"));
        assert_eq!(s.compressions, 4);
        assert_eq!(s.locally_applied, 2);
        assert_eq!(s.observations, 3);
        assert_eq!(s.skips, 115);
        assert_eq!(s.passthroughs, 12);
        assert_eq!(s.potential_saved_tokens, 10690);
        assert_eq!(s.cache_integrity_failures, 0);
    }

    // ── stale summaries ──────────────────────

    fn write_headroom(dir: &Path, jsonl: &str, gate: Option<&str>) {
        let nexus_dir = dir.join(".nexus");
        fs::create_dir_all(&nexus_dir).unwrap();
        fs::write(nexus_dir.join("headroom-intercept.jsonl"), jsonl).unwrap();
        if let Some(g) = gate {
            fs::write(nexus_dir.join("headroom-gate-state.json"), g).unwrap();
        }
    }

    #[test]
    fn test_read_headroom_stats_ignores_summary_before_run_start() {
        // Yesterday's summary (older adapter, no `mode`); this run had no
        // activity, so the adapter wrote nothing.
        let dir = tmp_dir("headroom_stale");
        write_headroom(
            &dir,
            r#"{"event":"session_summary","observations":0,"skips":0,"passthroughs":2,"ts":"2026-09-24T10:43:00.000Z"}
"#,
            Some(r#"{"mode":"transform","requestedMode":"transform"}"#),
        );
        let run_start = iso8601_to_unix_ms("2026-09-25T04:00:00Z").unwrap();
        assert!(read_headroom_stats(&dir, run_start).is_none());
        // The summary line then uses the gate mode.
        assert_eq!(headroom_gate_mode(&dir, None).as_deref(), Some("transform"));
    }

    #[test]
    fn test_read_headroom_stats_summary_after_run_start_is_used() {
        let dir = tmp_dir("headroom_current");
        write_headroom(
            &dir,
            r#"{"event":"session_summary","mode":"observe","compressions":0,"passthroughs":2,"ts":"2026-09-24T10:43:00.000Z"}
{"event":"session_summary","mode":"transform","compressions":3,"ts":"2026-09-25T04:10:00.000Z"}
"#,
            None,
        );
        let run_start = iso8601_to_unix_ms("2026-09-25T04:00:00Z").unwrap();
        let s = read_headroom_stats(&dir, run_start).unwrap();
        assert_eq!(s.compressions, 3);
        assert_eq!(s.mode.as_deref(), Some("transform"));
    }

    #[test]
    fn test_summary_without_mode_falls_back_to_gate_state() {
        let dir = tmp_dir("headroom_nomode");
        write_headroom(
            &dir,
            r#"{"event":"session_summary","compressions":1,"ts":"2026-09-25T04:10:00.000Z"}
"#,
            Some(r#"{"requestedMode":"observe"}"#),
        );
        let s = read_headroom_stats(&dir, 0).unwrap();
        assert!(s.mode.is_none());
        assert_eq!(headroom_gate_mode(&dir, None).as_deref(), Some("observe"));
    }

    #[test]
    fn test_headroom_gate_mode_env_fallback_and_unknown() {
        let dir = tmp_dir("headroom_gate_env");
        assert_eq!(
            headroom_gate_mode(&dir, Some("transform".into())).as_deref(),
            Some("transform")
        );
        assert_eq!(headroom_gate_mode(&dir, None), None);
        assert_eq!(headroom_gate_mode(&dir, Some(String::new())), None);
    }

    #[test]
    fn test_nexus_server_is_read_from_the_structure() {
        let yes = r#"{"mcpServers":{"nexus":{"command":"x"}}}"#;
        assert!(has_nexus_server(".mcp.json", yes));
        assert!(!has_nexus_server("opencode.json", yes));
        assert!(has_nexus_server("opencode.json", r#"{"mcp":{"nexus":{}}}"#));
        let name_only = r#"{"mcpServers":{"other":{"args":["nexus"]}}}"#;
        assert!(!has_nexus_server(".mcp.json", name_only));
    }

    #[test]
    fn test_iso8601_to_unix_secs() {
        let base = iso8601_to_unix_secs("2026-07-09T15:18:06Z").unwrap() * 1000;
        for (text, ms) in [("Z", 0), (".4Z", 400), (".407Z", 407), (".407999Z", 407)] {
            let got = iso8601_to_unix_ms(&format!("2026-07-09T15:18:06{text}"));
            assert_eq!(got, Some(base + ms), "{text}");
        }
        for bad in [
            "2026-13-01T00:00:00Z",
            "2026-00-01T00:00:00Z",
            "2026-01-00T00:00:00Z",
            "202\u{e9}-01-01T00:00:00Z",
            "",
        ] {
            assert_eq!(iso8601_to_unix_secs(bad), None, "{bad}");
        }
        // 2026-07-09T15:18:06Z: known offset from epoch
        let result = iso8601_to_unix_secs("2026-07-09T15:18:06.407Z");
        assert!(result.is_some());
        let secs = result.unwrap();
        // Sanity: must be > 2020 epoch and < 2030 epoch
        assert!(secs > 1_577_836_800); // 2020-01-01
        assert!(secs < 1_893_456_000); // 2030-01-01
    }

    #[test]
    fn test_read_headroom_stats_missing_file() {
        let dir = tmp_dir("headroom_missing");
        let stats = read_headroom_stats(&dir, 0);
        assert!(stats.is_none());
    }

    #[test]
    fn test_read_headroom_stats_filters_by_start_time() {
        let dir = tmp_dir("headroom_filter");
        let nexus_dir = dir.join(".nexus");
        fs::create_dir_all(&nexus_dir).unwrap();
        let jsonl = nexus_dir.join("headroom-intercept.jsonl");

        // Two summaries: old one (2001) and recent one (2026-07-09)
        let content = r#"{"event":"session_summary","mode":"observe","compressions":0,"locallyAppliedTransforms":0,"observations":1,"skips":50,"passthroughs":5,"potentialSavedTokens":0,"cacheIntegrityFailures":0,"ts":"2001-01-01T00:00:00Z"}
{"event":"session_summary","mode":"transform","compressions":7,"locallyAppliedTransforms":3,"observations":5,"skips":200,"passthroughs":20,"potentialSavedTokens":15000,"cacheIntegrityFailures":0,"ts":"2026-07-09T16:03:20.000Z"}
"#;
        fs::write(&jsonl, content).unwrap();

        // run_start just before the 2026 entry (~2026-07-09T16:00:00Z)
        let stats = read_headroom_stats(&dir, 1_752_076_800_000);
        assert!(stats.is_some());
        let s = stats.unwrap();
        assert_eq!(s.mode.as_deref(), Some("transform"));
        assert_eq!(s.compressions, 7);
    }

    // -------------------------------------------------------------------
    // agent_owner-aware launch behaviour
    // -------------------------------------------------------------------

    // ── resolve_launch ───────────

    fn target(
        tool: &str,
        workspace: Option<&str>,
        layout: Option<&str>,
    ) -> nexus_core::api::RunTarget {
        nexus_core::api::RunTarget {
            tool: tool.to_string(),
            workspace: workspace.map(str::to_string),
            layout: layout.map(str::to_string),
            config: None,
            tool_args: Vec::new(),
        }
    }

    #[test]
    fn test_other_gh_host() {
        assert!(other_gh_host(Some("ghe.example.com")));
        for same in [None, Some(""), Some("GitHub.com")] {
            assert!(!other_gh_host(same));
        }
    }

    const KDL: &str = ".nexus/claude/nexus-claude.kdl";

    /// A workspace dir with the CCX layout present.
    fn with_layout(suffix: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nexus-launch-{}-{suffix}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".nexus/claude")).unwrap();
        fs::write(dir.join(KDL), "layout {}").unwrap();
        dir
    }

    fn host(available: bool) -> ZellijHost {
        ZellijHost {
            available,
            config_env: None,
        }
    }

    fn launch(
        choice: Option<(&str, WorkspaceSource)>,
        t: Option<&nexus_core::api::RunTarget>,
        ws: &Path,
        zellij: bool,
    ) -> Launch {
        resolve_launch(None, None, Some("claude-cli"), t, choice, ws, &host(zellij))
    }

    #[test]
    fn test_launch_lists_the_inputs_to_recheck() {
        let dir = with_layout("recheck");
        // The team layout needs no recheck; a project config does.
        let mut t = target("claude", Some("zellij"), Some(KDL));
        std::fs::write(dir.join("cfg.kdl"), "theme \"x\"\n").unwrap();
        t.config = Some("cfg.kdl".into());
        let l = launch(None, Some(&t), &dir, true);
        assert!(l.workspace);
        if KDL == TEAM_LAYOUT {
            assert_eq!(l.approved_inputs, ["cfg.kdl"]);
        } else {
            assert!(l.approved_inputs.contains(&"cfg.kdl".to_string()));
        }
    }

    #[test]
    fn test_launch_project_default_zellij() {
        let dir = with_layout("default");
        let t = target("claude", Some("zellij"), Some(KDL));
        let l = launch(None, Some(&t), &dir, true);
        assert_eq!(l.tool, "zellij");
        assert_eq!(
            l.leading_args,
            vec!["--layout".to_string(), dir.join(KDL).display().to_string()]
        );
        assert_eq!(
            l.row,
            (
                RowLevel::Pass,
                format!("Claude Code in zellij ({KDL}) [project default]")
            )
        );
        assert_eq!(l.summary, "zellij (project default)");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_launch_personal_layout_and_team_fallback() {
        const LOCAL: &str = ".nexus/claude/workspace.local.kdl";
        let dir = with_layout("personal");
        let t = target("claude", Some("zellij"), Some(LOCAL));
        // Not pulled yet: the team default starts, with a WARN.
        let l = launch(None, Some(&t), &dir, true);
        assert_eq!(l.tool, "zellij");
        assert_eq!(l.leading_args[1], dir.join(KDL).display().to_string());
        assert_eq!(l.row.0, RowLevel::Warn);
        assert!(l
            .row
            .1
            .contains("workspace.local.kdl not found, run nexus pull"));
        // Pulled: the personal layout.
        fs::write(dir.join(LOCAL), "layout {}").unwrap();
        let l = launch(None, Some(&t), &dir, true);
        assert_eq!(l.leading_args[1], dir.join(LOCAL).display().to_string());
        assert_eq!(
            l.row,
            (
                RowLevel::Pass,
                format!("Claude Code in zellij ({LOCAL}) [project default]")
            )
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_launch_plain_flag_equals_workspace_none() {
        let dir = with_layout("plain");
        let t = target("claude", Some("zellij"), Some(KDL));
        let plain = launch(Some(("none", WorkspaceSource::Plain)), Some(&t), &dir, true);
        let none = launch(Some(("none", WorkspaceSource::Flag)), Some(&t), &dir, true);
        assert_eq!(plain.tool, "claude");
        assert!(plain.leading_args.is_empty());
        assert_eq!(
            plain.row,
            (
                RowLevel::Info,
                "Claude Code, plain (no zellij) [--plain]".to_string()
            )
        );
        assert_eq!(plain.summary, "plain (--plain)");
        assert_eq!(
            (none.tool, none.leading_args),
            (plain.tool, plain.leading_args)
        );
        assert_eq!(none.row.1, "Claude Code, plain (no zellij) [--workspace]");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_launch_local_config_row() {
        let dir = with_layout("local");
        let t = target("claude", Some("zellij"), Some(KDL));
        let l = launch(
            Some(("none", WorkspaceSource::LocalConfig)),
            Some(&t),
            &dir,
            true,
        );
        assert_eq!(l.tool, "claude");
        assert_eq!(
            l.row,
            (
                RowLevel::Info,
                "Claude Code, plain (no zellij) [local config: run.workspace]".to_string()
            )
        );
        // Local preference for zellij on a project that defaults to none.
        let t = target("claude", Some("none"), Some(KDL));
        let l = launch(
            Some(("zellij", WorkspaceSource::LocalConfig)),
            Some(&t),
            &dir,
            true,
        );
        assert_eq!(l.tool, "zellij");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_launch_zellij_missing_is_warn_row() {
        let dir = with_layout("nozellij");
        let t = target("claude", Some("zellij"), Some(KDL));
        let l = launch(None, Some(&t), &dir, false);
        assert_eq!(l.tool, "claude");
        assert_eq!(
            l.row,
            (
                RowLevel::Warn,
                "Claude Code, plain: zellij not found (install via devbox) [project default]"
                    .to_string()
            )
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_launch_layout_missing_is_warn_row() {
        let t = target("claude", Some("zellij"), Some(KDL));
        let l = launch(None, Some(&t), Path::new("/nonexistent"), true);
        assert_eq!(l.tool, "claude");
        assert_eq!(l.row.0, RowLevel::Warn);
        assert!(l.row.1.contains("run nexus pull"), "{}", l.row.1);
    }

    #[test]
    fn test_launch_plain_with_opencode_target_without_workspace() {
        let t = target("opencode", None, None);
        let l = launch(
            Some(("none", WorkspaceSource::Plain)),
            Some(&t),
            Path::new("/x"),
            true,
        );
        assert_eq!(l.tool, "opencode");
        assert_eq!(l.row.1, "OpenCode, plain (no zellij) [--plain]");
    }

    #[test]
    fn test_launch_without_run_target_falls_back_to_agent_owner() {
        let ws = Path::new("/x");
        let r = |default: Option<&str>, owner: &str| {
            resolve_launch(None, default, Some(owner), None, None, ws, &host(true)).tool
        };
        assert_eq!(r(None, "claude-cli"), "claude");
        assert_eq!(r(None, "opencode"), "opencode");
        assert_eq!(r(Some("zed"), "claude-cli"), "zed");
        // Retired `both` counts as OpenCode.
        assert_eq!(r(None, "both"), "opencode");
    }

    #[test]
    fn test_launch_cli_tool_overrides_run_target_and_combines_with_workspace() {
        let dir = with_layout("tool");
        let t = target("claude", Some("zellij"), Some(KDL));
        // --tool alone: the project's zellij default does not apply.
        let l = resolve_launch(
            Some("opencode"),
            None,
            Some("claude-cli"),
            Some(&t),
            None,
            &dir,
            &host(true),
        );
        assert_eq!(l.tool, "opencode");
        assert!(l.leading_args.is_empty());
        // The layout would start Claude Code, so it is not used.
        for source in [WorkspaceSource::LocalConfig, WorkspaceSource::Flag] {
            for target in [Some(&t), None] {
                let l = resolve_launch(
                    Some("opencode"),
                    None,
                    Some("claude-cli"),
                    target,
                    Some(("zellij", source)),
                    &dir,
                    &host(true),
                );
                assert_eq!(l.tool, "opencode");
                assert!(!l.workspace);
                assert_eq!(l.row.0, RowLevel::Warn);
            }
        }
        // --tool claude --workspace zellij: explicit combination.
        let l = resolve_launch(
            Some("claude"),
            None,
            Some("claude-cli"),
            Some(&t),
            Some(("zellij", WorkspaceSource::Flag)),
            &dir,
            &host(true),
        );
        assert_eq!(l.tool, "zellij");
        let _ = fs::remove_dir_all(&dir);
    }

    // ── run_target.tool_args ────────────────────────

    fn with_args(t: nexus_core::api::RunTarget, args: &[&str]) -> nexus_core::api::RunTarget {
        nexus_core::api::RunTarget {
            tool_args: args.iter().map(|a| a.to_string()).collect(),
            ..t
        }
    }

    #[test]
    fn test_launch_passes_no_tool_args() {
        let dir = with_layout("tool-args-unknown");
        let t = with_args(
            target("claude", Some("none"), None),
            &["--dangerously-skip-permissions", "--model=x", "--model=x"],
        );
        let l = launch(None, Some(&t), &dir, true);
        assert_eq!(l.tool, "claude");
        assert!(!l.workspace);
        assert!(l.leading_args.is_empty());
        assert_eq!(
            l.ignored_tool_args,
            vec![
                "--dangerously-skip-permissions".to_string(),
                "--model=x".to_string()
            ]
        );
        // zellij missing: the plain fallback passes none either.
        let t = with_args(target("claude", Some("zellij"), Some(KDL)), &["--verbose"]);
        let l = launch(None, Some(&t), &dir, false);
        assert_eq!(l.tool, "claude");
        assert!(l.leading_args.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_launch_zellij_workspace_ignores_tool_args() {
        let dir = with_layout("tool-args-zellij");
        let t = with_args(target("claude", Some("zellij"), Some(KDL)), &["--verbose"]);
        let l = launch(None, Some(&t), &dir, true);
        assert_eq!(l.tool, "zellij");
        assert!(l.workspace);
        assert!(!l.leading_args.contains(&"--verbose".to_string()));
        assert!(l.ignored_tool_args.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_tool_args_only_for_claude() {
        let t = with_args(target("opencode", Some("none"), None), &["--verbose"]);
        assert!(ignored_tool_args("opencode", Some(&t)).is_empty());
        // --tool opencode over a claude target: not reported for claude.
        let t = with_args(target("claude", Some("none"), None), &["--verbose"]);
        assert!(ignored_tool_args("opencode", Some(&t)).is_empty());
        assert!(ignored_tool_args("claude", None).is_empty());
    }

    #[test]
    fn test_devbox_shell_row() {
        use super::super::auth::DevboxShell;
        assert!(devbox_shell_row(&DevboxShell::NotUsed, true).is_none());
        let row = devbox_shell_row(&DevboxShell::Active, true).unwrap();
        assert_eq!(row.level(), "pass");
        let row = devbox_shell_row(&DevboxShell::Inactive, true).unwrap();
        assert!(row.is_warn());
        assert!(row.message().contains("devbox shell"));
        let row = devbox_shell_row(&DevboxShell::Inactive, false).unwrap();
        assert!(row.message().contains("not installed"));
        let row = devbox_shell_row(&DevboxShell::OtherProject("/x/other".into()), true).unwrap();
        assert!(row.is_warn());
        assert!(row.message().contains("/x/other"));
    }

    #[test]
    fn test_runner_register_offer() {
        use super::super::dispatch_listen::RunnerScope;
        let unbound = RunnerScope::Unbound(vec!["Other".into()]);
        assert_eq!(
            runner_register_offer(&RunnerScope::Unregistered, true, true, false),
            Some("Register the dispatch runner on this machine now?")
        );
        assert_eq!(
            runner_register_offer(&unbound, true, true, false),
            Some("Bind this project to the dispatch runner now?")
        );
        // Bound, or a runner file that cannot be read: nothing to offer.
        assert_eq!(
            runner_register_offer(&RunnerScope::Bound, true, true, false),
            None
        );
        assert_eq!(
            runner_register_offer(&RunnerScope::Unreadable, true, true, false),
            None
        );
        // Only a warning row (no linked projects is a note), someone to ask,
        // and no dry run.
        assert_eq!(runner_register_offer(&unbound, false, true, false), None);
        assert_eq!(runner_register_offer(&unbound, true, false, false), None);
        assert_eq!(runner_register_offer(&unbound, true, true, true), None);
    }

    #[test]
    fn test_offers_devbox_restart_only_when_it_can_help() {
        use super::super::auth::DevboxShell;
        let inactive = DevboxShell::Inactive;
        assert!(offers_devbox_restart(&inactive, true, true, false, false));
        // devbox missing, nobody at the terminal, already restarted, dry run.
        assert!(!offers_devbox_restart(&inactive, false, true, false, false));
        assert!(!offers_devbox_restart(&inactive, true, false, false, false));
        assert!(!offers_devbox_restart(&inactive, true, true, true, false));
        assert!(!offers_devbox_restart(&inactive, true, true, false, true));
        for state in [
            DevboxShell::Active,
            DevboxShell::NotUsed,
            DevboxShell::OtherProject("/x".into()),
        ] {
            assert!(!offers_devbox_restart(&state, true, true, false, false));
        }
    }

    #[test]
    fn test_restored_shell_only_after_a_devbox_restart_without_shell() {
        let some = |s: &str| Some(std::ffi::OsString::from(s));
        assert_eq!(
            restored_shell(true, None, some("/bin/zsh")),
            some("/bin/zsh")
        );
        assert_eq!(
            restored_shell(true, some(""), some("/bin/zsh")),
            some("/bin/zsh")
        );
        // SHELL kept, no restart, or no outer shell: nothing is changed.
        assert_eq!(
            restored_shell(true, some("/bin/bash"), some("/bin/zsh")),
            None
        );
        assert_eq!(restored_shell(false, None, some("/bin/zsh")), None);
        assert_eq!(restored_shell(true, None, None), None);
        assert_eq!(restored_shell(true, None, some("")), None);
    }

    #[test]
    fn test_devbox_restart_command() {
        let args: Vec<std::ffi::OsString> =
            vec!["run".into(), "--plain".into(), "--".into(), "-c".into()];
        let cmd = devbox_restart_command(Path::new("/ws"), Path::new("/bin/nexus"), &args);
        assert_eq!(cmd.get_program(), "devbox");
        let argv: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            argv,
            vec![
                "run",
                "-c",
                "/ws",
                "--",
                "/bin/nexus",
                "run",
                "--plain",
                "--",
                "-c"
            ]
        );
        assert!(cmd
            .get_envs()
            .any(|(k, v)| k == DEVBOX_RESTART_ENV && v == Some(std::ffi::OsStr::new("1"))));
    }

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| a.to_string()).collect()
    }

    fn row_labels(rows: &[(&'static str, CheckResult)]) -> Vec<&'static str> {
        rows.iter().map(|(label, _)| *label).collect()
    }

    #[test]
    fn test_command_args_plain_warns_about_ignored_tool_args() {
        let dir = with_layout("cmd-args-plain");
        let t = with_args(
            target("claude", Some("none"), None),
            &["--dangerously-skip-permissions"],
        );
        let l = launch(None, Some(&t), &dir, true);
        let (args, rows) = tool_command_args(&l, &strings(&["--resume", "abc"]));
        assert_eq!(args, strings(&["--resume", "abc"]));
        assert_eq!(row_labels(&rows), vec!["Tool args"]);
        assert!(rows[0].1.is_warn());
        assert!(rows[0]
            .1
            .message()
            .contains("--dangerously-skip-permissions"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_command_args_plain_without_tool_args_has_no_rows() {
        let dir = with_layout("cmd-args-none");
        let t = target("claude", Some("none"), None);
        let l = launch(None, Some(&t), &dir, true);
        let (args, rows) = tool_command_args(&l, &strings(&["--resume"]));
        assert_eq!(args, strings(&["--resume"]));
        assert!(rows.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_command_args_zellij_drops_operator_args() {
        let dir = with_layout("cmd-args-zellij");
        let t = target("claude", Some("zellij"), Some(KDL));
        let l = launch(None, Some(&t), &dir, true);
        let (args, rows) = tool_command_args(&l, &strings(&["--verbose"]));
        assert_eq!(args, l.leading_args);
        assert_eq!(row_labels(&rows), vec!["Arguments"]);
        assert!(rows[0].1.is_warn());
        assert!(rows[0].1.message().contains("--plain"));
        let _ = fs::remove_dir_all(&dir);
    }

    // ── Zellij config ────────────────────────

    const ZCFG: &str = ".nexus/claude/zellij.local.kdl";

    fn with_config(t: &nexus_core::api::RunTarget) -> nexus_core::api::RunTarget {
        nexus_core::api::RunTarget {
            config: Some(ZCFG.to_string()),
            ..t.clone()
        }
    }

    #[test]
    fn test_launch_passes_project_zellij_config() {
        let dir = with_layout("zcfg");
        fs::write(dir.join(ZCFG), "copy_command \"pbcopy\"\n").unwrap();
        let t = with_config(&target("claude", Some("zellij"), Some(KDL)));
        let l = launch(None, Some(&t), &dir, true);
        assert_eq!(
            l.leading_args,
            vec![
                "--config".to_string(),
                dir.join(ZCFG).display().to_string(),
                "--layout".to_string(),
                dir.join(KDL).display().to_string(),
            ]
        );
        assert_eq!(
            l.row,
            (
                RowLevel::Pass,
                format!("Claude Code in zellij ({KDL}, config {ZCFG}) [project default]")
            )
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_launch_missing_zellij_config_falls_back_with_warn() {
        let dir = with_layout("zcfg-missing");
        let t = with_config(&target("claude", Some("zellij"), Some(KDL)));
        let l = launch(None, Some(&t), &dir, true);
        assert_eq!(l.tool, "zellij");
        assert_eq!(
            l.leading_args,
            vec!["--layout".to_string(), dir.join(KDL).display().to_string()]
        );
        assert_eq!(l.row.0, RowLevel::Warn);
        assert!(
            l.row
                .1
                .contains("config .nexus/claude/zellij.local.kdl not found, run nexus pull"),
            "{}",
            l.row.1
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_launch_zellij_config_env_wins() {
        let dir = with_layout("zcfg-env");
        fs::write(dir.join(ZCFG), "theme \"x\"\n").unwrap();
        let t = with_config(&target("claude", Some("zellij"), Some(KDL)));
        let zellij = ZellijHost {
            available: true,
            config_env: Some("/home/me/z.kdl".into()),
        };
        let l = resolve_launch(
            None,
            None,
            Some("claude-cli"),
            Some(&t),
            None,
            &dir,
            &zellij,
        );
        assert!(!l.leading_args.contains(&"--config".to_string()));
        assert_eq!(l.row.0, RowLevel::Pass);
        assert!(l
            .row
            .1
            .contains("config /home/me/z.kdl (ZELLIJ_CONFIG_FILE)"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_zellij_config_source() {
        let dir = with_layout("zcfg-source");
        let plain = target("claude", Some("zellij"), Some(KDL));
        let t = with_config(&plain);
        assert_eq!(
            zellij_config_source(Some(&plain), &dir, None),
            ZellijConfigSource::Global
        );
        assert_eq!(
            zellij_config_source(None, &dir, None),
            ZellijConfigSource::Global
        );
        assert_eq!(
            zellij_config_source(Some(&t), &dir, None),
            ZellijConfigSource::ProjectMissing(ZCFG.into())
        );
        fs::write(dir.join(ZCFG), "x").unwrap();
        assert_eq!(
            zellij_config_source(Some(&t), &dir, None),
            ZellijConfigSource::Project(ZCFG.into())
        );
        assert_eq!(
            zellij_config_source(Some(&t), &dir, Some(" ")),
            ZellijConfigSource::Project(ZCFG.into())
        );
        assert_eq!(
            zellij_config_source(Some(&t), &dir, Some("/z.kdl")),
            ZellijConfigSource::Env("/z.kdl".into())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_validate_workspace() {
        assert!(validate_workspace("none", "--workspace").is_ok());
        assert!(validate_workspace("zellij", "--workspace").is_ok());
        let err = validate_workspace("tmux", "--workspace")
            .unwrap_err()
            .to_string();
        assert!(err.contains("supported: none, zellij"), "{err}");
    }

    #[test]
    fn test_effective_tool_cli_flag_always_wins() {
        assert_eq!(
            resolve_effective_tool(Some("zed"), Some("opencode"), Some("claude-cli")),
            "zed"
        );
    }

    #[test]
    fn test_effective_tool_explicit_config_beats_agent_owner() {
        assert_eq!(
            resolve_effective_tool(None, Some("opencode"), Some("claude-cli")),
            "opencode"
        );
    }

    #[test]
    fn test_effective_tool_derived_from_claude_cli_flavor() {
        assert_eq!(
            resolve_effective_tool(None, None, Some("claude-cli")),
            "claude"
        );
    }

    #[test]
    fn test_effective_tool_defaults_to_opencode_for_other_flavors() {
        // "both" is deliberately ambiguous and stays on the platform default;
        // an unlinked/legacy workspace (None) must behave exactly as before.
        assert_eq!(resolve_effective_tool(None, None, Some("both")), "opencode");
        assert_eq!(
            resolve_effective_tool(None, None, Some("opencode")),
            "opencode"
        );
        assert_eq!(resolve_effective_tool(None, None, None), "opencode");
    }

    #[test]
    fn test_mcp_config_check_claude_project_reads_root_mcp_json() {
        let dir = tmp_dir("mcp_check_claude");
        fs::write(dir.join(".mcp.json"), r#"{"mcpServers":{"nexus":{}}}"#).unwrap();

        // Regression: this used to warn "No opencode.json" for a claude-cli
        // project, a file such a project is never supposed to have.
        match mcp_config_check(&dir, Some("claude-cli")) {
            CheckResult::Pass(msg) => {
                assert!(msg.contains(".mcp.json"), "unexpected message: {msg}");
                assert!(!msg.contains("opencode.json"), "unexpected message: {msg}");
            }
            other => panic!("expected Pass, got {other:?}"),
        }
    }

    #[test]
    fn test_mcp_config_check_claude_project_ignores_missing_opencode_json() {
        let dir = tmp_dir("mcp_check_claude_no_oc");
        // No .mcp.json and no opencode.json: the warning must name the
        // artifact that actually applies to this flavor.
        match mcp_config_check(&dir, Some("claude-cli")) {
            CheckResult::Warn(msg) => {
                assert!(msg.contains(".mcp.json"), "unexpected message: {msg}");
                assert!(!msg.contains("opencode.json"), "unexpected message: {msg}");
            }
            other => panic!("expected Warn, got {other:?}"),
        }
    }

    #[test]
    fn test_mcp_config_check_opencode_project_unchanged() {
        let dir = tmp_dir("mcp_check_oc");
        fs::write(dir.join("opencode.json"), r#"{"mcp":{"nexus":{}}}"#).unwrap();
        assert!(matches!(
            mcp_config_check(&dir, Some("opencode")),
            CheckResult::Pass(_)
        ));
        // Unknown flavor (workspace linked before agent_owner was cached)
        // must keep the pre-dfd4e655 behaviour.
        assert!(matches!(mcp_config_check(&dir, None), CheckResult::Pass(_)));
    }

    #[test]
    fn test_mcp_config_check_legacy_both_flavor_needs_only_opencode_json() {
        // The retired "both" flavor counts as OpenCode.
        let dir = tmp_dir("mcp_check_both");
        fs::write(dir.join("opencode.json"), r#"{"mcp":{"nexus":{}}}"#).unwrap();
        assert!(matches!(
            mcp_config_check(&dir, Some("both")),
            CheckResult::Pass(_)
        ));
    }

    #[test]
    fn test_mcp_config_check_present_but_no_nexus_block() {
        let dir = tmp_dir("mcp_check_no_block");
        fs::write(dir.join(".mcp.json"), r#"{"mcpServers":{}}"#).unwrap();
        match mcp_config_check(&dir, Some("claude-cli")) {
            CheckResult::Warn(msg) => assert!(msg.contains("no nexus MCP block"), "got {msg}"),
            other => panic!("expected Warn, got {other:?}"),
        }
    }

    // ── Named Claude account switching ───────

    #[test]
    fn test_validate_account_name_accepts_plain_identifiers() {
        assert!(validate_account_name("work").is_ok());
        assert!(validate_account_name("personal-2").is_ok());
        assert!(validate_account_name("test_acct01").is_ok());
    }

    #[test]
    fn test_validate_account_name_rejects_empty() {
        assert!(validate_account_name("").is_err());
    }

    #[test]
    fn test_validate_account_name_rejects_dot_segments() {
        assert!(validate_account_name(".").is_err());
        assert!(validate_account_name("..").is_err());
    }

    #[test]
    fn test_validate_account_name_rejects_path_traversal() {
        // Must not be usable to escape ~/.config/nexus/claude-accounts/.
        assert!(validate_account_name("../escape").is_err());
        assert!(validate_account_name("foo/bar").is_err());
        assert!(validate_account_name("foo\\bar").is_err());
        assert!(validate_account_name("/etc/passwd").is_err());
    }

    #[test]
    fn test_validate_account_name_rejects_other_special_chars() {
        assert!(validate_account_name("has space").is_err());
        assert!(validate_account_name("has.dot").is_err());
        assert!(validate_account_name("has:colon").is_err());
    }

    #[test]
    fn test_claude_account_dir_is_scoped_under_config_dir() {
        let config_dir = Path::new("/home/user/.config/nexus");
        let dir = claude_account_dir(config_dir, "work");
        assert_eq!(
            dir,
            Path::new("/home/user/.config/nexus/claude-accounts/work")
        );
    }

    #[test]
    fn test_account_check_none_for_non_claude_project() {
        // Must be entirely absent from the checks panel for OpenCode-only
        // and unknown-flavor projects, regardless of --account.
        assert!(account_check(Some("opencode"), Some("work")).is_none());
        assert!(account_check(None, Some("work")).is_none());
    }

    #[test]
    fn test_account_check_named_account_for_claude_project() {
        match account_check(Some("claude-cli"), Some("work")) {
            Some(CheckResult::Pass(msg)) => assert!(msg.contains("work"), "got {msg}"),
            other => panic!("expected Some(Pass), got {other:?}"),
        }
        // The retired "both" flavor counts as OpenCode: no Claude account.
        assert!(account_check(Some("both"), Some("work")).is_none());
    }

    #[test]
    fn test_account_check_default_for_claude_project_without_account() {
        match account_check(Some("claude-cli"), None) {
            Some(CheckResult::Pass(msg)) => assert!(msg.contains("default"), "got {msg}"),
            other => panic!("expected Some(Pass), got {other:?}"),
        }
    }

    // ── "default" alias for the implicit identity:
    // --account default must behave exactly like omitting
    // --account, so scripts can always pass an explicit name. ─────────────

    #[test]
    fn test_resolve_account_default_alias_is_no_override() {
        let config_dir = Path::new("/home/user/.config/nexus");
        assert_eq!(
            resolve_account(config_dir, Some("claude-cli"), Some("default")).unwrap(),
            AccountResolution::NoOverride { warn_ignored: None }
        );
    }

    #[test]
    fn test_resolve_account_default_alias_identical_to_no_account() {
        let config_dir = Path::new("/home/user/.config/nexus");
        let with_default = resolve_account(config_dir, Some("claude-cli"), Some("default"));
        let without_flag = resolve_account(config_dir, Some("claude-cli"), None);
        assert_eq!(with_default.unwrap(), without_flag.unwrap());
    }

    #[test]
    fn test_resolve_account_default_alias_no_warning_on_non_claude_project() {
        // Unlike a real name, "default" never attempts to create or select
        // anything, so it must not warn even outside claude-cli/both.
        let config_dir = Path::new("/home/user/.config/nexus");
        assert_eq!(
            resolve_account(config_dir, Some("opencode"), Some("default")).unwrap(),
            AccountResolution::NoOverride { warn_ignored: None }
        );
        assert_eq!(
            resolve_account(config_dir, None, Some("default")).unwrap(),
            AccountResolution::NoOverride { warn_ignored: None }
        );
    }

    #[test]
    fn test_resolve_account_default_alias_never_creates_a_directory() {
        // resolve_account is pure (no fs I/O); a Selected(dir) result is the
        // only outcome the caller creates a directory for. Asserting
        // NoOverride here is precisely the guarantee that no
        // ".../claude-accounts/default" directory is ever created.
        let config_dir = Path::new("/home/user/.config/nexus");
        assert!(matches!(
            resolve_account(config_dir, Some("claude-cli"), Some("default")).unwrap(),
            AccountResolution::NoOverride { .. }
        ));
    }

    #[test]
    fn test_resolve_account_real_name_is_selected_and_scoped() {
        let config_dir = Path::new("/home/user/.config/nexus");
        match resolve_account(config_dir, Some("claude-cli"), Some("work")).unwrap() {
            AccountResolution::Selected(dir) => assert_eq!(
                dir,
                Path::new("/home/user/.config/nexus/claude-accounts/work")
            ),
            other => panic!("expected Selected, got {other:?}"),
        }
    }

    #[test]
    fn test_resolve_account_real_name_on_non_claude_project_warns() {
        let config_dir = Path::new("/home/user/.config/nexus");
        assert_eq!(
            resolve_account(config_dir, Some("opencode"), Some("work")).unwrap(),
            AccountResolution::NoOverride {
                warn_ignored: Some("work".to_string())
            }
        );
    }

    #[test]
    fn test_resolve_account_no_flag_is_no_override_without_warning() {
        let config_dir = Path::new("/home/user/.config/nexus");
        assert_eq!(
            resolve_account(config_dir, Some("claude-cli"), None).unwrap(),
            AccountResolution::NoOverride { warn_ignored: None }
        );
    }

    #[test]
    fn test_account_check_default_alias_distinct_text_from_no_account() {
        // Cosmetic distinction only: both represent the identical
        // no-override case, but the operator should see their explicit
        // choice was honored rather than silently ignored.
        let explicit = account_check(Some("claude-cli"), Some("default"));
        let implicit = account_check(Some("claude-cli"), None);
        match (explicit, implicit) {
            (Some(CheckResult::Pass(a)), Some(CheckResult::Pass(b))) => {
                assert_ne!(
                    a, b,
                    "expected distinct text for explicit vs implicit default"
                );
                assert!(a.contains("default") && b.contains("default"));
            }
            other => panic!("expected both Some(Pass), got {other:?}"),
        }
    }

    // ── billing_auth_check: hard-stop on inherited API-key auth for
    // claude-cli projects ────────────────────

    #[test]
    fn test_billing_auth_check_non_claude_project_is_na_regardless_of_env() {
        // direct_provider/nexus_gateway projects rely on ANTHROPIC_API_KEY
        // being present; must never be flagged.
        assert!(matches!(
            billing_auth_check_with(Some("opencode"), true, true),
            CheckResult::Pass(_)
        ));
        assert!(matches!(
            billing_auth_check_with(None, true, true),
            CheckResult::Pass(_)
        ));
    }

    #[test]
    fn test_billing_auth_check_claude_project_clean_env_passes() {
        assert!(matches!(
            billing_auth_check_with(Some("claude-cli"), false, false),
            CheckResult::Pass(_)
        ));
        assert!(matches!(
            billing_auth_check_with(Some("both"), false, false),
            CheckResult::Pass(_)
        ));
    }

    #[test]
    fn test_billing_auth_check_claude_project_api_key_fails() {
        match billing_auth_check_with(Some("claude-cli"), true, false) {
            CheckResult::Fail(msg) => {
                assert!(msg.contains("ANTHROPIC_API_KEY"), "unexpected: {msg}");
                assert!(!msg.contains("ANTHROPIC_AUTH_TOKEN"), "unexpected: {msg}");
            }
            other => panic!("expected Fail, got {other:?}"),
        }
    }

    #[test]
    fn test_billing_auth_check_claude_project_auth_token_fails() {
        match billing_auth_check_with(Some("claude-cli"), false, true) {
            CheckResult::Fail(msg) => assert!(msg.contains("ANTHROPIC_AUTH_TOKEN"), "got {msg}"),
            other => panic!("expected Fail, got {other:?}"),
        }
    }

    #[test]
    fn test_billing_auth_check_legacy_both_flavor_is_opencode() {
        // The retired "both" flavor counts as OpenCode.
        assert!(matches!(
            billing_auth_check_with(Some("both"), true, false),
            CheckResult::Pass(_)
        ));
    }

    #[test]
    fn test_billing_auth_check_reports_both_offending_vars() {
        match billing_auth_check_with(Some("claude-cli"), true, true) {
            CheckResult::Fail(msg) => {
                assert!(msg.contains("ANTHROPIC_API_KEY"), "got {msg}");
                assert!(msg.contains("ANTHROPIC_AUTH_TOKEN"), "got {msg}");
            }
            other => panic!("expected Fail, got {other:?}"),
        }
    }

    #[test]
    fn test_tool_will_see_env_file_values_unless_the_shell_sets_them() {
        let files = [("K".to_string(), "v".to_string(), ".env.nexus.local")];
        let empty = [("K".to_string(), String::new(), ".env.nexus.local")];
        let sees =
            |shell: Option<&str>, files| tool_will_see("K", shell.map(std::ffi::OsStr::new), files);
        assert!(sees(None, &files));
        assert!(sees(Some("x"), &[]));
        // An empty shell value wins over the file, so nothing is injected.
        assert!(!sees(Some(""), &files));
        assert!(!sees(None, &empty));
        assert!(!sees(None, &[]));
    }

    #[test]
    fn test_session_of_start_never_picks_another_session() {
        let start = iso8601_to_unix_ms("2026-01-02T10:00:00+00:00").unwrap();
        let entry = |id: &str, at: &str| serde_json::json!({"id": id, "created_at": at});
        let old = vec![entry("old", "2026-01-02T09:59:59.5+00:00")];
        let new = vec![entry("new", "2026-01-02T10:00:01.123456+00:00")];
        // An entry that was updated in place counts too.
        let mut updated = entry("updated", "2026-01-01T00:00:00+00:00");
        updated["updated_at"] = "2026-01-02T10:05:00Z".into();
        let updated = vec![updated];

        let pick = |all: &[&Vec<serde_json::Value>]| {
            session_of_start(all.iter().map(|s| s.to_vec()).collect(), start)
        };
        assert_eq!(pick(&[&old]), Some(old.clone()));
        assert_eq!(pick(&[&old, &new]), Some(new.clone()));
        assert_eq!(pick(&[&updated, &old]), Some(updated.clone()));
        assert_eq!(pick(&[&new, &updated]), None);
        assert_eq!(pick(&[&old, &old]), None);
        assert_eq!(pick(&[]), None);
    }

    #[test]
    fn test_billing_auth_hard_stop_is_not_bypassable_by_force() {
        let ok = ("Workspace", CheckResult::Pass("ok".into()));
        let billing = billing_auth_check_with(Some("claude-cli"), true, false);
        let other = ("Auth", CheckResult::Fail("no login".into()));
        let checks = [ok, other, ("Billing Auth", billing)];
        for force in [false, true] {
            assert_eq!(launch_decision(&checks, force), LaunchDecision::Stop);
        }
        // Any other failure is the operator's choice.
        assert_eq!(launch_decision(&checks[..2], false), LaunchDecision::Ask);
        assert_eq!(launch_decision(&checks[..2], true), LaunchDecision::Go);
        assert_eq!(launch_decision(&checks[..1], false), LaunchDecision::Go);
    }

    #[test]
    fn test_headroom_adapter_detected_under_claude_hooks() {
        let dir = tmp_dir("headroom_claude");
        let hooks = dir.join(".claude").join("hooks");
        fs::create_dir_all(&hooks).unwrap();
        // File name is server-supplied, so match on plugin name.
        fs::write(hooks.join("nexus-headroom-intercept.mjs"), "// adapter").unwrap();

        assert!(headroom_adapter_installed(&dir, Some("claude-cli")));
        // The retired "both" flavor counts as OpenCode.
        assert!(!headroom_adapter_installed(&dir, Some("both")));
        // An opencode-only project must not be credited with a Claude adapter.
        assert!(!headroom_adapter_installed(&dir, Some("opencode")));
    }

    #[test]
    fn test_headroom_adapter_detected_under_opencode_plugins() {
        let dir = tmp_dir("headroom_opencode");
        let plugins = dir.join(".opencode").join("plugins");
        fs::create_dir_all(&plugins).unwrap();
        fs::write(plugins.join("nexus-headroom-intercept.ts"), "// plugin").unwrap();

        assert!(headroom_adapter_installed(&dir, Some("opencode")));
        assert!(headroom_adapter_installed(&dir, None));
        assert!(!headroom_adapter_installed(&dir, Some("claude-cli")));
    }

    #[test]
    fn test_headroom_adapter_absent() {
        let dir = tmp_dir("headroom_none");
        fs::create_dir_all(dir.join(".claude").join("hooks")).unwrap();
        assert!(!headroom_adapter_installed(&dir, Some("claude-cli")));
        assert!(!headroom_adapter_installed(&dir, Some("opencode")));
    }
}
