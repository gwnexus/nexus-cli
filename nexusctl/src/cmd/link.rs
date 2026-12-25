//! The `nexus link` and `nexus unlink` commands.
//!
//! `link` associates the current directory with a Nexus project by writing
//! the project info to `.nexus/config.toml`.
//!
//! `unlink` removes the `[project]` section from `.nexus/config.toml`.

use console::style;
use nexus_core::api::NexusClient;
use nexus_core::auth::require_token;
use nexus_core::config::{self, ProjectConfig, ProjectInfo};

/// Run the `nexus link` command.
///
/// If `--project-id` is provided, validates it against the API and links directly.
/// Otherwise, lists available projects and lets the user pick interactively.
pub async fn link(api_url: &str, project_id: Option<&str>) -> anyhow::Result<()> {
    println!(
        "{} Link directory to a Nexus project",
        style(">>").bold().cyan()
    );
    println!();

    // Require authentication
    let token = require_token()?;
    let client = NexusClient::new(api_url, Some(token))?;

    // Verify identity first
    let identity = client
        .get_identity()
        .await
        .map_err(|e| anyhow::anyhow!("Authentication failed: {}. Run 'nexus login' first.", e))?;
    println!(
        "   {} Authenticated as {}",
        style("+").bold().green(),
        style(&identity.email).bold()
    );

    let selected_project = if let Some(pid) = project_id {
        // Direct link: validate the project exists and user has access
        println!("   Validating project {}...", style(pid).dim());
        let resp = client
            .get_project(pid)
            .await
            .map_err(|e| anyhow::anyhow!("Cannot access project '{}': {}", pid, e))?;
        resp.project
    } else {
        // Interactive: list projects and let user pick
        let resp = client
            .list_projects()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to list projects: {}", e))?;

        if resp.projects.is_empty() {
            anyhow::bail!("No projects found. Create a project in the Nexus dashboard first.");
        }

        println!();
        let items: Vec<String> = resp.projects.iter().map(project_label).collect();
        // The currently linked project, if any, is preselected.
        let linked = config::load_linked_project(None).ok().flatten();
        let current = linked
            .and_then(|l| resp.projects.iter().position(|p| p.id == l.id))
            .unwrap_or(0);

        let selection = if console::Term::stderr().is_term() && console::user_attended() {
            match dialoguer::FuzzySelect::with_theme(&dialoguer::theme::ColorfulTheme::default())
                .with_prompt("Select project (type to filter, ↑/↓, Enter; Esc to cancel)")
                .items(&items)
                .default(current)
                .max_length(15)
                .interact_opt()?
            {
                Some(i) => i,
                None => {
                    println!("   {} Cancelled, nothing linked.", style("--").yellow());
                    return Ok(());
                }
            }
        } else {
            // No terminal (piped input, scripts): numbered list.
            println!("   Available projects:");
            println!();
            for (i, item) in items.iter().enumerate() {
                println!("   {}  {}", style(format!("[{}]", i + 1)).bold(), item);
            }
            println!();
            read_selection(items.len())?
        };
        resp.projects[selection].clone()
    };

    // Load existing config or create new
    let mut project_config = config::load_project_config(None)?.unwrap_or(ProjectConfig {
        project: None,
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    });
    let previous = project_config.project.as_ref().map(|p| p.id.clone());
    // Relinking the same project keeps what is cached of it (link does not
    // fetch it again); another project starts without.
    let (start_gate, env_secrets) = project_config
        .project
        .as_ref()
        .filter(|p| p.id == selected_project.id)
        .map(|p| (p.start_gate.clone(), p.env_secrets.clone()))
        .unwrap_or_default();

    // Write to .nexus/config.toml
    let project_info = ProjectInfo {
        id: selected_project.id.clone(),
        name: selected_project.name.clone(),
        slug: selected_project.slug.clone().unwrap_or_default(),
        agent_owner: selected_project
            .agent_owner
            .clone()
            .filter(|v| !v.is_empty()),
        env_secrets,
        run_target: None,
        start_gate,
    };
    project_config.project = Some(project_info);
    config::save_project_config(None, &project_config)?;

    println!();
    println!(
        "{} Linked to project: {} ({})",
        style("OK").bold().green(),
        style(&selected_project.name).bold(),
        selected_project.id
    );

    super::project::drop_stale_env_token(
        &std::env::current_dir()?,
        previous.as_deref(),
        &selected_project.id,
    );

    // Code-free summary of the repository for the hub's improvement
    // suggestions; never fails the link.
    let workspace = std::env::current_dir()?;
    super::code_signals::report_after_link(&client, &selected_project.id, &workspace).await;

    // Local vault for screenshots; ignored by git (shadowed projects use
    // .git/info/exclude so nothing visible changes).
    let shadow_level = match client.get_project_settings(&selected_project.id).await {
        Ok(s) => Some(
            s.settings
                .get("policy.shadow")
                .and_then(|v| v.as_str())
                .unwrap_or("off")
                .to_string(),
        ),
        Err(_) => None,
    };
    super::vault::print_report(&super::vault::scaffold(&workspace, shadow_level.as_deref()));

    Ok(())
}

/// Run the `nexus unlink` command.
///
/// Removes the `[project]` section from `.nexus/config.toml`.
/// Does NOT delete the `.nexus/` directory.
pub fn unlink() -> anyhow::Result<()> {
    let removed = config::remove_project_section(None)?;

    if removed {
        println!(
            "{} Project unlinked. The .nexus/ directory has been preserved.",
            style("OK").bold().green()
        );
    } else {
        println!(
            "{} No project is currently linked.",
            style("--").bold().yellow()
        );
    }

    Ok(())
}

/// One line of the project list: `name (slug) [executioner]`.
fn project_label(p: &nexus_core::api::ProjectSummary) -> String {
    let flavor = match p.agent_owner.as_deref() {
        Some(owner @ ("opencode" | "claude-cli")) => format!(" [{owner}]"),
        _ => String::new(),
    };
    format!(
        "{} ({}){}",
        p.name,
        p.slug.as_deref().unwrap_or("-"),
        flavor
    )
}

/// Read a numeric selection from stdin (1-indexed).
fn read_selection(max: usize) -> anyhow::Result<usize> {
    use std::io::{self, BufRead, Write};

    print!("   Select project [1-{}]: ", max);
    io::stdout().flush()?;

    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    let trimmed = line.trim();

    let num: usize = trimmed
        .parse()
        .map_err(|_| anyhow::anyhow!("Invalid selection: '{}'", trimmed))?;

    if num < 1 || num > max {
        anyhow::bail!("Selection out of range: {} (expected 1-{})", num, max);
    }

    Ok(num - 1)
}
