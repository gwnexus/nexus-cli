//! The `nexus actors` command group.
//!
//! Provides subcommands for listing, viewing, and managing actor profiles
//! assigned to the linked Nexus project.

use console::style;
use nexus_core::api::NexusClient;
use nexus_core::auth::resolve_token;
use nexus_core::config;
use std::fs;
use std::path::Path;
use yaml_rust2::{Yaml, YamlLoader};

/// List actors assigned to the project.
pub async fn list(api_url: &str, cli_project_id: Option<&str>) -> anyhow::Result<()> {
    let workspace = std::env::current_dir()?;
    let project_id = config::resolve_project_id(cli_project_id, Some(&workspace))?;

    let token = resolve_token().ok_or_else(|| {
        anyhow::anyhow!("No authentication token found. Run 'nexus login' first.")
    })?;

    let client = NexusClient::new(api_url, Some(token))?;
    let response = client.list_actors(&project_id).await?;

    if response.actors.is_empty() {
        println!(
            "   {} No actors assigned to this project.",
            style("·").dim()
        );
        return Ok(());
    }

    println!(
        "{} Actors assigned to project ({}):",
        style(">>").bold().cyan(),
        response.count
    );
    println!();

    // Header
    println!(
        "   {:<20} {:<24} {:<16} {}",
        style("SLUG").bold().underlined(),
        style("NAME").bold().underlined(),
        style("ROLE").bold().underlined(),
        style("STATUS").bold().underlined(),
    );

    for actor in &response.actors {
        let status = actor.status.as_deref().unwrap_or("active");
        let status_styled = match status {
            "active" => style(status).green(),
            "inactive" => style(status).yellow(),
            _ => style(status).dim(),
        };

        println!(
            "   {:<20} {:<24} {:<16} {}",
            style(&actor.slug).cyan(),
            actor.name,
            actor.role,
            status_styled,
        );
    }

    println!();
    Ok(())
}

/// Show full actor profile.
pub async fn show(api_url: &str, slug: &str, cli_project_id: Option<&str>) -> anyhow::Result<()> {
    let workspace = std::env::current_dir()?;
    let project_id = config::resolve_project_id(cli_project_id, Some(&workspace))?;

    let token = resolve_token().ok_or_else(|| {
        anyhow::anyhow!("No authentication token found. Run 'nexus login' first.")
    })?;

    let client = NexusClient::new(api_url, Some(token))?;
    let response = client.get_actor(&project_id, slug).await?;
    let actor = &response.actor;

    println!(
        "{} Actor: {} ({})",
        style(">>").bold().cyan(),
        style(&actor.name).bold(),
        style(&actor.slug).dim(),
    );
    println!();
    println!("   Role:        {}", actor.role);
    if let Some(ref desc) = actor.description {
        println!("   Description: {}", desc);
    }
    if let Some(ref model) = actor.model_routing {
        println!("   Model:       {}", model);
    }
    if let Some(ref status) = actor.status {
        println!("   Status:      {}", status);
    }
    if let Some(ref avatar) = actor.avatar {
        if let Some(ref avatar_style) = avatar.style {
            println!("   Avatar:      {}", avatar_style);
        }
        if let Some(ref url) = avatar.url {
            println!("   Avatar URL:  {}", style(url).dim());
        }
    }
    println!("   Created:     {}", actor.created_at);
    println!("   Updated:     {}", actor.updated_at);

    // Show profile body if available
    if let Some(ref body) = actor.profile_body {
        println!();
        println!("{}", style("--- Profile ---").bold());
        println!();
        println!("{}", body);
    }

    println!();
    Ok(())
}

/// Normalize actor markdown to YAML frontmatter format.
///
/// Reads a markdown file, extracts or generates frontmatter fields (slug, name,
/// role, description, model_profile, route_alias), and rewrites the file with
/// normalized format.
pub fn normalize(path: &str) -> anyhow::Result<()> {
    let file_path = Path::new(path);
    if !file_path.exists() {
        anyhow::bail!("File not found: {}", path);
    }

    let content = fs::read_to_string(file_path)?;
    let (frontmatter, body) = parse_frontmatter(&content);

    // Extract or infer fields from frontmatter and body
    let slug = frontmatter
        .get("slug")
        .cloned()
        .or_else(|| {
            file_path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "unknown".to_string());

    let name = frontmatter
        .get("name")
        .cloned()
        .unwrap_or_else(|| slug.clone());
    let role = frontmatter
        .get("role")
        .cloned()
        .unwrap_or_else(|| "agent".to_string());
    let description = frontmatter.get("description").cloned();
    let model_profile = frontmatter.get("model_profile").cloned();
    let route_alias = frontmatter.get("route_alias").cloned();

    // Rebuild normalized markdown
    let mut normalized = String::from("---\n");
    normalized.push_str(&format!("slug: {}\n", yaml_scalar(&slug)));
    normalized.push_str(&format!("name: {}\n", yaml_scalar(&name)));
    normalized.push_str(&format!("role: {}\n", yaml_scalar(&role)));
    if let Some(ref desc) = description {
        normalized.push_str(&format!("description: {}\n", yaml_scalar(desc)));
    }
    if let Some(ref profile) = model_profile {
        normalized.push_str(&format!("model_profile: {}\n", yaml_scalar(profile)));
    }
    if let Some(ref route) = route_alias {
        normalized.push_str(&format!("route_alias: {}\n", yaml_scalar(route)));
    }
    normalized.push_str("source: nexus-platform\n");
    normalized.push_str("---\n\n");
    normalized.push_str(body.trim());
    normalized.push('\n');

    fs::write(file_path, &normalized)?;

    println!(
        "   {} Normalized: {} (slug: {})",
        style("+").bold().green(),
        path,
        style(&slug).cyan()
    );

    Ok(())
}

/// Validate actor profile(s) against the expected schema.
///
/// Checks: required frontmatter fields, the `model_profile` slug, legacy
/// `route_alias` references (if model routes are available), and markdown
/// structure.
pub async fn validate(
    api_url: &str,
    path: &str,
    cli_project_id: Option<&str>,
) -> anyhow::Result<()> {
    let file_path = Path::new(path);
    if !file_path.exists() {
        anyhow::bail!("File not found: {}", path);
    }

    let content = tokio::fs::read_to_string(file_path).await?;
    let (frontmatter, _body) = parse_frontmatter(&content);

    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    // Required fields
    if !frontmatter.contains_key("slug") {
        errors.push("Missing required field: slug".to_string());
    }
    if !frontmatter.contains_key("name") {
        errors.push("Missing required field: name".to_string());
    }
    if !frontmatter.contains_key("role") {
        errors.push("Missing required field: role".to_string());
    }

    // Validate slug format
    if let Some(slug) = frontmatter.get("slug") {
        if !slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            errors.push(format!(
                "Invalid slug '{}': only alphanumeric, dash, underscore allowed",
                slug
            ));
        }
    }

    // A legacy route_alias is checked against the hub's route catalog (if
    // available); a model_profile needs no catalog.
    let mut routes: Option<serde_json::Value> = None;
    if frontmatter.contains_key("route_alias") && !frontmatter.contains_key("model_profile") {
        let workspace = std::env::current_dir()?;
        if let Ok(project_id) = config::resolve_project_id(cli_project_id, Some(&workspace)) {
            if let Some(token) = resolve_token() {
                if let Ok(client) = NexusClient::new(api_url, Some(token)) {
                    if let Ok(af_export) = client.export_agent_files(&project_id).await {
                        routes = af_export.model_routes;
                    }
                }
            }
        }
    }
    let (routing_errors, routing_warnings) = routing_findings(&frontmatter, routes.as_ref());
    errors.extend(routing_errors);
    warnings.extend(routing_warnings);

    // Report results
    println!(
        "{} Validating: {}",
        style(">>").bold().cyan(),
        style(path).bold()
    );

    if errors.is_empty() && warnings.is_empty() {
        println!("   {} Valid actor profile", style("+").bold().green());
    } else {
        for err in &errors {
            println!("   {} {}", style("ERROR").bold().red(), err);
        }
        for warn in &warnings {
            println!("   {} {}", style("WARN").bold().yellow(), warn);
        }
        if !errors.is_empty() {
            anyhow::bail!(
                "Validation failed: {} error(s), {} warning(s)",
                errors.len(),
                warnings.len()
            );
        }
    }

    Ok(())
}

/// The profile at `path`, or every `.md` profile in that directory.
fn read_profiles(path: &Path) -> anyhow::Result<Vec<nexus_core::api::ActorImportEntry>> {
    let files = if path.is_dir() {
        let mut entries = Vec::new();
        for entry in fs::read_dir(path)? {
            let entry = entry?.path();
            if entry.extension().is_some_and(|ext| ext == "md") {
                entries.push(entry);
            }
        }
        entries
    } else {
        vec![path.to_path_buf()]
    };
    files
        .iter()
        .map(|file| {
            let content = fs::read_to_string(file)?;
            let stem = file.file_stem().and_then(|s| s.to_str());
            Ok(import_entry(&content, stem.unwrap_or("unknown")))
        })
        .collect()
}

/// Import actor profiles from local markdown files into the Actor Registry.
pub async fn import(api_url: &str, path: &str, cli_project_id: Option<&str>) -> anyhow::Result<()> {
    let workspace = std::env::current_dir()?;
    let project_id = config::resolve_project_id(cli_project_id, Some(&workspace))?;

    let token = resolve_token().ok_or_else(|| {
        anyhow::anyhow!("No authentication token found. Run 'nexus login' first.")
    })?;

    let source = Path::new(path).to_path_buf();
    let import_entries = tokio::task::spawn_blocking(move || read_profiles(&source)).await??;

    if import_entries.is_empty() {
        println!("   {} No .md files found at: {}", style("·").dim(), path);
        return Ok(());
    }

    println!(
        "{} Importing {} actor profile(s)...",
        style(">>").bold().cyan(),
        import_entries.len()
    );

    let client = NexusClient::new(api_url, Some(token))?;
    let payload = nexus_core::api::ActorImportPayload {
        action: "actor_import".to_string(),
        project_id,
        actors: import_entries,
    };

    let response = match client.import_actors(&payload).await {
        Err(nexus_core::Error::NotFound(_)) => anyhow::bail!(
            "this Nexus backend has no actor import endpoint (POST /api/mcp/actors); \
             update the backend or create the actors in the dashboard"
        ),
        other => other?,
    };

    println!(
        "   {} {} actor(s) imported",
        style("+").bold().green(),
        response.imported
    );
    if let Some(ref msg) = response.message {
        println!("   {}", msg);
    }
    for line in unbound_warnings(&response.unbound_profiles) {
        println!("   {} {}", style("WARN").bold().yellow(), line);
    }

    Ok(())
}

/// One warning per imported actor whose Model Profile matched no active
/// profile on the platform.
fn unbound_warnings(unbound: &[nexus_core::api::UnboundProfile]) -> Vec<String> {
    unbound
        .iter()
        .map(|u| match u.model_profile.as_deref() {
            Some(p) => format!(
                "{}: model profile '{}' matches no active profile; the actor runs on the project default",
                u.slug, p
            ),
            None => format!(
                "{}: no model profile; the actor runs on the project default",
                u.slug
            ),
        })
        .collect()
}

/// Errors and warnings for the routing fields of an actor file.
///
/// Actors route through a Model Profile (`model_profile`). A `route_alias`
/// is legacy: the hub still accepts it on import but binds the actor to the
/// Model Profile with the same slug, so it only yields warnings. `routes` is
/// the hub's `model_routes` map, when it was available.
fn routing_findings(
    frontmatter: &std::collections::HashMap<String, String>,
    routes: Option<&serde_json::Value>,
) -> (Vec<String>, Vec<String>) {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let route_alias = frontmatter.get("route_alias");

    if let Some(profile) = frontmatter.get("model_profile") {
        if profile.is_empty()
            || !profile
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        {
            errors.push(format!(
                "Invalid model_profile '{}': only alphanumeric, dash, underscore, dot allowed",
                profile
            ));
        }
        if route_alias.is_some() {
            warnings.push(
                "route_alias is legacy and not stored by the hub; model_profile applies"
                    .to_string(),
            );
        }
        return (errors, warnings);
    }

    let Some(route_alias) = route_alias else {
        return (errors, warnings);
    };
    warnings.push(format!(
        "route_alias '{}' is legacy: the hub binds the actor to the Model Profile \
         with the same slug; set model_profile instead",
        route_alias
    ));
    if let Some(map) = routes.and_then(|r| r.as_object()) {
        match map.get(route_alias.as_str()) {
            None => warnings.push(format!(
                "route_alias '{}' not found in model route catalog",
                route_alias
            )),
            Some(route)
                if route.get("lifecycle_status").and_then(|s| s.as_str()) == Some("deprecated") =>
            {
                warnings.push(format!(
                    "route_alias '{}' references a deprecated route",
                    route_alias
                ))
            }
            Some(_) => {}
        }
    }
    (errors, warnings)
}

/// Build the import entry for one actor file. `fallback_slug` (the file
/// stem) is used when the frontmatter has no `slug`.
fn import_entry(content: &str, fallback_slug: &str) -> nexus_core::api::ActorImportEntry {
    let (frontmatter, body) = parse_frontmatter(content);
    nexus_core::api::ActorImportEntry {
        slug: frontmatter
            .get("slug")
            .cloned()
            .unwrap_or_else(|| fallback_slug.to_string()),
        name: frontmatter
            .get("name")
            .cloned()
            .unwrap_or_else(|| "Unnamed".to_string()),
        role: frontmatter
            .get("role")
            .cloned()
            .unwrap_or_else(|| "agent".to_string()),
        description: frontmatter.get("description").cloned(),
        model_routing: frontmatter.get("model_routing").cloned(),
        route_alias: frontmatter.get("route_alias").cloned(),
        model_profile: frontmatter.get("model_profile").cloned(),
        profile_body: Some(body.to_string()),
    }
}

/// Export actor configuration for a target format.
pub async fn export(
    api_url: &str,
    target: &str,
    cli_project_id: Option<&str>,
) -> anyhow::Result<()> {
    let workspace = std::env::current_dir()?;
    let project_id = config::resolve_project_id(cli_project_id, Some(&workspace))?;

    let token = resolve_token().ok_or_else(|| {
        anyhow::anyhow!("No authentication token found. Run 'nexus login' first.")
    })?;

    let client = NexusClient::new(api_url, Some(token))?;
    let response = client.export_actors(&project_id, target).await?;

    match target {
        "opencode" => {
            if let Some(ref agents) = response.opencode_agents {
                let json = serde_json::to_string_pretty(agents)?;
                println!("{}", json);
            } else {
                println!(
                    "   {} No opencode agent configuration available.",
                    style("·").dim()
                );
            }
        }
        "claude" => {
            for warning in &response.warnings {
                eprintln!("   {} {warning}", style("!").bold().yellow());
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&claude_export_json(&response))?
            );
        }
        _ => {
            anyhow::bail!(
                "Unsupported export target: '{}'. Use 'opencode' or 'claude'.",
                target
            );
        }
    }

    Ok(())
}

/// The `--target claude` output: what `nexus pull` would render for Claude
/// Code (subagent files, lane actors and the main-thread agent).
fn claude_export_json(response: &nexus_core::api::ActorExportResponse) -> serde_json::Value {
    serde_json::json!({
        "claude_agents": response.claude_agents,
        "claude_lane_actors": response.claude_lane_actors,
        "claude_main_agent": response.claude_main_agent,
        "count": response.count,
    })
}

/// Trigger avatar regeneration for an actor.
pub async fn avatar_generate(
    api_url: &str,
    slug: &str,
    cli_project_id: Option<&str>,
) -> anyhow::Result<()> {
    let workspace = std::env::current_dir()?;
    let project_id = config::resolve_project_id(cli_project_id, Some(&workspace))?;

    let token = resolve_token().ok_or_else(|| {
        anyhow::anyhow!("No authentication token found. Run 'nexus login' first.")
    })?;

    let client = NexusClient::new(api_url, Some(token))?;
    let response = client.generate_actor_avatar(&project_id, slug).await?;

    println!(
        "   {} Avatar regenerated for '{}'",
        style("+").bold().green(),
        slug
    );

    if let Some(ref avatar) = response.avatar {
        if let Some(ref url) = avatar.url {
            println!("   URL: {}", style(url).dim());
        }
    }
    if let Some(ref msg) = response.message {
        println!("   {}", msg);
    }

    Ok(())
}

/// Reset actor avatar to DiceBear default.
pub async fn avatar_reset(
    api_url: &str,
    slug: &str,
    cli_project_id: Option<&str>,
) -> anyhow::Result<()> {
    let workspace = std::env::current_dir()?;
    let project_id = config::resolve_project_id(cli_project_id, Some(&workspace))?;

    let token = resolve_token().ok_or_else(|| {
        anyhow::anyhow!("No authentication token found. Run 'nexus login' first.")
    })?;

    let client = NexusClient::new(api_url, Some(token))?;
    let response = client.reset_actor_avatar(&project_id, slug).await?;

    println!(
        "   {} Avatar reset to DiceBear default for '{}'",
        style("+").bold().green(),
        slug
    );

    if let Some(ref avatar) = response.avatar {
        if let Some(ref url) = avatar.url {
            println!("   URL: {}", style(url).dim());
        }
    }
    if let Some(ref msg) = response.message {
        println!("   {}", msg);
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Frontmatter parser (simple YAML key: value from --- delimited block)
// ---------------------------------------------------------------------------

/// The text of a frontmatter value: a quoted scalar without its quotes and
/// escapes, anything else as written.
fn scalar_text(raw: &str) -> String {
    if raw.starts_with(['"', '\'']) {
        if let Ok([Yaml::String(text)]) = YamlLoader::load_from_str(raw).as_deref() {
            return text.clone();
        }
    }
    raw.to_string()
}

/// `value` as a YAML scalar: plain when YAML reads it back as the same text,
/// double-quoted otherwise.
fn yaml_scalar(value: &str) -> String {
    match YamlLoader::load_from_str(value).as_deref() {
        Ok([Yaml::String(text)]) if text == value => value.to_string(),
        _ => super::claude_render::yaml_escape(value),
    }
}

/// Parse YAML frontmatter from a Markdown file.
///
/// Returns a map of key-value pairs and the remaining body text. Nested keys
/// are stored with their parent path (`routing.route_alias`), list items are
/// skipped. The hub's export shape (`display_name`, `title`, nested
/// `routing.route_alias` and `routing.model_profile`) is mapped onto the flat
/// fields (`name`, `role`, `route_alias`, `model_profile`) when those are
/// missing, so both shapes validate and import alike.
fn parse_frontmatter(content: &str) -> (std::collections::HashMap<String, String>, &str) {
    let mut map = std::collections::HashMap::new();

    let trimmed = content.trim_start();
    if !trimmed.starts_with("---") {
        return (map, content);
    }

    // Find the closing ---
    let after_first = &trimmed[3..].trim_start_matches(['\r', '\n']);
    let Some(end) = after_first.find("\n---") else {
        return (map, content);
    };

    let frontmatter_block = &after_first[..end];
    // The rest of the closing line, then empty lines; a leading list marker
    // belongs to the body.
    let body_start = after_first[end + 4..]
        .trim_start_matches('-')
        .trim_start_matches(['\r', '\n']);

    // (indent, key) of the enclosing mappings.
    let mut parents: Vec<(usize, String)> = Vec::new();
    for raw in frontmatter_block.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("- ") || line == "-" {
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        while parents.last().is_some_and(|(i, _)| *i >= indent) {
            parents.pop();
        }
        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim();
            let value = value.trim();
            if key.is_empty() {
                continue;
            }
            let path = parents
                .iter()
                .map(|(_, k)| k.as_str())
                .chain(std::iter::once(key))
                .collect::<Vec<_>>()
                .join(".");
            if value.is_empty() {
                parents.push((indent, key.to_string()));
            } else {
                map.insert(path, scalar_text(value));
            }
        }
    }

    for (flat, alias) in [
        ("name", "display_name"),
        ("role", "title"),
        ("route_alias", "routing.route_alias"),
        ("model_profile", "routing.model_profile"),
    ] {
        if !map.contains_key(flat) {
            if let Some(v) = map.get(alias).cloned() {
                map.insert(flat.to_string(), v);
            }
        }
    }

    (map, body_start)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -- parse_frontmatter tests --

    #[test]
    fn test_parse_frontmatter_valid() {
        let content = "---\nslug: my-agent\nname: My Agent\nrole: developer\n---\n\n# Profile\n\nHello world.\n";
        let (fm, body) = parse_frontmatter(content);
        assert_eq!(fm.get("slug").unwrap(), "my-agent");
        assert_eq!(fm.get("name").unwrap(), "My Agent");
        assert_eq!(fm.get("role").unwrap(), "developer");
        assert!(body.contains("# Profile"));
        assert!(body.contains("Hello world."));
    }

    #[test]
    fn test_parse_frontmatter_no_frontmatter() {
        let content = "# Just a markdown file\n\nNo frontmatter here.\n";
        let (fm, body) = parse_frontmatter(content);
        assert!(fm.is_empty());
        assert_eq!(body, content);
    }

    #[test]
    fn test_parse_frontmatter_empty_values_skipped() {
        let content = "---\nslug: my-agent\nempty_field:\nrole: agent\n---\n\nBody.\n";
        let (fm, _body) = parse_frontmatter(content);
        assert_eq!(fm.get("slug").unwrap(), "my-agent");
        assert_eq!(fm.get("role").unwrap(), "agent");
        assert!(!fm.contains_key("empty_field"));
    }

    #[test]
    fn test_parse_frontmatter_comments_ignored() {
        let content = "---\n# This is a comment\nslug: test\nname: Test Agent\n---\n\nBody.\n";
        let (fm, _body) = parse_frontmatter(content);
        assert_eq!(fm.len(), 2);
        assert_eq!(fm.get("slug").unwrap(), "test");
        assert_eq!(fm.get("name").unwrap(), "Test Agent");
    }

    #[test]
    fn test_parse_frontmatter_colon_in_value() {
        let content = "---\nslug: my-agent\ndescription: A description: with colon\n---\n\nBody.\n";
        let (fm, _body) = parse_frontmatter(content);
        assert_eq!(fm.get("slug").unwrap(), "my-agent");
        assert_eq!(fm.get("description").unwrap(), "A description: with colon");
    }

    #[test]
    fn test_parse_frontmatter_unclosed_returns_raw() {
        let content = "---\nslug: my-agent\nname: Test\n";
        let (fm, body) = parse_frontmatter(content);
        assert!(fm.is_empty());
        assert_eq!(body, content);
    }

    #[test]
    fn test_parse_frontmatter_with_route_alias() {
        let content =
            "---\nslug: coder\nname: Coder\nrole: developer\nroute_alias: fast-model\n---\n\nDoes coding.\n";
        let (fm, body) = parse_frontmatter(content);
        assert_eq!(fm.get("slug").unwrap(), "coder");
        assert_eq!(fm.get("route_alias").unwrap(), "fast-model");
        assert!(body.contains("Does coding."));
    }

    #[test]
    fn test_parse_frontmatter_leading_whitespace() {
        let content = "\n\n---\nslug: test\n---\n\nBody.\n";
        let (fm, _body) = parse_frontmatter(content);
        assert_eq!(fm.get("slug").unwrap(), "test");
    }

    #[test]
    fn test_parse_frontmatter_hub_export_shape() {
        let content = [
            "---",
            "id: actor-spark-coder",
            "slug: spark-coder",
            "display_name: Spark Coder",
            "title: Local coder",
            "mode: subagent",
            "domains:",
            "  - backend",
            "routing:",
            "  route_alias: local-coder-main",
            "  local_allowed: true",
            "avatar:",
            "  provider: dicebear",
            "export_targets:",
            "  opencode:",
            "    enabled: true",
            "    mode: primary",
            "---",
            "",
            "# Spark Coder",
            "",
        ]
        .join("\n");
        let (fm, body) = parse_frontmatter(&content);

        assert_eq!(fm.get("name").unwrap(), "Spark Coder");
        assert_eq!(fm.get("role").unwrap(), "Local coder");
        assert_eq!(fm.get("route_alias").unwrap(), "local-coder-main");
        // Nested keys no longer overwrite top-level ones.
        assert_eq!(fm.get("mode").unwrap(), "subagent");
        assert_eq!(fm.get("export_targets.opencode.mode").unwrap(), "primary");
        assert!(!fm.contains_key("provider"));
        assert!(body.starts_with("# Spark Coder"));
    }

    fn hub_profile_file() -> String {
        [
            "---",
            "slug: spark-coder",
            "display_name: Spark Coder",
            "title: Local coder",
            "routing:",
            "  model_profile: coding",
            "---",
            "",
            "# Spark Coder",
            "",
        ]
        .join("\n")
    }

    #[test]
    fn test_parse_frontmatter_maps_nested_model_profile() {
        let (fm, _) = parse_frontmatter(&hub_profile_file());
        assert_eq!(fm.get("model_profile").unwrap(), "coding");
        assert!(!fm.contains_key("route_alias"));
    }

    #[test]
    fn test_import_entry_sends_model_profile() {
        let entry = import_entry(&hub_profile_file(), "fallback");
        assert_eq!(entry.slug, "spark-coder");
        assert_eq!(entry.name, "Spark Coder");
        assert_eq!(entry.model_profile.as_deref(), Some("coding"));
        assert!(entry.route_alias.is_none());
        let json = serde_json::to_value(&entry).unwrap();
        assert_eq!(json["model_profile"], "coding");
    }

    #[test]
    fn test_import_entry_omits_missing_model_profile() {
        let entry = import_entry("---\nroute_alias: fast\n---\nBody\n", "coder");
        assert_eq!(entry.slug, "coder");
        assert_eq!(entry.route_alias.as_deref(), Some("fast"));
        let json = serde_json::to_value(&entry).unwrap();
        assert!(json.get("model_profile").is_none());
    }

    #[test]
    fn test_import_response_reports_unbound_profiles() {
        let resp: nexus_core::api::ActorImportResponse = serde_json::from_value(serde_json::json!({
            "action": "actor_import", "project_id": "p", "imported": 2,
            "unbound_profiles": [{"slug": "coder", "model_profile": "missing"}, {"slug": "lead"}]
        }))
        .unwrap();
        let lines = unbound_warnings(&resp.unbound_profiles);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("coder: model profile 'missing'"));
        assert!(lines[1].starts_with("lead: no model profile"));

        let old: nexus_core::api::ActorImportResponse = serde_json::from_value(
            serde_json::json!({"action": "actor_import", "project_id": "p", "imported": 1}),
        )
        .unwrap();
        assert!(old.unbound_profiles.is_empty());
    }

    fn fm(pairs: &[(&str, &str)]) -> std::collections::HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn test_routing_findings_model_profile_is_valid() {
        let (errors, warnings) = routing_findings(&fm(&[("model_profile", "coding")]), None);
        assert!(errors.is_empty());
        assert!(warnings.is_empty());
    }

    #[test]
    fn test_routing_findings_rejects_bad_model_profile() {
        let (errors, _) = routing_findings(&fm(&[("model_profile", "a b")]), None);
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn test_routing_findings_route_alias_only_warns() {
        let routes = serde_json::json!({"fast": {"lifecycle_status": "deprecated"}});
        let (errors, warnings) = routing_findings(&fm(&[("route_alias", "fast")]), Some(&routes));
        assert!(errors.is_empty());
        assert_eq!(warnings.len(), 2);
        assert!(warnings[0].contains("legacy"));
        assert!(warnings[1].contains("deprecated"));

        let (errors, warnings) =
            routing_findings(&fm(&[("route_alias", "missing")]), Some(&routes));
        assert!(errors.is_empty());
        assert!(warnings[1].contains("not found"));
    }

    #[test]
    fn test_routing_findings_model_profile_wins_over_route_alias() {
        let (errors, warnings) = routing_findings(
            &fm(&[("model_profile", "coding"), ("route_alias", "fast")]),
            None,
        );
        assert!(errors.is_empty());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("model_profile applies"));
    }

    #[test]
    fn test_normalize_keeps_model_profile() {
        let dir = std::env::temp_dir().join("nexus-actors-test-normalize-profile");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let file = dir.join("spark-coder.md");
        fs::write(&file, hub_profile_file()).unwrap();
        normalize(file.to_str().unwrap()).unwrap();

        let result = fs::read_to_string(&file).unwrap();
        assert!(result.contains("model_profile: coding"));
        assert!(result.contains("name: Spark Coder"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_parse_frontmatter_flat_fields_win_over_hub_aliases() {
        let content = "---\nslug: a\nname: Flat\ndisplay_name: Hub\nrole: dev\ntitle: T\n---\n";
        let (fm, _) = parse_frontmatter(content);
        assert_eq!(fm.get("name").unwrap(), "Flat");
        assert_eq!(fm.get("role").unwrap(), "dev");
    }

    #[test]
    fn test_parse_frontmatter_decodes_quoted_values() {
        let content = "---\nslug: \"coder\"\nname: 'It''s: me'\ndescription: \"a \\\"b\\\" \\u00fc\"\nrole: \"open\n---\n\n- first\n- second\n";
        let (fm, body) = parse_frontmatter(content);
        assert_eq!(fm.get("slug").unwrap(), "coder");
        assert_eq!(fm.get("name").unwrap(), "It's: me");
        assert_eq!(fm.get("description").unwrap(), "a \"b\" \u{fc}");
        // Not a valid scalar: as written.
        assert_eq!(fm.get("role").unwrap(), "\"open");
        assert_eq!(body, "- first\n- second\n");
    }

    #[test]
    fn test_normalize_keeps_values_and_body_when_repeated() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("coder.md");
        let source = "---\nslug: coder\nname: \"Lead: Backend\"\nrole: dev\ndescription: 'He said \"no\" # twice'\n---\n- first\n";
        fs::write(&file, source).unwrap();
        let path = file.to_str().unwrap();
        normalize(path).unwrap();
        let once = fs::read_to_string(&file).unwrap();
        assert!(
            once.contains("slug: coder\n") && once.ends_with("---\n\n- first\n"),
            "{once}"
        );
        let (before, _) = parse_frontmatter(source);
        let (after, _) = parse_frontmatter(&once);
        for key in ["slug", "name", "role", "description"] {
            assert_eq!(before.get(key), after.get(key));
        }
        normalize(path).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), once);
    }

    // -- normalize tests --

    #[test]
    fn test_normalize_creates_frontmatter() {
        let dir = std::env::temp_dir().join("nexus-actors-test-normalize");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let file = dir.join("my-agent.md");
        fs::write(&file, "# My Agent\n\nJust a plain profile.\n").unwrap();

        normalize(file.to_str().unwrap()).unwrap();

        let result = fs::read_to_string(&file).unwrap();
        assert!(result.starts_with("---\n"));
        assert!(result.contains("slug: my-agent"));
        assert!(result.contains("name: my-agent"));
        assert!(result.contains("role: agent"));
        assert!(result.contains("source: nexus-platform"));
        assert!(result.contains("# My Agent"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_normalize_preserves_existing_frontmatter() {
        let dir = std::env::temp_dir().join("nexus-actors-test-normalize-existing");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let file = dir.join("coder.md");
        let input = "---\nslug: coder\nname: The Coder\nrole: developer\ndescription: Writes code\nroute_alias: opus-4\n---\n\n# Profile Body\n";
        fs::write(&file, input).unwrap();

        normalize(file.to_str().unwrap()).unwrap();

        let result = fs::read_to_string(&file).unwrap();
        assert!(result.contains("slug: coder"));
        assert!(result.contains("name: The Coder"));
        assert!(result.contains("role: developer"));
        assert!(result.contains("description: Writes code"));
        assert!(result.contains("route_alias: opus-4"));
        assert!(result.contains("source: nexus-platform"));
        assert!(result.contains("# Profile Body"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_claude_export_json_keeps_hub_shapes() {
        let response: nexus_core::api::ActorExportResponse = serde_json::from_value(
            serde_json::json!({
                "action": "actor_export",
                "project_id": "00000000-0000-4000-8000-000000000001",
                "target": "claude",
                "claude_agents": [
                    {"slug": "lead", "path": ".claude/agents/lead.md", "body": "---\nname: lead\n---\n"}
                ],
                "claude_lane_actors": [
                    {"slug": "coder", "profile_slug": "coder-long", "body": "Writes code."}
                ],
                "claude_main_agent": "lead",
                "warnings": ["actor x has no profile"],
                "count": 2
            }),
        )
        .unwrap();
        assert_eq!(response.warnings, vec!["actor x has no profile"]);
        let out = claude_export_json(&response);
        assert_eq!(out["claude_agents"][0]["path"], ".claude/agents/lead.md");
        assert_eq!(out["claude_lane_actors"][0]["profile_slug"], "coder-long");
        assert!(out["claude_lane_actors"][0].get("context_window").is_none());
        assert_eq!(out["claude_main_agent"], "lead");
        assert_eq!(out["count"], 2);
    }

    #[test]
    fn test_claude_export_json_without_claude_fields() {
        // An opencode-only hub answer still parses; the claude lists are empty.
        let response: nexus_core::api::ActorExportResponse = serde_json::from_value(
            serde_json::json!({"action": "actor_export", "project_id": "p", "count": 0}),
        )
        .unwrap();
        let out = claude_export_json(&response);
        assert_eq!(out["claude_agents"], serde_json::json!([]));
        assert!(out["claude_main_agent"].is_null());
    }

    #[test]
    fn test_normalize_nonexistent_file_errors() {
        let result = normalize("/tmp/nexus-does-not-exist-xyz.md");
        assert!(result.is_err());
    }
}
