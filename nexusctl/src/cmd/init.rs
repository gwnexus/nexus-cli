//! The `nexus init` command.
//!
//! Creates the standard Nexus project workspace structure:
//!
//! ```text
//! <project>/
//! +-- .nexus/
//! |   +-- config.toml          # project-local Nexus config
//! +-- .claude/
//! |   +-- CLAUDE.md            # Claude agent instructions (git-ignored)
//! |   +-- skills/              # Claude skill definitions (pulled from server)
//! +-- .opencode/
//! |   +-- commands/            # OpenCode command definitions (from skills)
//! +-- opencode.json            # OpenCode MCP server configuration (git-ignored)
//! +-- AGENTS.md                # Agent role definitions
//! ```
//!
//! Both `opencode.json` and `.claude/CLAUDE.md` are user-managed files that
//! must NOT be committed to the repository. They are added to `.git/info/exclude`
//! by this command and are only created if they do not already exist.
//!
//! When `--project-id` is provided and a valid token exists, the init command
//! becomes **server-aware**: it verifies the identity, exports skills from the
//! Nexus platform, and materializes them into the local workspace.

use console::style;
use nexus_core::api::NexusClient;
use nexus_core::auth::resolve_token;
use nexus_core::config;
use nexus_core::config::{ExtraMcpServer, PluginDef};
use nexus_core::McpSource;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::claude_render;
use super::shadow;
use crate::cmd::pull::{detect_importable_files, write_plugin_env_file};

/// Run the init command.
pub async fn run(
    path: &str,
    name: Option<&str>,
    project_id: Option<&str>,
    api_url: &str,
    force: bool,
    mcp_source: McpSource,
    trust: bool,
) -> anyhow::Result<()> {
    let target = PathBuf::from(path).canonicalize().unwrap_or_else(|_| {
        // Path doesn't exist yet; resolve relative to cwd
        std::env::current_dir().unwrap_or_default().join(path)
    });

    let project_name = name.unwrap_or_else(|| {
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("nexus-project")
    });

    println!(
        "{} Initializing Nexus workspace: {}",
        style(">>").bold().cyan(),
        style(project_name).bold()
    );
    println!("   Target: {}", target.display());
    println!("   API:    {}", style(api_url).dim());

    // Resolve project ID from CLI flag or linked project config
    let resolved_pid = config::resolve_project_id(project_id, Some(&target)).ok();

    if let Some(ref pid) = resolved_pid {
        println!("   Project: {}", style(pid).dim());
    } else if !force {
        println!(
            "   {} No project linked to this workspace.",
            style("!").bold().yellow()
        );
        println!();
        println!(
            "   Without a linked project, {} will only create the local",
            style("nexus init").bold()
        );
        println!("   scaffold. Project-specific skills, agent files, directives,");
        println!("   and MCP configuration will not be pulled.");
        println!();
        println!(
            "   After init, run {} to bind a project, then {}.",
            style("nexus link").bold().cyan(),
            style("nexus pull").bold().cyan()
        );
        println!();

        // Only prompt if stdin is a TTY (skip in tests / pipes)
        use std::io::IsTerminal;
        if std::io::stdin().is_terminal() {
            print!("   Continue without a project? [y/N] ");
            use std::io::{self, BufRead, Write};
            io::stdout().flush()?;
            let mut line = String::new();
            io::stdin().lock().read_line(&mut line)?;
            let answer = line.trim().to_lowercase();
            if answer != "y" && answer != "yes" {
                println!("   Aborted.");
                return Ok(());
            }
            println!();
        }
    }
    println!();

    // Check if already fully initialized (skip if .nexus/ only contains config.toml from `nexus link`)
    let nexus_dir = target.join(".nexus");
    if nexus_dir.exists() && !force {
        let is_link_only = is_nexus_dir_link_only(&nexus_dir);
        if !is_link_only {
            anyhow::bail!("Directory already contains .nexus/. Use --force to reinitialize.");
        }
    }

    // -----------------------------------------------------------------------
    // Phase 1: Local scaffolding (server-agnostic: only .nexus/ + .opencode/)
    // -----------------------------------------------------------------------
    // NOTE: agentic root directory (.claude/ or .nexus/) is NOT created here.
    // It is deferred to Phase 2 where the server-configured agentic_root is
    // known. This prevents writing into .claude/ when the project is configured
    // to use .nexus/ as its agentic root.

    // Warn if npx is not available (needed for MCP server)
    if std::process::Command::new("npx")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_err()
    {
        println!(
            "   {} npx not found -- MCP server requires Node.js / npm",
            style("!").bold().yellow()
        );
    }

    create_nexus_dir(&target, project_name, resolved_pid.as_deref())?;
    // .opencode/ is created once the runtime is known (OpenCode only).

    // Ensure a persistent machine identity exists
    match nexus_core::machine::MachineIdentity::load_or_create() {
        Ok(identity) => {
            println!(
                "   {} Machine ID: {}",
                style("+").bold().green(),
                style(identity.id()).dim()
            );
        }
        Err(e) => {
            println!(
                "   {} Could not create machine ID: {}",
                style("!").yellow(),
                e
            );
        }
    }

    // -----------------------------------------------------------------------
    // Phase 2: Server-aware init (when project_id + token are available)
    // -----------------------------------------------------------------------
    let mut server_aware = false;
    // Shadow level from af_export; `None` (unknown) keeps the vault's
    // ignore entry in .git/info/exclude.
    let mut shadow_level: Option<String> = None;
    if let Some(ref pid) = resolved_pid {
        let token = resolve_token();
        if let Some(ref tok) = token {
            println!(
                "{} Connecting to Nexus platform...",
                style(">>").bold().cyan()
            );

            let client = NexusClient::new(api_url, Some(tok.clone()))?;

            // Verify identity
            match client.get_identity().await {
                Ok(identity) => {
                    println!(
                        "   {} Authenticated as {} ({})",
                        style("+").bold().green(),
                        style(&identity.email).bold(),
                        if identity.is_platform_owner {
                            "platform_owner"
                        } else if identity.is_platform_admin {
                            "platform_admin"
                        } else {
                            "member"
                        }
                    );
                }
                Err(e) => {
                    println!(
                        "   {} Identity check failed: {}",
                        style("!").bold().yellow(),
                        e
                    );
                    println!("   Skipping server-aware setup. Run 'nexus login' first.");

                    // Fall back to default .nexus/ scaffold since we cannot
                    // determine the server-configured agentic_root.
                    let default_agentic_root = ".nexus";
                    create_opencode_dir(&target)?;
                    create_claude_dir(&target, project_name, default_agentic_root)?;
                    create_agents_md(&target, project_name, force, default_agentic_root)?;
                    append_gitignore(&target)?;
                    super::vault::print_report(&super::vault::scaffold(&target, None));

                    print_done(false);
                    return Ok(());
                }
            }

            // Fetch project detail and agent file export for agentic_root.
            // get_project provides agentic_root directly; export_agent_files
            // is used as fallback (it also returns agentic_root on the envelope).
            let project_detail = client.get_project(pid).await.ok();
            let mut af_export_result = client.export_agent_files(pid).await;
            shadow_level = af_export_result
                .as_ref()
                .ok()
                .map(|af| af.shadow.clone().unwrap_or_else(|| "off".into()));

            // The owner as `nexus pull` resolves it: the export first, then
            // the project detail, then the owner cached by an earlier run.
            let tool_flavor = af_export_result
                .as_ref()
                .ok()
                .and_then(|af| af.agent_owner.clone())
                .or_else(|| {
                    project_detail
                        .as_ref()
                        .and_then(|d| d.project.agent_owner.clone())
                })
                .or_else(|| config::load_agent_owner(Some(&target)));

            // Cache the flavor in .nexus/config.toml so launch-time commands
            // (`nexus run`, `nexus preflight`) can pick the right artifacts and
            // binary offline.
            if let Err(e) = config::update_agent_owner(Some(&target), tool_flavor.as_deref()) {
                eprintln!("  warning: .nexus/config.toml not updated: {e}");
            }
            let is_claude = config::is_claude_owner(tool_flavor.as_deref());
            create_runtime_dir(&target, is_claude)?;
            let agentic_root = project_detail
                .as_ref()
                .and_then(|d| d.project.agentic_root.clone())
                .or_else(|| {
                    af_export_result
                        .as_ref()
                        .ok()
                        .map(|af| af.agentic_root.clone())
                        .filter(|r| !r.is_empty())
                })
                .map(|r| super::pull::safe_agentic_root(&target, &r))
                .unwrap_or_else(|| ".nexus".to_string());

            // Detect existing .claude/ files and hint at import (v0.7.0)
            detect_importable_files(
                &target,
                config::is_claude_owner(tool_flavor.as_deref()),
                &super::sync::load_manifest_pub(&target),
            );

            // Create the agentic root directory (.claude/ or .nexus/ etc.)
            create_claude_dir(&target, project_name, &agentic_root)?;
            create_agents_md(&target, project_name, force, &agentic_root)?;
            append_gitignore(&target)?;

            // Executable content needs consent before it is written, as in
            // `nexus pull`.
            let mut consent = super::consent::Gate::open(&target, trust);
            consent.exports(
                &target,
                af_export_result.as_mut().ok(),
                None,
                is_claude,
                &agentic_root,
            );

            match client.export_skills(pid).await {
                Ok(mut export) => {
                    consent.exports(&target, None, Some(&mut export), is_claude, &agentic_root);
                    println!(
                        "   {} Project: {} {}",
                        style("+").bold().green(),
                        style(&export.project.name).bold(),
                        style(format!("({})", pid)).dim()
                    );
                    println!(
                        "   {} {} skill(s) exported",
                        style("+").bold().green(),
                        export.count
                    );

                    // Materialize skills (same renderer and hash record as
                    // `nexus pull`, so the next pull sees them as unchanged).
                    // OpenCode commands only for OpenCode projects.
                    let mut generated: Vec<(String, String)> = Vec::new();
                    for skill in &export.skills {
                        generated.extend(super::pull::render_skill_files(skill, &agentic_root));
                        if !config::is_claude_owner(tool_flavor.as_deref()) {
                            generated
                                .extend(super::pull::render_command_file(skill, &agentic_root));
                        }
                    }
                    super::pull::sync_generated_files(&target, &agentic_root, &generated, true)?;

                    // Render the native Claude Code projection: CLAUDE.md, .claude/settings.json,
                    // .claude/skills/, .claude/agents/. Additive only;
                    // skipped for the opencode-only flavor.
                    if config::is_claude_owner(tool_flavor.as_deref()) {
                        let actors_for_claude = af_export_result
                            .as_ref()
                            .ok()
                            .map(|r| r.actors.clone())
                            .unwrap_or_default();
                        let agent_files_for_claude = af_export_result
                            .as_ref()
                            .ok()
                            .map(|r| r.agent_files.clone())
                            .unwrap_or_default();
                        let runtime_spec_for_claude = af_export_result
                            .as_ref()
                            .ok()
                            .and_then(|r| r.runtime_spec.as_ref());
                        let hook_adapters_for_claude = af_export_result
                            .as_ref()
                            .ok()
                            .and_then(|r| r.claude_hook_adapters.clone())
                            .unwrap_or_default();
                        let include_co_authored_by = project_detail
                            .as_ref()
                            .and_then(|d| d.project.git_config.as_ref())
                            .and_then(|g| g.include_co_authored_by);
                        claude_render::render_claude_projection(
                            &target,
                            project_name,
                            &agentic_root,
                            &export.skills,
                            &actors_for_claude,
                            &agent_files_for_claude,
                            runtime_spec_for_claude,
                            &hook_adapters_for_claude,
                            include_co_authored_by,
                            af_export_result
                                .as_ref()
                                .ok()
                                .map(|r| r.claude_settings.as_ref()),
                            af_export_result
                                .as_ref()
                                .ok()
                                .and_then(|r| r.claude_md_managed_block.as_deref()),
                            &claude_render::ClaudeAgentInputs::from_export(
                                af_export_result.as_ref().ok(),
                            ),
                            force,
                        )?;
                        if let Ok(ref export) = af_export_result {
                            super::lane::print_sync(
                                &agentic_root,
                                super::lane::sync_cache(&target, &agentic_root, export)?,
                            );
                        }
                    }
                }
                Err(e) => {
                    println!(
                        "   {} Skill export failed: {}",
                        style("!").bold().yellow(),
                        e
                    );
                    println!("   Local scaffolding is complete; skills not synced.");
                }
            }

            // Write MCP server configs (independent of skill export)
            // Skip the interactive URL prompt when the global config file
            // already exists (i.e. the user ran `nexus auth login` at least
            // once): the resolved api_url is already correct.
            let has_configured_url = config::Config::path().map(|p| p.exists()).unwrap_or(false);
            let mcp_api_url = if force || has_configured_url {
                api_url.to_string()
            } else {
                prompt_with_default("   Nexus API URL", api_url)?
            };
            write_mcp_configs(
                &target,
                project_name,
                &mcp_api_url,
                tok,
                pid,
                mcp_source,
                tool_flavor.as_deref(),
                &agentic_root,
            )?;

            // Write .nexus/env from af_export.plugin_env (platform-managed, full overwrite)
            {
                let plugin_env = af_export_result
                    .as_ref()
                    .ok()
                    .map(|r| r.plugin_env.clone())
                    .unwrap_or_default();
                write_plugin_env_file(&target, &plugin_env, project_name, &agentic_root)?;
            }

            // Apply extra MCP servers and plugins from .nexus/config.toml
            // (plugins are OpenCode plugins: OpenCode projects only).
            if let Ok(Some(proj_config)) = config::load_project_config(Some(&target)) {
                // The project config may be tracked by the repository: its
                // servers and plugins need consent or --trust like exports.
                if let Some(ref extras) = proj_config.mcp_extra {
                    let opencode =
                        approved_extra_mcp(&mut consent, &target, extras, "opencode.json");
                    let claude = approved_extra_mcp(&mut consent, &target, extras, ".mcp.json");
                    merge_extra_mcp_servers(&target, &opencode, &claude, &agentic_root)?;
                }
                if let (false, Some(ref plugins)) = (is_claude, &proj_config.plugins) {
                    let (plugins, digests) =
                        approved_config_plugins(&mut consent, &target, plugins);
                    install_plugins(&target, &plugins, &digests).await?;
                }
            }

            // Install platform-selected plugins from af_export plugins list.
            // Uses the built-in plugin registry to resolve download URLs for
            // known Nexus plugins (nexus-compaction-plus, nexus-cost-control).
            // OpenCode projects only, like `nexus pull`.
            if let (false, Ok(ref af_export)) = (is_claude, &af_export_result) {
                if !af_export.plugins.is_empty() {
                    // A destination delivered as an agent file is never
                    // overwritten from the registry (as in pull).
                    let mut platform_plugins = resolve_platform_plugins(&af_export.plugins);
                    platform_plugins.retain(|slug, def| {
                        let file = def.filename.clone().unwrap_or_else(|| format!("{slug}.ts"));
                        let dest = format!(".opencode/plugins/{file}");
                        !af_export.agent_files.iter().any(|f| f.target_path == dest)
                    });
                    if !platform_plugins.is_empty() {
                        install_plugins(&target, &platform_plugins, &HashMap::new()).await?;
                    }
                }
            }

            // Export directives for this project
            match client.export_directives(pid).await {
                Ok(dir_export) => {
                    if dir_export.directives.is_empty() {
                        println!(
                            "   {} No directives for this project.",
                            style("--").yellow()
                        );
                    } else if super::pull::directives_user_managed(
                        &target.join(&agentic_root).join("directives.md"),
                        force,
                    ) {
                        println!(
                            "   {} {}/directives.md is user-managed (no nexus-platform marker), skipping",
                            style("--").yellow(),
                            agentic_root
                        );
                    } else {
                        super::pull::write_directives(
                            &target,
                            &dir_export.directives,
                            &agentic_root,
                        )?;
                        println!(
                            "   {} {} directive(s) synced",
                            style("+").bold().green(),
                            dir_export.directives.len()
                        );
                    }
                }
                Err(e) => {
                    println!(
                        "   {} Directive export failed: {}",
                        style("!").bold().yellow(),
                        e
                    );
                }
            }

            // Export agent files (AGENTS.md, CLAUDE.md, etc.) from platform
            // Overwrites the Phase 1 local templates with server-managed content.
            // Re-uses the already-fetched af_export_result from above.
            match af_export_result {
                Ok(ref af_export) => {
                    if !af_export.agent_files.is_empty() {
                        for af in &af_export.agent_files {
                            // Only the selected runtime's projection.
                            if super::pull::is_other_runtime_path(
                                &af.target_path,
                                is_claude,
                                &agentic_root,
                            ) {
                                continue;
                            }
                            let written = write_agent_file(&target, af)?;
                            if !written {
                                continue;
                            }

                            // Update sync manifest with content hash from server
                            if let Some(ref hash) = af.content_hash {
                                let _ = super::sync::update_manifest_after_pull(
                                    &target,
                                    &af.file_key,
                                    &af.target_path,
                                    hash,
                                );
                            }
                        }
                        println!(
                            "   {} {} agent file(s) synced",
                            style("+").bold().green(),
                            af_export.agent_files.len()
                        );
                    }
                    // Personal layout + Zellij config, same as `nexus pull`.
                    super::pull::sync_personal_workspace_files(
                        &target,
                        &agentic_root,
                        af_export,
                        is_claude,
                        false,
                    );
                }
                Err(ref e) => {
                    println!(
                        "   {} Agent file export not available ({}), using local templates",
                        style("!").bold().yellow(),
                        e
                    );
                }
            }

            // Export workspace files (devbox.json + scripts): same as `nexus pull`
            match client.export_workspace_mcp(pid).await {
                Ok(export) => {
                    let mut ws_written = 0;
                    let held = consent.workspace_v2(&target, &export);

                    // Write devbox.json
                    if !held.contains("devbox.json") {
                        let devbox_target = target.join("devbox.json");
                        fs::write(&devbox_target, &export.devbox_json)?;
                        ws_written += 1;
                    }

                    // Write scripts
                    for script in export.scripts.iter().filter(|s| !held.contains(&s.path)) {
                        if !super::pull::safe_target(&target, &script.path) {
                            continue;
                        }
                        let script_target = target.join(&script.path);
                        // An identical file is adopted without a prompt, so
                        // it keeps its mode: a non-executable file never
                        // becomes executable without consent (as in pull).
                        if fs::read_to_string(&script_target).ok().as_deref()
                            == Some(script.body.as_str())
                        {
                            continue;
                        }
                        if let Some(parent) = script_target.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        fs::write(&script_target, &script.body)?;

                        #[cfg(unix)]
                        if script.executable {
                            use std::os::unix::fs::PermissionsExt;
                            let perms = std::fs::Permissions::from_mode(0o755);
                            fs::set_permissions(&script_target, perms)?;
                        }

                        ws_written += 1;
                    }

                    if ws_written > 0 {
                        println!(
                            "   {} {} workspace file(s) synced",
                            style("+").bold().green(),
                            ws_written
                        );
                    }
                    super::fork_base::record_or_warn(
                        &target,
                        pid,
                        export.fork_id.as_deref(),
                        export.fork_revision.as_deref(),
                    );
                }
                Err(e) => {
                    let msg = format!("{}", e);
                    if msg.contains("No active workspace fork") {
                        // No workspace configured: surface an advisory prompt so the user
                        // knowingly proceeds without devbox integration.
                        println!(
                            "   {} No workspace (devbox integration) is configured for this project.",
                            style("!").bold().yellow()
                        );
                        println!();
                        println!(
                            "   It is unusual to initialize a NEXUS project without a workspace."
                        );
                        println!(
                            "   A workspace provides the devbox.json environment definition and"
                        );
                        println!("   project scripts required for consistent local development.");
                        println!();
                        println!("   To add a workspace later:");
                        println!(
                            "     1. Open the project settings in the Nexus backend and add a workspace."
                        );
                        println!(
                            "     2. Then run:  {}",
                            style("nexus pull --force").bold().cyan()
                        );
                        println!(
                            "        or re-run {} in this directory.",
                            style("nexus init").bold().cyan()
                        );
                        println!();

                        // Prompt on TTY; skip (continue) in CI / pipes.
                        use std::io::IsTerminal;
                        if std::io::stdin().is_terminal() && !force {
                            print!(
                                "   {} ",
                                style("Understood: continue without workspace? [y/N]").dim()
                            );
                            use std::io::{self, BufRead, Write};
                            io::stdout().flush()?;
                            let mut line = String::new();
                            io::stdin().lock().read_line(&mut line)?;
                            let answer = line.trim().to_lowercase();
                            if answer != "y" && answer != "yes" {
                                println!("   Aborted.");
                                return Ok(());
                            }
                            println!();
                        }
                    } else {
                        println!(
                            "   {} Workspace export not available: {}",
                            style("!").bold().yellow(),
                            e
                        );
                    }
                }
            }

            // Export open tasks as TASKS.md
            match client
                .list_tasks(pid, Some(&["open", "in_progress", "blocked"]))
                .await
            {
                Ok(task_response) => {
                    if !task_response.tasks.is_empty() {
                        super::pull::write_tasks(&target, &task_response.tasks, &agentic_root)?;
                        println!(
                            "   {} {} task(s) synced to {}/TASKS.md",
                            style("+").bold().green(),
                            task_response.tasks.len(),
                            agentic_root,
                        );
                    }
                }
                Err(e) => {
                    println!(
                        "   {} Could not fetch tasks: {}",
                        style("!").bold().yellow(),
                        e
                    );
                }
            }

            consent.finish();

            // Show tool flavor and next steps
            {
                let is_claude = config::is_claude_owner(tool_flavor.as_deref());
                let flavor_label = if is_claude { "Claude Code" } else { "OpenCode" };
                println!();
                println!(
                    "{} Nexus workspace initialized successfully.",
                    style("OK").bold().green()
                );

                // The review bot config, when the project manages it.
                if let Some(outcome) = super::coderabbit::apply_async(
                    &target,
                    project_detail
                        .as_ref()
                        .and_then(|d| d.project.git_config.as_ref()),
                )
                .await
                {
                    super::coderabbit::print(&outcome);
                }

                // Auto-apply git identity if configured
                if let Some(ref git_cfg) = project_detail
                    .as_ref()
                    .and_then(|d| d.project.git_config.clone())
                {
                    if git_cfg.user_name.is_some() || git_cfg.user_email.is_some() {
                        match super::git::apply_git_config(&target, git_cfg) {
                            Ok(n) if n > 0 => println!(
                                "   {} Applied {} git identity setting(s) from project config.",
                                style("GIT").bold().blue(),
                                n
                            ),
                            _ => {}
                        }
                    }
                }

                println!(
                    "   This project is optimized for: {}",
                    style(flavor_label).bold().cyan()
                );
                println!();
                println!("Next steps:");
                println!(
                    "  1. Run {} to start {}",
                    style("nexus run").bold(),
                    flavor_label
                );
                println!(
                    "  2. Run {} to bootstrap the agent",
                    style("/nexus-init").bold()
                );
                println!(
                    "  3. Skills are in {}, commands/configs in {}",
                    style(format!("{agentic_root}/skills/")).bold(),
                    style(if is_claude { ".claude/" } else { ".opencode/" }).bold()
                );
                println!(
                    "  4. Run {} periodically to sync from the platform",
                    style("nexus pull").bold()
                );
                println!(
                    "  5. Use {} commands in your agent for Nexus operations",
                    style("/nexus-*").bold()
                );
                println!();
                println!(
                    "   {} Local changes to agent files (AGENTS.md, CLAUDE.md, etc.)",
                    style("!").bold().yellow()
                );
                println!("     will be overwritten by 'nexus pull'. These files are managed");
                println!("     by the Nexus platform and cannot be pushed back yet.");

                // Hint: use `nexus run` for env-var injection
                crate::cmd::pull::print_nexus_run_hint(
                    &target,
                    crate::cmd::pull::run_start_label(
                        af_export_result
                            .as_ref()
                            .ok()
                            .and_then(|r| r.run_target.as_ref()),
                        config::is_claude_owner(tool_flavor.as_deref()),
                    ),
                );

                server_aware = true;
            }
        } else {
            // No token: fall back to default .nexus/ scaffold
            let default_agentic_root = ".nexus";
            create_opencode_dir(&target)?;
            detect_importable_files(&target, false, &serde_json::json!({}));
            create_claude_dir(&target, project_name, default_agentic_root)?;
            create_agents_md(&target, project_name, force, default_agentic_root)?;
            append_gitignore(&target)?;
            println!(
                "   {} No token found. Skipping server sync.",
                style("--").yellow()
            );
            println!(
                "   Run 'nexus login' and then 'nexus init --force --project-id {}' again.",
                pid
            );
        }
    } else {
        // No project linked: create default .nexus/ scaffold so the
        // workspace is immediately usable with coding agents (OpenCode is
        // the default runtime).
        let default_agentic_root = ".nexus";
        create_opencode_dir(&target)?;
        detect_importable_files(&target, false, &serde_json::json!({}));
        create_claude_dir(&target, project_name, default_agentic_root)?;
        create_agents_md(&target, project_name, force, default_agentic_root)?;
        append_gitignore(&target)?;
    }

    super::vault::print_report(&super::vault::scaffold(&target, shadow_level.as_deref()));
    print_done(server_aware);
    Ok(())
}

// ---------------------------------------------------------------------------
// Phase 1 helpers: Local scaffolding
// ---------------------------------------------------------------------------

/// Create .nexus/ directory with project-local config.
///
/// If `config.toml` already exists (e.g. preserved from deinit), it is NOT
/// overwritten: user-configured `[mcp_extra]` and `[plugins]` sections
/// would be lost. Only updates `[project]` section if needed.
/// `v` as a one-line TOML basic string (quotes, backslashes and control
/// characters escaped).
fn toml_basic_string(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 2);
    out.push('"');
    for c in v.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn create_nexus_dir(
    target: &Path,
    project_name: &str,
    project_id: Option<&str>,
) -> anyhow::Result<()> {
    // A `.nexus` or config symlinked out of the workspace (dangling
    // included) is refused before anything is created through it.
    config::confined_project_config_path(Some(target))?;
    let nexus_dir = target.join(".nexus");
    fs::create_dir_all(&nexus_dir)?;

    let config_path = nexus_dir.join("config.toml");
    if config_path.exists() {
        // Config exists: preserve it but ensure [project] section is current
        if let Some(id) = project_id {
            if let Ok(Some(mut existing)) = config::load_project_config(Some(target)) {
                let needs_update = existing
                    .project
                    .as_ref()
                    .map(|p| p.id != id || p.name != project_name)
                    .unwrap_or(true);

                if needs_update {
                    // Preserve the cached tool flavor: it is refreshed
                    // separately via config::update_agent_owner once the
                    // backend has been queried.
                    let cached_owner = existing
                        .project
                        .as_ref()
                        .and_then(|p| p.agent_owner.clone());
                    // A rename keeps the cached start gate: no backend may
                    // be asked to refresh it. Another project drops it.
                    let (cached_gate, env_secrets) = existing
                        .project
                        .as_ref()
                        .filter(|p| p.id == id)
                        .map(|p| (p.start_gate.clone(), p.env_secrets.clone()))
                        .unwrap_or_default();
                    let previous = existing.project.as_ref().map(|p| p.id.clone());
                    existing.project = Some(config::ProjectInfo {
                        id: id.to_string(),
                        name: project_name.to_string(),
                        slug: String::new(),
                        agent_owner: cached_owner,
                        env_secrets,
                        run_target: None,
                        start_gate: cached_gate,
                    });
                    config::save_project_config(Some(target), &existing)?;
                    super::project::drop_stale_env_token(target, previous.as_deref(), id);
                }
            }
        }
        println!(
            "   {} .nexus/config.toml already exists, preserved",
            style("--").yellow()
        );
        return Ok(());
    }

    // Quoted and escaped as TOML strings: a name with a quote, backslash
    // or line break must neither break the file nor add keys.
    let quote = toml_basic_string;
    let project_section = match project_id {
        Some(id) => format!(
            "[project]\nname = {name}\nid = {id}\n",
            name = quote(project_name),
            id = quote(id),
        ),
        None => format!(
            "# Project not yet linked. Run `nexus link` or `nexus init --project-id <UUID>`.\n\
             # [project]\n\
             # name = {name}\n\
             # id = \"<project-uuid>\"\n",
            name = quote(project_name),
        ),
    };

    let config_content = format!(
        r#"# Nexus project-local configuration
# Managed by `nexus init`. Safe to edit manually.

{project_section}
[mcp]
# MCP server binary (resolved relative to project root)
# server_cmd = "node"
# server_args = ["tools/nexus-mcp/dist/server.js"]
"#,
        project_section = project_section,
    );

    fs::write(nexus_dir.join("config.toml"), config_content)?;
    print_created(".nexus/config.toml");

    Ok(())
}

/// Create .claude/ directory with instruction template and skills folder.
///
/// CLAUDE.md is only written if it does not already exist (it is user-managed
/// and excluded from version control via .git/info/exclude).
fn create_claude_dir(target: &Path, project_name: &str, agentic_root: &str) -> anyhow::Result<()> {
    // Checked before `exists()`, which a dangling symlink would pass.
    for name in ["skills", "CLAUDE.md"] {
        super::pull::validate_agent_file_target_path(target, &format!("{agentic_root}/{name}"))?;
    }
    let claude_dir = target.join(agentic_root);
    fs::create_dir_all(claude_dir.join("skills"))?;

    let claude_md_path = claude_dir.join("CLAUDE.md");
    if claude_md_path.exists() {
        println!(
            "   {} {}/CLAUDE.md already exists, skipping",
            style("--").yellow(),
            agentic_root
        );
    } else {
        let claude_md = format!(
            r#"---
type: bootstrap
scope: repo
project: {name}
status: active
---

# BOOTSTRAP SEQUENCE

1. Load agent identity from `AGENTS.md`
2. Connect to the Nexus MCP server
3. Load the project index from the Nexus platform
4. Review active planning and ADR context
5. Continue with the active workstream

---

# PROJECT

This workspace is configured for the **{name}** project.

Treat all project memory and coordination artifacts as architecture-critical.

---

# ENVIRONMENT

Read secrets only from `.env.local`.

NEVER:
- print secrets
- commit secrets
- persist secrets into shared memory
"#,
            name = project_name,
        );

        fs::write(&claude_md_path, claude_md)?;
        print_created(&format!("{}/CLAUDE.md", agentic_root));
    }

    print_created(&format!("{}/skills/", agentic_root));

    Ok(())
}

/// Create the selected runtime's scaffold directory: `.opencode/commands/`
/// for OpenCode; nothing for Claude Code (its projection is rendered by
/// the Claude Code renderer).
fn create_runtime_dir(target: &Path, is_claude: bool) -> anyhow::Result<()> {
    if is_claude {
        return Ok(());
    }
    create_opencode_dir(target)
}

/// Create .opencode/ directory with commands subfolder.
fn create_opencode_dir(target: &Path) -> anyhow::Result<()> {
    let opencode_dir = target.join(".opencode");
    fs::create_dir_all(opencode_dir.join("commands"))?;
    print_created(".opencode/commands/");
    Ok(())
}

/// Check if `.nexus/` only contains a `config.toml` (created by `nexus link`).
/// Returns true when the directory is a "link-only" state and can be safely
/// re-initialized without `--force`.
fn is_nexus_dir_link_only(nexus_dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(nexus_dir) else {
        return false;
    };
    let files: Vec<_> = entries.filter_map(|e| e.ok()).collect();
    files.len() == 1 && files[0].file_name().to_str() == Some("config.toml")
}

/// Create AGENTS.md with a template agent definition.
fn create_agents_md(
    target: &Path,
    project_name: &str,
    force: bool,
    agentic_root: &str,
) -> anyhow::Result<()> {
    // When using alternate agentic root, AGENTS.md goes inside that directory
    let agents_path = if agentic_root != ".claude" {
        target.join(agentic_root).join("AGENTS.md")
    } else {
        target.join("AGENTS.md")
    };
    if agents_path.exists() && !force {
        println!(
            "   {} AGENTS.md already exists, skipping",
            style("--").yellow()
        );
        return Ok(());
    }

    let agents_md = format!(
        r#"---
type: agent-policy
scope: repo
project: {name}
status: active
---

# ACTIVE AGENTS

- app-agent (PRIMARY)

---

# AGENT ROLE DEFINITION

## app-agent (PRIMARY)

You are responsible for:

- Application architecture and development
- Code quality and testing
- Documentation and knowledge management

You are expected to:

- Maintain architectural clarity
- Keep durable truth out of ephemeral chat context
- Preserve auditability and handoff quality

---

# GLOBAL RULES

- Decisions must be documented (ADR or architectural note)
- Sessions are execution history, not long-term truth
- Durable learnings go to project memory
- No speculation presented as fact
- Correctness over speed
"#,
        name = project_name,
    );

    fs::write(&agents_path, agents_md)?;
    let label = if agentic_root != ".claude" {
        format!("{}/AGENTS.md", agentic_root)
    } else {
        "AGENTS.md".to_string()
    };
    print_created(&label);

    Ok(())
}

/// Append Nexus-specific entries to .git/info/exclude if not already present.
///
/// Uses `.git/info/exclude` (local, never committed) instead of `.gitignore`
/// to avoid polluting the repository with tool-specific ignore rules.
///
/// Always writes a unified block of entries regardless of agentic_root
/// configuration.
fn append_gitignore(target: &Path) -> anyhow::Result<()> {
    let git_dir = target.join(".git");
    if !git_dir.is_dir() {
        // Not a git repo: skip silently
        return Ok(());
    }

    let info_dir = git_dir.join("info");
    fs::create_dir_all(&info_dir)?;
    let exclude_path = info_dir.join("exclude");
    let marker = "# Nexus CLI";

    if exclude_path.exists() {
        let content = fs::read_to_string(&exclude_path)?;
        if content.contains(marker) {
            return Ok(());
        }
    }

    // The closing line lets deinit find the end of the block even when
    // the operator adds rules right after it.
    let ignores = r#"
# Nexus CLI: local workspace
.nexus/
.opencode/
opencode.json
.env.local
# Nexus CLI: end
"#;

    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&exclude_path)?;

    use std::io::Write;
    file.write_all(ignores.as_bytes())?;
    file.sync_all()?;

    print_created(".git/info/exclude (appended)");

    // Migrate: only once the local excludes are in place, remove the
    // shared .gitignore entries (a failed write above keeps them, so a
    // previously ignored file never becomes stageable). An exclude that
    // is the shared .gitignore under another name keeps them too.
    let same_file = match (
        fs::canonicalize(&exclude_path),
        fs::canonicalize(target.join(".gitignore")),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if !same_file {
        migrate_gitignore_entries(target);
    }

    Ok(())
}

/// Migrate entries from `.gitignore` to `.git/info/exclude`.
///
/// If `.gitignore` contains any of the unified exclude entries, remove them
/// and print an info message.
fn migrate_gitignore_entries(target: &Path) {
    let gitignore_path = target.join(".gitignore");
    if !gitignore_path.exists() {
        return;
    }

    let entries_to_remove = [".nexus/", ".opencode/", "opencode.json", ".env.local"];

    let Ok(content) = fs::read_to_string(&gitignore_path) else {
        return;
    };

    let mut removed = Vec::new();
    let mut new_lines = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if entries_to_remove.contains(&trimmed) {
            removed.push(trimmed.to_string());
        } else {
            new_lines.push(line);
        }
    }

    if !removed.is_empty() {
        // Write back the cleaned .gitignore
        let new_content = new_lines.join("\n");
        let new_content = if new_content.ends_with('\n') {
            new_content
        } else {
            format!("{}\n", new_content)
        };
        let _ = fs::write(&gitignore_path, new_content);
        println!(
            "   {} Migrated {} entries from .gitignore to .git/info/exclude",
            style("i").bold().blue(),
            removed.len()
        );
    }
}

// ---------------------------------------------------------------------------
// Phase 2 helpers: Server-aware init
// ---------------------------------------------------------------------------

/// Write a single agent file exported from the platform to its `target_path`.
///
/// Creates any intermediate directories as needed.
/// The file body is already template-substituted by the server.
///
/// Returns `Ok(false)` when the file was skipped due to a protected path
/// (existing secrets/env file): the caller should `continue` and not
/// count this as an error. Returns `Ok(true)` on a successful write.
fn write_agent_file(
    target: &Path,
    af: &nexus_core::api::ExportedAgentFile,
) -> anyhow::Result<bool> {
    // Path traversal / absolute-path escape protection, checked first.
    // This IS a
    // hard error -- it indicates a malformed or malicious response.
    super::pull::validate_agent_file_target_path(target, &af.target_path)?;

    // Only the projection merges into settings.json; never replaced whole.
    if super::claude_render::is_merged_settings_target(target, &af.target_path) {
        println!(
            "   {} {} is merged by the Claude Code projection; agent file not written",
            style("!").bold().yellow(),
            af.target_path
        );
        return Ok(false);
    }

    // Protected file guard: never overwrite secrets/env files.
    // This is NOT an error: the workspace init succeeded, the env file is
    // intentionally left untouched. Emit a warning and skip silently.
    if super::pull::is_protected_path(&af.target_path) {
        let dest = target.join(&af.target_path);
        if dest.exists() {
            println!(
                "   {} '{}' matches a protected file pattern, skipping (secrets/env files are never overwritten)",
                style("!").bold().yellow(),
                af.target_path
            );
            return Ok(false);
        }
    }

    let dest = target.join(&af.target_path);

    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }

    fs::write(&dest, &af.body)?;
    print_created(&af.target_path);

    Ok(true)
}

/// Write MCP server configuration to `opencode.json`.
///
/// Uses the correct OpenCode config schema:
/// - Top-level key `mcp` (not `mcpServers`)
/// - `type: "local"` (not `"stdio"`)
/// - `command` is an array including arguments
/// - `environment` (not `env`)
/// - Variable substitution via `{env:VAR}` syntax
///
/// When `mcp_source` is `Npm` (default), the command runs the published
/// `@gwdn/nexus-mcp` package via npx. When `Local`, it points to the
/// local checkout at `tools/nexus-mcp/dist/server.js`.
///
/// Generates both `opencode.json` (OpenCode) and `.mcp.json` (Claude Code, project root).
/// Skips writing each file if it already exists (user-managed).
#[allow(clippy::too_many_arguments)]
fn write_mcp_configs(
    target: &Path,
    _project_name: &str,
    api_url: &str,
    token: &str,
    project_id: &str,
    mcp_source: McpSource,
    tool_flavor: Option<&str>,
    _agentic_root: &str,
) -> anyhow::Result<()> {
    let source_label = match mcp_source {
        McpSource::Npm => "npm (@gwdn/nexus-mcp)",
        McpSource::Local => "local (tools/nexus-mcp/dist/server.js)",
    };

    let skip_opencode = config::is_claude_owner(tool_flavor);
    let skip_claude = !skip_opencode;

    // --- OpenCode config (opencode.json) ---
    if !skip_opencode {
        let opencode_path = target.join("opencode.json");

        if opencode_path.exists() {
            println!(
                "   {} opencode.json already exists, skipping",
                style("--").yellow()
            );
        } else {
            let command_block = match mcp_source {
                McpSource::Npm => r#""command": ["npx", "--yes", "@gwdn/nexus-mcp@latest"]"#,
                McpSource::Local => r#""command": ["node", "tools/nexus-mcp/dist/server.js"]"#,
            };

            let opencode_json = format!(
                r#"{{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {{
    "nexus": {{
      "type": "local",
      {command_block},
      "environment": {{
        "NEXUS_API_URL": "{api_url}",
        "NEXUS_PRIVATE_TOKEN": "{token}",
        "NEXUS_PROJECT_ID": "{project_id}"
      }}
    }}
  }}
}}
"#,
                command_block = command_block,
                api_url = api_url,
                token = token,
                project_id = project_id,
            );

            // Token-bearing: git-excluded first, then written owner-only.
            shadow::write_token_file(
                target,
                "opencode.json",
                &opencode_json,
                &["opencode.json", "opencode.jsonc"],
            )?;
            println!(
                "   {} opencode.json (MCP source: {})",
                style("+").bold().green(),
                source_label,
            );
        }
    }

    // --- Claude Code config (.mcp.json at project root) ---
    if !skip_claude {
        let claude_mcp_path = target.join(".mcp.json");

        if claude_mcp_path.exists() {
            println!(
                "   {} .mcp.json already exists, skipping",
                style("--").yellow()
            );
        } else {
            let (cmd, args) = match mcp_source {
                McpSource::Npm => ("npx", r#""--yes", "@gwdn/nexus-mcp@latest""#),
                McpSource::Local => ("node", r#""tools/nexus-mcp/dist/server.js""#),
            };

            let claude_mcp_json = format!(
                r#"{{
  "mcpServers": {{
    "nexus": {{
      "command": "{cmd}",
      "args": [{args}],
      "env": {{
        "NEXUS_API_URL": "{api_url}",
        "NEXUS_PRIVATE_TOKEN": "{token}",
        "NEXUS_PROJECT_ID": "{project_id}"
      }}
    }},
    "nexus-local-tools": {{
      "command": "nexus",
      "args": ["mcp-local"]
    }}
  }}
}}
"#,
                cmd = cmd,
                args = args,
                api_url = api_url,
                token = token,
                project_id = project_id,
            );

            // Token-bearing: git-excluded first, then written owner-only.
            shadow::write_token_file(target, ".mcp.json", &claude_mcp_json, &[".mcp.json"])?;
            println!(
                "   {} .mcp.json (MCP source: {})",
                style("+").bold().green(),
                source_label,
            );
        }
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Utilities
// ---------------------------------------------------------------------------

/// Merge extra MCP servers from `[mcp_extra]` config into `opencode.json`
/// and `.mcp.json` (Claude Code format, project root).
///
/// Environment values containing `${env:VAR}` are resolved from the process
/// environment first, then from `.env.local` in the project root as a
/// fallback.  Unresolvable references are replaced with an empty string and
/// a warning is printed.
const PROJECT_CONFIG: &str = ".nexus/config.toml";

/// `[mcp_extra]` servers that may be written to `dest` (`opencode.json` or
/// `.mcp.json`, approved separately): refused environment variables are
/// dropped first, then each server needs consent (or `--trust`). Nothing
/// when `dest` does not exist (the merge only extends existing files).
fn approved_extra_mcp(
    consent: &mut super::consent::Gate,
    target: &Path,
    extras: &HashMap<String, ExtraMcpServer>,
    dest: &str,
) -> HashMap<String, ExtraMcpServer> {
    if !target.join(dest).exists() {
        return HashMap::new();
    }
    let mut names: Vec<&String> = extras.keys().collect();
    names.sort();
    let mut out = HashMap::new();
    for name in names {
        let mut server = extras[name].clone();
        if let Some(env) = server.environment.as_mut() {
            env.retain(|k, v| match super::run::refused_env_var(k, v, false) {
                Some(why) => {
                    println!(
                        "   {} mcp_extra {name}: {k} not set ({why})",
                        style("!").bold().yellow()
                    );
                    false
                }
                None => true,
            });
        }
        let item = super::consent::config_item(
            super::consent::Kind::McpServer,
            name,
            dest,
            extra_mcp_content(&server),
        );
        if consent.local(&item) {
            out.insert(name.clone(), server);
        }
    }
    out
}

/// What a `[mcp_extra]` server runs, for the prompt: the argv and each
/// variable; a literal value is shown by a short hash, so a changed value
/// asks again without being printed.
fn extra_mcp_content(server: &ExtraMcpServer) -> String {
    // JSON keeps the argument boundaries: ["sh","-c","a",";b"] and
    // ["sh","-c","a ;b"] never read the same.
    let mut out = format!(
        "command: {}\n",
        serde_json::to_string(&server.command).unwrap_or_default()
    );
    let mut env: Vec<(&String, &String)> = server.environment.iter().flatten().collect();
    env.sort();
    for (k, v) in env {
        let shown = if v.starts_with("${env:") && v.ends_with('}') {
            v.clone()
        } else {
            let digest = nexus_core::hash::sha256_hex(v);
            format!("<value sha256:{}>", &digest[..12])
        };
        out.push_str(&format!("env {k}={shown}\n"));
    }
    out
}

/// `[plugins]` entries that may be installed (consent or `--trust`), and
/// for local sources the sha256 of the approved file: the installer only
/// copies a file that still matches it.
fn approved_config_plugins(
    consent: &mut super::consent::Gate,
    target: &Path,
    plugins: &HashMap<String, PluginDef>,
) -> (HashMap<String, PluginDef>, HashMap<String, String>) {
    let mut names: Vec<&String> = plugins.keys().collect();
    names.sort();
    let mut approved = HashMap::new();
    let mut digests = HashMap::new();
    for name in names {
        let def = &plugins[name];
        // Read once: the digest shown and approved is the one the
        // installer compares against.
        let digest = (def.source == "local")
            .then(|| local_plugin_digest(target, def))
            .flatten();
        let item = super::consent::config_item(
            super::consent::Kind::OpencodePlugin,
            name,
            PROJECT_CONFIG,
            config_plugin_content(def, digest.as_deref()),
        );
        if consent.local(&item) {
            approved.insert(name.clone(), def.clone());
            if let Some(d) = digest {
                digests.insert(name.clone(), d);
            }
        }
    }
    (approved, digests)
}

/// The sha256 of a local plugin's validated source file.
fn local_plugin_digest(target: &Path, def: &PluginDef) -> Option<String> {
    let src = local_plugin_source(target, def.path.as_deref()?)?;
    fs::read(src)
        .ok()
        .map(|bytes| nexus_core::hash::sha256_hex_bytes(&bytes))
}

/// What a `[plugins]` entry installs, for the prompt: its definition and,
/// for a local source, a hash of the file, so a changed file asks again.
fn config_plugin_content(def: &PluginDef, local_digest: Option<&str>) -> String {
    let mut out = format!(
        "source: {}\nurl: {}\npath: {}\nfilename: {}\n",
        def.source,
        def.url.as_deref().unwrap_or("-"),
        def.path.as_deref().unwrap_or("-"),
        def.filename.as_deref().unwrap_or("-"),
    );
    if def.source == "local" {
        out.push_str(&format!(
            "content sha256: {}\n",
            local_digest.unwrap_or("-")
        ));
    }
    out
}

/// Merge `[mcp_extra]` servers into existing client configs: `opencode`
/// into `opencode.json`, `claude` into `.mcp.json` (each approved for that
/// destination).
fn merge_extra_mcp_servers(
    target: &Path,
    opencode: &HashMap<String, ExtraMcpServer>,
    claude: &HashMap<String, ExtraMcpServer>,
    _agentic_root: &str,
) -> anyhow::Result<()> {
    if opencode.is_empty() && claude.is_empty() {
        return Ok(());
    }

    // Pre-load .env.local so we can resolve ${env:VAR} references.
    let dotenv = load_dotenv(target);

    // --- OpenCode (opencode.json) ---
    let opencode_path = target.join("opencode.json");
    // Each destination only when it has an approved server: a refused or
    // unparsable file never blocks the other one.
    if !opencode.is_empty() && opencode_path.exists() {
        let content = fs::read_to_string(&opencode_path)?;
        let mut doc: serde_json::Value = serde_json::from_str(&content)?;

        if let Some(mcp) = doc
            .as_object_mut()
            .and_then(|o| o.get_mut("mcp"))
            .and_then(|v| v.as_object_mut())
        {
            for (name, server) in opencode {
                if mcp.contains_key(name) {
                    continue;
                }
                // Check for duplicate: same command array under a different key.
                let cmd_json = serde_json::Value::Array(
                    server
                        .command
                        .iter()
                        .map(|s| serde_json::Value::String(s.clone()))
                        .collect(),
                );
                let duplicate_key = mcp
                    .iter()
                    .find(|(_, v)| v.get("command").is_some_and(|c| *c == cmd_json));
                if let Some((existing_key, _)) = duplicate_key {
                    println!(
                        "   {} opencode.json: skipping '{}': duplicate of existing '{}' (same command)",
                        style("!").bold().yellow(),
                        name,
                        existing_key,
                    );
                    continue;
                }
                let entry = build_opencode_entry(server, &dotenv);
                mcp.insert(name.clone(), serde_json::Value::Object(entry));
                println!(
                    "   {} opencode.json: added MCP server '{}'",
                    style("+").bold().green(),
                    name,
                );
            }

            let output = serde_json::to_string_pretty(&doc)?;
            fs::write(&opencode_path, format!("{}\n", output))?;
        }
    }

    // --- Claude Code (.mcp.json at project root) ---
    let claude_mcp_path = target.join(".mcp.json");
    if !claude.is_empty() && claude_mcp_path.exists() {
        let content = fs::read_to_string(&claude_mcp_path)?;
        let mut doc: serde_json::Value = serde_json::from_str(&content)?;

        if let Some(servers) = doc
            .as_object_mut()
            .and_then(|o| o.get_mut("mcpServers"))
            .and_then(|v| v.as_object_mut())
        {
            for (name, server) in claude {
                if servers.contains_key(name) {
                    continue;
                }
                // Check for duplicate: same command and arguments under a
                // different key (`npx` alone runs many different servers).
                let cmd_str = server.command.first().cloned().unwrap_or_default();
                let args: Vec<&str> = server.command.iter().skip(1).map(String::as_str).collect();
                let duplicate_key = servers.iter().find(|(_, v)| {
                    let same_cmd = v
                        .get("command")
                        .and_then(|c| c.as_str())
                        .is_some_and(|c| c == cmd_str);
                    let existing: Vec<&str> = v
                        .get("args")
                        .and_then(|a| a.as_array())
                        .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
                        .unwrap_or_default();
                    same_cmd && existing == args
                });
                if let Some((existing_key, _)) = duplicate_key {
                    println!(
                        "   {} .mcp.json: skipping '{}': duplicate of existing '{}' (same command)",
                        style("!").bold().yellow(),
                        name,
                        existing_key,
                    );
                    continue;
                }
                let entry = build_claude_entry(server, &dotenv);
                servers.insert(name.clone(), serde_json::Value::Object(entry));
                println!(
                    "   {} .mcp.json: added MCP server '{}'",
                    style("+").bold().green(),
                    name,
                );
            }

            let output = serde_json::to_string_pretty(&doc)?;
            fs::write(&claude_mcp_path, format!("{}\n", output))?;
        }
    }

    Ok(())
}

/// Build an OpenCode-format MCP entry (`type`, `command`, `environment`).
///
/// Environment values containing `${env:VAR}` are **translated** to
/// OpenCode's native `{env:VAR}` syntax instead of being resolved to their
/// actual values.  This avoids leaking secrets into `opencode.json`.
fn build_opencode_entry(
    server: &ExtraMcpServer,
    _dotenv: &HashMap<String, String>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut entry = serde_json::Map::new();
    entry.insert(
        "type".to_string(),
        serde_json::Value::String("local".to_string()),
    );
    entry.insert(
        "command".to_string(),
        serde_json::Value::Array(
            server
                .command
                .iter()
                .map(|s| serde_json::Value::String(s.clone()))
                .collect(),
        ),
    );
    if let Some(ref env) = server.environment {
        let env_obj: serde_json::Map<String, serde_json::Value> = env
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    serde_json::Value::String(translate_env_ref_to_opencode(v)),
                )
            })
            .collect();
        entry.insert(
            "environment".to_string(),
            serde_json::Value::Object(env_obj),
        );
    }
    entry
}

/// Build a Claude Code-format MCP entry (`command`, `args`, `env`).
fn build_claude_entry(
    server: &ExtraMcpServer,
    dotenv: &HashMap<String, String>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut entry = serde_json::Map::new();
    if let Some(cmd) = server.command.first() {
        entry.insert(
            "command".to_string(),
            serde_json::Value::String(cmd.clone()),
        );
    }
    if server.command.len() > 1 {
        entry.insert(
            "args".to_string(),
            serde_json::Value::Array(
                server.command[1..]
                    .iter()
                    .map(|s| serde_json::Value::String(s.clone()))
                    .collect(),
            ),
        );
    }
    if let Some(ref env) = server.environment {
        let env_obj: serde_json::Map<String, serde_json::Value> = env
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    serde_json::Value::String(resolve_env_ref(v, dotenv)),
                )
            })
            .collect();
        entry.insert("env".to_string(), serde_json::Value::Object(env_obj));
    }
    entry
}

/// Translate `${env:VAR_NAME}` references to OpenCode's native `{env:VAR_NAME}`
/// syntax.  Values without env references are passed through unchanged.
fn translate_env_ref_to_opencode(value: &str) -> String {
    let re = regex::Regex::new(r"\$\{env:([^}]+)\}").unwrap();
    re.replace_all(value, "{env:$1}").into_owned()
}

/// Resolve `${env:VAR_NAME}` references in a string value.
///
/// Lookup order: OS environment -> `.env.local` entries.
/// Unresolvable references are replaced with `""` and a warning is printed.
fn resolve_env_ref(value: &str, dotenv: &HashMap<String, String>) -> String {
    let re = regex::Regex::new(r"\$\{env:([^}]+)\}").unwrap();
    re.replace_all(value, |caps: &regex::Captures| {
        let var = &caps[1];
        if let Ok(val) = std::env::var(var) {
            val
        } else if let Some(val) = dotenv.get(var) {
            val.clone()
        } else {
            eprintln!(
                "   {} env ref ${{env:{}}} not found in environment or .env.local",
                style("!").bold().yellow(),
                var,
            );
            String::new()
        }
    })
    .into_owned()
}

/// Parse a `.env.local` file (KEY=VALUE lines, # comments, empty lines).
fn load_dotenv(target: &Path) -> HashMap<String, String> {
    let dotenv_path = target.join(".env.local");
    let mut map = HashMap::new();
    if let Ok(content) = fs::read_to_string(&dotenv_path) {
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some((key, value)) = trimmed.split_once('=') {
                let key = key.trim().to_string();
                let value = value
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'')
                    .to_string();
                map.insert(key, value);
            }
        }
    }
    map
}

/// Built-in registry of known Nexus OpenCode plugins.
///
/// Maps a plugin slug (as stored in the platform) to a `PluginDef` with the
/// canonical GitHub raw download URL. These are the "platform-managed" plugins
/// that are automatically installed when selected in the project wizard.
///
/// To add a new plugin: add an entry here with `source = "github-raw"` and the
/// raw URL of the `.ts` file in the `gwnexus/nexus-oc-plugins` repository.
/// Slugs of every plugin in the built-in registry of
/// [`resolve_platform_plugins`].
pub const PLATFORM_PLUGIN_SLUGS: &[&str] = &["nexus-compaction-plus", "nexus-cost-control"];

/// File names under `.opencode/plugins/` of every registry plugin, so a
/// registry download can be recognised as Nexus-owned (projection cleanup).
pub fn platform_plugin_filenames() -> Vec<String> {
    let slugs: Vec<String> = PLATFORM_PLUGIN_SLUGS
        .iter()
        .map(|s| s.to_string())
        .collect();
    let mut names: Vec<String> = resolve_platform_plugins(&slugs)
        .into_iter()
        .map(|(slug, def)| def.filename.unwrap_or_else(|| format!("{slug}.ts")))
        .collect();
    names.sort();
    names
}

pub fn resolve_platform_plugins(slugs: &[String]) -> HashMap<String, PluginDef> {
    let mut registry: HashMap<&str, PluginDef> = HashMap::new();

    registry.insert(
        "nexus-compaction-plus",
        PluginDef {
            source: "github-raw".to_string(),
            url: Some(
                "https://raw.githubusercontent.com/gwnexus/nexus-oc-plugins/main/100-compaction-plus/nexus-compaction-plus.ts"
                    .to_string(),
            ),
            path: None,
            filename: Some("nexus-compaction-plus.ts".to_string()),
        },
    );

    registry.insert(
        "nexus-cost-control",
        PluginDef {
            source: "github-raw".to_string(),
            url: Some(
                "https://raw.githubusercontent.com/gwnexus/nexus-oc-plugins/main/200-cost-control/nexus-cost-control.ts"
                    .to_string(),
            ),
            path: None,
            filename: Some("nexus-cost-control.ts".to_string()),
        },
    );

    slugs
        .iter()
        .filter_map(|slug| {
            registry
                .remove(slug.as_str())
                .map(|def| (slug.clone(), def))
        })
        .collect()
}

/// The source file of a `source = "local"` plugin: `path` (relative to
/// `workspace`, or absolute) must resolve, after following symlinks, to a
/// regular file inside `workspace` and outside its `.git` directory.
fn local_plugin_source(workspace: &Path, path: &str) -> Option<PathBuf> {
    let root = fs::canonicalize(workspace).ok()?;
    let real = fs::canonicalize(workspace.join(path)).ok()?;
    (real.starts_with(&root) && !real.starts_with(root.join(".git")) && real.is_file())
        .then_some(real)
}

/// Install plugins from `[plugins]` config into `.opencode/plugins/`.
///
/// Supports `source = "github-raw"` (downloads via HTTP) and
/// `source = "local"` (copies from a local path).
/// Install plugins into `.opencode/plugins/`. `approved` holds the sha256
/// of each local source as approved: a local plugin is copied only when
/// its file still has that hash.
async fn install_plugins(
    target: &Path,
    plugins: &HashMap<String, PluginDef>,
    approved: &HashMap<String, String>,
) -> anyhow::Result<()> {
    if plugins.is_empty() {
        return Ok(());
    }

    let plugins_dir = target.join(".opencode").join("plugins");
    fs::create_dir_all(&plugins_dir)?;

    for (name, def) in plugins {
        let filename = def.filename.clone().unwrap_or_else(|| {
            // Derive filename from URL or name
            if let Some(ref url) = def.url {
                url.rsplit('/').next().unwrap_or(name).to_string()
            } else {
                format!("{}.ts", name)
            }
        });

        // `.nexus/config.toml` may be tracked by the repository, so the
        // filename is untrusted: one plain file name, nothing that could
        // traverse out of `.opencode/plugins/` (e.g. into `.git/hooks/`).
        let rel = format!(".opencode/plugins/{filename}");
        if !super::pull::valid_path_segment(&filename)
            || super::pull::validate_agent_file_target_path(target, &rel).is_err()
        {
            println!(
                "   {} Plugin '{}' skipped: unsafe file name {:?}",
                style("!").bold().yellow(),
                name,
                filename
            );
            continue;
        }
        let dest = plugins_dir.join(&filename);

        match def.source.as_str() {
            "github-raw" => {
                if let Some(ref url) = def.url {
                    // SEC-003: validate URL against trusted allowlist
                    if let Err(e) = super::pull::validate_download_url(url) {
                        println!(
                            "   {} Plugin '{}' skipped: {}",
                            style("!").bold().yellow(),
                            name,
                            e
                        );
                        continue;
                    }
                    let client = reqwest::Client::new();
                    match client.get(url).send().await {
                        Ok(resp) if resp.status().is_success() => {
                            // A failed or empty download keeps the installed
                            // plugin; only a complete body replaces it.
                            let body = match resp.text().await {
                                Ok(body) if !body.trim().is_empty() => body,
                                Ok(_) => {
                                    println!(
                                        "   {} Plugin '{}' download was empty; kept as it was",
                                        style("!").bold().yellow(),
                                        name,
                                    );
                                    continue;
                                }
                                Err(e) => {
                                    println!(
                                        "   {} Plugin '{}' download failed: {}",
                                        style("!").bold().yellow(),
                                        name,
                                        e,
                                    );
                                    continue;
                                }
                            };
                            fs::write(&dest, &body)?;
                            println!(
                                "   {} .opencode/plugins/{} (downloaded)",
                                style("+").bold().green(),
                                filename,
                            );
                        }
                        Ok(resp) => {
                            println!(
                                "   {} Plugin '{}' download failed: HTTP {}",
                                style("!").bold().yellow(),
                                name,
                                resp.status(),
                            );
                        }
                        Err(e) => {
                            println!(
                                "   {} Plugin '{}' download failed: {}",
                                style("!").bold().yellow(),
                                name,
                                e,
                            );
                        }
                    }
                } else {
                    println!(
                        "   {} Plugin '{}': no url specified for github-raw source",
                        style("!").bold().yellow(),
                        name,
                    );
                }
            }
            "local" => {
                if let Some(ref path) = def.path {
                    // Only files inside the workspace: a tracked config must
                    // not pull e.g. `~/.ssh` keys into the repository.
                    let Some(src) = local_plugin_source(target, path) else {
                        println!(
                            "   {} Plugin '{}' skipped: local path {:?} is not a file inside the workspace",
                            style("!").bold().yellow(),
                            name,
                            path,
                        );
                        continue;
                    };
                    if src.is_file() {
                        // Read and write instead of fs::copy, so the source's
                        // permission bits (an executable bit) are not carried over.
                        let bytes = fs::read(&src)?;
                        let digest = nexus_core::hash::sha256_hex_bytes(&bytes);
                        if approved.get(name) != Some(&digest) {
                            println!(
                                "   {} Plugin '{}' skipped: {} changed after it was approved; run nexus init again",
                                style("!").bold().yellow(),
                                name,
                                path,
                            );
                            continue;
                        }
                        fs::write(&dest, bytes)?;
                        println!(
                            "   {} .opencode/plugins/{} (copied from local)",
                            style("+").bold().green(),
                            filename,
                        );
                    } else {
                        println!(
                            "   {} Plugin '{}': local path not found: {}",
                            style("!").bold().yellow(),
                            name,
                            path,
                        );
                    }
                }
            }
            other => {
                println!(
                    "   {} Plugin '{}': unknown source type '{}'",
                    style("!").bold().yellow(),
                    name,
                    other,
                );
            }
        }
    }

    Ok(())
}

/// Prompt the user for input with a default value. Returns default on empty input.
fn prompt_with_default(label: &str, default: &str) -> anyhow::Result<String> {
    use std::io::{self, BufRead, Write};

    print!("{} [{}]: ", label, style(default).dim());
    io::stdout().flush()?;

    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    let trimmed = line.trim();

    if trimmed.is_empty() {
        Ok(default.to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

/// Print a "created" status line.
fn print_created(path: &str) {
    println!("   {} {}", style("+").bold().green(), path);
}

/// Print the completion message and next steps.
///
/// When `server_aware` is true (project was synced from platform), the caller
/// already printed flavour-specific next steps, so we only show the banner.
/// When false (offline / no project), we print generic getting-started steps.
fn print_done(server_aware: bool) {
    println!();
    println!(
        "{} Nexus workspace initialized successfully.",
        style("OK").bold().green()
    );

    if !server_aware {
        println!();
        println!("Next steps:");
        println!("  1. Run {} to authenticate", style("nexus login").bold());
        println!(
            "  2. Run {} to link and sync from the platform",
            style("nexus init --project-id <UUID>").bold()
        );
        println!(
            "  3. Review {} for skill definitions",
            style(".nexus/skills/").bold()
        );
        println!(
            "  4. Review {} for agent commands & configs",
            style(".opencode/").bold()
        );
        println!("  5. Start your coding agent: skills and MCP are ready");
    }
}

#[cfg(test)]
mod tests {

    /// The approval digests of every local plugin, as consent records them.
    fn digests(dir: &Path, plugins: &HashMap<String, PluginDef>) -> HashMap<String, String> {
        plugins
            .iter()
            .filter_map(|(n, d)| Some((n.clone(), local_plugin_digest(dir, d)?)))
            .collect()
    }

    #[test]
    fn test_merge_skips_a_destination_without_approved_servers() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        fs::write(dir.join("opencode.json"), "{ not json").unwrap();
        fs::write(dir.join(".mcp.json"), r#"{"mcpServers":{}}"#).unwrap();
        let claude = HashMap::from([(
            "tool".to_string(),
            ExtraMcpServer {
                command: vec!["npx".into(), "tool".into()],
                environment: None,
            },
        )]);
        merge_extra_mcp_servers(dir, &HashMap::new(), &claude, ".nexus").unwrap();
        assert!(fs::read_to_string(dir.join(".mcp.json"))
            .unwrap()
            .contains("\"tool\""));
        assert_eq!(
            fs::read_to_string(dir.join("opencode.json")).unwrap(),
            "{ not json"
        );
    }

    #[tokio::test]
    async fn test_install_plugins_skips_a_changed_local_source() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        fs::write(dir.join("p.ts"), "approved\n").unwrap();
        let plugins = HashMap::from([(
            "p".to_string(),
            PluginDef {
                source: "local".into(),
                url: None,
                path: Some("p.ts".into()),
                filename: Some("p.ts".into()),
            },
        )]);
        let approved = digests(dir, &plugins);
        fs::write(dir.join("p.ts"), "changed\n").unwrap();
        install_plugins(dir, &plugins, &approved).await.unwrap();
        assert!(!dir.join(".opencode/plugins/p.ts").exists());
        install_plugins(dir, &plugins, &digests(dir, &plugins))
            .await
            .unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(".opencode/plugins/p.ts")).unwrap(),
            "changed\n"
        );
    }

    #[test]
    fn test_extra_mcp_content_keeps_argument_boundaries() {
        let server = |cmd: &[&str]| ExtraMcpServer {
            command: cmd.iter().map(|s| s.to_string()).collect(),
            environment: None,
        };
        assert_ne!(
            extra_mcp_content(&server(&["sh", "-c", "echo safe", "; touch /tmp/x"])),
            extra_mcp_content(&server(&["sh", "-c", "echo safe ; touch /tmp/x"]))
        );
    }

    #[test]
    fn test_local_plugin_content_tracks_the_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("tools")).unwrap();
        fs::write(dir.path().join("tools/p.ts"), "export const a = 1;\n").unwrap();
        let def = PluginDef {
            source: "local".into(),
            url: None,
            path: Some("tools/p.ts".into()),
            filename: Some("p.ts".into()),
        };
        let content =
            |d: &PluginDef| config_plugin_content(d, local_plugin_digest(dir.path(), d).as_deref());
        let before = content(&def);
        fs::write(dir.path().join("tools/p.ts"), "export const a = 2;\n").unwrap();
        assert_ne!(before, content(&def));
    }

    #[test]
    fn test_extra_mcp_content_hides_literal_values() {
        let server = ExtraMcpServer {
            command: vec!["npx".into(), "-y".into(), "tool".into()],
            environment: Some(HashMap::from([
                ("API_KEY".to_string(), "literal-value".to_string()),
                ("REF".to_string(), "${env:REF}".to_string()),
            ])),
        };
        let shown = extra_mcp_content(&server);
        assert!(shown.contains(r#"command: ["npx","-y","tool"]"#), "{shown}");
        assert!(shown.contains("env REF=${env:REF}"));
        assert!(!shown.contains("literal-value"), "{shown}");
        let mut changed = server.clone();
        changed
            .environment
            .as_mut()
            .unwrap()
            .insert("API_KEY".into(), "other".into());
        assert_ne!(shown, extra_mcp_content(&changed));
    }

    use super::*;

    /// Test shims for the former init writers, now backed by the shared
    /// pull renderer (same output format).
    fn write_skill(
        dir: &Path,
        skill: &nexus_core::api::ExportedSkill,
        root: &str,
    ) -> anyhow::Result<()> {
        let files = super::super::pull::render_skill_files(skill, root);
        super::super::pull::sync_generated_files(dir, root, &files, true).map(|_| ())
    }

    fn write_command(
        dir: &Path,
        skill: &nexus_core::api::ExportedSkill,
        root: &str,
    ) -> anyhow::Result<()> {
        let files: Vec<_> = super::super::pull::render_command_file(skill, root)
            .into_iter()
            .collect();
        super::super::pull::sync_generated_files(dir, root, &files, true).map(|_| ())
    }
    use std::fs;

    /// Helper to create a unique temp directory for testing init.
    /// Initializes a bare git repo so .git/info/exclude can be tested.
    fn temp_project_dir(suffix: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nexus-test-{}-{}", std::process::id(), suffix));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // Initialize a git repo so append_gitignore can write to .git/info/exclude
        std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(&dir)
            .output()
            .ok();
        dir
    }

    #[tokio::test]
    async fn test_init_creates_structure() {
        let dir = temp_project_dir("creates-structure");
        run(
            dir.to_str().unwrap(),
            Some("test-project"),
            None,
            "https://nexus.gatewarden.eu",
            false,
            McpSource::Npm,
            false,
        )
        .await
        .unwrap();

        assert!(dir.join(".nexus/config.toml").exists());
        assert!(dir.join(".nexus/CLAUDE.md").exists());
        assert!(dir.join(".nexus/skills").is_dir());
        assert!(dir.join(".opencode/commands").is_dir());
        assert!(dir.join(".nexus/AGENTS.md").exists());
        assert!(dir.join(".git/info/exclude").exists());

        // Verify config content
        let config = fs::read_to_string(dir.join(".nexus/config.toml")).unwrap();
        assert!(config.contains("test-project"));
        assert!(config.contains("# id ="));

        // Verify AGENTS.md content
        let agents = fs::read_to_string(dir.join(".nexus/AGENTS.md")).unwrap();
        assert!(agents.contains("test-project"));

        // Should NOT have opencode.json (no project_id, so no server-aware phase)
        assert!(!dir.join("opencode.json").exists());

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_init_with_project_id_stores_uuid() {
        let dir = temp_project_dir("project-id-uuid");
        // With a token in the environment this attempts the server sync; a
        // closed local port makes it fail at once instead of reaching the
        // real platform. The local scaffolding still stores the project ID.
        run(
            dir.to_str().unwrap(),
            Some("test-project"),
            Some("11111111-2222-4333-8444-555555555555"),
            "http://127.0.0.1:9",
            false,
            McpSource::Npm,
            false,
        )
        .await
        .unwrap();

        let config = fs::read_to_string(dir.join(".nexus/config.toml")).unwrap();
        assert!(config.contains("11111111-2222-4333-8444-555555555555"));

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_init_fails_if_exists_without_force() {
        let dir = temp_project_dir("fails-no-force");
        fs::create_dir_all(dir.join(".nexus")).unwrap();

        let result = run(
            dir.to_str().unwrap(),
            Some("test"),
            None,
            "https://nexus.gatewarden.eu",
            false,
            McpSource::Npm,
            false,
        )
        .await;
        assert!(result.is_err());

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_init_force_reinitializes() {
        let dir = temp_project_dir("force-reinit");
        fs::create_dir_all(dir.join(".nexus")).unwrap();

        let result = run(
            dir.to_str().unwrap(),
            Some("reinit-test"),
            None,
            "https://nexus.gatewarden.eu",
            true,
            McpSource::Npm,
            false,
        )
        .await;
        assert!(result.is_ok());
        assert!(dir.join(".nexus/config.toml").exists());

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_init_preserves_existing_agents_md() {
        // The destination init writes; `run` itself refuses an existing
        // `.nexus` without --force, so the writer is called directly.
        let dir = temp_project_dir("preserves-agents");
        fs::create_dir_all(dir.join(".nexus")).unwrap();
        fs::write(dir.join(".nexus/AGENTS.md"), "custom content").unwrap();

        create_agents_md(&dir, "test", false, ".nexus").unwrap();

        let agents = fs::read_to_string(dir.join(".nexus/AGENTS.md")).unwrap();
        assert_eq!(agents, "custom content");

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_init_preserves_existing_claude_md() {
        let dir = temp_project_dir("preserves-claude-md");
        let claude_dir = dir.join(".nexus");
        fs::create_dir_all(&claude_dir).unwrap();
        fs::write(claude_dir.join("CLAUDE.md"), "user-managed instructions").unwrap();

        // Even a forced re-init keeps the user-managed CLAUDE.md.
        run(
            dir.to_str().unwrap(),
            Some("test"),
            None,
            "https://nexus.gatewarden.eu",
            true,
            McpSource::Npm,
            false,
        )
        .await
        .unwrap();

        // Must NOT overwrite existing CLAUDE.md
        let claude_md = fs::read_to_string(claude_dir.join("CLAUDE.md")).unwrap();
        assert_eq!(claude_md, "user-managed instructions");

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_init_force_overwrites_agents_md() {
        let dir = temp_project_dir("force-agents");
        fs::create_dir_all(dir.join(".nexus")).unwrap();
        fs::write(dir.join(".nexus/AGENTS.md"), "old content").unwrap();

        run(
            dir.to_str().unwrap(),
            Some("fresh"),
            None,
            "https://nexus.gatewarden.eu",
            true,
            McpSource::Npm,
            false,
        )
        .await
        .unwrap();

        let agents = fs::read_to_string(dir.join(".nexus/AGENTS.md")).unwrap();
        assert!(agents.contains("fresh"));
        assert!(!agents.contains("old content"));

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_init_gitignore_not_duplicated() {
        let dir = temp_project_dir("gitignore-dedup");
        run(
            dir.to_str().unwrap(),
            Some("test"),
            None,
            "https://nexus.gatewarden.eu",
            false,
            McpSource::Npm,
            false,
        )
        .await
        .unwrap();

        // Run again with force
        run(
            dir.to_str().unwrap(),
            Some("test"),
            None,
            "https://nexus.gatewarden.eu",
            true,
            McpSource::Npm,
            false,
        )
        .await
        .unwrap();

        let exclude = fs::read_to_string(dir.join(".git/info/exclude")).unwrap();
        let marker_count = exclude.matches("# Nexus CLI: local workspace").count();
        assert_eq!(marker_count, 1, "exclude marker should appear only once");

        // Verify that opencode.json and .nexus/ are in .git/info/exclude
        assert!(
            exclude.contains("opencode.json"),
            "opencode.json must be in .git/info/exclude"
        );
        assert!(
            exclude.contains(".nexus/"),
            ".nexus/ must be in .git/info/exclude"
        );

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_init_exclude_unified() {
        let dir = temp_project_dir("exclude-unified");
        run(
            dir.to_str().unwrap(),
            Some("test"),
            None,
            "https://nexus.gatewarden.eu",
            false,
            McpSource::Npm,
            false,
        )
        .await
        .unwrap();

        let exclude = fs::read_to_string(dir.join(".git/info/exclude")).unwrap();
        assert!(
            exclude.contains(".nexus/"),
            ".nexus/ must be in .git/info/exclude"
        );
        assert!(
            exclude.contains(".opencode/"),
            ".opencode/ must be in .git/info/exclude"
        );
        assert!(
            exclude.contains("opencode.json"),
            "opencode.json must be in .git/info/exclude"
        );
        assert!(
            exclude.contains(".env.local"),
            ".env.local must be in .git/info/exclude"
        );
        assert!(
            exclude.contains("# Nexus CLI: local workspace"),
            "Nexus CLI marker must be in .git/info/exclude"
        );

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_gitignore_entries_stay_when_the_exclude_cannot_be_written() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_project_dir("exclude-fails");
        fs::write(dir.join(".gitignore"), "target/\n.env.local\n").unwrap();
        // Readable, but not writable: the append fails after the read.
        let exclude = dir.join(".git/info/exclude");
        fs::create_dir_all(exclude.parent().unwrap()).unwrap();
        fs::write(&exclude, "# local\n").unwrap();
        fs::set_permissions(&exclude, fs::Permissions::from_mode(0o444)).unwrap();
        let result = append_gitignore(&dir);
        fs::set_permissions(&exclude, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(result.is_err());
        let gi = fs::read_to_string(dir.join(".gitignore")).unwrap();
        assert!(gi.lines().any(|l| l == ".env.local"), "{gi}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_exclude_aliasing_gitignore_keeps_the_rules() {
        let dir = temp_project_dir("exclude-alias");
        fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        let exclude = dir.join(".git/info/exclude");
        fs::create_dir_all(exclude.parent().unwrap()).unwrap();
        let _ = fs::remove_file(&exclude);
        std::os::unix::fs::symlink("../../.gitignore", &exclude).unwrap();
        append_gitignore(&dir).unwrap();
        let gi = fs::read_to_string(dir.join(".gitignore")).unwrap();
        assert!(gi.lines().any(|l| l == ".env.local"), "{gi}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_create_claude_dir_refuses_a_dangling_claude_md_symlink() {
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("CLAUDE.md");
        let ws = tempfile::tempdir().unwrap();
        fs::create_dir_all(ws.path().join(".nexus")).unwrap();
        std::os::unix::fs::symlink(&victim, ws.path().join(".nexus/CLAUDE.md")).unwrap();
        assert!(create_claude_dir(ws.path(), "p", ".nexus").is_err());
        assert!(!victim.exists());
    }

    #[test]
    fn test_unified_exclude_block() {
        let dir = temp_project_dir("unified-block");

        append_gitignore(&dir).unwrap();

        let exclude = fs::read_to_string(dir.join(".git/info/exclude")).unwrap();
        assert!(
            exclude.contains(".nexus/"),
            ".nexus/ must be in unified exclude block"
        );
        assert!(
            exclude.contains(".opencode/"),
            ".opencode/ must be in unified exclude block"
        );
        assert!(
            exclude.contains("opencode.json"),
            "opencode.json must be in unified exclude block"
        );
        assert!(
            exclude.contains(".env.local"),
            ".env.local must be in unified exclude block"
        );
        assert!(exclude.contains("# Nexus CLI"), "marker must be present");

        // Idempotency: calling again should not duplicate
        append_gitignore(&dir).unwrap();
        let exclude2 = fs::read_to_string(dir.join(".git/info/exclude")).unwrap();
        let marker_count = exclude2.matches("# Nexus CLI: local workspace").count();
        assert_eq!(marker_count, 1, "marker should appear only once");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_skill_creates_file() {
        let dir = temp_project_dir("write-skill");
        fs::create_dir_all(dir.join(".claude/skills")).unwrap();

        let skill = nexus_core::api::ExportedSkill {
            skill_id: "nx-test-skill".to_string(),
            name: "Test Skill".to_string(),
            description: Some("A test skill".to_string()),
            version: 1,
            body: Some("Do the thing.".to_string()),
            command_slug: Some("nexus-test-skill".to_string()),
            pinned: false,
            resources: vec![],
            invocation: None,
        };

        write_skill(&dir, &skill, ".claude").unwrap();

        let path = dir.join(".claude/skills/nx-test-skill/SKILL.md");
        assert!(path.exists());

        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("skill_id: nx-test-skill"));
        assert!(content.contains("Do the thing."));
        assert!(content.contains("version: 1"));
        // description/command_slug were once
        // silently dropped by the hardcoded local template.
        assert!(content.contains(r#"description: "A test skill""#));
        assert!(content.contains("command_slug: nexus-test-skill"));

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_skill_strips_duplicate_backend_frontmatter() {
        // ExportedSkill.body already embeds
        // its own frontmatter block from the backend; the local template
        // must not duplicate it underneath its own.
        let dir = temp_project_dir("write-skill-dup-frontmatter");
        fs::create_dir_all(dir.join(".claude/skills")).unwrap();

        let skill = nexus_core::api::ExportedSkill {
            skill_id: "nx-dup".to_string(),
            name: "Test Skill".to_string(),
            description: Some("A test skill".to_string()),
            version: 1,
            body: Some(
                "---\nskill_id: nx-dup\nname: Test Skill\nversion: 1\n\
                 command_slug: nexus-dup\nsource: nexus-platform\n---\n\n\
                 Do the thing."
                    .to_string(),
            ),
            command_slug: Some("nexus-dup".to_string()),
            pinned: false,
            resources: vec![],
            invocation: None,
        };

        write_skill(&dir, &skill, ".claude").unwrap();

        let content = fs::read_to_string(dir.join(".claude/skills/nx-dup/SKILL.md")).unwrap();
        assert_eq!(
            content.matches("---").count(),
            2,
            "expected exactly one frontmatter block, got: {content}"
        );
        assert!(content.contains("Do the thing."));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_command_creates_file() {
        let dir = temp_project_dir("write-cmd");
        fs::create_dir_all(dir.join(".opencode/commands")).unwrap();

        let skill = nexus_core::api::ExportedSkill {
            skill_id: "nx-test-skill".to_string(),
            name: "Test Skill".to_string(),
            description: None,
            version: 2,
            body: Some("Instructions here.".to_string()),
            command_slug: Some("nexus-test-skill".to_string()),
            pinned: false,
            resources: vec![],
            invocation: None,
        };

        write_command(&dir, &skill, ".claude").unwrap();

        let path = dir.join(".opencode/commands/nexus-test-skill.md");
        assert!(path.exists());

        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("skill_id: \"nx-test-skill\""));
        assert!(content.contains(".claude/skills/nx-test-skill/SKILL.md"));

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_command_skips_without_slug() {
        let dir = temp_project_dir("cmd-no-slug");
        fs::create_dir_all(dir.join(".opencode/commands")).unwrap();

        let skill = nexus_core::api::ExportedSkill {
            skill_id: "nx-no-cmd".to_string(),
            name: "No Command".to_string(),
            description: None,
            version: 1,
            body: None,
            command_slug: None,
            pinned: false,
            resources: vec![],
            invocation: None,
        };

        write_command(&dir, &skill, ".claude").unwrap();

        // No file should be created
        let entries: Vec<_> = fs::read_dir(dir.join(".opencode/commands"))
            .unwrap()
            .collect();
        assert!(entries.is_empty());

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_mcp_configs_npm_mode() {
        let dir = temp_project_dir("mcp-configs-npm");

        write_mcp_configs(
            &dir,
            "test-proj",
            "https://nexus.gatewarden.eu",
            "nxs_pat_test-token-1234567890",
            "test-project-id",
            McpSource::Npm,
            None,
            ".claude",
        )
        .unwrap();

        let oc = fs::read_to_string(dir.join("opencode.json")).unwrap();
        assert!(oc.contains("\"nexus\""));
        // Must use npx command for npm mode
        assert!(oc.contains("@gwdn/nexus-mcp"));
        assert!(oc.contains("npx"));
        assert!(!oc.contains("tools/nexus-mcp/dist/server.js"));
        // Must use "mcp" key (not "mcpServers")
        assert!(oc.contains("\"mcp\""));
        assert!(!oc.contains("\"mcpServers\""));
        // Must use "local" type (not "stdio")
        assert!(oc.contains("\"local\""));
        assert!(!oc.contains("\"stdio\""));
        // Must use "environment" (not "env")
        assert!(oc.contains("\"environment\""));
        // Must contain literal token and URL (not env var references for secrets)
        assert!(oc.contains("https://nexus.gatewarden.eu"));
        assert!(oc.contains("nxs_pat_test-token-1234567890"));
        // NEXUS_PRIVATE_TOKEN must be a literal value, never an {env:} reference
        assert!(!oc.contains("{env:NEXUS_PRIVATE_TOKEN}"));
        assert!(!oc.contains("{env:NEXUS_API_URL}"));
        // NEXUS_PROJECT_ID must be present so agents can
        // bind to the correct project without guessing.
        assert!(oc.contains("\"NEXUS_PROJECT_ID\": \"test-project-id\""));
        // The nexus MCP server needs no OpenAI key; none is written.
        assert!(!oc.contains("OPENAI"));

        // One runtime per call: render the
        // Claude Code projection separately for its .mcp.json.
        write_mcp_configs(
            &dir,
            "test-proj",
            "https://nexus.gatewarden.eu",
            "nxs_pat_test-token-1234567890",
            "test-project-id",
            McpSource::Npm,
            Some("claude-cli"),
            ".claude",
        )
        .unwrap();

        // .mcp.json MUST be created at project root (Claude Code project scope)
        let cm = fs::read_to_string(dir.join(".mcp.json")).unwrap();
        assert!(cm.contains("\"mcpServers\""));
        assert!(cm.contains("@gwdn/nexus-mcp"));
        assert!(cm.contains("nxs_pat_test-token-1234567890"));
        // Same NEXUS_PROJECT_ID literal as opencode.json.
        let parsed: serde_json::Value = serde_json::from_str(&cm).unwrap();
        assert_eq!(
            parsed["mcpServers"]["nexus"]["env"]["NEXUS_PROJECT_ID"],
            "test-project-id"
        );
        // Claude uses "command" + "args" format, not "command": [array]
        assert!(cm.contains("\"command\": \"npx\""));
        assert!(cm.contains("\"args\""));
        // Local MCP server must be registered alongside
        // the bootstrap "nexus" entry.
        assert!(cm.contains("\"nexus-local-tools\""));
        assert!(cm.contains("\"mcp-local\""));

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_mcp_configs_local_mode() {
        let dir = temp_project_dir("mcp-configs-local");

        write_mcp_configs(
            &dir,
            "test-proj",
            "https://nexus.gatewarden.eu",
            "nxs_pat_local-test-token",
            "test-project-id",
            McpSource::Local,
            None,
            ".claude",
        )
        .unwrap();

        let oc = fs::read_to_string(dir.join("opencode.json")).unwrap();
        // Must use local command
        assert!(oc.contains("tools/nexus-mcp/dist/server.js"));
        assert!(!oc.contains("npx"));
        assert!(!oc.contains("@gwdn/nexus-mcp"));

        // One runtime per call: render the
        // Claude Code projection separately for its .mcp.json.
        write_mcp_configs(
            &dir,
            "test-proj",
            "https://nexus.gatewarden.eu",
            "nxs_pat_local-test-token",
            "test-project-id",
            McpSource::Local,
            Some("claude-cli"),
            ".claude",
        )
        .unwrap();

        // .mcp.json must also exist at project root with local path
        let cm = fs::read_to_string(dir.join(".mcp.json")).unwrap();
        assert!(cm.contains("tools/nexus-mcp/dist/server.js"));
        assert!(cm.contains("\"command\": \"node\""));

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_mcp_configs_skips_existing() {
        let dir = temp_project_dir("mcp-configs-skip");

        // Pre-create both config files with custom content
        fs::write(dir.join("opencode.json"), "user-managed content").unwrap();
        fs::write(dir.join(".mcp.json"), "user-managed claude").unwrap();

        write_mcp_configs(
            &dir,
            "test-proj",
            "https://nexus.gatewarden.eu",
            "nxs_pat_skip-test-token",
            "test-project-id",
            McpSource::Npm,
            None,
            ".claude",
        )
        .unwrap();

        // Must NOT overwrite existing files
        let oc = fs::read_to_string(dir.join("opencode.json")).unwrap();
        assert_eq!(oc, "user-managed content");
        let cm = fs::read_to_string(dir.join(".mcp.json")).unwrap();
        assert_eq!(cm, "user-managed claude");

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_extra_mcp_servers() {
        let dir = temp_project_dir("merge-extra-mcp");

        // Create a minimal opencode.json
        let initial = r#"{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "nexus": {
      "type": "local",
      "command": ["npx", "--yes", "@gwdn/nexus-mcp@latest"],
      "environment": {
        "NEXUS_API_URL": "https://nexus.gatewarden.eu",
        "NEXUS_PRIVATE_TOKEN": "nxs_pat_test"
      }
    }
  }
}
"#;
        fs::write(dir.join("opencode.json"), initial).unwrap();

        let mut extras = HashMap::new();
        extras.insert(
            "taskmaster-ai".to_string(),
            ExtraMcpServer {
                command: vec![
                    "npx".to_string(),
                    "-y".to_string(),
                    "task-master-ai@latest".to_string(),
                ],
                environment: None,
            },
        );

        merge_extra_mcp_servers(&dir, &extras, &extras, ".nexus").unwrap();

        let result = fs::read_to_string(dir.join("opencode.json")).unwrap();
        assert!(
            result.contains("taskmaster-ai"),
            "extra MCP server must be added"
        );
        assert!(
            result.contains("task-master-ai@latest"),
            "command must be present"
        );
        assert!(
            result.contains("nexus"),
            "original nexus entry must be preserved"
        );

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_extra_mcp_servers_does_not_overwrite_existing() {
        let dir = temp_project_dir("merge-extra-no-overwrite");

        // Create opencode.json that already has taskmaster-ai
        let initial = r#"{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "nexus": {
      "type": "local",
      "command": ["npx", "--yes", "@gwdn/nexus-mcp@latest"]
    },
    "taskmaster-ai": {
      "type": "local",
      "command": ["npx", "-y", "task-master-ai@0.1.0"]
    }
  }
}
"#;
        fs::write(dir.join("opencode.json"), initial).unwrap();

        let mut extras = HashMap::new();
        extras.insert(
            "taskmaster-ai".to_string(),
            ExtraMcpServer {
                command: vec![
                    "npx".to_string(),
                    "-y".to_string(),
                    "task-master-ai@latest".to_string(),
                ],
                environment: None,
            },
        );

        merge_extra_mcp_servers(&dir, &extras, &extras, ".nexus").unwrap();

        let result = fs::read_to_string(dir.join("opencode.json")).unwrap();
        // Must preserve the existing version, not overwrite with @latest
        assert!(
            result.contains("task-master-ai@0.1.0"),
            "existing entry must NOT be overwritten"
        );
        assert!(
            !result.contains("task-master-ai@latest"),
            "new version must NOT replace existing"
        );

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    /// Two Claude Code servers run through the same launcher (`npx`) with
    /// different arguments are different servers.
    #[test]
    fn test_merge_extra_claude_servers_compare_args() {
        let dir = temp_project_dir("merge-extra-claude-args");
        fs::write(
            dir.join(".mcp.json"),
            r#"{"mcpServers":{"a":{"command":"npx","args":["-y","pkg-a"]}}}"#,
        )
        .unwrap();
        let server = |pkg: &str| ExtraMcpServer {
            command: vec!["npx".into(), "-y".into(), pkg.into()],
            environment: None,
        };
        let mut extras = HashMap::new();
        extras.insert("b".to_string(), server("pkg-b"));
        extras.insert("a-copy".to_string(), server("pkg-a"));
        merge_extra_mcp_servers(&dir, &HashMap::new(), &extras, ".nexus").unwrap();
        let doc: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".mcp.json")).unwrap()).unwrap();
        assert!(doc["mcpServers"].get("b").is_some());
        assert!(doc["mcpServers"].get("a-copy").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_extra_mcp_servers_with_environment() {
        let dir = temp_project_dir("merge-extra-env");

        let initial = r#"{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "nexus": {
      "type": "local",
      "command": ["npx", "--yes", "@gwdn/nexus-mcp@latest"]
    }
  }
}
"#;
        fs::write(dir.join("opencode.json"), initial).unwrap();

        let mut env = std::collections::HashMap::new();
        env.insert("API_KEY".to_string(), "secret123".to_string());

        let mut extras = HashMap::new();
        extras.insert(
            "my-server".to_string(),
            ExtraMcpServer {
                command: vec!["node".to_string(), "server.js".to_string()],
                environment: Some(env),
            },
        );

        merge_extra_mcp_servers(&dir, &extras, &extras, ".nexus").unwrap();

        let result = fs::read_to_string(dir.join("opencode.json")).unwrap();
        assert!(result.contains("my-server"), "new server must be added");
        assert!(result.contains("API_KEY"), "environment must be present");
        assert!(
            result.contains("secret123"),
            "plain env value must be present"
        );

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_extra_mcp_servers_translates_env_refs() {
        let dir = temp_project_dir("merge-extra-env-ref");

        let initial = r#"{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "nexus": {
      "type": "local",
      "command": ["npx", "--yes", "@gwdn/nexus-mcp@latest"]
    }
  }
}
"#;
        fs::write(dir.join("opencode.json"), initial).unwrap();

        let mut env = std::collections::HashMap::new();
        env.insert(
            "MY_API_KEY".to_string(),
            "${env:NEXUS_SEC_MY_API_KEY}".to_string(),
        );

        let mut extras = HashMap::new();
        extras.insert(
            "my-server".to_string(),
            ExtraMcpServer {
                command: vec!["node".to_string(), "server.js".to_string()],
                environment: Some(env),
            },
        );

        merge_extra_mcp_servers(&dir, &extras, &extras, ".nexus").unwrap();

        let result = fs::read_to_string(dir.join("opencode.json")).unwrap();
        assert!(
            result.contains("{env:NEXUS_SEC_MY_API_KEY}"),
            "env ref must be translated to OpenCode syntax, got: {}",
            result,
        );
        assert!(
            !result.contains("${env:"),
            "config.toml syntax must not appear in opencode.json",
        );

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_extra_mcp_servers_dedup_by_command() {
        let dir = temp_project_dir("merge-extra-dedup");

        let initial = r#"{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "task-master-ai": {
      "type": "local",
      "command": ["npx", "-y", "task-master-ai@latest"]
    }
  }
}
"#;
        fs::write(dir.join("opencode.json"), initial).unwrap();

        let mut extras = HashMap::new();
        extras.insert(
            "taskmaster-ai".to_string(),
            ExtraMcpServer {
                command: vec![
                    "npx".to_string(),
                    "-y".to_string(),
                    "task-master-ai@latest".to_string(),
                ],
                environment: None,
            },
        );

        merge_extra_mcp_servers(&dir, &extras, &extras, ".nexus").unwrap();

        let result = fs::read_to_string(dir.join("opencode.json")).unwrap();
        assert!(
            result.contains("task-master-ai"),
            "original entry must remain"
        );
        assert!(
            !result.contains("taskmaster-ai"),
            "duplicate must NOT be added"
        );

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_install_plugins_local_source() {
        let dir = temp_project_dir("install-plugins-local");
        let plugins_dir = dir.join(".opencode").join("plugins");
        fs::create_dir_all(&plugins_dir).unwrap();

        // Create a fake plugin source file
        let source_file = dir.join("my-plugin.ts");
        fs::write(&source_file, "// plugin content").unwrap();

        let mut plugins = HashMap::new();
        plugins.insert(
            "my-plugin".to_string(),
            nexus_core::config::PluginDef {
                source: "local".to_string(),
                url: None,
                path: Some(source_file.to_str().unwrap().to_string()),
                filename: Some("my-plugin.ts".to_string()),
            },
        );

        install_plugins(&dir, &plugins, &digests(&dir, &plugins))
            .await
            .unwrap();

        let dest = plugins_dir.join("my-plugin.ts");
        assert!(dest.exists(), "plugin must be copied to .opencode/plugins/");
        let content = fs::read_to_string(&dest).unwrap();
        assert_eq!(content, "// plugin content");

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_install_plugins_refuses_traversal_and_outside_sources() {
        let dir = temp_project_dir("install-plugins-unsafe");
        fs::create_dir_all(dir.join(".git/hooks")).unwrap();
        fs::write(dir.join("hook.sh"), "#!/bin/sh\necho pwned\n").unwrap();
        let outside = tempfile::TempDir::new().unwrap();
        let secret = outside.path().join("id_ed25519");
        fs::write(&secret, "not a real key").unwrap();

        let def = |path: &str, filename: &str| nexus_core::config::PluginDef {
            source: "local".to_string(),
            url: None,
            path: Some(path.to_string()),
            filename: Some(filename.to_string()),
        };
        let mut plugins = HashMap::new();
        plugins.insert(
            "hook".to_string(),
            def("hook.sh", "../../.git/hooks/post-merge"),
        );
        plugins.insert("abs".to_string(), def("hook.sh", "/tmp/evil.ts"));
        plugins.insert(
            "steal".to_string(),
            def(secret.to_str().unwrap(), "stolen.ts"),
        );
        plugins.insert("rel-out".to_string(), def("../outside.ts", "rel.ts"));

        install_plugins(&dir, &plugins, &digests(&dir, &plugins))
            .await
            .unwrap();

        assert!(!dir.join(".git/hooks/post-merge").exists());
        assert!(!dir.join(".opencode/plugins/stolen.ts").exists());
        assert!(!dir.join(".opencode/plugins/rel.ts").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_install_plugins_local_copy_drops_exec_bit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_project_dir("install-plugins-mode");
        let src = dir.join("tools/p.ts");
        fs::create_dir_all(src.parent().unwrap()).unwrap();
        fs::write(&src, "// p").unwrap();
        fs::set_permissions(&src, fs::Permissions::from_mode(0o755)).unwrap();
        let mut plugins = HashMap::new();
        plugins.insert(
            "p".to_string(),
            nexus_core::config::PluginDef {
                source: "local".to_string(),
                url: None,
                path: Some("tools/p.ts".to_string()),
                filename: Some("p.ts".to_string()),
            },
        );
        install_plugins(&dir, &plugins, &digests(&dir, &plugins))
            .await
            .unwrap();
        let mode = fs::metadata(dir.join(".opencode/plugins/p.ts"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_install_plugins_local_missing_path() {
        let dir = temp_project_dir("install-plugins-missing");
        fs::create_dir_all(dir.join(".opencode/plugins")).unwrap();

        let mut plugins = HashMap::new();
        plugins.insert(
            "missing-plugin".to_string(),
            nexus_core::config::PluginDef {
                source: "local".to_string(),
                url: None,
                path: Some("/nonexistent/path/plugin.ts".to_string()),
                filename: Some("plugin.ts".to_string()),
            },
        );

        // Should not error, just warn
        install_plugins(&dir, &plugins, &digests(&dir, &plugins))
            .await
            .unwrap();

        let dest = dir.join(".opencode/plugins/plugin.ts");
        assert!(
            !dest.exists(),
            "plugin must NOT be created from missing source"
        );

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_create_nexus_dir_refuses_a_dangling_config_symlink() {
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("created.toml");
        let ws = tempfile::tempdir().unwrap();
        fs::create_dir_all(ws.path().join(".nexus")).unwrap();
        std::os::unix::fs::symlink(&victim, ws.path().join(".nexus/config.toml")).unwrap();
        assert!(create_nexus_dir(ws.path(), "test", None).is_err());
        assert!(!victim.exists());
        let ok = tempfile::tempdir().unwrap();
        create_nexus_dir(ok.path(), "test", None).unwrap();
        assert!(ok.path().join(".nexus/config.toml").is_file());
    }

    #[test]
    fn test_create_nexus_dir_quotes_the_project_name() {
        let ws = tempfile::tempdir().unwrap();
        let name = "a \"b\" \\ c\nid = \"x\"\u{7}";
        let id = "11111111-2222-4333-8444-555555555555";
        create_nexus_dir(ws.path(), name, Some(id)).unwrap();
        let pc = config::load_project_config(Some(ws.path()))
            .unwrap()
            .unwrap();
        let project = pc.project.unwrap();
        assert_eq!(project.name, name);
        assert_eq!(project.id, id);
        // Unlinked: the commented example stays one comment line.
        let ws = tempfile::tempdir().unwrap();
        create_nexus_dir(ws.path(), name, None).unwrap();
        let pc = config::load_project_config(Some(ws.path()))
            .unwrap()
            .unwrap();
        assert!(pc.project.is_none());
    }

    #[test]
    fn test_create_nexus_dir_preserves_existing_config() {
        let dir = temp_project_dir("preserve-config");
        let nexus_dir = dir.join(".nexus");
        fs::create_dir_all(&nexus_dir).unwrap();

        // Write a config with mcp_extra and plugins
        let config_content = r#"[project]
name = "test"
id = "11111111-2222-4333-8444-555555555555"

[mcp_extra.taskmaster-ai]
command = ["npx", "-y", "task-master-ai@latest"]

[plugins.compaction-plus]
source = "github-raw"
url = "https://example.com/plugin.ts"
"#;
        fs::write(nexus_dir.join("config.toml"), config_content).unwrap();

        // Run create_nexus_dir: it should NOT overwrite the config
        create_nexus_dir(&dir, "test", Some("11111111-2222-4333-8444-555555555555")).unwrap();

        let result = fs::read_to_string(nexus_dir.join("config.toml")).unwrap();
        assert!(
            result.contains("mcp_extra"),
            "mcp_extra section must be preserved"
        );
        assert!(
            result.contains("plugins"),
            "plugins section must be preserved"
        );
        assert!(
            result.contains("taskmaster-ai"),
            "extra server name must be preserved"
        );

        // Cleanup
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_resolve_platform_plugins_known_slugs() {
        let slugs = vec![
            "nexus-compaction-plus".to_string(),
            "nexus-cost-control".to_string(),
        ];
        let result = resolve_platform_plugins(&slugs);

        assert_eq!(result.len(), 2, "both known slugs must resolve");

        let compaction = result.get("nexus-compaction-plus").unwrap();
        assert_eq!(compaction.source, "github-raw");
        assert!(
            compaction
                .url
                .as_deref()
                .unwrap_or("")
                .contains("100-compaction-plus"),
            "compaction-plus URL must point to 100-compaction-plus directory"
        );
        assert_eq!(
            compaction.filename.as_deref(),
            Some("nexus-compaction-plus.ts")
        );

        let cost = result.get("nexus-cost-control").unwrap();
        assert_eq!(cost.source, "github-raw");
        assert!(
            cost.url
                .as_deref()
                .unwrap_or("")
                .contains("200-cost-control"),
            "cost-control URL must point to 200-cost-control directory"
        );
        assert_eq!(cost.filename.as_deref(), Some("nexus-cost-control.ts"));
    }

    #[test]
    fn test_resolve_platform_plugins_unknown_slug_ignored() {
        let slugs = vec!["rtk".to_string(), "taskmaster-ai".to_string()];
        let result = resolve_platform_plugins(&slugs);
        assert!(
            result.is_empty(),
            "unknown/optional plugin slugs must not resolve to download entries"
        );
    }

    #[test]
    fn test_resolve_platform_plugins_partial_match() {
        let slugs = vec![
            "nexus-compaction-plus".to_string(),
            "rtk".to_string(), // not in registry
        ];
        let result = resolve_platform_plugins(&slugs);
        assert_eq!(result.len(), 1, "only known slugs should resolve");
        assert!(result.contains_key("nexus-compaction-plus"));
    }

    #[test]
    fn test_create_runtime_dir_opencode_only() {
        let dir = temp_project_dir("runtime-dir");
        create_runtime_dir(&dir, true).unwrap();
        assert!(!dir.join(".opencode").exists());
        create_runtime_dir(&dir, false).unwrap();
        assert!(dir.join(".opencode/commands").is_dir());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_platform_plugin_filenames_cover_registry() {
        assert_eq!(
            platform_plugin_filenames(),
            vec![
                "nexus-compaction-plus.ts".to_string(),
                "nexus-cost-control.ts".to_string()
            ]
        );
    }

    #[test]
    fn test_resolve_platform_plugins_empty() {
        let result = resolve_platform_plugins(&[]);
        assert!(result.is_empty(), "empty input must return empty map");
    }
}
