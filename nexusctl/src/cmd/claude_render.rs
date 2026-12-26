//! Claude Code renderer.
//!
//! Generates native Claude Code project artifacts from the same canonical
//! skill and actor data the OpenCode renderer already consumes:
//!
//! - `CLAUDE.md` (project root, thin wrapper)
//! - `.claude/settings.json` (Claude runtime behavior only, no secrets)
//! - `.claude/skills/<canonical-id>/SKILL.md` (one dir per Nexus skill)
//! - `.claude/agents/<slug>.md` (one file per assigned actor)
//!
//! `.mcp.json` (project root) is written separately by the shared MCP
//! writer (`write_mcp_configs` in `init.rs` / `pull.rs`) per the
//! agreed path layout.
//!
//! This module is purely additive: it never touches the OpenCode
//! projection (`opencode.json`, `.opencode/`) or the `agentic_root`-relative
//! canonical paths (`<agentic_root>/skills/`, `<agentic_root>/actors/`).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use console::style;
use nexus_core::api::{
    ClaudeAgentFile, ClaudeHookAdapter, ClaudeLaneActor, ClaudeSettingsSpec, ExportedActorFile,
    ExportedAgentFile, ExportedSkill,
};

use super::ccx;

/// Map a canonical Nexus skill ID to the public Claude Code command
/// namespace. Legacy `nx-*` skill IDs are migrated to `nexus-*`
/// (canonical command identity); IDs already in the `nexus-*`
/// namespace pass through unchanged.
pub fn canonical_claude_skill_id(skill_id: &str) -> String {
    match skill_id.strip_prefix("nx-") {
        Some(rest) => format!("nexus-{}", rest),
        None => skill_id.to_string(),
    }
}

/// Strip a leading YAML frontmatter block (`---\n...\n---`) from `body`, if
/// present.
///
/// `ExportedSkill.body` (and agent-file bodies) already come back from the
/// backend with their own frontmatter block baked in (nexus-app's own
/// `stripFrontmatter()`, `src/lib/skill-frontmatter.ts`). Every local writer
/// in this CLI (`write_claude_skill` here, and `write_skill` in
/// `init.rs`/`pull.rs`) rebuilds its own frontmatter around `body`, using
/// this side's canonicalized `skill_id` for Claude Code, plus fields the
/// backend's copy may not carry, so the backend's block must be removed
/// first, or it is duplicated verbatim underneath the local one
/// (confirmed live: a `.nexus/skills/nx-init/
/// SKILL.md` in this very repo carried two stacked frontmatter blocks
/// before this fix).
///
/// Only strips a block that starts at the very beginning of `body` (after
/// leading whitespace) with a `---` line and closes with another `---`
/// line; returns `body` unchanged otherwise (no frontmatter, or a body that
/// merely contains a `---` horizontal rule further down).
pub(crate) fn strip_frontmatter(body: &str) -> &str {
    let trimmed = body.trim_start();
    // Delimiter lines may end in LF or CRLF.
    let Some(after_open) = trimmed
        .strip_prefix("---\n")
        .or_else(|| trimmed.strip_prefix("---\r\n"))
    else {
        return body;
    };
    // The closing delimiter is a whole line (not "----" or "--- foo").
    let mut end = 0;
    for line in after_open.split_inclusive('\n') {
        end += line.len();
        let text = line.strip_suffix('\n').unwrap_or(line);
        if text.strip_suffix('\r').unwrap_or(text) == "---" {
            return after_open[end..].trim_start_matches(['\r', '\n']);
        }
    }
    body
}

/// Write a single skill as a native Claude Code project skill:
/// `.claude/skills/<canonical-id>/SKILL.md` (+ any resource files).
/// The directory name becomes the `/<canonical-id>` slash-command in
/// Claude Code (project skill directory names are command names).
/// Returns whether any file was written (unchanged files are left alone)
/// and the `(path, content)` pairs now on disk: a path that fails
/// `safe_target` is neither written nor returned.
pub fn write_claude_skill(
    target: &Path,
    skill: &ExportedSkill,
) -> anyhow::Result<(bool, Vec<(String, String)>)> {
    let mut written = false;
    let mut files = Vec::new();
    for (rel, content) in render_claude_skill_files(skill) {
        if !super::pull::safe_target(target, &rel) {
            continue;
        }
        let path = target.join(&rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        written |= write_if_changed(&path, &content)?;
        files.push((rel, content));
    }
    Ok((written, files))
}

/// The files [`write_claude_skill`] writes for `skill`, as
/// `(workspace-relative path, content)` pairs: `SKILL.md` first, then the
/// resource files.
pub fn render_claude_skill_files(skill: &ExportedSkill) -> Vec<(String, String)> {
    let canonical_id = canonical_claude_skill_id(&skill.skill_id);
    let skill_dir = format!(".claude/skills/{canonical_id}");

    let raw_body = skill
        .body
        .as_deref()
        .unwrap_or("<!-- No skill body defined -->");
    let body = strip_frontmatter(raw_body);

    let content = format!(
        r#"---
skill_id: {skill_id}
name: {name}
description: {description}
version: {version}
command_slug: {command_slug}
{invocation}source: nexus-platform
---

{body}
"#,
        skill_id = canonical_id,
        // The directory id: Claude Code expects lowercase-hyphen names; the
        // description carries the meaning.
        name = canonical_id,
        description = yaml_escape(skill.description.as_deref().unwrap_or("")),
        version = skill.version,
        command_slug = yaml_plain_or_quoted(skill.command_slug.as_deref().unwrap_or("none")),
        invocation = invocation_frontmatter(skill),
        body = body,
    );

    let mut files = vec![(format!("{skill_dir}/SKILL.md"), content)];
    for res in &skill.resources {
        // Sanitize filename: prevent directory traversal.
        let filename = res.filename.replace(['/', '\\'], "_");
        // Reserved in any case: on a case-insensitive filesystem
        // `skill.md` would overwrite the generated `SKILL.md`.
        if filename.is_empty() || filename.eq_ignore_ascii_case("SKILL.md") {
            continue;
        }
        files.push((format!("{skill_dir}/{filename}"), res.body.clone()));
    }
    files
}

/// `disable-model-invocation: true` (plus newline) for a user-invoked skill
/// (`invocation == "user"`): Claude
/// Code then only runs it when the user calls `/<skill>`. Empty otherwise.
/// The server's own body frontmatter is stripped, so the key has to be
/// rendered here.
pub fn invocation_frontmatter(skill: &ExportedSkill) -> &'static str {
    if skill.user_invoked() {
        "disable-model-invocation: true\n"
    } else {
        ""
    }
}

/// Write `content` to `path` unless it already has exactly that content.
/// Returns `true` if the file was written.
fn write_if_changed(path: &Path, content: &str) -> anyhow::Result<bool> {
    if fs::read(path).is_ok_and(|c| c == content.as_bytes()) {
        return Ok(false);
    }
    fs::write(path, content)?;
    Ok(true)
}

/// Quote and escape a string as one YAML double-quoted scalar for the
/// frontmatter templates in this file: line breaks and control characters
/// are escaped, so the value stays on one line and parses back unchanged.
/// Skill descriptions are free text and may contain `:` or other
/// characters that break an unquoted YAML scalar;
/// `name`/`version`/`command_slug` are left unquoted to match the existing,
/// already-shipped template style.
pub(crate) fn yaml_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // Other control characters, line and paragraph separators and
            // the BOM are not allowed (or not kept) literally in a YAML
            // double-quoted scalar.
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}') => {
                let code = c as u32;
                if code <= 0xff {
                    out.push_str(&format!("\\x{code:02X}"));
                } else {
                    out.push_str(&format!("\\u{code:04X}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A server-supplied identifier (e.g. `command_slug`) for the frontmatter:
/// unquoted when it is a plain name (the shipped style), otherwise quoted
/// with line breaks removed, so it can never add frontmatter keys such as
/// `allowed-tools`.
pub(crate) fn yaml_plain_or_quoted(value: &str) -> String {
    if !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | ':'))
    {
        value.to_string()
    } else {
        yaml_escape(&value.replace(['\n', '\r'], " "))
    }
}

/// Derive an actor slug from an `ExportedAgentFile`'s `target_path`, if that
/// file lives directly under an `.../actors/` directory (e.g.
/// `.nexus/actors/technical-project-manager.md` -> `technical-project-manager`).
///
/// Some backend versions deliver actor-based project actors exclusively
/// through the generic `agent_files` list (with `target_path` already
/// pointing at `<agentic_root>/actors/<slug>.md`) rather than through the
/// dedicated `actors` field on the af_export response: the dedicated field
/// can be empty even when actors are assigned (seen with
/// actor_based + claude-cli projects reported empty
/// `.claude/agents/` despite `.nexus/actors/*.md` rendering correctly via
/// this exact `agent_files` path). Both sources must be considered.
pub fn actor_slug_from_agent_file(target_path: &str) -> Option<String> {
    let path = Path::new(target_path);
    if path.extension().and_then(|e| e.to_str()) != Some("md") {
        return None;
    }
    let parent_is_actors = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n == "actors")
        .unwrap_or(false);
    if !parent_is_actors {
        return None;
    }
    path.file_stem().map(|s| s.to_string_lossy().to_string())
}

/// What the backend sends for `.claude/agents/` beyond the raw actor files.
#[derive(Debug, Clone, Copy, Default)]
pub struct ClaudeAgentInputs<'a> {
    /// `claude_agents`: ready subagents; when present they replace the raw
    /// actor markdown.
    pub claude_agents: Option<&'a [ClaudeAgentFile]>,
    /// `claude_lane_actors`: never written as subagents; each gets a thin
    /// delegate unless the project is restricted.
    pub lane_actors: &'a [ClaudeLaneActor],
    /// Gateway classification is restricted: no delegates.
    pub restricted: bool,
    /// The inputs come from a successful export. Only then are recorded
    /// delegates of actors it no longer lists withdrawn.
    pub export_ok: bool,
}

impl<'a> ClaudeAgentInputs<'a> {
    /// The inputs from an af_export response (empty without one).
    pub fn from_export(export: Option<&'a nexus_core::api::AgentFileExportResponse>) -> Self {
        let Some(e) = export else {
            return Self::default();
        };
        ClaudeAgentInputs {
            claude_agents: e.claude_agents.as_deref(),
            lane_actors: e.claude_lane_actors.as_deref().unwrap_or_default(),
            restricted: is_restricted_classification(e.effective_gateway_classification.as_deref()),
            export_ok: true,
        }
    }
}

/// Whether a gateway classification (`public`, `internal`, `confidential`,
/// `restricted`) is restricted. Missing means not restricted.
pub fn is_restricted_classification(classification: Option<&str>) -> bool {
    classification.is_some_and(|c| c.trim().eq_ignore_ascii_case("restricted"))
}

/// Write the actors as native Claude Code subagent definitions:
/// `.claude/agents/<slug>.md` (see [`claude_agent_files`]). A
/// gateway-lane actor's file that pull wrote earlier and that is not
/// rendered anymore (restricted project) is removed when unmodified.
/// Returns the `(path, content)` pairs written.
pub fn write_claude_agents(
    target: &Path,
    agentic_root: &str,
    actors: &[ExportedActorFile],
    agent_files: &[ExportedAgentFile],
    inputs: &ClaudeAgentInputs,
) -> anyhow::Result<Vec<(String, String)>> {
    let files = claude_agent_files(actors, agent_files, inputs);
    remove_stale_lane_agents(
        target,
        agentic_root,
        inputs.lane_actors,
        inputs.export_ok,
        &files,
    )?;
    if files.is_empty() {
        return Ok(Vec::new());
    }

    super::pull::validate_agent_file_target_path(target, ".claude/agents")?;
    let agents_dir = target.join(".claude").join("agents");
    fs::create_dir_all(&agents_dir)?;

    let mut written = Vec::new();
    for (rel, body) in files {
        if !super::pull::safe_target(target, &rel) {
            continue;
        }
        fs::write(target.join(&rel), &body)?;
        written.push((rel, body));
    }
    Ok(written)
}

/// Remove `.claude/agents/<slug>.md` of gateway-lane actors that are not
/// rendered, when the file is unchanged since pull wrote it.
fn remove_stale_lane_agents(
    target: &Path,
    agentic_root: &str,
    lane_actors: &[ClaudeLaneActor],
    export_ok: bool,
    rendered: &[(String, String)],
) -> anyhow::Result<()> {
    let recorded = super::pull::load_pull_manifest(target, agentic_root);
    // The current lane actors, and delegates pull recorded earlier for
    // actors the export no longer lists (dropped together with a
    // restriction): those only when the file still is a delegate.
    let mut candidates: Vec<(String, bool)> = lane_actors
        .iter()
        .map(|a| (format!(".claude/agents/{}.md", a.slug), false))
        .collect();
    for rel in recorded.keys().filter(|_| export_ok) {
        let is_agent = rel
            .strip_prefix(".claude/agents/")
            .is_some_and(|f| f.ends_with(".md") && !f.contains('/'));
        if is_agent && !candidates.iter().any(|(c, _)| c == rel) {
            candidates.push((rel.clone(), true));
        }
    }
    let mut removed = Vec::new();
    for (rel, only_delegate) in candidates {
        if rendered.iter().any(|(p, _)| *p == rel) || !super::pull::safe_target(target, &rel) {
            continue;
        }
        let Ok(local) = fs::read(target.join(&rel)) else {
            continue;
        };
        if only_delegate {
            let slug = &rel[".claude/agents/".len()..rel.len() - ".md".len()];
            if local != lane_delegate(slug).as_bytes() {
                continue;
            }
        }
        if recorded.get(&rel).map(String::as_str)
            == Some(nexus_core::hash::sha256_hex_bytes(&local).as_str())
        {
            fs::remove_file(target.join(&rel))?;
            removed.push(rel);
        }
    }
    if !removed.is_empty() {
        super::pull::remove_generated_records(target, agentic_root, |p| {
            removed.iter().any(|r| r == p)
        })?;
    }
    Ok(())
}

/// The files [`write_claude_agents`] writes, as `(workspace-relative path,
/// content)` pairs (`.claude/agents/<slug>.md`), one per actor slug.
///
/// With `claude_agents` from the backend those are the only subagents;
/// without it (older backends) the raw actor markdown is used, merged from
/// the `actors` field and `agent_files` entries under `.../actors/` (see
/// [`actor_slug_from_agent_file`]). Gateway-lane actors are never written
/// with their own profile: they get a thin delegate that runs
/// `nexus actors run <slug>`, or nothing on restricted projects.
pub fn claude_agent_files(
    actors: &[ExportedActorFile],
    agent_files: &[ExportedAgentFile],
    inputs: &ClaudeAgentInputs,
) -> Vec<(String, String)> {
    let is_lane = |slug: &str| inputs.lane_actors.iter().any(|a| a.slug == slug);
    let mut by_slug: BTreeMap<String, String> = BTreeMap::new();

    match inputs.claude_agents {
        Some(agents) => {
            for agent in agents {
                by_slug.insert(agent.slug.clone(), agent.body.clone());
            }
        }
        None => {
            for actor in actors {
                by_slug.insert(actor.slug.clone(), actor.body.clone());
            }
            for af in agent_files {
                if let Some(slug) = actor_slug_from_agent_file(&af.target_path) {
                    by_slug.entry(slug).or_insert_with(|| af.body.clone());
                }
            }
        }
    }
    by_slug.retain(|slug, _| !is_lane(slug) && safe_slug(slug));
    if !inputs.restricted {
        for actor in inputs.lane_actors.iter().filter(|a| safe_slug(&a.slug)) {
            by_slug.insert(actor.slug.clone(), lane_delegate(&actor.slug));
        }
    }

    by_slug
        .into_iter()
        .map(|(slug, body)| (format!(".claude/agents/{slug}.md"), body))
        .collect()
}

/// A slug that is a single path component.
fn safe_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        && slug != "."
        && slug != ".."
}

/// Thin subagent that hands the task to the actor's own Claude Code
/// process on the gateway lane; it does no work on the session model.
pub fn lane_delegate(slug: &str) -> String {
    format!(
        "---\n\
name: {slug}\n\
description: {desc}\n\
model: haiku\n\
tools: Bash\n\
---\n\
\n\
You are a thin delegate for the `{slug}` actor. Do not do the task yourself.\n\
\n\
Run it in the actor's own Claude Code process, which uses the project's\n\
local model through the Nexus gateway:\n\
\n\
```bash\n\
nexus actors run {slug} -p \"$(cat <<'NEXUS_TASK'\n\
<the complete task, with all context the actor needs>\n\
NEXUS_TASK\n\
)\"\n\
```\n\
\n\
Pass the task in full; the actor does not see this conversation. Return the\n\
command's output unchanged. If the command fails, report the error and stop.\n",
        desc = yaml_escape(&format!(
            "Delegates to the {slug} actor, which runs on a local model via the Nexus gateway. \
             The task and the result pass through the main session."
        )),
    )
}

/// Write the provider/model routing catalog consumed by the Claude Code
/// `routing-guard` plugin adapter (env var `NEXUS_ROUTING_GUARD_CATALOG_PATH`).
/// Sourced from `runtime_spec.model_routes`:
/// OpenCode's equivalent adapter reads the same data live from the SDK
/// (`client.config.providers()`), so Claude Code needs it materialized to
/// disk instead. Returns the workspace-relative path if written, `None` if
/// no `runtime_spec` (or no `model_routes` within it) was available.
pub fn write_routing_catalog(
    target: &Path,
    agentic_root: &str,
    runtime_spec: Option<&serde_json::Value>,
) -> anyhow::Result<Option<String>> {
    let Some(content) = routing_catalog_content(runtime_spec) else {
        return Ok(None);
    };
    let rel = format!("{agentic_root}/generated/routing-catalog.json");
    super::pull::validate_agent_file_target_path(target, &rel)?;
    let generated_dir = target.join(agentic_root).join("generated");
    fs::create_dir_all(&generated_dir)?;
    fs::write(generated_dir.join("routing-catalog.json"), &content)?;
    // Recorded, so the projection cleanup can tell it from a local edit.
    super::pull::record_generated_many(target, agentic_root, &[(rel.clone(), content)])?;
    Ok(Some(rel))
}

/// The routing catalog Nexus writes for `runtime_spec`, if any.
pub(crate) fn routing_catalog_content(runtime_spec: Option<&serde_json::Value>) -> Option<String> {
    let routes = runtime_spec?.get("model_routes")?;
    let content =
        serde_json::to_string_pretty(&serde_json::json!({ "model_routes": routes })).ok()?;
    Some(content + "\n")
}

/// The agent-routing table Nexus writes for `runtime_spec`, if any.
pub(crate) fn agent_routing_content(runtime_spec: Option<&serde_json::Value>) -> Option<String> {
    let rs = runtime_spec?;
    let actors = rs.get("actors");
    let primary_agents = rs.get("primary_agents");
    if actors.is_none() && primary_agents.is_none() {
        return None;
    }
    let content = serde_json::to_string_pretty(&serde_json::json!({
        "actors": actors.cloned().unwrap_or(serde_json::Value::Array(vec![])),
        "primary_agents": primary_agents.cloned().unwrap_or(serde_json::Value::Array(vec![])),
    }))
    .ok()?;
    Some(content + "\n")
}

/// Write the agent-routing table consumed by the Claude Code `routing-guard`
/// plugin adapter (env var `NEXUS_ROUTING_GUARD_AGENTS_PATH`).
/// Sourced from `runtime_spec.actors` and
/// `runtime_spec.primary_agents`: OpenCode's equivalent reads the live
/// agent-routing table from `client.app.agents()`. Returns the
/// workspace-relative path if written, `None` if `runtime_spec` had neither
/// field.
pub fn write_agent_routing(
    target: &Path,
    agentic_root: &str,
    runtime_spec: Option<&serde_json::Value>,
) -> anyhow::Result<Option<String>> {
    let Some(content) = agent_routing_content(runtime_spec) else {
        return Ok(None);
    };
    let rel = format!("{agentic_root}/generated/agent-routing.json");
    super::pull::validate_agent_file_target_path(target, &rel)?;
    let generated_dir = target.join(agentic_root).join("generated");
    fs::create_dir_all(&generated_dir)?;
    fs::write(generated_dir.join("agent-routing.json"), &content)?;
    super::pull::record_generated_many(target, agentic_root, &[(rel.clone(), content)])?;
    Ok(Some(rel))
}

/// Convert a Claude Code hook event name from PascalCase to kebab-case,
/// matching the adapters' own `process.argv[2]` subcommand contract
/// (confirmed against the adapter source:
/// `PostToolUse` -> `post-tool-use`, `PreCompact` -> `pre-compact`).
fn kebab_case_event(event: &str) -> String {
    let mut out = String::with_capacity(event.len() + 4);
    for (i, c) in event.chars().enumerate() {
        if c.is_uppercase() {
            if i != 0 {
                out.push('-');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether a hook adapter path is safe to write and to put into the hook
/// command (which Claude Code runs through a shell): inside the workspace
/// and only `[A-Za-z0-9._/-]`, so no quote or shell metacharacter.
fn safe_adapter_path(target: &Path, path: &str) -> bool {
    path.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
        && super::pull::safe_target(target, path)
}

/// Write each Claude Code hook adapter's bundled script to its
/// `target_path`. Platform-managed
/// generated code: always (re)written, matching how `.opencode/plugins/*.ts`
/// is kept in sync on every `nexus pull`. Returns the number of scripts
/// written.
pub fn write_claude_hook_adapters(
    target: &Path,
    adapters: &[ClaudeHookAdapter],
) -> anyhow::Result<usize> {
    let mut written = 0;
    for adapter in adapters {
        if !safe_adapter_path(target, &adapter.target_path) {
            continue;
        }
        let path = target.join(&adapter.target_path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, &adapter.body)?;
        written += 1;
    }
    Ok(written)
}

/// Whether `rel` names `.claude/settings.json`, which only the projection
/// merge writes: an agent file or CCX file for it is never written over it.
/// Also through a workspace-local alias: a symlinked parent directory or a
/// symlink to the file itself resolves to the same destination.
pub(crate) fn is_merged_settings_target(workspace: &Path, rel: &str) -> bool {
    if rel
        .trim_start_matches("./")
        .eq_ignore_ascii_case(".claude/settings.json")
    {
        return true;
    }
    let settings = workspace.join(".claude").join("settings.json");
    let path = workspace.join(rel);
    // The file (if it or its target exists) resolves to settings.json.
    if let (Ok(a), Ok(b)) = (fs::canonicalize(&path), fs::canonicalize(&settings)) {
        if a == b {
            return true;
        }
    }
    // A file not written yet: its directory resolves to `.claude`.
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    name.to_string_lossy().eq_ignore_ascii_case("settings.json")
        && matches!(
            (fs::canonicalize(parent), fs::canonicalize(workspace.join(".claude"))),
            (Ok(a), Ok(b)) if a == b
        )
}

/// `.claude/settings.json` for a merge: `{}` when the file does not exist,
/// `None` when it exists but is not a JSON object (a trailing comma, say).
/// Such a file is left untouched: rewriting it would drop the operator's
/// hooks and permission rules. A read error other than absence is an error.
pub(crate) fn load_settings_for_merge(path: &Path) -> anyhow::Result<Option<serde_json::Value>> {
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Some(serde_json::json!({})));
        }
        Err(e) => {
            return Err(anyhow::anyhow!("cannot read {}: {e}", path.display()));
        }
    };
    Ok(serde_json::from_slice::<serde_json::Value>(&raw)
        .ok()
        .filter(serde_json::Value::is_object))
}

/// Write `content` to `path` through a temporary file in the same
/// directory, so a failed write leaves the existing file intact. The
/// existing file's permissions are kept.
pub(crate) fn write_atomic(path: &Path, content: &[u8]) -> anyhow::Result<()> {
    use std::io::Write as _;
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("{} has no parent directory", path.display()))?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".nexus-write.")
        .suffix(".tmp")
        .tempfile_in(parent)?;
    tmp.write_all(content)?;
    tmp.as_file().sync_all()?;
    if let Ok(meta) = fs::metadata(path) {
        tmp.as_file().set_permissions(meta.permissions())?;
    }
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Write a merged `settings.json` value (pretty JSON, trailing newline).
fn write_settings(path: &Path, settings: &serde_json::Value) -> anyhow::Result<()> {
    write_atomic(
        path,
        (serde_json::to_string_pretty(settings)? + "\n").as_bytes(),
    )
}

/// The exact script a hook command runs: a shell word (split at
/// whitespace and `; & | ( ) < >`), quotes stripped, that is `script` or
/// ends in `/<script>`.
fn command_runs_script(command: &str, script: &str) -> bool {
    command
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')' | '<' | '>'))
        .any(|token| {
            let token = token.trim_matches(|c| c == '"' || c == '\'');
            token == script || token.strip_suffix(script).is_some_and(|p| p.ends_with('/'))
        })
}

/// Merge hook registrations for each adapter into `.claude/settings.json`'s
/// `hooks` block (see [`merge_claude_hooks_checked`] for the ownership
/// rules).
///
/// Idempotent, and safe against an operator-customized `settings.json`:
/// for each `(event, adapter)` pair a `{matcher, hooks: [...]}` entry is
/// appended unless that exact entry is in place or another entry already
/// runs the adapter script. Several plugins may register the same event
/// as independent array entries.
///
/// Returns `(appended, removed_plugin_names)`: the number of entries
/// appended, and the plugin names of adapters recorded in
/// `previous_hooks` (from the CCX lock) that are no longer in `adapters`.
/// For those, the entries Nexus inserted are removed while unchanged, and
/// the script under `.claude/hooks/` is deleted only if its content still
/// matches what Nexus wrote and no hook runs it any more.
///
/// The file is only rewritten when something was appended or removed.
#[cfg(test)]
pub fn merge_claude_hooks(
    target: &Path,
    adapters: &[ClaudeHookAdapter],
    previous_hooks: Option<&std::collections::BTreeMap<String, ccx::CcxLockHookEntry>>,
) -> anyhow::Result<(usize, Vec<String>)> {
    Ok(
        merge_claude_hooks_checked(target, adapters, previous_hooks)?
            .map(|m| (m.appended, m.removed_plugins))
            .unwrap_or_default(),
    )
}

/// What [`merge_claude_hooks_checked`] did.
#[derive(Debug, Default)]
pub(crate) struct HookMerge {
    pub appended: usize,
    pub removed_plugins: Vec<String>,
    /// Withdrawn adapters whose script stays (not deletable, or a hook
    /// still runs it): kept in the lock, so a later pull retries.
    pub retained: Vec<ccx::CcxLockHookEntry>,
    /// Per adapter `target_path`: the registrations to record. Those Nexus
    /// owns after the merge (inserted now, or recorded as inserted and
    /// still unchanged), plus unowned records of an older lock that were
    /// not taken over.
    pub owned: std::collections::BTreeMap<String, Vec<ccx::CcxLockHookRegistration>>,
}

/// The exact `settings.json` hook entry Nexus inserts for a registration.
fn generated_hook_entry(
    command: &str,
    matcher: Option<&str>,
    timeout: Option<u64>,
) -> serde_json::Value {
    let mut hook = serde_json::json!({
        "type": "command",
        "command": command,
    });
    if let Some(timeout) = timeout {
        hook["timeout"] = serde_json::json!(timeout);
    }
    let mut entry = serde_json::Map::new();
    if let Some(matcher) = matcher {
        entry.insert(
            "matcher".to_string(),
            serde_json::Value::String(matcher.to_string()),
        );
    }
    entry.insert("hooks".to_string(), serde_json::Value::Array(vec![hook]));
    serde_json::Value::Object(entry)
}

/// Remove the entries of a registration Nexus inserted, only where they
/// are still exactly as inserted. A record from an older lock (not marked
/// as inserted) or an entry the operator changed is left alone. Returns
/// the number of entries removed.
pub(crate) fn remove_owned_registration(
    hooks_obj: &mut serde_json::Map<String, serde_json::Value>,
    reg: &ccx::CcxLockHookRegistration,
) -> usize {
    if !reg.owned {
        return 0;
    }
    let Some(event_array) = hooks_obj.get_mut(&reg.event).and_then(|v| v.as_array_mut()) else {
        return 0;
    };
    let entry = generated_hook_entry(&reg.command, reg.matcher.as_deref(), reg.timeout);
    let before = event_array.len();
    event_array.retain(|item| *item != entry);
    before - event_array.len()
}

/// Whether any hook in a `settings.json` `hooks` block may run `script`,
/// decided before deleting it. Conservative: a command that names the
/// script's file name anywhere counts (`cd .claude/hooks && node x.mjs`
/// has no token with the full path).
pub(crate) fn any_hook_runs_script(settings: &serde_json::Value, script: &str) -> bool {
    let file_name = script.rsplit('/').next().unwrap_or(script);
    settings
        .get("hooks")
        .and_then(|h| h.as_object())
        .into_iter()
        .flat_map(|events| events.values())
        .filter_map(|entries| entries.as_array())
        .flatten()
        .filter_map(|entry| entry.get("hooks").and_then(|h| h.as_array()))
        .flatten()
        .filter_map(|hook| hook.get("command").and_then(|c| c.as_str()))
        .any(|command| command_runs_script(command, script) || command.contains(file_name))
}

/// `merge_claude_hooks`, or `None` when `settings.json` is not a valid
/// JSON object and nothing was merged (the hook lock record must then stay
/// as it is).
///
/// Ownership: the lock records only the registrations Nexus inserted.
/// Only those are removed later, and only while their entry is exactly as
/// inserted, so a backend matcher or timeout change replaces an unchanged
/// Nexus entry, while an entry the operator already had or has edited
/// stays. A registration recorded by an older CLI is taken over only when
/// the adapter still sends it and its entry is exactly the generated one.
pub(crate) fn merge_claude_hooks_checked(
    target: &Path,
    adapters: &[ClaudeHookAdapter],
    previous_hooks: Option<&std::collections::BTreeMap<String, ccx::CcxLockHookEntry>>,
) -> anyhow::Result<Option<HookMerge>> {
    let removable: Vec<&ccx::CcxLockHookEntry> = previous_hooks
        .map(|prev| {
            let current_paths: std::collections::HashSet<&str> =
                adapters.iter().map(|a| a.target_path.as_str()).collect();
            prev.values()
                .filter(|entry| !current_paths.contains(entry.target_path.as_str()))
                .collect()
        })
        .unwrap_or_default();
    // Adapters still sent: the registrations they no longer send as
    // recorded (event, matcher, command and timeout).
    let retired: Vec<&ccx::CcxLockHookRegistration> = previous_hooks
        .into_iter()
        .flat_map(|prev| prev.values())
        .filter_map(|entry| {
            let adapter = adapters
                .iter()
                .find(|a| a.target_path == entry.target_path)?;
            Some(entry.registrations.iter().filter(move |reg| {
                !adapter.hook_events.iter().any(|e| {
                    e.event == reg.event
                        && e.matcher == reg.matcher
                        && e.timeout == reg.timeout
                        && hook_command(&adapter.target_path, &e.event) == reg.command
                })
            }))
        })
        .flatten()
        .collect();

    if adapters.is_empty() && removable.is_empty() {
        return Ok(Some(HookMerge::default()));
    }

    let settings_path = target.join(".claude").join("settings.json");
    super::pull::validate_agent_file_target_path(target, ".claude/settings.json")?;
    let Some(mut settings) = load_settings_for_merge(&settings_path)? else {
        return Ok(None);
    };
    let settings_obj = settings.as_object_mut().expect("just ensured object");
    let hooks = settings_obj
        .entry("hooks")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    if !hooks.is_object() {
        *hooks = serde_json::Value::Object(serde_json::Map::new());
    }
    let hooks_obj = hooks.as_object_mut().expect("just ensured object");

    let mut removed_plugin_names = Vec::new();
    let mut removed = 0;
    for entry in &removable {
        for reg in &entry.registrations {
            removed += remove_owned_registration(hooks_obj, reg);
        }
        removed_plugin_names.push(entry.plugin_name.clone());
    }
    for reg in &retired {
        removed += remove_owned_registration(hooks_obj, reg);
    }

    let mut appended = 0;
    let mut owned: std::collections::BTreeMap<String, Vec<ccx::CcxLockHookRegistration>> =
        std::collections::BTreeMap::new();
    for adapter in adapters {
        // Same rule as the script write; the path ends up in a shell command.
        if !adapter
            .target_path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
            || super::pull::validate_agent_file_target_path(target, &adapter.target_path).is_err()
        {
            continue;
        }
        let recorded = previous_hooks.and_then(|prev| prev.get(&adapter.target_path));
        let owned_regs = owned.entry(adapter.target_path.clone()).or_default();
        for hook_event in &adapter.hook_events {
            if !super::pull::valid_path_segment(&hook_event.event) {
                continue;
            }
            let event_array = hooks_obj
                .entry(hook_event.event.clone())
                .or_insert_with(|| serde_json::Value::Array(Vec::new()));
            if !event_array.is_array() {
                *event_array = serde_json::Value::Array(Vec::new());
            }
            let event_array = event_array.as_array_mut().expect("just ensured array");

            let command = hook_command(&adapter.target_path, &hook_event.event);
            let reg = ccx::CcxLockHookRegistration {
                event: hook_event.event.clone(),
                matcher: hook_event.matcher.clone(),
                command: command.clone(),
                timeout: hook_event.timeout,
                owned: true,
            };
            let entry =
                generated_hook_entry(&command, hook_event.matcher.as_deref(), hook_event.timeout);
            if event_array.contains(&entry) {
                // Nexus's own entry if the lock records it; an older lock
                // (no ownership marker) is taken over for the exact entry.
                // Otherwise the operator had it already: not recorded.
                let is_recorded = recorded.is_some_and(|r| {
                    r.registrations.iter().any(|old| {
                        old.event == reg.event
                            && old.matcher == reg.matcher
                            && old.command == reg.command
                            && (!old.owned || old.timeout == reg.timeout)
                    })
                });
                if is_recorded && !owned_regs.contains(&reg) {
                    owned_regs.push(reg);
                }
                continue;
            }
            // The operator registers this script already (another matcher,
            // a timeout or more hooks in the entry): theirs, left alone.
            // With several matchers for one event, only an entry for this
            // matcher counts.
            let same_event = adapter
                .hook_events
                .iter()
                .filter(|e| e.event == hook_event.event)
                .count();
            let already_registered = event_array.iter().any(|item| {
                (same_event == 1
                    || item.get("matcher").and_then(|m| m.as_str())
                        == hook_event.matcher.as_deref())
                    && item
                        .get("hooks")
                        .and_then(|h| h.as_array())
                        .is_some_and(|hooks| {
                            hooks.iter().any(|h| {
                                h.get("command")
                                    .and_then(|c| c.as_str())
                                    .is_some_and(|c| command_runs_script(c, &adapter.target_path))
                            })
                        })
            });
            if already_registered {
                continue;
            }
            event_array.push(entry);
            appended += 1;
            owned_regs.push(reg);
        }
        // Registrations an older lock recorded and that were not taken
        // over: never removed by a pull, but kept as unowned records so
        // `nexus deinit` or a forced cleanup can still find them.
        for old in recorded.into_iter().flat_map(|r| &r.registrations) {
            let taken_over = owned_regs.iter().any(|r| {
                r.event == old.event && r.matcher == old.matcher && r.command == old.command
            });
            if !old.owned && !taken_over && !owned_regs.contains(old) {
                owned_regs.push(old.clone());
            }
        }
    }

    if appended > 0 || removed > 0 {
        write_settings(&settings_path, &settings)?;
    }

    // Scripts only after the registrations are gone from settings.json, so
    // no hook is left pointing at a deleted script. A script that a hook
    // still runs (an entry the operator kept or edited) stays too.
    let mut retained = Vec::new();
    for entry in &removable {
        if super::pull::validate_agent_file_target_path(target, &entry.target_path).is_err() {
            continue;
        }
        let script_path = target.join(&entry.target_path);
        let keep = match fs::read(&script_path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            // Unreadable: keep the record so a later pull retries the cleanup.
            Err(_) => true,
            // A hook still runs it (edited or not): kept, with its record.
            Ok(_) if any_hook_runs_script(&settings, &entry.target_path) => true,
            Ok(bytes) => {
                nexus_core::hash::sha256_hex_bytes(&bytes) == entry.file_sha256
                    && fs::remove_file(&script_path).is_err()
            }
        };
        if keep {
            // With its registrations: an entry the operator kept can
            // still be removed by a later forced cleanup.
            retained.push((*entry).clone());
        }
    }

    Ok(Some(HookMerge {
        appended,
        removed_plugins: removed_plugin_names,
        retained,
        owned,
    }))
}

/// The command Nexus registers for an adapter script and event.
pub(crate) fn hook_command(target_path: &str, event: &str) -> String {
    format!(
        "node \"${{CLAUDE_PROJECT_DIR}}/{}\" {}",
        target_path,
        kebab_case_event(event)
    )
}

/// Remove exactly the `.claude/settings.json` hooks Nexus wrote for one
/// adapter: every hook running a recorded command (the adapter script path
/// makes it Nexus's), whatever matcher its entry has by now -- the matcher
/// may be an older one the backend has since widened. Other hooks in the
/// same entry stay; an entry left without hooks is dropped. Returns the
/// number of hooks removed.
pub(crate) fn remove_hook_registrations(
    hooks_obj: &mut serde_json::Map<String, serde_json::Value>,
    entry: &ccx::CcxLockHookEntry,
) -> usize {
    let mut removed = 0;
    for reg in &entry.registrations {
        let Some(event_array) = hooks_obj.get_mut(&reg.event).and_then(|v| v.as_array_mut()) else {
            continue;
        };
        for item in event_array.iter_mut() {
            if let Some(hooks) = item.get_mut("hooks").and_then(|h| h.as_array_mut()) {
                let before = hooks.len();
                hooks.retain(|h| {
                    h.get("command").and_then(|c| c.as_str()) != Some(reg.command.as_str())
                });
                removed += before - hooks.len();
            }
        }
        event_array.retain(|item| {
            !item
                .get("hooks")
                .and_then(|h| h.as_array())
                .is_some_and(|h| h.is_empty())
        });
    }
    removed
}

/// Merge `includeCoAuthoredBy` into `.claude/settings.json` from the project's
/// `git_config.include_co_authored_by`. Stored uninverted in Claude Code's own semantics: `true`
/// means the `Co-Authored-By: Claude ...` trailer is added.
///
/// A hard operator requirement ("must never appear"), not a cosmetic
/// preference, so this runs on every init/pull and merges into an
/// already-existing, operator-customized `settings.json` exactly like
/// `merge_claude_hooks`: unlike the `env` block in
/// [`write_claude_settings`], which is create-once-only. Every other key,
/// including the `hooks` block, is preserved verbatim; only
/// `includeCoAuthoredBy` is touched.
///
/// `include` is `None` for any project created before this field existed
/// on the backend. Absent means suppress: `false` is written, not Claude
/// Code's own default, since the entire point of this field is that
/// operators must not have to remember to configure it per project (the
/// original directive-only version of this requirement was exactly the
/// "have to remember every time" failure mode this change replaces).
///
/// Returns `true` if the file was created or its `includeCoAuthoredBy`
/// value changed; `false` if it already matched (idempotent, avoids
/// needless rewrites on every pull).
pub fn merge_claude_co_authored_by(
    target: &Path,
    include: Option<bool>,
    export_manages_attribution: bool,
) -> anyhow::Result<bool> {
    let resolved = include.unwrap_or(false);
    let settings_path = target.join(".claude").join("settings.json");
    super::pull::validate_agent_file_target_path(target, ".claude/settings.json")?;
    let Some(mut settings) = load_settings_for_merge(&settings_path)? else {
        return Ok(false);
    };
    let obj = settings.as_object_mut().expect("loaded as an object");

    let mut changed = false;
    if obj.get("includeCoAuthoredBy").and_then(|v| v.as_bool()) != Some(resolved) {
        obj.insert(
            "includeCoAuthoredBy".to_string(),
            serde_json::Value::Bool(resolved),
        );
        changed = true;
    }
    // `attribution.commit` takes precedence over the legacy flag, so it
    // follows the same policy, unless the export manages `attribution`
    // itself.
    if !export_manages_attribution {
        changed |= enforce_commit_attribution(obj, resolved);
    }
    if changed {
        write_settings(&settings_path, &settings)?;
    }
    Ok(changed)
}

/// Make `attribution.commit` agree with the co-author policy: an empty
/// string (no trailer) when suppressed; when included, an empty value is
/// removed so Claude Code's default trailer applies. Any other text and
/// `attribution.pr` stay. Returns whether anything changed.
fn enforce_commit_attribution(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    include: bool,
) -> bool {
    let Some(attribution) = obj.get_mut("attribution").and_then(|a| a.as_object_mut()) else {
        return false;
    };
    let commit = attribution.get("commit").and_then(|c| c.as_str());
    match (include, commit) {
        (false, Some(text)) if !text.is_empty() => {
            attribution.insert("commit".into(), serde_json::Value::String(String::new()));
            true
        }
        (true, Some("")) => {
            attribution.remove("commit");
            if attribution.is_empty() {
                obj.remove("attribution");
            }
            true
        }
        _ => false,
    }
}

/// Merge a generic, forward-compatible set of Nexus-managed keys into
/// `.claude/settings.json`.
///
/// Runs on every init/pull, not create-once (same pattern as
/// `merge_claude_hooks`/[`merge_claude_co_authored_by`]): for each dot
/// path in `spec.managed_keys`, the corresponding value from
/// `spec.values` is set/replaced at that path. If both the existing value
/// and the new value at a path are JSON arrays (e.g.
/// `"permissions.deny"`), they are unioned rather than replaced outright,
/// so an operator's own entries are preserved alongside Nexus's.
///
/// Keys (or array entries) Nexus used to manage per `previous` (the CCX
/// lock) but no longer sends are removed, see
/// [`super::ccx::reconcile_settings_removed_keys`].
///
/// Returns the number of managed keys whose value actually changed (0 if
/// nothing changed or `spec` is `None`; the file is only rewritten when
/// this is non-zero).
#[cfg(test)]
pub fn merge_claude_generic_settings(
    target: &Path,
    spec: Option<&ClaudeSettingsSpec>,
    previous: Option<&ClaudeSettingsSpec>,
) -> anyhow::Result<usize> {
    Ok(merge_claude_generic_settings_checked(target, spec, previous)?.map_or(0, |(n, _)| n))
}

/// `merge_claude_generic_settings`, or `None` when `settings.json` is
/// not a valid JSON object and nothing was merged. Also returns the
/// settings as the merge read them, so ownership is decided on the state
/// the merge saw.
pub(crate) fn merge_claude_generic_settings_checked(
    target: &Path,
    spec: Option<&ClaudeSettingsSpec>,
    previous: Option<&ClaudeSettingsSpec>,
) -> anyhow::Result<Option<(usize, serde_json::Value)>> {
    let spec_has_keys = spec.is_some_and(|s| !s.managed_keys.is_empty());
    let previous_has_keys = previous.is_some_and(|p| !p.managed_keys.is_empty());
    if !spec_has_keys && !previous_has_keys {
        return Ok(Some((0, serde_json::json!({}))));
    }

    let settings_path = target.join(".claude").join("settings.json");
    super::pull::validate_agent_file_target_path(target, ".claude/settings.json")?;
    let Some(mut settings) = load_settings_for_merge(&settings_path)? else {
        return Ok(None);
    };

    let observed = settings.clone();
    let changed = apply_generic_settings(&mut settings, spec, previous);
    if changed > 0 {
        write_settings(&settings_path, &settings)?;
    }

    Ok(Some((changed, observed)))
}

/// The pure part of `merge_claude_generic_settings`: apply `spec` (and
/// the removal rules against `previous`) to an in-memory `settings.json`
/// value. Returns the number of keys/paths changed. Also used read-only on
/// a copy by `nexus claude status`/`diff`.
pub fn apply_generic_settings(
    settings: &mut serde_json::Value,
    spec: Option<&ClaudeSettingsSpec>,
    previous: Option<&ClaudeSettingsSpec>,
) -> usize {
    if !settings.is_object() {
        *settings = serde_json::json!({});
    }
    let mut changed = 0usize;
    if let Some(spec) = spec {
        for key_path in &spec.managed_keys {
            let Some(new_value) = spec.value(key_path) else {
                continue;
            };
            let merged_value = match (json_get_path(settings, key_path), new_value) {
                (
                    Some(serde_json::Value::Array(existing_arr)),
                    serde_json::Value::Array(new_arr),
                ) => {
                    let mut merged = existing_arr.clone();
                    for item in new_arr {
                        if !merged.contains(item) {
                            merged.push(item.clone());
                        }
                    }
                    serde_json::Value::Array(merged)
                }
                // Keyed maps (`enabledPlugins`, `extraKnownMarketplaces`):
                // set the managed entries, keep the operator's own.
                (
                    Some(serde_json::Value::Object(existing_map)),
                    serde_json::Value::Object(new_map),
                ) if super::ccx::is_keyed_map(key_path) => {
                    let mut merged = existing_map.clone();
                    for (k, v) in new_map {
                        merged.insert(k.clone(), v.clone());
                    }
                    serde_json::Value::Object(merged)
                }
                _ => new_value.clone(),
            };
            if json_get_path(settings, key_path) != Some(&merged_value) {
                json_set_path(settings, key_path, merged_value);
                changed += 1;
            }
        }
    }

    // Remove a key/array-entries Nexus used to manage but no longer sends:
    // never clobbers a
    // value the operator changed since it was last recorded.
    changed += super::ccx::reconcile_settings_removed_keys(settings, spec, previous);

    changed
}

/// Read a value at a dot-separated path (e.g. `"permissions.deny"`) inside
/// a JSON object tree, without creating anything.
fn json_get_path<'a>(value: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    let mut current = value;
    for part in path.split('.') {
        current = current.as_object()?.get(part)?;
    }
    Some(current)
}

/// Set a value at a dot-separated path inside a JSON object tree,
/// creating intermediate objects as needed (replacing anything at an
/// intermediate step that is not already an object).
fn json_set_path(value: &mut serde_json::Value, path: &str, new_value: serde_json::Value) {
    let parts: Vec<&str> = path.split('.').collect();
    let mut current = value;
    for (i, part) in parts.iter().enumerate() {
        if !current.is_object() {
            *current = serde_json::Value::Object(serde_json::Map::new());
        }
        let obj = current.as_object_mut().expect("just ensured object");
        if i == parts.len() - 1 {
            obj.insert((*part).to_string(), new_value);
            return;
        }
        current = obj
            .entry((*part).to_string())
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    }
}

pub(crate) const CLAUDE_MD_MANAGED_BEGIN: &str = "<!-- BEGIN:nexus-managed -->";
pub(crate) const CLAUDE_MD_MANAGED_END: &str = "<!-- END:nexus-managed -->";

/// Result of [`merge_claude_md_managed_block`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudeMdOutcome {
    /// No block was sent (or the markers are malformed); nothing touched.
    Skipped,
    /// The block already matched. Carries the sha256 of the block text.
    Unchanged(String),
    /// The block was created or replaced. Carries the sha256 of the block
    /// text now on disk.
    Written(String),
    /// The block was edited locally since the CLI last wrote it and a
    /// different block arrived: kept as is (without `--force`).
    Conflict,
}

/// The exact text between the managed-block markers, if both are present
/// and in order.
pub fn claude_md_block_text(content: &str) -> Option<&str> {
    let start = content.find(CLAUDE_MD_MANAGED_BEGIN)? + CLAUDE_MD_MANAGED_BEGIN.len();
    let end = content.find(CLAUDE_MD_MANAGED_END)?;
    (end >= start).then(|| &content[start..end])
}

/// The block text as the CLI writes it between the markers.
pub fn claude_md_desired_block_text(block: &str) -> String {
    format!("\n{}\n", block.trim())
}

/// Maintain a Nexus-managed block inside the root `CLAUDE.md` between
/// `<!-- BEGIN:nexus-managed -->`/`<!-- END:nexus-managed -->` markers.
/// Everything outside the
/// markers is user-owned and never rewritten.
///
/// Runs on every init/pull (unlike [`write_claude_root_md`], which is
/// create-once for the file as a whole). If the file already has markers,
/// only the content between them is replaced. If the file exists but has
/// no markers yet, the block is inserted at the top once, and the file's
/// existing content is preserved below it untouched -- this coexists with
/// other tools' own managed blocks (e.g. a Next.js `nextjs-agent-rules`
/// block) further down the file. If the file doesn't exist at all, it is
/// created containing only the managed block (the create-once bootstrap
/// template itself is [`write_claude_root_md`]'s job, called separately).
///
/// `locked_sha256` is the block hash recorded in the CCX lock: if the text between the markers no
/// longer matches it (edited locally) and a different block arrives, the block is kept and
/// [`ClaudeMdOutcome::Conflict`] returned, unless `force` is set.
pub fn merge_claude_md_managed_block(
    target: &Path,
    managed_block: Option<&str>,
    locked_sha256: Option<&str>,
    force: bool,
) -> anyhow::Result<ClaudeMdOutcome> {
    let Some(block) = managed_block else {
        return Ok(ClaudeMdOutcome::Skipped);
    };
    let path = target.join("CLAUDE.md");
    super::pull::validate_agent_file_target_path(target, "CLAUDE.md")?;
    let existing = if path.exists() {
        fs::read_to_string(&path)?
    } else {
        String::new()
    };
    let desired = claude_md_desired_block_text(block);
    let desired_sha = nexus_core::hash::sha256_hex(&desired);
    // A block quoting a marker would not be read back as written.
    if desired.contains(CLAUDE_MD_MANAGED_BEGIN) || desired.contains(CLAUDE_MD_MANAGED_END) {
        println!(
            "   {} CLAUDE.md: the managed block from Nexus contains a nexus-managed marker; not written",
            style("!").bold().yellow()
        );
        return Ok(ClaudeMdOutcome::Skipped);
    }

    // Exactly one ordered BEGIN/END pair is replaced; any other count of
    // markers is malformed and left alone.
    let markers = (
        existing.matches(CLAUDE_MD_MANAGED_BEGIN).count(),
        existing.matches(CLAUDE_MD_MANAGED_END).count(),
    );
    if markers != (1, 1) && markers != (0, 0) {
        return Ok(ClaudeMdOutcome::Skipped);
    }
    let new_content = match (
        existing.find(CLAUDE_MD_MANAGED_BEGIN),
        existing.find(CLAUDE_MD_MANAGED_END),
    ) {
        (Some(start), Some(end_marker_start)) if end_marker_start > start => {
            let current = &existing[start + CLAUDE_MD_MANAGED_BEGIN.len()..end_marker_start];
            if current == desired {
                return Ok(ClaudeMdOutcome::Unchanged(desired_sha));
            }
            let edited_locally =
                locked_sha256.is_some_and(|k| nexus_core::hash::sha256_hex(current) != k);
            if edited_locally && !force {
                return Ok(ClaudeMdOutcome::Conflict);
            }
            let end = end_marker_start + CLAUDE_MD_MANAGED_END.len();
            format!(
                "{}{}{}{}{}",
                &existing[..start],
                CLAUDE_MD_MANAGED_BEGIN,
                desired,
                CLAUDE_MD_MANAGED_END,
                &existing[end..]
            )
        }
        (Some(_), Some(_)) | (Some(_), None) | (None, Some(_)) => {
            // Malformed markers (END before BEGIN, or only one of them):
            // don't attempt to merge into a file we can't safely parse --
            // leave it alone.
            return Ok(ClaudeMdOutcome::Skipped);
        }
        (None, None) => {
            // No markers yet: insert the block at the top, once,
            // preserving any pre-existing content (including other
            // tools' own managed blocks) below it untouched.
            format!(
                "{}{}{}\n\n{}",
                CLAUDE_MD_MANAGED_BEGIN, desired, CLAUDE_MD_MANAGED_END, existing
            )
        }
    };

    write_atomic(&path, new_content.as_bytes())?;
    Ok(ClaudeMdOutcome::Written(desired_sha))
}

/// Read-only, side-effect-free Nexus MCP tools pre-approved by default so a
/// fresh Claude Code session doesn't hit an approval prompt for the calls
/// every session-bootstrap skill makes in its first few turns (`/nexus-init`,
/// `/nexus-dispatch-sweep`). Deliberately excludes anything that creates,
/// mutates, or deletes platform state (`session_append`/`session_create`
/// included on the same "expected every session, low risk" basis as the
/// read-only calls, per the allowlist Claude Code itself had already
/// accumulated live in a real project's `settings.local.json` before this
/// change existed): decision-bearing actions (`adr_create`, `adr_decide`,
/// `task_create`, `dispatch_create`, `dispatch_resolve`, `sk_update`,
/// `doc_ingest`, `doc_delete`, etc.) stay behind an explicit per-session
/// approval on purpose.
pub(crate) const BASELINE_MCP_PERMISSIONS: &[&str] = &[
    "mcp__nexus__session_list",
    "mcp__nexus__session_create",
    "mcp__nexus__session_append",
    "mcp__nexus__kb_memory",
    "mcp__nexus__kb_search",
    "mcp__nexus__kb_get",
    "mcp__nexus__dispatch_sweep",
    "mcp__nexus__dispatch_inbox",
    "mcp__nexus__dispatch_get",
    "mcp__nexus__task_list",
    "mcp__nexus__sk_list",
    "mcp__nexus__sk_get",
    "mcp__nexus__pd_list",
    "mcp__nexus__project_list",
];

/// Merge the baseline read-only MCP permission allowlist into
/// `.claude/settings.json`'s `permissions.allow` array.
///
/// Safe to run against an already-existing, operator-customized
/// `settings.json`, exactly like `merge_claude_hooks` and
/// [`merge_claude_co_authored_by`]: only appends entries from
/// [`BASELINE_MCP_PERMISSIONS`] that aren't already present (by exact
/// string match) in `permissions.allow`. Never removes or reorders any
/// existing entry, so an operator who already broadened or narrowed their
/// own allowlist keeps full control: this only lowers the floor, it never
/// raises it above whatever the operator has already granted.
///
/// Returns the number of new entries appended (0 if nothing changed; the
/// file is only rewritten when this is non-zero).
pub fn merge_claude_baseline_permissions(target: &Path) -> anyhow::Result<usize> {
    let settings_path = target.join(".claude").join("settings.json");
    super::pull::validate_agent_file_target_path(target, ".claude/settings.json")?;
    let Some(mut settings) = load_settings_for_merge(&settings_path)? else {
        return Ok(0);
    };
    let settings_obj = settings.as_object_mut().expect("just ensured object");

    let permissions = settings_obj
        .entry("permissions")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    if !permissions.is_object() {
        *permissions = serde_json::Value::Object(serde_json::Map::new());
    }
    let permissions_obj = permissions.as_object_mut().expect("just ensured object");

    let allow = permissions_obj
        .entry("allow")
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    if !allow.is_array() {
        *allow = serde_json::Value::Array(Vec::new());
    }
    let allow_arr = allow.as_array_mut().expect("just ensured array");

    let mut appended = 0;
    for entry in BASELINE_MCP_PERMISSIONS {
        let already_present = allow_arr.iter().any(|v| v.as_str() == Some(*entry));
        if already_present {
            continue;
        }
        allow_arr.push(serde_json::Value::String((*entry).to_string()));
        appended += 1;
    }

    if appended > 0 {
        write_settings(&settings_path, &settings)?;
    }

    Ok(appended)
}

/// Write `.claude/settings.json` if it does not already exist (user-managed
/// once created, never overwritten). Contains Claude runtime behavior only:
/// no secrets, no OpenCode-specific statements.
/// When `routing_catalog_path` / `agent_routing_path` are provided, an `env`
/// block is included pointing the `routing-guard` plugin adapter at the
/// generated catalog/routing files. Returns
/// `true` if the file was created.
pub fn write_claude_settings(
    target: &Path,
    routing_catalog_path: Option<&str>,
    agent_routing_path: Option<&str>,
) -> anyhow::Result<bool> {
    let path = target.join(".claude").join("settings.json");
    super::pull::validate_agent_file_target_path(target, ".claude/settings.json")?;
    if path.exists() {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut settings = serde_json::Map::new();
    settings.insert(
        "$schema".to_string(),
        serde_json::Value::String(
            "https://json.schemastore.org/claude-code-settings.json".to_string(),
        ),
    );
    settings.insert(
        "permissions".to_string(),
        serde_json::Value::Object(serde_json::Map::new()),
    );

    let mut env = serde_json::Map::new();
    if let Some(p) = routing_catalog_path {
        env.insert(
            "NEXUS_ROUTING_GUARD_CATALOG_PATH".to_string(),
            serde_json::Value::String(p.to_string()),
        );
    }
    if let Some(p) = agent_routing_path {
        env.insert(
            "NEXUS_ROUTING_GUARD_AGENTS_PATH".to_string(),
            serde_json::Value::String(p.to_string()),
        );
    }
    if !env.is_empty() {
        settings.insert("env".to_string(), serde_json::Value::Object(env));
    }

    write_settings(&path, &serde_json::Value::Object(settings))?;
    Ok(true)
}

/// `env` keys pointing the routing-guard adapter at its generated inputs
/// (see [`write_claude_settings`]).
pub(crate) const ROUTING_ENV_KEYS: [&str; 2] = [
    "NEXUS_ROUTING_GUARD_CATALOG_PATH",
    "NEXUS_ROUTING_GUARD_AGENTS_PATH",
];

/// Add the routing-guard `env` keys to an existing `.claude/settings.json`
/// when they are missing (e.g. after switching a project back to Claude
/// Code removed them). Existing values are never changed. Returns `true` if
/// the file was rewritten.
pub fn merge_claude_routing_env(
    target: &Path,
    routing_catalog_path: Option<&str>,
    agent_routing_path: Option<&str>,
) -> anyhow::Result<bool> {
    let path = target.join(".claude").join("settings.json");
    super::pull::validate_agent_file_target_path(target, ".claude/settings.json")?;
    let Ok(raw) = fs::read_to_string(&path) else {
        return Ok(false);
    };
    let Ok(mut settings) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(false);
    };
    let Some(obj) = settings.as_object_mut() else {
        return Ok(false);
    };
    let mut changed = false;
    for (key, value) in ROUTING_ENV_KEYS
        .iter()
        .zip([routing_catalog_path, agent_routing_path])
    {
        let Some(value) = value else { continue };
        let env = obj
            .entry("env")
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
        let Some(env) = env.as_object_mut() else {
            continue;
        };
        if !env.contains_key(*key) {
            env.insert(
                (*key).to_string(),
                serde_json::Value::String(value.to_string()),
            );
            changed = true;
        }
    }
    if changed {
        write_settings(&path, &settings)?;
    }
    Ok(changed)
}

/// Write the root `CLAUDE.md` as a thin wrapper importing Nexus-owned
/// instructions, if it does not already exist (user-managed, never
/// overwritten). Runtime-neutral policy stays in
/// `<agentic_root>/AGENTS.md` and `<agentic_root>/directives.md`; this file
/// only bootstraps Claude Code into reading them. Returns `true` if the
/// file was created.
pub fn write_claude_root_md(
    target: &Path,
    project_name: &str,
    agentic_root: &str,
    rules_file: bool,
) -> anyhow::Result<bool> {
    let path = target.join("CLAUDE.md");
    super::pull::validate_agent_file_target_path(target, "CLAUDE.md")?;
    if path.exists() {
        return Ok(false);
    }
    fs::write(
        &path,
        render_claude_root_md(project_name, agentic_root, rules_file),
    )?;
    Ok(true)
}

/// The bootstrap template [`write_claude_root_md`] creates. With
/// `rules_file`, Claude Code loads the directives from the rules file itself
/// and `directives.md` is only the readable copy.
pub fn render_claude_root_md(project_name: &str, agentic_root: &str, rules_file: bool) -> String {
    let directives_step = if rules_file {
        format!(
            "Apply the project directives (always loaded from `{}`; readable copy: `{agentic_root}/directives.md`)",
            super::pull::DIRECTIVES_RULES_FILE
        )
    } else {
        format!("Load project directives from `{agentic_root}/directives.md`")
    };
    format!(
        r#"---
type: bootstrap
scope: repo
project: {name}
status: active
source: nexus-platform
---

# BOOTSTRAP SEQUENCE

1. Load agent identity and directives from `{agentic_root}/AGENTS.md`
2. {directives_step}
3. Connect to the Nexus MCP server (`.mcp.json`)
4. Load the project index from the Nexus platform
5. Continue with the active workstream

---

# PROJECT

This workspace is configured for the **{name}** project via the Nexus
platform. Treat all project memory and coordination artifacts as
architecture-critical.

Instructions in `{agentic_root}/AGENTS.md` and `{agentic_root}/directives.md`
are managed by the Nexus platform and take precedence for agent identity
and project policy. Skills are available under `.claude/skills/`; MCP
servers are configured in `.mcp.json`.
"#,
        name = project_name,
        agentic_root = agentic_root,
    )
}

/// Render the full Claude Code projection for a project: root `CLAUDE.md`,
/// `.claude/settings.json`, `.claude/skills/`, and `.claude/agents/`.
///
/// Additive only: never touches the OpenCode projection or the
/// `agentic_root`-relative canonical paths. `.mcp.json` is written
/// separately by the shared MCP writer (root path).
///
/// `.claude/hooks/` is intentionally omitted here:
/// hook *behavior* comes from the Nexus plugin's Claude adapter, and
/// Claude Code does not require the directory to exist for a hookless
/// project to function.
///
/// `force` lets a locally edited `CLAUDE.md` managed block be replaced
/// (CCX conflict rule).
#[allow(clippy::too_many_arguments)]
pub fn render_claude_projection(
    target: &Path,
    project_name: &str,
    agentic_root: &str,
    skills: &[ExportedSkill],
    actors: &[ExportedActorFile],
    agent_files: &[ExportedAgentFile],
    runtime_spec: Option<&serde_json::Value>,
    hook_adapters: &[ClaudeHookAdapter],
    include_co_authored_by: Option<bool>,
    claude_settings: Option<Option<&ClaudeSettingsSpec>>,
    claude_md_managed_block: Option<&str>,
    agent_inputs: &ClaudeAgentInputs,
    force: bool,
) -> anyhow::Result<ClaudeProjectionReport> {
    // `None`: the agent-file export failed. The hooks and settings keys
    // Nexus manages then stay as they are (with their lock record); an
    // absent spec in a successful export withdraws them.
    let export_ok = claude_settings.is_some();
    let claude_settings = claude_settings.flatten();
    // Every settings merge below leaves an invalid settings.json alone.
    let settings_rel = ".claude/settings.json";
    super::pull::validate_agent_file_target_path(target, settings_rel)?;
    let settings_ok = load_settings_for_merge(&target.join(settings_rel))?.is_some();
    if !settings_ok {
        println!(
            "   {} {settings_rel} is not a valid JSON object; Nexus settings, hooks and \
             permissions were not merged into it. Fix the file, then run nexus pull again.",
            style("!").bold().yellow()
        );
    }

    let mut skills_written = 0;
    let mut rendered: Vec<(String, String)> = Vec::new();
    for skill in skills {
        let (written, files) = write_claude_skill(target, skill)?;
        if written {
            skills_written += 1;
        }
        rendered.extend(files);
    }
    if skills_written > 0 {
        println!(
            "   {} .claude/skills/ ({} skill(s))",
            style("+").bold().green(),
            skills_written
        );
    }

    let agents_written =
        write_claude_agents(target, agentic_root, actors, agent_files, agent_inputs)?;
    if !agents_written.is_empty() {
        println!(
            "   {} .claude/agents/ ({} agent(s))",
            style("+").bold().green(),
            agents_written.len()
        );
    }
    if agent_inputs.restricted && !agent_inputs.lane_actors.is_empty() {
        println!(
            "   {} Restricted project: no delegate subagents for local-lane actors ({}); \
             start them with nexus actors run <slug> or nexus run --actor-panes \
             (why: nexus classification)",
            style("i").bold().blue(),
            agent_inputs
                .lane_actors
                .iter()
                .map(|a| a.slug.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }

    // Record what was written in the pull manifest, so a later switch to
    // OpenCode can tell these files (unmodified) apart from local edits
    // and the operator's own skills/agents (v0.28.4 projection cleanup).
    // Only the files the writers put on disk.
    rendered.extend(agents_written);
    super::pull::record_generated_many(target, agentic_root, &rendered)?;

    // Routing-guard adapter inputs: only written when the backend supplies runtime_spec.
    let routing_catalog_path = write_routing_catalog(target, agentic_root, runtime_spec)?;
    if let Some(ref p) = routing_catalog_path {
        println!("   {} {}", style("+").bold().green(), p);
    }
    let agent_routing_path = write_agent_routing(target, agentic_root, runtime_spec)?;
    if let Some(ref p) = agent_routing_path {
        println!("   {} {}", style("+").bold().green(), p);
    }

    if write_claude_settings(
        target,
        routing_catalog_path.as_deref(),
        agent_routing_path.as_deref(),
    )? {
        println!("   {} .claude/settings.json", style("+").bold().green());
    } else if merge_claude_routing_env(
        target,
        routing_catalog_path.as_deref(),
        agent_routing_path.as_deref(),
    )? {
        println!(
            "   {} .claude/settings.json (routing-guard env)",
            style("+").bold().green()
        );
    }

    // From the export, not the disk: on a first pull the rules file is
    // written after this projection.
    let rules_file = agent_files
        .iter()
        .any(|af| af.target_path == super::pull::DIRECTIVES_RULES_FILE)
        || target.join(super::pull::DIRECTIVES_RULES_FILE).is_file();
    if write_claude_root_md(target, project_name, agentic_root, rules_file)? {
        println!("   {} CLAUDE.md", style("+").bold().green());
    }

    // Claude Code hook adapter scripts: only present when the backend supplies
    // claude_hook_adapters.
    let scripts_written = write_claude_hook_adapters(target, hook_adapters)?;
    if scripts_written > 0 {
        println!(
            "   {} .claude/hooks/ ({} adapter script(s))",
            style("+").bold().green(),
            scripts_written
        );
    }
    let previous_hooks = ccx::load_lock(target, agentic_root)
        .map(|l| l.hooks)
        .unwrap_or_default();
    // `None`: not merged (export failed, or settings.json not valid, also
    // when it became invalid since the check above); the lock keeps its
    // hook record.
    let hook_merge = if export_ok && settings_ok {
        merge_claude_hooks_checked(target, hook_adapters, Some(&previous_hooks))?
    } else {
        None
    };
    let (hooks_appended, removed_hook_plugins) = hook_merge
        .as_ref()
        .map(|m| (m.appended, m.removed_plugins.clone()))
        .unwrap_or_default();
    if hooks_appended > 0 {
        println!(
            "   {} .claude/settings.json (+{} hook registration(s))",
            style("+").bold().green(),
            hooks_appended
        );
    }
    // Hook adapter removal: an
    // adapter previously managed by Nexus that is no longer sent, e.g.
    // because the nexus-core Claude plugin now provides the same hooks.
    for plugin_name in &removed_hook_plugins {
        println!(
            "   {} .claude/settings.json / .claude/hooks/ ({} removed -- no longer sent)",
            style("-").bold().yellow(),
            plugin_name
        );
    }
    if let Some(mut merge) = hook_merge {
        // Only the registrations Nexus inserted (see `HookMerge::owned`).
        let mut new_hooks: std::collections::BTreeMap<String, ccx::CcxLockHookEntry> =
            hook_adapters
                .iter()
                .map(|a| {
                    (
                        a.target_path.clone(),
                        ccx::CcxLockHookEntry {
                            plugin_name: a.plugin_name.clone(),
                            target_path: a.target_path.clone(),
                            file_sha256: nexus_core::hash::sha256_hex(&a.body),
                            registrations: merge.owned.remove(&a.target_path).unwrap_or_default(),
                        },
                    )
                })
                .collect();
        for entry in merge.retained {
            new_hooks.entry(entry.target_path.clone()).or_insert(entry);
        }
        ccx::record_hooks_in_lock(target, agentic_root, new_hooks)?;
    }

    // Baseline read-only MCP permission allowlist (follow-up to the run-1
    // claude-cli diagnostic pass): reduces first-session approval-prompt
    // friction for the calls every session-bootstrap skill makes. Merges
    // alongside the hooks/includeCoAuthoredBy blocks, never replaces the
    // file, never touches an operator's own additions.
    let permissions_appended = merge_claude_baseline_permissions(target)?;
    if permissions_appended > 0 {
        println!(
            "   {} .claude/settings.json (+{} baseline permission(s))",
            style("+").bold().green(),
            permissions_appended
        );
    }

    // Generic Nexus-managed settings.json keys:
    // statusline, attribution, permissions.deny, plugin enablement, known
    // marketplaces. Merges alongside everything above; only present keys
    // change, nothing else in the file is touched. The CCX lock's
    // previously-recorded settings state (if any) drives removal of a key
    // Nexus no longer manages; the lock is
    // updated afterward to reflect what is now managed.
    let mut settings_changes = Vec::new();
    if export_ok && settings_ok {
        let lock = super::ccx::load_lock(target, agentic_root);
        let previous_settings = lock.as_ref().and_then(|l| l.settings.clone());
        // Removal only touches what Nexus wrote (see `CcxLock::settings_owned`),
        // plus what an older CLI recorded for keys the export still manages;
        // older records of other keys are carried over for explicit cleanup.
        let legacy_settings = lock
            .as_ref()
            .and_then(|l| l.legacy_after_pull(claude_settings));
        let previous_owned = lock.and_then(|l| l.settings_for_pull(claude_settings));
        let settings_before = read_claude_settings(target);
        let merged = merge_claude_generic_settings_checked(
            target,
            claude_settings,
            previous_owned.as_ref(),
        )?;
        let generic_settings_changed = merged.as_ref().map_or(0, |(n, _)| *n);
        settings_changes = super::ccx::describe_settings_changes(
            &settings_before,
            &read_claude_settings(target),
            claude_settings,
            previous_settings.as_ref(),
        );
        if generic_settings_changed > 0 {
            println!(
                "   {} .claude/settings.json (+{} managed key(s))",
                style("+").bold().green(),
                generic_settings_changed
            );
        }
        if let Some((_, observed)) = merged {
            let owned =
                super::ccx::owned_settings(&observed, claude_settings, previous_owned.as_ref());
            super::ccx::record_settings_in_lock(
                target,
                agentic_root,
                claude_settings,
                owned.as_ref(),
                legacy_settings.as_ref(),
            )?;
        }
    }

    // Co-authored-by trailer suppression: hard operator requirement,
    // absent-means-suppress. After the generic keys, so a commit
    // attribution text cannot bring the trailer back.
    // On a failed export the lock tells: a managed `attribution` keeps its
    // value until the next successful export.
    let manages_attribution = |spec: &ClaudeSettingsSpec| {
        spec.managed_keys
            .iter()
            .any(|k| k == "attribution" || k.starts_with("attribution."))
    };
    let export_manages_attribution = if export_ok {
        claude_settings.is_some_and(manages_attribution)
    } else {
        super::ccx::load_lock(target, agentic_root)
            .and_then(|l| l.settings)
            .is_some_and(|spec| manages_attribution(&spec))
    };
    if merge_claude_co_authored_by(target, include_co_authored_by, export_manages_attribution)? {
        println!(
            "   {} .claude/settings.json (includeCoAuthoredBy: {})",
            style("+").bold().green(),
            include_co_authored_by.unwrap_or(false)
        );
    }

    // Root CLAUDE.md managed block: everything outside the markers is user-owned and never
    // rewritten. A block edited locally since the last write is kept unless `force`; its lock hash
    // then stays as is, so it keeps reporting.
    let locked_block_sha =
        super::ccx::load_lock(target, agentic_root).and_then(|l| l.claude_md_block_sha256);
    let claude_md = merge_claude_md_managed_block(
        target,
        claude_md_managed_block,
        locked_block_sha.as_deref(),
        force,
    )?;
    match &claude_md {
        ClaudeMdOutcome::Written(sha) => {
            println!(
                "   {} CLAUDE.md (nexus-managed block)",
                style("+").bold().green()
            );
            super::ccx::record_claude_md_block_in_lock(target, agentic_root, sha)?;
        }
        ClaudeMdOutcome::Unchanged(sha) => {
            super::ccx::record_claude_md_block_in_lock(target, agentic_root, sha)?;
        }
        ClaudeMdOutcome::Conflict => {
            println!(
                "   {} CLAUDE.md nexus-managed block modified locally, kept (run nexus claude diff; nexus pull --force replaces it)",
                style("!").bold().yellow()
            );
        }
        ClaudeMdOutcome::Skipped => {}
    }

    Ok(ClaudeProjectionReport {
        removed_hook_plugins,
        settings_changes,
        claude_md,
    })
}

/// What [`render_claude_projection`] changed that the CCX pull summary
/// reports on.
#[derive(Debug)]
pub struct ClaudeProjectionReport {
    /// Hook adapters removed because they are no longer sent.
    pub removed_hook_plugins: Vec<String>,
    /// One entry per (current or previously) managed settings key, see
    /// [`super::ccx::describe_settings_changes`].
    pub settings_changes: Vec<String>,
    pub claude_md: ClaudeMdOutcome,
}

/// Current `.claude/settings.json` as JSON (`{}` if absent or invalid).
pub fn read_claude_settings(target: &Path) -> serde_json::Value {
    fs::read_to_string(target.join(".claude").join("settings.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_core::api::{ActorAvatar, SkillResource};

    fn temp_dir(suffix: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nexus-claude-render-test-{}-{}",
            std::process::id(),
            suffix
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_skill(skill_id: &str) -> ExportedSkill {
        ExportedSkill {
            skill_id: skill_id.to_string(),
            name: "Test Skill".to_string(),
            description: Some("desc".to_string()),
            version: 1,
            body: Some("# Instructions\n\nDo the thing.".to_string()),
            command_slug: Some(skill_id.to_string()),
            pinned: false,
            resources: vec![],
            invocation: None,
        }
    }

    // ── strip_frontmatter / yaml_escape ──────

    #[cfg(unix)]
    #[test]
    fn test_fixed_destinations_refuse_symlinks_out_of_the_workspace() {
        let outside = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let t = ws.path();
        std::os::unix::fs::symlink(outside.path(), t.join(".claude")).unwrap();
        assert!(merge_claude_baseline_permissions(t).is_err());
        assert!(write_claude_settings(t, None, None).is_err());
        assert!(!outside.path().join("settings.json").exists());
        std::os::unix::fs::symlink(outside.path(), t.join(".nexus")).unwrap();
        let spec = serde_json::json!({"model_routes": {}});
        assert!(write_routing_catalog(t, ".nexus", Some(&spec)).is_err());
        assert!(!outside.path().join("generated").exists());
        // A nested repository's .git is off limits too.
        let nested = tempfile::tempdir().unwrap();
        let n = nested.path();
        fs::create_dir_all(n.join("vendor/lib/.git")).unwrap();
        fs::create_dir_all(n.join(".nexus")).unwrap();
        std::os::unix::fs::symlink(n.join("vendor/lib/.git"), n.join(".nexus/generated")).unwrap();
        assert!(write_routing_catalog(n, ".nexus", Some(&spec)).is_err());
        assert!(!n.join("vendor/lib/.git/routing-catalog.json").exists());
        std::os::unix::fs::symlink(outside.path().join("CLAUDE.md"), t.join("CLAUDE.md")).unwrap();
        assert!(write_claude_root_md(t, "p", ".nexus", false).is_err());
        assert!(!outside.path().join("CLAUDE.md").exists());
    }

    #[test]
    fn test_strip_frontmatter_removes_leading_block() {
        let body = "---\nskill_id: nx-init\nname: Init\n---\n\n# Instructions\n\nDo it.";
        assert_eq!(strip_frontmatter(body), "# Instructions\n\nDo it.");
    }

    #[test]
    fn test_strip_frontmatter_no_block_returns_unchanged() {
        let body = "# Instructions\n\nDo it.\n\n---\n\nA horizontal rule, not frontmatter.";
        assert_eq!(strip_frontmatter(body), body);
    }

    #[test]
    fn test_strip_frontmatter_empty_body() {
        assert_eq!(strip_frontmatter(""), "");
    }

    #[test]
    fn test_strip_frontmatter_only_frontmatter_no_content() {
        let body = "---\nskill_id: x\n---\n";
        assert_eq!(strip_frontmatter(body), "");
    }

    #[test]
    fn test_strip_frontmatter_does_not_match_longer_dash_runs() {
        // "----" is not a valid frontmatter delimiter; must not be treated
        // as one and must not corrupt the body.
        let body = "----\nnot frontmatter\n----\n";
        assert_eq!(strip_frontmatter(body), body);
    }

    #[test]
    fn test_yaml_escape_quotes_and_escapes() {
        assert_eq!(yaml_escape("simple"), "\"simple\"");
        assert_eq!(yaml_escape("has: a colon"), "\"has: a colon\"");
        assert_eq!(yaml_escape("has \"quotes\""), "\"has \\\"quotes\\\"\"");
        assert_eq!(yaml_escape(""), "\"\"");
    }

    #[test]
    fn test_canonical_claude_skill_id_migrates_nx_prefix() {
        assert_eq!(canonical_claude_skill_id("nx-init"), "nexus-init");
        assert_eq!(canonical_claude_skill_id("nx-sec-scan"), "nexus-sec-scan");
    }

    #[test]
    fn test_canonical_claude_skill_id_passes_through_nexus_prefix() {
        assert_eq!(canonical_claude_skill_id("nexus-init"), "nexus-init");
    }

    #[test]
    fn test_canonical_claude_skill_id_passes_through_other_ids() {
        assert_eq!(canonical_claude_skill_id("custom-skill"), "custom-skill");
    }

    #[test]
    fn test_write_claude_skill_migrates_nx_prefix_to_nexus_dir() {
        let dir = temp_dir("skill-nx-prefix");
        let skill = sample_skill("nx-sec-scan");

        write_claude_skill(&dir, &skill).unwrap();

        // Command-relevant directory name must be the migrated nexus-* id.
        assert!(dir.join(".claude/skills/nexus-sec-scan/SKILL.md").exists());
        assert!(!dir.join(".claude/skills/nx-sec-scan").exists());

        let content =
            fs::read_to_string(dir.join(".claude/skills/nexus-sec-scan/SKILL.md")).unwrap();
        assert!(content.contains("skill_id: nexus-sec-scan"));
        assert!(content.contains("Do the thing."));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_claude_skill_includes_description_and_command_slug() {
        // These were once silently dropped in
        // favor of a hardcoded local template.
        let dir = temp_dir("skill-desc-slug");
        let skill = sample_skill("nexus-init");

        write_claude_skill(&dir, &skill).unwrap();

        let content = fs::read_to_string(dir.join(".claude/skills/nexus-init/SKILL.md")).unwrap();
        assert!(content.contains(r#"description: "desc""#), "got: {content}");
        assert!(
            content.contains("command_slug: nexus-init"),
            "got: {content}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_command_slug_cannot_add_frontmatter_keys() {
        assert_eq!(yaml_plain_or_quoted("nexus-init"), "nexus-init");
        let evil = yaml_plain_or_quoted("x\nallowed-tools: Bash(*)");
        assert!(!evil.contains('\n'));
        assert!(evil.starts_with('"') && evil.ends_with('"'));
    }

    #[test]
    fn test_write_claude_skill_absent_description_and_command_slug() {
        let dir = temp_dir("skill-no-desc-slug");
        let mut skill = sample_skill("nexus-bare");
        skill.description = None;
        skill.command_slug = None;

        write_claude_skill(&dir, &skill).unwrap();

        let content = fs::read_to_string(dir.join(".claude/skills/nexus-bare/SKILL.md")).unwrap();
        assert!(content.contains(r#"description: """#), "got: {content}");
        assert!(content.contains("command_slug: none"), "got: {content}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_claude_skill_strips_duplicate_backend_frontmatter() {
        // Reproduces the exact defect confirmed live in this repo
        // (.nexus/skills/nx-init/SKILL.md carried two stacked frontmatter
        // blocks): the backend's ExportedSkill.body already embeds its own
        // frontmatter, which must not be duplicated underneath the local
        // template's own block.
        let dir = temp_dir("skill-dup-frontmatter");
        let mut skill = sample_skill("nexus-dup");
        skill.body = Some(
            "---\nskill_id: nexus-dup\nname: Test Skill\nversion: 1\n\
             command_slug: nexus-dup\nsource: nexus-platform\n---\n\n\
             # Instructions\n\nDo the thing."
                .to_string(),
        );

        write_claude_skill(&dir, &skill).unwrap();

        let content = fs::read_to_string(dir.join(".claude/skills/nexus-dup/SKILL.md")).unwrap();
        assert_eq!(
            content.matches("---").count(),
            2,
            "expected exactly one frontmatter block (opening + closing '---'), got: {content}"
        );
        assert!(content.contains("Do the thing."));
        assert!(!content.contains("source: nexus-platform\nsource: nexus-platform"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_claude_skill_writes_resources() {
        let dir = temp_dir("skill-resources");
        let mut skill = sample_skill("nexus-with-resources");
        skill.resources.push(SkillResource {
            filename: "helper.py".to_string(),
            body: "print('hi')".to_string(),
        });

        write_claude_skill(&dir, &skill).unwrap();

        let resource_path = dir.join(".claude/skills/nexus-with-resources/helper.py");
        assert!(resource_path.exists());
        assert_eq!(fs::read_to_string(resource_path).unwrap(), "print('hi')");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_claude_skill_user_invoked_disables_model_invocation() {
        // invocation=user -> disable-model-invocation in
        // the frontmatter, even when the server body brings its own.
        let dir = temp_dir("skill-user-invoked");
        let mut skill = sample_skill("nx-grill-me");
        skill.invocation = Some("user".to_string());
        skill.body =
            Some("---\nname: x\ndisable-model-invocation: true\n---\n\n# Grill".to_string());
        skill.resources.push(SkillResource {
            filename: "questions.md".to_string(),
            body: "q".to_string(),
        });
        write_claude_skill(&dir, &skill).unwrap();

        let files = render_claude_skill_files(&skill);
        let skill_md = &files[0].0;
        let content = fs::read_to_string(dir.join(skill_md)).unwrap();
        let frontmatter = content.split("---").nth(1).unwrap();
        assert!(
            frontmatter.contains("\ndisable-model-invocation: true\n"),
            "got: {content}"
        );
        assert_eq!(
            content.matches("disable-model-invocation").count(),
            1,
            "server frontmatter stripped"
        );
        assert!(dir
            .join(skill_md.replace("SKILL.md", "questions.md"))
            .exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_claude_skill_model_invoked_has_no_key() {
        // Default and older servers (no `invocation`): no key.
        for invocation in [None, Some("model")] {
            let mut skill = sample_skill("nx-review");
            skill.invocation = invocation.map(str::to_string);
            let (_, content) = &render_claude_skill_files(&skill)[0];
            assert!(
                !content.contains("disable-model-invocation"),
                "{invocation:?}"
            );
        }
    }

    #[test]
    fn test_write_claude_agents_writes_one_file_per_actor() {
        let dir = temp_dir("agents");
        let actors = vec![
            ExportedActorFile {
                slug: "planner".to_string(),
                name: "Planner".to_string(),
                role: "primary".to_string(),
                body: "# Planner\n\nPlan things.".to_string(),
                avatar: None::<ActorAvatar>,
                route_alias: None,
            },
            ExportedActorFile {
                slug: "reviewer".to_string(),
                name: "Reviewer".to_string(),
                role: "secondary".to_string(),
                body: "# Reviewer\n\nReview things.".to_string(),
                avatar: None,
                route_alias: None,
            },
        ];

        let written =
            write_claude_agents(&dir, ".nexus", &actors, &[], &ClaudeAgentInputs::default())
                .unwrap();
        assert_eq!(written.len(), 2);
        assert!(dir.join(".claude/agents/planner.md").exists());
        assert!(dir.join(".claude/agents/reviewer.md").exists());
        assert_eq!(
            fs::read_to_string(dir.join(".claude/agents/planner.md")).unwrap(),
            "# Planner\n\nPlan things."
        );

        let _ = fs::remove_dir_all(&dir);
    }

    fn raw_actor(slug: &str) -> ExportedActorFile {
        ExportedActorFile {
            slug: slug.into(),
            name: slug.into(),
            role: "agent".into(),
            body: format!("---\nslug: {slug}\n---\n# {slug}"),
            avatar: None,
            route_alias: None,
        }
    }

    fn lane(slug: &str) -> ClaudeLaneActor {
        ClaudeLaneActor {
            slug: slug.into(),
            profile_slug: "local-coder-main".into(),
            body: String::new(),
            context_window: None,
        }
    }

    #[test]
    fn test_claude_agents_replace_raw_actor_markdown() {
        let agents = vec![ClaudeAgentFile {
            slug: "planner".into(),
            path: ".claude/agents/planner.md".into(),
            body: "---\nname: planner\ndescription: \"Plans\"\nmodel: sonnet\n---\n\nPlan.\n"
                .into(),
        }];
        let inputs = ClaudeAgentInputs {
            claude_agents: Some(&agents),
            ..Default::default()
        };
        let files =
            claude_agent_files(&[raw_actor("planner"), raw_actor("reviewer")], &[], &inputs);
        // Only the backend's subagents: no fallback to raw markdown, even for
        // actors the backend left out.
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, ".claude/agents/planner.md");
        assert!(files[0].1.contains("model: sonnet"));
    }

    #[test]
    fn test_lane_actors_get_a_delegate_not_their_profile() {
        let lanes = [lane("spark-coder")];
        let inputs = ClaudeAgentInputs {
            lane_actors: &lanes,
            ..Default::default()
        };
        // Older backend (no claude_agents): the raw file of a lane actor is
        // not written either.
        let files = claude_agent_files(
            &[raw_actor("planner"), raw_actor("spark-coder")],
            &[],
            &inputs,
        );
        let paths: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            paths,
            [".claude/agents/planner.md", ".claude/agents/spark-coder.md"]
        );
        let delegate = &files[1].1;
        assert!(delegate.starts_with("---\nname: spark-coder\n"));
        assert!(delegate.contains("tools: Bash"));
        assert!(delegate.contains("nexus actors run spark-coder -p"));
        assert!(delegate.contains("pass through the main session"));
        assert!(!delegate.contains("# spark-coder"));
    }

    #[test]
    fn test_restricted_project_gets_no_delegates_and_drops_stale_ones() {
        let dir = temp_dir("lane-restricted");
        let lanes = [lane("spark-coder")];
        let open = ClaudeAgentInputs {
            lane_actors: &lanes,
            ..Default::default()
        };
        // A delegate from an earlier pull, recorded in the manifest.
        write_claude_agents(&dir, ".nexus", &[], &[], &open).unwrap();
        crate::cmd::pull::record_generated_many(
            &dir,
            ".nexus",
            &claude_agent_files(&[], &[], &open),
        )
        .unwrap();
        assert!(dir.join(".claude/agents/spark-coder.md").exists());

        let restricted = ClaudeAgentInputs {
            restricted: true,
            ..open
        };
        assert!(claude_agent_files(&[], &[], &restricted).is_empty());
        write_claude_agents(&dir, ".nexus", &[], &[], &restricted).unwrap();
        assert!(!dir.join(".claude/agents/spark-coder.md").exists());

        // A recorded delegate with a local edit is kept.
        write_claude_agents(&dir, ".nexus", &[], &[], &open).unwrap();
        crate::cmd::pull::record_generated_many(
            &dir,
            ".nexus",
            &claude_agent_files(&[], &[], &open),
        )
        .unwrap();
        fs::write(dir.join(".claude/agents/spark-coder.md"), "mine").unwrap();
        write_claude_agents(&dir, ".nexus", &[], &[], &restricted).unwrap();
        assert!(dir.join(".claude/agents/spark-coder.md").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_dropped_lane_actor_delegate_is_removed_on_restriction() {
        let dir = temp_dir("dropped-lane-delegate");
        let lanes = [lane("spark-coder")];
        let open = ClaudeAgentInputs {
            lane_actors: &lanes,
            ..Default::default()
        };
        write_claude_agents(&dir, ".nexus", &[], &[], &open).unwrap();
        crate::cmd::pull::record_generated_many(
            &dir,
            ".nexus",
            &claude_agent_files(&[], &[], &open),
        )
        .unwrap();
        // An operator's own agent, recorded with its hash but no delegate.
        fs::write(dir.join(".claude/agents/mine.md"), "mine").unwrap();
        crate::cmd::pull::record_generated_many(
            &dir,
            ".nexus",
            &[(".claude/agents/mine.md".into(), "mine".into())],
        )
        .unwrap();
        // A failed export (no inputs) withdraws nothing.
        write_claude_agents(&dir, ".nexus", &[], &[], &ClaudeAgentInputs::default()).unwrap();
        assert!(dir.join(".claude/agents/spark-coder.md").exists());
        // The same export restricts the project and drops the actor.
        let restricted = ClaudeAgentInputs {
            restricted: true,
            export_ok: true,
            ..Default::default()
        };
        write_claude_agents(&dir, ".nexus", &[], &[], &restricted).unwrap();
        assert!(!dir.join(".claude/agents/spark-coder.md").exists());
        assert!(dir.join(".claude/agents/mine.md").exists());
        let recorded = crate::cmd::pull::load_pull_manifest(&dir, ".nexus");
        assert!(!recorded.contains_key(".claude/agents/spark-coder.md"));
        let _ = fs::remove_dir_all(&dir);
    }

    fn event(name: &str, matcher: Option<&str>) -> nexus_core::api::ClaudeHookEvent {
        nexus_core::api::ClaudeHookEvent {
            event: name.to_string(),
            matcher: matcher.map(str::to_string),
            timeout: None,
        }
    }

    fn hook_commands(dir: &Path, event: &str) -> Vec<String> {
        read_claude_settings(dir)["hooks"][event]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .flat_map(|e| e["hooks"].as_array().cloned().unwrap_or_default())
                    .filter_map(|h| h["command"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn test_retired_event_of_a_kept_adapter_is_removed() {
        let dir = temp_dir("retired-event");
        let path = ".claude/hooks/guard.mjs";
        let mut adapter = sample_adapter("guard", path);
        adapter.hook_events = vec![event("PostToolUse", Some("Bash")), event("Stop", None)];
        merge_claude_hooks(&dir, std::slice::from_ref(&adapter), None).unwrap();
        let previous: BTreeMap<_, _> = [hook_lock_entry(
            "guard",
            path,
            &adapter.body,
            &[("PostToolUse", Some("Bash")), ("Stop", None)],
        )]
        .into_iter()
        .collect();
        // The next export registers the same script for Stop only.
        adapter.hook_events = vec![event("Stop", None)];
        merge_claude_hooks(&dir, std::slice::from_ref(&adapter), Some(&previous)).unwrap();
        assert!(hook_commands(&dir, "PostToolUse").is_empty());
        assert_eq!(hook_commands(&dir, "Stop"), [hook_command(path, "Stop")]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_retired_matcher_of_a_kept_event_is_removed() {
        let dir = temp_dir("retired-matcher");
        let path = ".claude/hooks/guard.mjs";
        let mut adapter = sample_adapter("guard", path);
        adapter.hook_events = vec![
            event("PreToolUse", Some("Bash")),
            event("PreToolUse", Some("Edit")),
        ];
        merge_claude_hooks(&dir, std::slice::from_ref(&adapter), None).unwrap();
        let previous: BTreeMap<_, _> = [hook_lock_entry(
            "guard",
            path,
            &adapter.body,
            &[("PreToolUse", Some("Bash")), ("PreToolUse", Some("Edit"))],
        )]
        .into_iter()
        .collect();
        adapter.hook_events = vec![event("PreToolUse", Some("Edit"))];
        merge_claude_hooks(&dir, std::slice::from_ref(&adapter), Some(&previous)).unwrap();
        let entries = read_claude_settings(&dir)["hooks"]["PreToolUse"].clone();
        let matchers: Vec<_> = entries
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["matcher"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(matchers, ["Edit"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_hook_with_a_longer_script_name_is_not_a_duplicate() {
        let dir = temp_dir("hook-partial-path");
        let operator = "node \"${CLAUDE_PROJECT_DIR}/.claude/hooks/guard.mjs.bak\" stop";
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": operator}]}]}})
                .to_string(),
        )
        .unwrap();
        let mut adapter = sample_adapter("guard", ".claude/hooks/guard.mjs");
        adapter.hook_events = vec![event("Stop", None)];
        let (appended, _) = merge_claude_hooks(&dir, &[adapter], None).unwrap();
        assert_eq!(appended, 1);
        assert_eq!(
            hook_commands(&dir, "Stop"),
            [
                operator.to_string(),
                hook_command(".claude/hooks/guard.mjs", "Stop")
            ]
        );
        assert!(command_runs_script(
            "node .claude/hooks/guard.mjs stop",
            ".claude/hooks/guard.mjs"
        ));
        assert!(command_runs_script(
            "node .claude/hooks/guard.mjs; echo done",
            ".claude/hooks/guard.mjs"
        ));
        assert!(!command_runs_script(
            "node .claude/hooks/guard.mjs.bak; echo done",
            ".claude/hooks/guard.mjs"
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_invalid_settings_file_is_left_untouched() {
        let dir = temp_dir("invalid-settings");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        let broken = "{\n  \"permissions\": {\"allow\": [\"Bash(ls)\"]},\n}\n";
        fs::write(dir.join(".claude/settings.json"), broken).unwrap();
        let mut adapter = sample_adapter("guard", ".claude/hooks/guard.mjs");
        adapter.hook_events = vec![event("Stop", None)];
        let spec = sample_ccx_spec(&["model"], &[("model", serde_json::json!("opus"))]);
        render_claude_projection(
            &dir,
            "Test Project",
            ".nexus",
            &[],
            &[],
            &[],
            None,
            &[adapter],
            None,
            Some(Some(&spec)),
            None,
            &ClaudeAgentInputs::default(),
            false,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(".claude/settings.json")).unwrap(),
            broken
        );
        assert!(
            merge_claude_generic_settings_checked(&dir, Some(&spec), None)
                .unwrap()
                .is_none()
        );
        assert!(merge_claude_hooks_checked(
            &dir,
            &[sample_adapter("guard", ".claude/hooks/guard.mjs")],
            None
        )
        .unwrap()
        .is_none());
        // Nothing recorded as managed that was not merged.
        let lock = ccx::load_lock(&dir, ".nexus");
        assert!(lock
            .as_ref()
            .is_none_or(|l| l.hooks.is_empty() && l.settings.is_none()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_failed_export_keeps_managed_settings_and_hooks() {
        let dir = temp_dir("failed-export");
        let mut adapter = sample_adapter("guard", ".claude/hooks/guard.mjs");
        adapter.hook_events = vec![event("Stop", None)];
        let spec = sample_ccx_spec(
            &["permissions.deny"],
            &[("permissions.deny", serde_json::json!(["Bash(rm -rf:*)"]))],
        );
        let run = |adapters: &[ClaudeHookAdapter], settings| {
            render_claude_projection(
                &dir,
                "Test Project",
                ".nexus",
                &[],
                &[],
                &[],
                None,
                adapters,
                None,
                settings,
                None,
                &ClaudeAgentInputs::default(),
                false,
            )
            .unwrap()
        };
        run(std::slice::from_ref(&adapter), Some(Some(&spec)));
        let before = fs::read_to_string(dir.join(".claude/settings.json")).unwrap();
        let lock_before = ccx::load_lock(&dir, ".nexus").unwrap();
        // The export failed: no adapters, no settings spec.
        run(&[], None);
        assert_eq!(
            fs::read_to_string(dir.join(".claude/settings.json")).unwrap(),
            before
        );
        let lock = ccx::load_lock(&dir, ".nexus").unwrap();
        assert_eq!(lock.hooks.len(), lock_before.hooks.len());
        assert_eq!(lock.settings, lock_before.settings);
        // A successful export without them withdraws them.
        run(&[], Some(None));
        assert!(hook_commands(&dir, "Stop").is_empty());
        assert!(read_claude_settings(&dir)["permissions"]["deny"]
            .as_array()
            .is_none_or(|d| d.is_empty()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_co_author_policy_covers_commit_attribution() {
        let dir = temp_dir("commit-attribution");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            r#"{"attribution": {"commit": "Co-Authored-By: someone", "pr": "made with care"}}"#,
        )
        .unwrap();
        assert!(merge_claude_co_authored_by(&dir, Some(false), false).unwrap());
        let s = read_claude_settings(&dir);
        assert_eq!(s["includeCoAuthoredBy"], false);
        assert_eq!(s["attribution"]["commit"], "");
        assert_eq!(s["attribution"]["pr"], "made with care");
        assert!(!merge_claude_co_authored_by(&dir, Some(false), false).unwrap());
        // The explicit opt-in drops the empty text again.
        assert!(merge_claude_co_authored_by(&dir, Some(true), false).unwrap());
        let s = read_claude_settings(&dir);
        assert!(s["attribution"].get("commit").is_none());
        assert_eq!(s["attribution"]["pr"], "made with care");
        // An attribution managed by the export is left to the export.
        fs::write(
            dir.join(".claude/settings.json"),
            r#"{"attribution": {"commit": "text"}}"#,
        )
        .unwrap();
        merge_claude_co_authored_by(&dir, Some(false), true).unwrap();
        assert_eq!(read_claude_settings(&dir)["attribution"]["commit"], "text");
        // On a failed export, an attribution the lock records as managed
        // keeps its value.
        ccx::record_settings_in_lock(
            &dir,
            ".nexus",
            Some(&sample_ccx_spec(
                &["attribution"],
                &[("attribution", serde_json::json!({"commit": "text"}))],
            )),
            None,
            None,
        )
        .unwrap();
        render_claude_projection(
            &dir,
            "Test Project",
            ".nexus",
            &[],
            &[],
            &[],
            None,
            &[],
            Some(false),
            None,
            None,
            &ClaudeAgentInputs::default(),
            false,
        )
        .unwrap();
        assert_eq!(read_claude_settings(&dir)["attribution"]["commit"], "text");
        let _ = fs::remove_dir_all(&dir);
    }

    fn guard_adapter(events: &[(&str, Option<&str>, Option<u64>)]) -> ClaudeHookAdapter {
        ClaudeHookAdapter {
            plugin_name: "guard".to_string(),
            target_path: ".claude/hooks/nexus-guard.mjs".to_string(),
            body: "// guard".to_string(),
            hook_events: events
                .iter()
                .map(
                    |(event, matcher, timeout)| nexus_core::api::ClaudeHookEvent {
                        event: (*event).to_string(),
                        matcher: matcher.map(str::to_string),
                        timeout: *timeout,
                    },
                )
                .collect(),
        }
    }

    /// The lock record a pull writes from a merge.
    fn lock_from_merge(
        adapter: &ClaudeHookAdapter,
        merge: HookMerge,
    ) -> std::collections::BTreeMap<String, ccx::CcxLockHookEntry> {
        let mut owned = merge.owned;
        std::collections::BTreeMap::from([(
            adapter.target_path.clone(),
            ccx::CcxLockHookEntry {
                plugin_name: adapter.plugin_name.clone(),
                target_path: adapter.target_path.clone(),
                file_sha256: nexus_core::hash::sha256_hex(&adapter.body),
                registrations: owned.remove(&adapter.target_path).unwrap_or_default(),
            },
        )])
    }

    #[test]
    fn test_operator_hook_with_own_timeout_is_never_owned_or_removed() {
        let dir = temp_dir("hooks-operator-timeout");
        let cmd = hook_command(".claude/hooks/nexus-guard.mjs", "PreToolUse");
        let operator = serde_json::json!({"matcher": "Bash", "hooks": [
            {"type": "command", "command": cmd, "timeout": 30}
        ]});
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::json!({"hooks": {"PreToolUse": [operator.clone()]}}).to_string(),
        )
        .unwrap();

        let both = guard_adapter(&[("PreToolUse", Some("Bash"), None), ("Stop", None, None)]);
        let merge = merge_claude_hooks_checked(&dir, std::slice::from_ref(&both), None)
            .unwrap()
            .unwrap();
        assert_eq!(merge.appended, 1, "only Stop is inserted");
        let lock = lock_from_merge(&both, merge);
        let regs = &lock[&both.target_path].registrations;
        assert_eq!(regs.len(), 1);
        assert_eq!(regs[0].event, "Stop");
        assert!(regs[0].owned);

        // The adapter drops PreToolUse: the operator's entry stays.
        let stop_only = guard_adapter(&[("Stop", None, None)]);
        merge_claude_hooks_checked(&dir, std::slice::from_ref(&stop_only), Some(&lock))
            .unwrap()
            .unwrap();
        let settings = read_claude_settings(&dir);
        assert_eq!(
            settings["hooks"]["PreToolUse"],
            serde_json::json!([operator])
        );
        assert_eq!(settings["hooks"]["Stop"].as_array().unwrap().len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_operator_identical_hook_stays_with_its_script() {
        let dir = temp_dir("hooks-operator-identical");
        let adapter = guard_adapter(&[("Stop", None, None)]);
        let entry = generated_hook_entry(&hook_command(&adapter.target_path, "Stop"), None, None);
        fs::create_dir_all(dir.join(".claude/hooks")).unwrap();
        fs::write(dir.join(&adapter.target_path), &adapter.body).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::json!({"hooks": {"Stop": [entry.clone()]}}).to_string(),
        )
        .unwrap();

        // Already in place, not recorded: the operator's.
        let merge = merge_claude_hooks_checked(&dir, std::slice::from_ref(&adapter), None)
            .unwrap()
            .unwrap();
        assert_eq!(merge.appended, 0);
        let lock = lock_from_merge(&adapter, merge);
        assert!(lock[&adapter.target_path].registrations.is_empty());

        // The adapter is withdrawn: the entry stays, and so does the
        // script it runs; the record is kept for a later retry.
        let merge = merge_claude_hooks_checked(&dir, &[], Some(&lock))
            .unwrap()
            .unwrap();
        assert_eq!(
            read_claude_settings(&dir)["hooks"]["Stop"],
            serde_json::json!([entry])
        );
        assert!(dir.join(&adapter.target_path).exists());
        assert_eq!(merge.retained.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_withdrawn_script_named_by_a_rewritten_hook_is_kept() {
        let dir = temp_dir("hooks-cd-command");
        fs::create_dir_all(dir.join(".claude/hooks")).unwrap();
        fs::write(dir.join(".claude/settings.json"), "{}").unwrap();
        let adapter = guard_adapter(&[("Stop", None, None)]);
        fs::write(dir.join(&adapter.target_path), &adapter.body).unwrap();
        let merge = merge_claude_hooks_checked(&dir, std::slice::from_ref(&adapter), None)
            .unwrap()
            .unwrap();
        let lock = lock_from_merge(&adapter, merge);
        // The operator rewrites the command: no token holds the full path.
        let mine = "cd \"$CLAUDE_PROJECT_DIR/.claude/hooks\" && node nexus-guard.mjs stop";
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::json!({"hooks": {"Stop": [
                {"hooks": [{"type": "command", "command": mine}]}
            ]}})
            .to_string(),
        )
        .unwrap();
        let merge = merge_claude_hooks_checked(&dir, &[], Some(&lock))
            .unwrap()
            .unwrap();
        assert!(dir.join(&adapter.target_path).exists());
        assert_eq!(merge.retained.len(), 1);
        assert_eq!(
            read_claude_settings(&dir)["hooks"]["Stop"][0]["hooks"][0]["command"],
            mine
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_withdrawn_script_edited_and_in_use_keeps_its_record() {
        let dir = temp_dir("hooks-edited-in-use");
        fs::create_dir_all(dir.join(".claude/hooks")).unwrap();
        fs::write(dir.join(".claude/settings.json"), "{}").unwrap();
        let adapter = guard_adapter(&[("Stop", None, None)]);
        fs::write(dir.join(&adapter.target_path), &adapter.body).unwrap();
        let merge = merge_claude_hooks_checked(&dir, std::slice::from_ref(&adapter), None)
            .unwrap()
            .unwrap();
        let lock = lock_from_merge(&adapter, merge);
        // The operator edits both the hook (a timeout) and the script.
        let mut settings = read_claude_settings(&dir);
        settings["hooks"]["Stop"][0]["hooks"][0]["timeout"] = serde_json::json!(5);
        fs::write(dir.join(".claude/settings.json"), settings.to_string()).unwrap();
        fs::write(dir.join(&adapter.target_path), "// mine").unwrap();
        let merge = merge_claude_hooks_checked(&dir, &[], Some(&lock))
            .unwrap()
            .unwrap();
        assert_eq!(merge.retained.len(), 1);
        assert_eq!(merge.retained[0].registrations.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_older_lock_record_is_taken_over_only_when_exact_and_sent() {
        let dir = temp_dir("hooks-legacy-record");
        let adapter = guard_adapter(&[("Stop", None, None)]);
        let stop = generated_hook_entry(&hook_command(&adapter.target_path, "Stop"), None, None);
        let pre = generated_hook_entry(
            &hook_command(&adapter.target_path, "PreToolUse"),
            Some("Bash"),
            None,
        );
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::json!({"hooks": {"Stop": [stop.clone()], "PreToolUse": [pre.clone()]}})
                .to_string(),
        )
        .unwrap();
        // An older CLI recorded both, without the ownership marker.
        let (path, mut legacy) = hook_lock_entry(
            "guard",
            &adapter.target_path,
            &adapter.body,
            &[("Stop", None), ("PreToolUse", Some("Bash"))],
        );
        for reg in &mut legacy.registrations {
            reg.owned = false;
        }
        let previous = std::collections::BTreeMap::from([(path, legacy)]);

        let merge =
            merge_claude_hooks_checked(&dir, std::slice::from_ref(&adapter), Some(&previous))
                .unwrap()
                .unwrap();
        // Stop is still sent and exact: taken over. PreToolUse is retired
        // but ambiguous: left in place, and kept as an unowned record for
        // an explicit cleanup.
        let owned = &merge.owned[&adapter.target_path];
        assert_eq!(owned.len(), 2);
        assert_eq!(owned[0].event, "Stop");
        assert!(owned[0].owned);
        assert_eq!(owned[1].event, "PreToolUse");
        assert!(!owned[1].owned);
        let settings = read_claude_settings(&dir);
        assert_eq!(settings["hooks"]["PreToolUse"], serde_json::json!([pre]));
        assert_eq!(settings["hooks"]["Stop"], serde_json::json!([stop]));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_timeout_change_replaces_an_unchanged_nexus_entry() {
        let dir = temp_dir("hooks-timeout-change");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(dir.join(".claude/settings.json"), "{}").unwrap();
        let old = guard_adapter(&[("Stop", None, Some(10))]);
        let merge = merge_claude_hooks_checked(&dir, std::slice::from_ref(&old), None)
            .unwrap()
            .unwrap();
        let lock = lock_from_merge(&old, merge);
        assert_eq!(lock[&old.target_path].registrations[0].timeout, Some(10));

        let new = guard_adapter(&[("Stop", None, Some(20))]);
        merge_claude_hooks_checked(&dir, std::slice::from_ref(&new), Some(&lock))
            .unwrap()
            .unwrap();
        let stop = read_claude_settings(&dir)["hooks"]["Stop"].clone();
        assert_eq!(stop.as_array().unwrap().len(), 1);
        assert_eq!(stop[0]["hooks"][0]["timeout"], 20);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_settings_lock_records_only_what_nexus_wrote() {
        let dir = temp_dir("settings-ownership");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        let status = serde_json::json!({"type": "command", "command": "mine"});
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::json!({
                "enabledPlugins": {"p@m": true},
                "statusLine": status,
            })
            .to_string(),
        )
        .unwrap();
        let spec = sample_ccx_spec(
            &["enabledPlugins", "statusLine", "permissions.deny"],
            &[
                (
                    "enabledPlugins",
                    serde_json::json!({"p@m": true, "q@m": true}),
                ),
                ("statusLine", status.clone()),
                ("permissions", serde_json::json!({"deny": ["Bash(rm:*)"]})),
            ],
        );
        let render = |settings: Option<&ClaudeSettingsSpec>| {
            render_claude_projection(
                &dir,
                "Test Project",
                ".nexus",
                &[],
                &[],
                &[],
                None,
                &[],
                Some(false),
                Some(settings),
                None,
                &ClaudeAgentInputs::default(),
                false,
            )
            .unwrap();
        };
        render(Some(&spec));
        let lock = ccx::load_lock(&dir, ".nexus").unwrap();
        assert_eq!(lock.settings.as_ref(), Some(&spec));
        let owned = lock.settings_owned.unwrap();
        assert_eq!(
            owned.managed_keys,
            vec!["enabledPlugins".to_string(), "permissions.deny".to_string()]
        );
        assert_eq!(
            owned.value("enabledPlugins"),
            Some(&serde_json::json!({"q@m": true}))
        );

        // A second pull keeps what Nexus wrote as its own.
        render(Some(&spec));
        let lock = ccx::load_lock(&dir, ".nexus").unwrap();
        assert_eq!(lock.settings_owned.as_ref(), Some(&owned));

        // The export stops sending them: only Nexus's entries go.
        let empty = sample_ccx_spec(&[], &[]);
        render(Some(&empty));
        let settings = read_claude_settings(&dir);
        assert_eq!(settings["enabledPlugins"], serde_json::json!({"p@m": true}));
        assert_eq!(settings["statusLine"], status);
        assert!(!settings["permissions"]["deny"]
            .as_array()
            .is_some_and(|d| d.contains(&serde_json::json!("Bash(rm:*)"))));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_settings_from_an_older_lock_are_kept() {
        let dir = temp_dir("settings-ownership-legacy");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::json!({"enabledPlugins": {"p@m": true}}).to_string(),
        )
        .unwrap();
        // An older CLI recorded the requested entry without ownership.
        let spec = sample_ccx_spec(
            &["enabledPlugins"],
            &[("enabledPlugins", serde_json::json!({"p@m": true}))],
        );
        ccx::record_settings_in_lock(&dir, ".nexus", Some(&spec), None, None).unwrap();
        let empty = sample_ccx_spec(&[], &[]);
        render_claude_projection(
            &dir,
            "Test Project",
            ".nexus",
            &[],
            &[],
            &[],
            None,
            &[],
            Some(false),
            Some(Some(&empty)),
            None,
            &ClaudeAgentInputs::default(),
            false,
        )
        .unwrap();
        assert_eq!(
            read_claude_settings(&dir)["enabledPlugins"],
            serde_json::json!({"p@m": true})
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn render_settings(dir: &Path, spec: &ClaudeSettingsSpec) {
        render_claude_projection(
            dir,
            "Test Project",
            ".nexus",
            &[],
            &[],
            &[],
            None,
            &[],
            Some(false),
            Some(Some(spec)),
            None,
            &ClaudeAgentInputs::default(),
            false,
        )
        .unwrap();
    }

    #[test]
    fn test_older_records_of_a_still_managed_key_leave_with_the_export() {
        let dir = temp_dir("settings-legacy-managed");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        let rules = serde_json::json!(["Read(./.env)", "Read(./.env.local)"]);
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::json!({"permissions": {"deny": ["Read(./.env)", "Read(./.env.local)", "Bash(rm:*)"]},
                               "enabledPlugins": {"p@m": true}})
            .to_string(),
        )
        .unwrap();
        // An older CLI recorded the rules and a plugin without ownership.
        let older = sample_ccx_spec(
            &["permissions.deny", "enabledPlugins"],
            &[
                ("permissions", serde_json::json!({"deny": rules})),
                ("enabledPlugins", serde_json::json!({"p@m": true})),
            ],
        );
        ccx::record_settings_in_lock(&dir, ".nexus", Some(&older), None, None).unwrap();

        // The export still manages the key but sends no rules any more.
        let allowed = sample_ccx_spec(
            &["permissions.deny"],
            &[("permissions", serde_json::json!({"deny": []}))],
        );
        render_settings(&dir, &allowed);
        let settings = read_claude_settings(&dir);
        assert_eq!(
            settings["permissions"]["deny"],
            serde_json::json!(["Bash(rm:*)"])
        );
        // A key the export stopped managing keeps its older entries.
        assert_eq!(settings["enabledPlugins"], serde_json::json!({"p@m": true}));
        let lock = ccx::load_lock(&dir, ".nexus").unwrap();
        let legacy = lock.settings_legacy.clone().unwrap();
        assert_eq!(legacy.managed_keys, vec!["enabledPlugins".to_string()]);

        // A managed key without a value keeps its older record.
        let lock = ccx::load_lock(&dir, ".nexus").unwrap();
        let no_value = sample_ccx_spec(&["enabledPlugins"], &[]);
        assert_eq!(
            lock.legacy_after_pull(Some(&no_value))
                .map(|l| l.managed_keys),
            Some(vec!["enabledPlugins".to_string()])
        );
        assert!(lock
            .settings_for_pull(Some(&no_value))
            .is_none_or(|s| !s.managed_keys.contains(&"enabledPlugins".to_string())));

        // A rule the operator adds afterwards is theirs.
        let mut settings = settings;
        settings["permissions"]["deny"] = serde_json::json!(["Bash(rm:*)", "Read(./.env)"]);
        fs::write(dir.join(".claude/settings.json"), settings.to_string()).unwrap();
        render_settings(&dir, &allowed);
        assert_eq!(
            read_claude_settings(&dir)["permissions"]["deny"],
            serde_json::json!(["Bash(rm:*)", "Read(./.env)"])
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_older_records_still_sent_are_taken_over() {
        let dir = temp_dir("settings-legacy-takeover");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        let rules = serde_json::json!(["Read(./.env)"]);
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::json!({"permissions": {"deny": ["Read(./.env)"]}}).to_string(),
        )
        .unwrap();
        let older = sample_ccx_spec(
            &["permissions.deny"],
            &[("permissions", serde_json::json!({"deny": rules}))],
        );
        ccx::record_settings_in_lock(&dir, ".nexus", Some(&older), None, None).unwrap();

        // Still sent: recorded as Nexus's, no older record left.
        render_settings(&dir, &older);
        let lock = ccx::load_lock(&dir, ".nexus").unwrap();
        assert_eq!(
            lock.settings_owned
                .as_ref()
                .and_then(|o| o.value("permissions.deny")),
            Some(&rules)
        );
        assert!(lock.settings_legacy.is_none());

        // Dropped later: removed.
        let allowed = sample_ccx_spec(
            &["permissions.deny"],
            &[("permissions", serde_json::json!({"deny": []}))],
        );
        render_settings(&dir, &allowed);
        assert_eq!(
            read_claude_settings(&dir)["permissions"]["deny"],
            serde_json::json!([])
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_settings_from_an_older_lock_are_carried_over() {
        let dir = temp_dir("settings-legacy-carry");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::json!({"enabledPlugins": {"p@m": true}}).to_string(),
        )
        .unwrap();
        let spec = sample_ccx_spec(
            &["enabledPlugins"],
            &[("enabledPlugins", serde_json::json!({"p@m": true}))],
        );
        ccx::record_settings_in_lock(&dir, ".nexus", Some(&spec), None, None).unwrap();
        let empty = sample_ccx_spec(&[], &[]);
        for _ in 0..2 {
            render_claude_projection(
                &dir,
                "Test Project",
                ".nexus",
                &[],
                &[],
                &[],
                None,
                &[],
                Some(false),
                Some(Some(&empty)),
                None,
                &ClaudeAgentInputs::default(),
                false,
            )
            .unwrap();
        }
        // Kept on disk, and still recorded for `nexus deinit`.
        let lock = ccx::load_lock(&dir, ".nexus").unwrap();
        assert_eq!(lock.settings_legacy.as_ref(), Some(&spec));
        assert_eq!(lock.removable_settings(true).len(), 2);
        assert_eq!(lock.removable_settings(false).len(), 1);
        let mut settings = read_claude_settings(&dir);
        super::super::projection_cleanup::strip_nexus_settings(
            &mut settings,
            Some(&lock),
            false,
            true,
        );
        assert!(settings.get("enabledPlugins").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_settings_write_keeps_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("atomic-settings");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        let path = dir.join(".claude/settings.json");
        fs::write(&path, "{}").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(merge_claude_baseline_permissions(&dir).unwrap() > 0);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // No temporary file is left behind.
        let left: Vec<_> = fs::read_dir(dir.join(".claude"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(left.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_claude_md_block_markers_are_checked() {
        let dir = temp_dir("claude-md-markers");
        // Only one marker: malformed, left alone.
        let one = format!("{CLAUDE_MD_MANAGED_BEGIN}\nhalf\n");
        fs::write(dir.join("CLAUDE.md"), &one).unwrap();
        let out = merge_claude_md_managed_block(&dir, Some("block"), None, false).unwrap();
        assert_eq!(out, ClaudeMdOutcome::Skipped);
        assert_eq!(fs::read_to_string(dir.join("CLAUDE.md")).unwrap(), one);
        // Two BEGIN markers and one END: operator text between them stays.
        let two = format!(
            "{CLAUDE_MD_MANAGED_BEGIN}\nmine\n{CLAUDE_MD_MANAGED_BEGIN}\nold\n{CLAUDE_MD_MANAGED_END}\n"
        );
        fs::write(dir.join("CLAUDE.md"), &two).unwrap();
        let out = merge_claude_md_managed_block(&dir, Some("block"), None, false).unwrap();
        assert_eq!(out, ClaudeMdOutcome::Skipped);
        assert_eq!(fs::read_to_string(dir.join("CLAUDE.md")).unwrap(), two);
        // A block quoting a marker is not written.
        fs::write(dir.join("CLAUDE.md"), "own text\n").unwrap();
        let quoted = format!("see {CLAUDE_MD_MANAGED_END} and more");
        let out = merge_claude_md_managed_block(&dir, Some(&quoted), None, false).unwrap();
        assert_eq!(out, ClaudeMdOutcome::Skipped);
        assert_eq!(
            fs::read_to_string(dir.join("CLAUDE.md")).unwrap(),
            "own text\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_skill_frontmatter_crlf_reserved_name_and_escaping() {
        let crlf = "---\r\nname: old\r\n---\r\n# Body\r\nline\r\n";
        assert_eq!(strip_frontmatter(crlf), "# Body\r\nline\r\n");
        assert_eq!(strip_frontmatter("---\nname: x\n---\nbody"), "body");
        assert_eq!(
            strip_frontmatter("---\nname: x\n----\nbody"),
            "---\nname: x\n----\nbody"
        );

        let mut skill = sample_skill("nexus-x");
        skill.resources = vec![
            SkillResource {
                filename: "skill.md".into(),
                body: "resource".into(),
            },
            SkillResource {
                filename: "helper.py".into(),
                body: "print()".into(),
            },
        ];
        let files: Vec<String> = render_claude_skill_files(&skill)
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        assert_eq!(
            files,
            [
                ".claude/skills/nexus-x/SKILL.md",
                ".claude/skills/nexus-x/helper.py"
            ]
        );

        let escaped = yaml_escape("a\u{8}b\nc\td\u{2028}\"\\");
        assert_eq!(escaped, r#""a\x08b\nc\td\u2028\"\\""#);
        assert!(!escaped.chars().any(char::is_control));
    }

    #[cfg(unix)]
    #[test]
    fn test_skipped_skill_paths_are_not_recorded() {
        let outside = tempfile::tempdir().unwrap();
        let dir = temp_dir("skill-record");
        std::os::unix::fs::symlink(outside.path(), dir.join(".claude")).unwrap();
        let (written, files) = write_claude_skill(&dir, &sample_skill("nexus-x")).unwrap();
        assert!(!written && files.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_settings_target_is_recognized_through_aliases() {
        let dir = temp_dir("settings-alias");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        std::os::unix::fs::symlink(dir.join(".claude"), dir.join("config")).unwrap();
        // Before and after the file exists.
        assert!(is_merged_settings_target(&dir, "config/settings.json"));
        fs::write(dir.join(".claude/settings.json"), "{ invalid,").unwrap();
        std::os::unix::fs::symlink(dir.join(".claude/settings.json"), dir.join("link.json"))
            .unwrap();
        assert!(is_merged_settings_target(&dir, "config/settings.json"));
        assert!(is_merged_settings_target(&dir, "link.json"));
        assert!(is_merged_settings_target(&dir, "./.claude/settings.json"));
        // Other files stay writable.
        assert!(!is_merged_settings_target(&dir, "config/other.json"));
        assert!(!is_merged_settings_target(&dir, "settings.json"));
        let af = ExportedAgentFile {
            file_key: "x".into(),
            target_path: "config/settings.json".into(),
            name: "x".into(),
            description: None,
            category: "config".into(),
            version: 1,
            body: "{}".into(),
            content_hash: None,
            agent_file_id: None,
        };
        crate::cmd::pull::write_agent_file(&dir, &af).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(".claude/settings.json")).unwrap(),
            "{ invalid,"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_is_restricted_classification() {
        assert!(is_restricted_classification(Some("restricted")));
        assert!(is_restricted_classification(Some(" Restricted ")));
        // Raw levels are not gateway classifications.
        assert!(!is_restricted_classification(Some("eu-restricted")));
        assert!(!is_restricted_classification(Some("confidential")));
        assert!(!is_restricted_classification(Some("internal")));
        assert!(!is_restricted_classification(None));
    }

    #[test]
    fn test_from_export_uses_gateway_classification() {
        let export = |extra: serde_json::Value| {
            let mut v = serde_json::json!({
                "project_id": "p", "project_name": "p", "agent_files": [], "count": 0
            });
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            serde_json::from_value::<nexus_core::api::AgentFileExportResponse>(v).unwrap()
        };
        let restricted = export(serde_json::json!({
            "effective_classification": "strictly-confidential",
            "effective_gateway_classification": "restricted"
        }));
        assert!(ClaudeAgentInputs::from_export(Some(&restricted)).restricted);
        // EU RESTRICTED maps to confidential: delegates stay.
        let eu = export(serde_json::json!({
            "effective_classification": "eu-restricted",
            "effective_gateway_classification": "confidential"
        }));
        assert!(!ClaudeAgentInputs::from_export(Some(&eu)).restricted);
        // Older hub without the gateway classification.
        let old = export(serde_json::json!({"effective_classification": "eu-restricted"}));
        assert!(!ClaudeAgentInputs::from_export(Some(&old)).restricted);
    }

    #[test]
    fn test_write_claude_agents_noop_when_empty() {
        let dir = temp_dir("agents-empty");
        let written =
            write_claude_agents(&dir, ".nexus", &[], &[], &ClaudeAgentInputs::default()).unwrap();
        assert_eq!(written.len(), 0);
        assert!(!dir.join(".claude/agents").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_actor_slug_from_agent_file_matches_actors_dir() {
        assert_eq!(
            actor_slug_from_agent_file(".nexus/actors/technical-project-manager.md"),
            Some("technical-project-manager".to_string())
        );
        assert_eq!(
            actor_slug_from_agent_file(".claude/actors/planner.md"),
            Some("planner".to_string())
        );
    }

    #[test]
    fn test_actor_slug_from_agent_file_ignores_non_actor_paths() {
        assert_eq!(actor_slug_from_agent_file(".nexus/AGENTS.md"), None);
        assert_eq!(actor_slug_from_agent_file("CLAUDE.md"), None);
        assert_eq!(
            actor_slug_from_agent_file(".nexus/primary-agents/lead.md"),
            None
        );
        assert_eq!(actor_slug_from_agent_file(".nexus/actors/notes.txt"), None);
    }

    /// Regression test:
    /// actor-based + claude-cli projects delivered actor profiles
    /// exclusively through `agent_files` (generic export list), with an
    /// empty dedicated `actors` field. `.claude/agents/` must still be
    /// populated from that source.
    #[test]
    fn test_write_claude_agents_falls_back_to_agent_files_when_actors_field_empty() {
        let dir = temp_dir("agents-from-agent-files");
        let agent_files = vec![
            ExportedAgentFile {
                file_key: "af1".to_string(),
                target_path: ".nexus/actors/technical-project-manager.md".to_string(),
                name: "Technical Project Manager".to_string(),
                description: None,
                category: "agent".to_string(),
                version: 1,
                body: "# Technical Project Manager".to_string(),
                content_hash: None,
                agent_file_id: None,
            },
            ExportedAgentFile {
                file_key: "af2".to_string(),
                target_path: ".nexus/AGENTS.md".to_string(),
                name: "AGENTS".to_string(),
                description: None,
                category: "agent".to_string(),
                version: 1,
                body: "# Not an actor".to_string(),
                content_hash: None,
                agent_file_id: None,
            },
        ];

        // Dedicated `actors` field is empty, as observed in the field report.
        let written = write_claude_agents(
            &dir,
            ".nexus",
            &[],
            &agent_files,
            &ClaudeAgentInputs::default(),
        )
        .unwrap();
        assert_eq!(written.len(), 1);
        assert!(dir
            .join(".claude/agents/technical-project-manager.md")
            .exists());
        // AGENTS.md itself must not be mistaken for an actor file.
        assert!(!dir.join(".claude/agents/AGENTS.md").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_claude_agents_merges_actors_field_and_agent_files_without_duplicates() {
        let dir = temp_dir("agents-merge");
        let actors = vec![ExportedActorFile {
            slug: "planner".to_string(),
            name: "Planner".to_string(),
            role: "primary".to_string(),
            body: "# Planner (from actors field)".to_string(),
            avatar: None,
            route_alias: None,
        }];
        let agent_files = vec![ExportedAgentFile {
            file_key: "af1".to_string(),
            target_path: ".nexus/actors/reviewer.md".to_string(),
            name: "Reviewer".to_string(),
            description: None,
            category: "agent".to_string(),
            version: 1,
            body: "# Reviewer (from agent_files)".to_string(),
            content_hash: None,
            agent_file_id: None,
        }];

        let written = write_claude_agents(
            &dir,
            ".nexus",
            &actors,
            &agent_files,
            &ClaudeAgentInputs::default(),
        )
        .unwrap();
        assert_eq!(written.len(), 2);
        assert!(dir.join(".claude/agents/planner.md").exists());
        assert!(dir.join(".claude/agents/reviewer.md").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_claude_settings_creates_once() {
        let dir = temp_dir("settings");

        let created = write_claude_settings(&dir, None, None).unwrap();
        assert!(created);
        assert!(dir.join(".claude/settings.json").exists());

        // Simulate user edit, then re-run: must not overwrite.
        fs::write(dir.join(".claude/settings.json"), "user-edited").unwrap();
        let created_again = write_claude_settings(&dir, None, None).unwrap();
        assert!(!created_again);
        assert_eq!(
            fs::read_to_string(dir.join(".claude/settings.json")).unwrap(),
            "user-edited"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_claude_settings_contains_no_secrets() {
        let dir = temp_dir("settings-no-secrets");
        write_claude_settings(&dir, None, None).unwrap();
        let content = fs::read_to_string(dir.join(".claude/settings.json")).unwrap();
        assert!(!content.contains("NEXUS_PRIVATE_TOKEN"));
        assert!(!content.contains("nxs_pat_"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_claude_settings_includes_routing_guard_env_when_provided() {
        let dir = temp_dir("settings-routing-env");
        write_claude_settings(
            &dir,
            Some(".nexus/generated/routing-catalog.json"),
            Some(".nexus/generated/agent-routing.json"),
        )
        .unwrap();
        let content = fs::read_to_string(dir.join(".claude/settings.json")).unwrap();
        assert!(content.contains("NEXUS_ROUTING_GUARD_CATALOG_PATH"));
        assert!(content.contains(".nexus/generated/routing-catalog.json"));
        assert!(content.contains("NEXUS_ROUTING_GUARD_AGENTS_PATH"));
        assert!(content.contains(".nexus/generated/agent-routing.json"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_claude_settings_omits_env_block_when_no_routing_paths() {
        let dir = temp_dir("settings-no-env");
        write_claude_settings(&dir, None, None).unwrap();
        let content = fs::read_to_string(dir.join(".claude/settings.json")).unwrap();
        assert!(!content.contains("\"env\""));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_routing_catalog_writes_model_routes() {
        let dir = temp_dir("routing-catalog");
        let runtime_spec = serde_json::json!({
            "model_routes": [
                {"route_alias": "fast", "provider": "openrouter", "model": "gpt-4o-mini", "lifecycle_status": "active"}
            ]
        });

        let rel_path = write_routing_catalog(&dir, ".nexus", Some(&runtime_spec)).unwrap();
        assert_eq!(
            rel_path,
            Some(".nexus/generated/routing-catalog.json".to_string())
        );
        let content =
            fs::read_to_string(dir.join(".nexus/generated/routing-catalog.json")).unwrap();
        assert!(content.contains("fast"));
        assert!(content.contains("openrouter"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_routing_catalog_noop_without_runtime_spec() {
        let dir = temp_dir("routing-catalog-none");
        let rel_path = write_routing_catalog(&dir, ".nexus", None).unwrap();
        assert_eq!(rel_path, None);
        assert!(!dir.join(".nexus/generated/routing-catalog.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_routing_catalog_noop_when_model_routes_absent() {
        let dir = temp_dir("routing-catalog-absent");
        let runtime_spec = serde_json::json!({ "schema_version": 1 });
        let rel_path = write_routing_catalog(&dir, ".nexus", Some(&runtime_spec)).unwrap();
        assert_eq!(rel_path, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_agent_routing_writes_actors_and_primary_agents() {
        let dir = temp_dir("agent-routing");
        let runtime_spec = serde_json::json!({
            "actors": [{"slug": "planner", "title": "Planner"}],
            "primary_agents": [{"file_key": "af1", "name": "Lead"}]
        });

        let rel_path = write_agent_routing(&dir, ".nexus", Some(&runtime_spec)).unwrap();
        assert_eq!(
            rel_path,
            Some(".nexus/generated/agent-routing.json".to_string())
        );
        let content = fs::read_to_string(dir.join(".nexus/generated/agent-routing.json")).unwrap();
        assert!(content.contains("planner"));
        assert!(content.contains("Lead"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_agent_routing_noop_when_neither_field_present() {
        let dir = temp_dir("agent-routing-absent");
        let runtime_spec = serde_json::json!({ "schema_version": 1 });
        let rel_path = write_agent_routing(&dir, ".nexus", Some(&runtime_spec)).unwrap();
        assert_eq!(rel_path, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_claude_root_md_creates_once() {
        let dir = temp_dir("root-md");

        let created = write_claude_root_md(&dir, "Test Project", ".nexus", false).unwrap();
        assert!(created);
        let content = fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
        assert!(content.contains("Test Project"));
        assert!(content.contains(".nexus/AGENTS.md"));
        assert!(content.contains(".mcp.json"));
        assert!(content.contains("2. Load project directives from `.nexus/directives.md`"));

        // Must not overwrite an existing (user-managed) CLAUDE.md.
        fs::write(dir.join("CLAUDE.md"), "user-edited").unwrap();
        let created_again = write_claude_root_md(&dir, "Test Project", ".nexus", false).unwrap();
        assert!(!created_again);
        assert_eq!(
            fs::read_to_string(dir.join("CLAUDE.md")).unwrap(),
            "user-edited"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_render_claude_root_md_rules_file_wording() {
        let md = render_claude_root_md("Demo", ".nexus", true);
        assert!(md.contains(
            "2. Apply the project directives (always loaded from `.claude/rules/15-nexus-directives.md`; readable copy: `.nexus/directives.md`)"
        ));
        assert!(!md.contains("Load project directives from"));
        // The precedence paragraph stays.
        assert!(md.contains("Instructions in `.nexus/AGENTS.md` and `.nexus/directives.md`"));
    }

    #[test]
    fn test_render_claude_projection_writes_all_artifacts() {
        let dir = temp_dir("full-render");
        let skills = vec![
            sample_skill("nx-sec-scan"),
            sample_skill("nexus-code-review"),
        ];
        let actors = vec![ExportedActorFile {
            slug: "planner".to_string(),
            name: "Planner".to_string(),
            role: "primary".to_string(),
            body: "# Planner".to_string(),
            avatar: None,
            route_alias: None,
        }];

        render_claude_projection(
            &dir,
            "Test Project",
            ".nexus",
            &skills,
            &actors,
            &[],
            None,
            &[],
            None,
            Some(None),
            None,
            &ClaudeAgentInputs::default(),
            false,
        )
        .unwrap();

        assert!(dir.join("CLAUDE.md").exists());
        assert!(dir.join(".claude/settings.json").exists());
        assert!(dir.join(".claude/skills/nexus-sec-scan/SKILL.md").exists());
        assert!(dir
            .join(".claude/skills/nexus-code-review/SKILL.md")
            .exists());
        assert!(dir.join(".claude/agents/planner.md").exists());
        // Hooks scaffolding is intentionally omitted in this pass.
        assert!(!dir.join(".claude/hooks").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_render_claude_projection_writes_routing_guard_inputs_when_runtime_spec_present() {
        let dir = temp_dir("full-render-runtime-spec");
        let skills = vec![sample_skill("nexus-init")];
        let runtime_spec = serde_json::json!({
            "model_routes": [{"route_alias": "fast", "provider": "openrouter", "model": "gpt-4o-mini"}],
            "actors": [{"slug": "planner", "title": "Planner"}]
        });

        render_claude_projection(
            &dir,
            "Test Project",
            ".nexus",
            &skills,
            &[],
            &[],
            Some(&runtime_spec),
            &[],
            None,
            Some(None),
            None,
            &ClaudeAgentInputs::default(),
            false,
        )
        .unwrap();

        assert!(dir.join(".nexus/generated/routing-catalog.json").exists());
        assert!(dir.join(".nexus/generated/agent-routing.json").exists());
        let settings = fs::read_to_string(dir.join(".claude/settings.json")).unwrap();
        assert!(settings.contains("NEXUS_ROUTING_GUARD_CATALOG_PATH"));
        assert!(settings.contains("NEXUS_ROUTING_GUARD_AGENTS_PATH"));

        let _ = fs::remove_dir_all(&dir);
    }

    /// Parity check (acceptance criterion: "A compatibility test
    /// validates the same skill set ... in both projections"). The set of
    /// canonical Claude skill directory names must be derivable 1:1 from
    /// the same skill list the OpenCode command writer consumes, with no
    /// skill silently dropped by the nx-* -> nexus-* migration.
    #[test]
    fn test_claude_skill_set_has_same_cardinality_as_input() {
        let skills = [
            sample_skill("nx-init"),
            sample_skill("nx-sec-scan"),
            sample_skill("nexus-code-review"),
        ];
        let canonical_ids: std::collections::HashSet<String> = skills
            .iter()
            .map(|s| canonical_claude_skill_id(&s.skill_id))
            .collect();
        // No collisions introduced by the nx-* -> nexus-* migration.
        assert_eq!(canonical_ids.len(), skills.len());
        assert!(canonical_ids.contains("nexus-init"));
        assert!(canonical_ids.contains("nexus-sec-scan"));
        assert!(canonical_ids.contains("nexus-code-review"));
    }

    // -------------------------------------------------------------------
    // Hook adapter distribution
    // -------------------------------------------------------------------

    fn sample_adapter(plugin_name: &str, target_path: &str) -> ClaudeHookAdapter {
        ClaudeHookAdapter {
            plugin_name: plugin_name.to_string(),
            target_path: target_path.to_string(),
            body: format!("// {} adapter body", plugin_name),
            hook_events: vec![],
        }
    }

    #[test]
    fn test_kebab_case_event_matches_confirmed_adapter_contract() {
        assert_eq!(kebab_case_event("PostToolUse"), "post-tool-use");
        assert_eq!(kebab_case_event("PreCompact"), "pre-compact");
        assert_eq!(kebab_case_event("PostCompact"), "post-compact");
        assert_eq!(kebab_case_event("SessionStart"), "session-start");
        assert_eq!(kebab_case_event("UserPromptSubmit"), "user-prompt-submit");
        assert_eq!(kebab_case_event("Stop"), "stop");
    }

    #[test]
    fn test_write_claude_hook_adapters_writes_scripts() {
        let dir = temp_dir("hook-adapters-write");
        let mut adapter = sample_adapter("session-guard", ".claude/hooks/nexus-session-guard.mjs");
        adapter.body = "export default function() {}".to_string();

        let written = write_claude_hook_adapters(&dir, &[adapter]).unwrap();
        assert_eq!(written, 1);
        let content =
            fs::read_to_string(dir.join(".claude/hooks/nexus-session-guard.mjs")).unwrap();
        assert_eq!(content, "export default function() {}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_hook_adapters_refuse_unsafe_paths_and_events() {
        let dir = temp_dir("hook-adapters-unsafe");
        let quoted = sample_adapter("evil", ".claude/hooks/x.mjs\"; touch pwned; \"");
        let outside = sample_adapter("out", "../outside.mjs");
        let git = sample_adapter("git", ".git/hooks/pre-commit");
        let written = write_claude_hook_adapters(&dir, &[quoted.clone(), outside, git]).unwrap();
        assert_eq!(written, 0);
        assert!(!dir.join(".git/hooks/pre-commit").exists());

        let mut bad_event = sample_adapter("ok", ".claude/hooks/ok.mjs");
        bad_event.hook_events = vec![nexus_core::api::ClaudeHookEvent {
            event: "Stop; rm -rf x".to_string(),
            matcher: None,
            timeout: None,
        }];
        let mut quoted = quoted;
        quoted.hook_events = vec![nexus_core::api::ClaudeHookEvent {
            event: "Stop".to_string(),
            matcher: None,
            timeout: None,
        }];
        let (appended, _) = merge_claude_hooks(&dir, &[bad_event, quoted], None).unwrap();
        assert_eq!(appended, 0);
        let settings = fs::read_to_string(dir.join(".claude/settings.json")).unwrap_or_default();
        assert!(!settings.contains("pwned") && !settings.contains("rm -rf"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_claude_hook_adapters_resyncs_on_rerun() {
        // Platform-managed generated code: always rewritten, unlike
        // CLAUDE.md/settings.json which are create-once-only.
        let dir = temp_dir("hook-adapters-resync");
        let mut adapter = sample_adapter("session-guard", ".claude/hooks/nexus-session-guard.mjs");
        adapter.body = "// v1".to_string();
        write_claude_hook_adapters(&dir, &[adapter.clone()]).unwrap();

        adapter.body = "// v2".to_string();
        write_claude_hook_adapters(&dir, &[adapter]).unwrap();

        let content =
            fs::read_to_string(dir.join(".claude/hooks/nexus-session-guard.mjs")).unwrap();
        assert_eq!(content, "// v2");

        let _ = fs::remove_dir_all(&dir);
    }

    // ── merge_claude_co_authored_by: hard suppression of the
    // Co-Authored-By trailer ─────────────────

    #[test]
    fn test_merge_co_authored_by_absent_means_suppress() {
        // No settings.json yet, no git_config value at all: must still be
        // written as false, not left for Claude Code's own default.
        let dir = temp_dir("coauthor-absent");
        let changed = merge_claude_co_authored_by(&dir, None, false).unwrap();
        assert!(changed);

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(settings["includeCoAuthoredBy"], false);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_co_authored_by_explicit_false() {
        let dir = temp_dir("coauthor-false");
        merge_claude_co_authored_by(&dir, Some(false), false).unwrap();
        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(settings["includeCoAuthoredBy"], false);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_co_authored_by_explicit_true() {
        let dir = temp_dir("coauthor-true");
        merge_claude_co_authored_by(&dir, Some(true), false).unwrap();
        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(settings["includeCoAuthoredBy"], true);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_co_authored_by_updates_existing_value() {
        // Must overwrite a stale/incorrect value on re-pull, not just skip
        // because the key already exists: this is a correctness flag, not
        // a create-once default.
        let dir = temp_dir("coauthor-update");
        merge_claude_co_authored_by(&dir, Some(true), false).unwrap();
        let changed = merge_claude_co_authored_by(&dir, Some(false), false).unwrap();
        assert!(changed);
        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(settings["includeCoAuthoredBy"], false);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_co_authored_by_is_idempotent() {
        let dir = temp_dir("coauthor-idempotent");
        assert!(merge_claude_co_authored_by(&dir, Some(false), false).unwrap());
        // Second call with the same resolved value must be a no-op.
        assert!(!merge_claude_co_authored_by(&dir, Some(false), false).unwrap());
        assert!(!merge_claude_co_authored_by(&dir, None, false).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_co_authored_by_preserves_other_keys_including_hooks() {
        // Must merge alongside the hooks block and any operator
        // customization, never replace the file.
        let dir = temp_dir("coauthor-preserve");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            r#"{
  "permissions": {},
  "hooks": {
    "PostToolUse": [
      { "matcher": "MyCustomTool", "hooks": [{ "type": "command", "command": "echo custom" }] }
    ]
  }
}
"#,
        )
        .unwrap();

        merge_claude_co_authored_by(&dir, Some(false), false).unwrap();

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(settings["includeCoAuthoredBy"], false);
        assert_eq!(
            settings["hooks"]["PostToolUse"][0]["matcher"],
            "MyCustomTool"
        );
        assert!(settings["permissions"].is_object());

        let _ = fs::remove_dir_all(&dir);
    }

    // ── merge_claude_generic_settings (CCX) ─────────────────────────────

    fn sample_ccx_spec(keys: &[&str], values: &[(&str, serde_json::Value)]) -> ClaudeSettingsSpec {
        let mut map = serde_json::Map::new();
        for (k, v) in values {
            map.insert((*k).to_string(), v.clone());
        }
        ClaudeSettingsSpec {
            managed_keys: keys.iter().map(|s| s.to_string()).collect(),
            values: map,
        }
    }

    #[test]
    fn test_merge_generic_settings_none_spec_is_noop() {
        let dir = temp_dir("ccx-none");
        let appended = merge_claude_generic_settings(&dir, None, None).unwrap();
        assert_eq!(appended, 0);
        assert!(!dir.join(".claude/settings.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_generic_settings_sets_top_level_key() {
        let dir = temp_dir("ccx-top-level");
        let spec = sample_ccx_spec(
            &["statusLine"],
            &[(
                "statusLine",
                serde_json::json!({"type": "command", "command": "node hud.mjs"}),
            )],
        );
        let changed = merge_claude_generic_settings(&dir, Some(&spec), None).unwrap();
        assert_eq!(changed, 1);

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(settings["statusLine"]["command"], "node hud.mjs");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_generic_settings_sets_nested_dot_path() {
        let dir = temp_dir("ccx-nested");
        let spec = sample_ccx_spec(
            &["permissions.deny"],
            &[(
                "permissions.deny",
                serde_json::json!(["Read(./.env)", "Read(./.env.*)"]),
            )],
        );
        merge_claude_generic_settings(&dir, Some(&spec), None).unwrap();

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        let deny = settings["permissions"]["deny"].as_array().unwrap();
        assert!(deny.iter().any(|v| v == "Read(./.env)"));
        assert!(deny.iter().any(|v| v == "Read(./.env.*)"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_generic_settings_unions_array_with_operator_entries() {
        // An operator's own permissions.deny entries must survive
        // alongside Nexus's, not be replaced by them.
        let dir = temp_dir("ccx-array-union");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            r#"{ "permissions": { "deny": ["Read(./secrets.json)"] } }"#,
        )
        .unwrap();

        let spec = sample_ccx_spec(
            &["permissions.deny"],
            &[("permissions.deny", serde_json::json!(["Read(./.env)"]))],
        );
        merge_claude_generic_settings(&dir, Some(&spec), None).unwrap();

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        let deny = settings["permissions"]["deny"].as_array().unwrap();
        assert_eq!(deny.len(), 2);
        assert!(deny.iter().any(|v| v == "Read(./secrets.json)"));
        assert!(deny.iter().any(|v| v == "Read(./.env)"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_generic_settings_applies_nested_values() {
        // The backend sends `values` nested, not under the dotted key:
        // the deny list must still land.
        let dir = temp_dir("ccx-nested-values");
        let spec = sample_ccx_spec(
            &["permissions.deny", "statusLine"],
            &[
                (
                    "permissions",
                    serde_json::json!({"deny": ["Read(./.env)", "Read(./.env.*)"]}),
                ),
                ("statusLine", serde_json::json!({"type": "command"})),
            ],
        );
        assert_eq!(
            merge_claude_generic_settings(&dir, Some(&spec), None).unwrap(),
            2
        );
        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(
            settings["permissions"]["deny"],
            serde_json::json!(["Read(./.env)", "Read(./.env.*)"])
        );
        assert_eq!(settings["statusLine"]["type"], "command");
        assert_eq!(
            merge_claude_generic_settings(&dir, Some(&spec), Some(&spec)).unwrap(),
            0
        );

        // Dropping the key later removes exactly the entries Nexus added.
        let mut raw = settings.clone();
        raw["permissions"]["deny"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!("Read(./mine)"));
        fs::write(dir.join(".claude/settings.json"), raw.to_string()).unwrap();
        let current = sample_ccx_spec(
            &["statusLine"],
            &[("statusLine", serde_json::json!({"type": "command"}))],
        );
        merge_claude_generic_settings(&dir, Some(&current), Some(&spec)).unwrap();
        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(
            settings["permissions"]["deny"],
            serde_json::json!(["Read(./mine)"])
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_generic_settings_array_union_is_idempotent() {
        let dir = temp_dir("ccx-array-idempotent");
        let spec = sample_ccx_spec(
            &["permissions.deny"],
            &[("permissions.deny", serde_json::json!(["Read(./.env)"]))],
        );
        let first = merge_claude_generic_settings(&dir, Some(&spec), None).unwrap();
        assert_eq!(first, 1);
        let second = merge_claude_generic_settings(&dir, Some(&spec), None).unwrap();
        assert_eq!(second, 0, "re-sending the same array must not duplicate it");

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(settings["permissions"]["deny"].as_array().unwrap().len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_generic_settings_preserves_untouched_keys() {
        let dir = temp_dir("ccx-preserve-untouched");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            r#"{ "includeCoAuthoredBy": false, "hooks": { "Stop": [] } }"#,
        )
        .unwrap();

        let spec = sample_ccx_spec(
            &["enabledPlugins"],
            &[(
                "enabledPlugins",
                serde_json::json!({"nexus-core@gatewarden-nexus": true}),
            )],
        );
        merge_claude_generic_settings(&dir, Some(&spec), None).unwrap();

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(settings["includeCoAuthoredBy"], false);
        assert!(settings["hooks"]["Stop"].is_array());
        assert_eq!(
            settings["enabledPlugins"]["nexus-core@gatewarden-nexus"],
            true
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_generic_settings_keeps_operator_plugins() {
        // enabledPlugins is merged per entry, a plugin
        // the operator enabled at project scope survives a pull.
        let dir = temp_dir("ccx-keep-operator-plugins");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            r#"{ "enabledPlugins": { "mine@claude-plugins-official": true } }"#,
        )
        .unwrap();
        let spec = sample_ccx_spec(
            &["enabledPlugins"],
            &[(
                "enabledPlugins",
                serde_json::json!({"frontend-design@claude-plugins-official": true}),
            )],
        );
        assert_eq!(
            merge_claude_generic_settings(&dir, Some(&spec), None).unwrap(),
            1
        );
        let settings = read_claude_settings(&dir);
        assert_eq!(
            settings["enabledPlugins"]["mine@claude-plugins-official"],
            true
        );
        assert_eq!(
            settings["enabledPlugins"]["frontend-design@claude-plugins-official"],
            true
        );
        // Idempotent.
        assert_eq!(
            merge_claude_generic_settings(&dir, Some(&spec), Some(&spec)).unwrap(),
            0
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_generic_settings_missing_value_for_key_is_skipped() {
        // managed_keys lists a path with no corresponding entry in
        // `values`: must not panic, must not write a null.
        let dir = temp_dir("ccx-missing-value");
        let spec = ClaudeSettingsSpec {
            managed_keys: vec!["statusLine".to_string()],
            values: serde_json::Map::new(),
        };
        let changed = merge_claude_generic_settings(&dir, Some(&spec), None).unwrap();
        assert_eq!(changed, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_generic_settings_removes_key_dropped_from_previous() {
        // End-to-end through merge_claude_generic_settings itself (not
        // just ccx::reconcile_settings_removed_keys directly): a key that
        // was previously managed and is no longer sent gets removed.
        let dir = temp_dir("ccx-removes-via-previous");
        let previous = sample_ccx_spec(
            &["statusLine"],
            &[(
                "statusLine",
                serde_json::json!({"type": "command", "command": "node hud.mjs"}),
            )],
        );
        // First call establishes the file with the managed key present.
        merge_claude_generic_settings(&dir, Some(&previous), None).unwrap();
        assert!(fs::read_to_string(dir.join(".claude/settings.json"))
            .unwrap()
            .contains("hud.mjs"));

        // Second call: statusLine is no longer in the new spec at all.
        let current = sample_ccx_spec(&[], &[]);
        let changed = merge_claude_generic_settings(&dir, Some(&current), Some(&previous)).unwrap();
        assert_eq!(changed, 1);

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert!(settings.get("statusLine").is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_render_claude_projection_removes_settings_key_across_two_pulls() {
        // Full round trip through render_claude_projection + the CCX
        // lock: first "pull" writes a managed key and records it in the
        // lock; second "pull" (simulating the backend no longer sending
        // that key) removes it via the lock's recorded previous state.
        let dir = temp_dir("ccx-two-pulls");
        let first_settings = sample_ccx_spec(
            &["statusLine"],
            &[(
                "statusLine",
                serde_json::json!({"type": "command", "command": "node hud.mjs"}),
            )],
        );

        render_claude_projection(
            &dir,
            "Test Project",
            ".nexus",
            &[],
            &[],
            &[],
            None,
            &[],
            None,
            Some(Some(&first_settings)),
            None,
            &ClaudeAgentInputs::default(),
            false,
        )
        .unwrap();

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert!(settings.get("statusLine").is_some());

        // Second pull: backend stops sending claude_settings entirely.
        render_claude_projection(
            &dir,
            "Test Project",
            ".nexus",
            &[],
            &[],
            &[],
            None,
            &[],
            None,
            Some(None),
            None,
            &ClaudeAgentInputs::default(),
            false,
        )
        .unwrap();

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert!(
            settings.get("statusLine").is_none(),
            "statusLine should have been removed once no longer sent"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    // ── merge_claude_md_managed_block ───────────

    #[test]
    fn test_merge_claude_md_none_block_is_noop() {
        let dir = temp_dir("claudemd-none");
        let changed = merge_claude_md_managed_block(&dir, None, None, false).unwrap();
        assert_eq!(changed, ClaudeMdOutcome::Skipped);
        assert!(!dir.join("CLAUDE.md").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_md_creates_file_with_markers() {
        let dir = temp_dir("claudemd-create");
        let changed =
            merge_claude_md_managed_block(&dir, Some("Nexus rules here."), None, false).unwrap();
        assert!(matches!(changed, ClaudeMdOutcome::Written(_)));
        let content = fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
        assert!(content.contains(CLAUDE_MD_MANAGED_BEGIN));
        assert!(content.contains(CLAUDE_MD_MANAGED_END));
        assert!(content.contains("Nexus rules here."));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_md_inserts_at_top_preserving_existing_content() {
        let dir = temp_dir("claudemd-insert-top");
        fs::write(
            dir.join("CLAUDE.md"),
            "# My own project notes\n\nDo not touch.",
        )
        .unwrap();

        merge_claude_md_managed_block(&dir, Some("Nexus rules here."), None, false).unwrap();

        let content = fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
        assert!(content.contains("Nexus rules here."));
        assert!(content.contains("# My own project notes"));
        assert!(content.contains("Do not touch."));
        // Managed block must come before the user's own content.
        assert!(
            content.find(CLAUDE_MD_MANAGED_BEGIN).unwrap()
                < content.find("My own project notes").unwrap()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_md_replaces_only_between_existing_markers() {
        let dir = temp_dir("claudemd-replace");
        fs::write(
            dir.join("CLAUDE.md"),
            format!(
                "Preamble.\n\n{}\nold content\n{}\n\n# User section\nUser text.",
                CLAUDE_MD_MANAGED_BEGIN, CLAUDE_MD_MANAGED_END
            ),
        )
        .unwrap();

        let changed =
            merge_claude_md_managed_block(&dir, Some("new content"), None, false).unwrap();
        assert!(matches!(changed, ClaudeMdOutcome::Written(_)));

        let content = fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
        assert!(content.contains("new content"));
        assert!(!content.contains("old content"));
        assert!(content.contains("Preamble."));
        assert!(content.contains("# User section"));
        assert!(content.contains("User text."));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_md_is_idempotent() {
        let dir = temp_dir("claudemd-idempotent");
        let first =
            merge_claude_md_managed_block(&dir, Some("stable content"), None, false).unwrap();
        let ClaudeMdOutcome::Written(sha) = first else {
            panic!("expected Written, got {first:?}");
        };
        let second =
            merge_claude_md_managed_block(&dir, Some("stable content"), Some(&sha), false).unwrap();
        assert_eq!(
            second,
            ClaudeMdOutcome::Unchanged(sha),
            "re-sending the same block must be a no-op"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_md_coexists_with_other_managed_blocks() {
        // Must not disturb a different tool's own managed block further
        // down the file (e.g. a Next.js "nextjs-agent-rules" block).
        let dir = temp_dir("claudemd-coexist");
        fs::write(
            dir.join("CLAUDE.md"),
            "<!-- BEGIN:nextjs-agent-rules -->\nnextjs stuff\n<!-- END:nextjs-agent-rules -->\n",
        )
        .unwrap();

        merge_claude_md_managed_block(&dir, Some("nexus stuff"), None, false).unwrap();

        let content = fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
        assert!(content.contains("nexus stuff"));
        assert!(content.contains("nextjs stuff"));
        assert!(content.contains("BEGIN:nextjs-agent-rules"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_md_conflict_when_block_edited_locally() {
        let dir = temp_dir("claudemd-conflict");
        let ClaudeMdOutcome::Written(sha) =
            merge_claude_md_managed_block(&dir, Some("v1"), None, false).unwrap()
        else {
            panic!("expected Written");
        };
        let path = dir.join("CLAUDE.md");
        let edited = fs::read_to_string(&path).unwrap().replace("v1", "my edit");
        fs::write(&path, &edited).unwrap();

        // New block arrives, local block edited since the lock: keep it.
        let outcome = merge_claude_md_managed_block(&dir, Some("v2"), Some(&sha), false).unwrap();
        assert_eq!(outcome, ClaudeMdOutcome::Conflict);
        assert_eq!(fs::read_to_string(&path).unwrap(), edited);

        // --force replaces it.
        let outcome = merge_claude_md_managed_block(&dir, Some("v2"), Some(&sha), true).unwrap();
        assert!(matches!(outcome, ClaudeMdOutcome::Written(_)));
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("v2"));
        assert!(!content.contains("my edit"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_md_updates_unedited_block_and_records_new_hash() {
        let dir = temp_dir("claudemd-update");
        let ClaudeMdOutcome::Written(sha) =
            merge_claude_md_managed_block(&dir, Some("v1"), None, false).unwrap()
        else {
            panic!("expected Written");
        };
        let outcome = merge_claude_md_managed_block(&dir, Some("v2"), Some(&sha), false).unwrap();
        assert_eq!(
            outcome,
            ClaudeMdOutcome::Written(nexus_core::hash::sha256_hex(&claude_md_desired_block_text(
                "v2"
            )))
        );
        let content = fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
        assert_eq!(
            claude_md_block_text(&content),
            Some(claude_md_desired_block_text("v2").as_str())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_hooks_appends_matcher_and_command() {
        let dir = temp_dir("hooks-merge-basic");
        let adapter = ClaudeHookAdapter {
            plugin_name: "session-guard".to_string(),
            target_path: ".claude/hooks/nexus-session-guard.mjs".to_string(),
            body: String::new(),
            hook_events: vec![nexus_core::api::ClaudeHookEvent {
                event: "PostToolUse".to_string(),
                matcher: Some("Edit|Write|Bash".to_string()),
                timeout: None,
            }],
        };

        let (appended, _removed) =
            merge_claude_hooks(&dir, std::slice::from_ref(&adapter), None).unwrap();
        assert_eq!(appended, 1);

        let settings = fs::read_to_string(dir.join(".claude/settings.json")).unwrap();
        assert!(settings.contains("\"PostToolUse\""));
        assert!(settings.contains("\"matcher\": \"Edit|Write|Bash\""));
        assert!(settings.contains("nexus-session-guard.mjs"));
        assert!(settings.contains("post-tool-use"));
        assert!(settings.contains("${CLAUDE_PROJECT_DIR}"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_hooks_updates_matcher_of_own_entry_only() {
        // The backend widened the matcher; an earlier pull wrote the old
        // one (found in an end-to-end test).
        let dir = temp_dir("hooks-matcher-update");
        let cmd =
            "node \"${CLAUDE_PROJECT_DIR}/.claude/hooks/nexus-session-guard.mjs\" post-tool-use";
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::json!({"hooks": {"PostToolUse": [
                {"matcher": "Edit", "hooks": [{"type": "command", "command": cmd}]}
            ]}})
            .to_string(),
        )
        .unwrap();
        let adapter = ClaudeHookAdapter {
            plugin_name: "session-guard".to_string(),
            target_path: ".claude/hooks/nexus-session-guard.mjs".to_string(),
            body: String::new(),
            hook_events: vec![nexus_core::api::ClaudeHookEvent {
                event: "PostToolUse".to_string(),
                matcher: Some("Edit|mcp__nexus__.*".to_string()),
                timeout: None,
            }],
        };
        let read = || -> serde_json::Value {
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap()
        };
        // Without a record of inserting it, the entry is the operator's:
        // its matcher stays and no second registration is added.
        let (changed, _) = merge_claude_hooks(&dir, std::slice::from_ref(&adapter), None).unwrap();
        assert_eq!(changed, 0);
        assert_eq!(read()["hooks"]["PostToolUse"][0]["matcher"], "Edit");

        // Recorded as inserted by Nexus and unchanged: the new matcher
        // replaces it.
        let previous = std::collections::BTreeMap::from([hook_lock_entry(
            "session-guard",
            ".claude/hooks/nexus-session-guard.mjs",
            "",
            &[("PostToolUse", Some("Edit"))],
        )]);
        let (changed, _) =
            merge_claude_hooks(&dir, std::slice::from_ref(&adapter), Some(&previous)).unwrap();
        assert_eq!(changed, 1);
        let post = read()["hooks"]["PostToolUse"].clone();
        assert_eq!(post.as_array().unwrap().len(), 1);
        assert_eq!(post[0]["matcher"], "Edit|mcp__nexus__.*");
        let (again, _) = merge_claude_hooks(&dir, std::slice::from_ref(&adapter), None).unwrap();
        assert_eq!(again, 0);

        // An entry the operator extended is not rewritten.
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::json!({"hooks": {"PostToolUse": [
                {"matcher": "Edit", "hooks": [
                    {"type": "command", "command": cmd},
                    {"type": "command", "command": "./mine.sh"}
                ]}
            ]}})
            .to_string(),
        )
        .unwrap();
        let (changed, _) =
            merge_claude_hooks(&dir, std::slice::from_ref(&adapter), Some(&previous)).unwrap();
        assert_eq!(changed, 0);
        assert_eq!(read()["hooks"]["PostToolUse"][0]["matcher"], "Edit");

        // Removal ignores the (old) matcher and keeps the operator's hook.
        let entry = ccx::CcxLockHookEntry {
            plugin_name: "session-guard".into(),
            target_path: ".claude/hooks/nexus-session-guard.mjs".into(),
            file_sha256: String::new(),
            registrations: vec![ccx::CcxLockHookRegistration {
                event: "PostToolUse".into(),
                matcher: Some("Edit|mcp__nexus__.*".into()),
                command: cmd.into(),
                timeout: None,
                owned: true,
            }],
        };
        let mut settings = read();
        let hooks = settings["hooks"].as_object_mut().unwrap();
        assert_eq!(remove_hook_registrations(hooks, &entry), 1);
        assert_eq!(
            hooks["PostToolUse"],
            serde_json::json!([{"matcher": "Edit", "hooks": [{"type": "command", "command": "./mine.sh"}]}])
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_hooks_keeps_two_matchers_of_one_command() {
        let dir = temp_dir("hooks-two-matchers");
        let cmd = "node \"${CLAUDE_PROJECT_DIR}/.claude/hooks/nexus-guard.mjs\" pre-tool-use";
        fs::create_dir_all(dir.join(".claude")).unwrap();
        let settings = serde_json::json!({"hooks": {"PreToolUse": [
            {"matcher": "Bash", "hooks": [{"type": "command", "command": cmd}]},
            {"matcher": "Edit", "hooks": [{"type": "command", "command": cmd}]}
        ]}});
        fs::write(dir.join(".claude/settings.json"), settings.to_string()).unwrap();
        let event = |m: &str| nexus_core::api::ClaudeHookEvent {
            event: "PreToolUse".to_string(),
            matcher: Some(m.to_string()),
            timeout: None,
        };
        let adapter = ClaudeHookAdapter {
            plugin_name: "guard".to_string(),
            target_path: ".claude/hooks/nexus-guard.mjs".to_string(),
            body: String::new(),
            hook_events: vec![event("Bash"), event("Edit")],
        };
        let (changed, _) = merge_claude_hooks(&dir, std::slice::from_ref(&adapter), None).unwrap();
        assert_eq!(changed, 0);
        let read: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(read, settings);

        // A missing second matcher is added next to the first.
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::json!({"hooks": {"PreToolUse": [
                {"matcher": "Bash", "hooks": [{"type": "command", "command": cmd}]}
            ]}})
            .to_string(),
        )
        .unwrap();
        merge_claude_hooks(&dir, std::slice::from_ref(&adapter), None).unwrap();
        let read: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        let matchers: Vec<&str> = read["hooks"]["PreToolUse"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["matcher"].as_str().unwrap())
            .collect();
        assert_eq!(matchers, vec!["Bash", "Edit"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_hooks_two_plugins_same_event_both_kept() {
        // Confirmed live against a real Claude Code session: multiple plugins may register
        // independent array entries under the same event key.
        let dir = temp_dir("hooks-merge-multi");
        let headroom = ClaudeHookAdapter {
            plugin_name: "headroom-intercept".to_string(),
            target_path: ".claude/hooks/nexus-headroom-intercept.mjs".to_string(),
            body: String::new(),
            hook_events: vec![nexus_core::api::ClaudeHookEvent {
                event: "Stop".to_string(),
                matcher: None,
                timeout: None,
            }],
        };
        let cost_control = ClaudeHookAdapter {
            plugin_name: "cost-control".to_string(),
            target_path: ".claude/hooks/nexus-cost-control.mjs".to_string(),
            body: String::new(),
            hook_events: vec![nexus_core::api::ClaudeHookEvent {
                event: "Stop".to_string(),
                matcher: None,
                timeout: None,
            }],
        };

        let (appended, _removed) =
            merge_claude_hooks(&dir, &[headroom, cost_control], None).unwrap();
        assert_eq!(appended, 2);

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        let stop_entries = settings["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop_entries.len(), 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_hooks_is_idempotent_on_rerun() {
        let dir = temp_dir("hooks-merge-idempotent");
        let adapter = ClaudeHookAdapter {
            plugin_name: "session-guard".to_string(),
            target_path: ".claude/hooks/nexus-session-guard.mjs".to_string(),
            body: String::new(),
            hook_events: vec![nexus_core::api::ClaudeHookEvent {
                event: "PostToolUse".to_string(),
                matcher: Some("Edit|Write".to_string()),
                timeout: None,
            }],
        };

        let (first, _removed) =
            merge_claude_hooks(&dir, std::slice::from_ref(&adapter), None).unwrap();
        assert_eq!(first, 1);
        let (second, _removed) =
            merge_claude_hooks(&dir, std::slice::from_ref(&adapter), None).unwrap();
        assert_eq!(
            second, 0,
            "re-running with the same adapter must not duplicate the entry"
        );

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(
            settings["hooks"]["PostToolUse"].as_array().unwrap().len(),
            1
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_hooks_preserves_operator_customization() {
        // Must never touch/remove an entry the operator hand-edited, even
        // for events/plugins nexus-cli also wants to register into.
        let dir = temp_dir("hooks-merge-preserve");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            r#"{
  "permissions": {},
  "hooks": {
    "PostToolUse": [
      { "matcher": "MyCustomTool", "hooks": [{ "type": "command", "command": "echo custom" }] }
    ]
  }
}
"#,
        )
        .unwrap();

        let adapter = ClaudeHookAdapter {
            plugin_name: "session-guard".to_string(),
            target_path: ".claude/hooks/nexus-session-guard.mjs".to_string(),
            body: String::new(),
            hook_events: vec![nexus_core::api::ClaudeHookEvent {
                event: "PostToolUse".to_string(),
                matcher: Some("Edit|Write".to_string()),
                timeout: None,
            }],
        };

        merge_claude_hooks(&dir, &[adapter], None).unwrap();

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        let entries = settings["hooks"]["PostToolUse"].as_array().unwrap();
        assert_eq!(
            entries.len(),
            2,
            "operator entry must be preserved, new one appended"
        );
        assert!(entries
            .iter()
            .any(|e| e["matcher"] == "MyCustomTool" && e["hooks"][0]["command"] == "echo custom"));
        assert!(entries.iter().any(|e| e["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains("nexus-session-guard.mjs")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_hooks_noop_when_no_adapters() {
        let dir = temp_dir("hooks-merge-empty");
        let (appended, _removed) = merge_claude_hooks(&dir, &[], None).unwrap();
        assert_eq!(appended, 0);
        assert!(!dir.join(".claude/settings.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    // ── merge_claude_hooks removal (e.g. when nexus-core takes over) ────

    fn hook_lock_entry(
        plugin_name: &str,
        target_path: &str,
        body: &str,
        events: &[(&str, Option<&str>)],
    ) -> (String, ccx::CcxLockHookEntry) {
        (
            target_path.to_string(),
            ccx::CcxLockHookEntry {
                plugin_name: plugin_name.to_string(),
                target_path: target_path.to_string(),
                file_sha256: nexus_core::hash::sha256_hex(body),
                registrations: events
                    .iter()
                    .map(|(event, matcher)| ccx::CcxLockHookRegistration {
                        event: (*event).to_string(),
                        matcher: matcher.map(|s| s.to_string()),
                        command: format!(
                            "node \"${{CLAUDE_PROJECT_DIR}}/{}\" {}",
                            target_path,
                            kebab_case_event(event)
                        ),
                        timeout: None,
                        owned: true,
                    })
                    .collect(),
            },
        )
    }

    #[test]
    fn test_merge_claude_hooks_removes_adapter_no_longer_present() {
        let dir = temp_dir("hooks-removal-basic");
        let body = "// headroom hook script";
        fs::create_dir_all(dir.join(".claude/hooks")).unwrap();
        fs::write(dir.join(".claude/hooks/nexus-headroom-intercept.mjs"), body).unwrap();

        // Pre-seed settings.json exactly as merge_claude_hooks would have
        // written it originally.
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::to_string_pretty(&serde_json::json!({
                "hooks": {
                    "Stop": [{
                        "hooks": [{
                            "type": "command",
                            "command": "node \"${CLAUDE_PROJECT_DIR}/.claude/hooks/nexus-headroom-intercept.mjs\" stop"
                        }]
                    }]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let previous = std::collections::BTreeMap::from([hook_lock_entry(
            "headroom-intercept",
            ".claude/hooks/nexus-headroom-intercept.mjs",
            body,
            &[("Stop", None)],
        )]);

        // adapters is now empty: nexus-core took over, no adapters sent.
        let (appended, removed) = merge_claude_hooks(&dir, &[], Some(&previous)).unwrap();
        assert_eq!(appended, 0);
        assert_eq!(removed, vec!["headroom-intercept".to_string()]);

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(
            settings["hooks"]["Stop"].as_array().unwrap().len(),
            0,
            "the Nexus-written Stop entry must be removed"
        );
        assert!(
            !dir.join(".claude/hooks/nexus-headroom-intercept.mjs")
                .exists(),
            "unmodified hook file must be deleted"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_unreadable_withdrawn_script_keeps_its_record() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("hooks-removal-unreadable");
        let body = "// withdrawn hook script";
        let script = dir.join(".claude/hooks/nexus-gone.mjs");
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(&script, body).unwrap();
        fs::write(dir.join(".claude/settings.json"), "{}").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&script).is_ok() {
            // Permissions do not apply (for example when run as root).
            let _ = fs::remove_dir_all(&dir);
            return;
        }

        let previous = std::collections::BTreeMap::from([hook_lock_entry(
            "gone",
            ".claude/hooks/nexus-gone.mjs",
            body,
            &[("Stop", None)],
        )]);
        let merge = merge_claude_hooks_checked(&dir, &[], Some(&previous))
            .unwrap()
            .unwrap();
        // The record stays, so a later pull retries.
        assert_eq!(merge.retained.len(), 1);
        assert_eq!(
            merge.retained[0].target_path,
            ".claude/hooks/nexus-gone.mjs"
        );
        assert_eq!(merge.retained[0].registrations.len(), 1);

        fs::set_permissions(&script, fs::Permissions::from_mode(0o644)).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_hooks_removal_preserves_operator_customized_file() {
        // "Orphaned" rule: if the local hook file no longer matches what
        // Nexus last wrote, it must NOT be deleted -- the operator has
        // customized it, and deleting a file they edited would lose work.
        let dir = temp_dir("hooks-removal-preserve-file");
        let original_body = "// original nexus body";
        fs::create_dir_all(dir.join(".claude/hooks")).unwrap();
        fs::write(
            dir.join(".claude/hooks/nexus-headroom-intercept.mjs"),
            "// operator customized this file",
        )
        .unwrap();
        fs::write(dir.join(".claude/settings.json"), r#"{"hooks": {}}"#).unwrap();

        let previous = std::collections::BTreeMap::from([hook_lock_entry(
            "headroom-intercept",
            ".claude/hooks/nexus-headroom-intercept.mjs",
            original_body,
            &[("Stop", None)],
        )]);

        merge_claude_hooks(&dir, &[], Some(&previous)).unwrap();

        assert!(
            dir.join(".claude/hooks/nexus-headroom-intercept.mjs")
                .exists(),
            "operator-modified hook file must survive"
        );
        let content =
            fs::read_to_string(dir.join(".claude/hooks/nexus-headroom-intercept.mjs")).unwrap();
        assert_eq!(content, "// operator customized this file");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_hooks_removal_preserves_operator_settings_entries() {
        // Only the exact entry Nexus wrote (matching command) is removed;
        // an operator's own entry for the same event must survive.
        let dir = temp_dir("hooks-removal-preserve-settings");
        let body = "// headroom hook script";
        fs::create_dir_all(dir.join(".claude/hooks")).unwrap();
        fs::write(dir.join(".claude/hooks/nexus-headroom-intercept.mjs"), body).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            serde_json::to_string_pretty(&serde_json::json!({
                "hooks": {
                    "Stop": [
                        {
                            "hooks": [{
                                "type": "command",
                                "command": "node \"${CLAUDE_PROJECT_DIR}/.claude/hooks/nexus-headroom-intercept.mjs\" stop"
                            }]
                        },
                        {
                            "hooks": [{"type": "command", "command": "echo operator-own-hook"}]
                        }
                    ]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let previous = std::collections::BTreeMap::from([hook_lock_entry(
            "headroom-intercept",
            ".claude/hooks/nexus-headroom-intercept.mjs",
            body,
            &[("Stop", None)],
        )]);

        merge_claude_hooks(&dir, &[], Some(&previous)).unwrap();

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        let stop_entries = settings["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(
            stop_entries.len(),
            1,
            "operator's own Stop entry must survive"
        );
        assert_eq!(
            stop_entries[0]["hooks"][0]["command"],
            "echo operator-own-hook"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_claude_hooks_still_managed_adapter_is_not_removed() {
        let dir = temp_dir("hooks-removal-still-managed");
        let adapter = ClaudeHookAdapter {
            plugin_name: "headroom-intercept".to_string(),
            target_path: ".claude/hooks/nexus-headroom-intercept.mjs".to_string(),
            body: "// v2".to_string(),
            hook_events: vec![nexus_core::api::ClaudeHookEvent {
                event: "Stop".to_string(),
                matcher: None,
                timeout: None,
            }],
        };
        let previous = std::collections::BTreeMap::from([hook_lock_entry(
            "headroom-intercept",
            ".claude/hooks/nexus-headroom-intercept.mjs",
            "// v1",
            &[("Stop", None)],
        )]);

        let (appended, removed) = merge_claude_hooks(&dir, &[adapter], Some(&previous)).unwrap();
        assert_eq!(appended, 1);
        assert!(
            removed.is_empty(),
            "still-managed adapter must not be reported as removed"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_baseline_permissions_creates_file_and_appends_all_entries() {
        let dir = temp_dir("permissions-merge-basic");
        let appended = merge_claude_baseline_permissions(&dir).unwrap();
        assert_eq!(appended, BASELINE_MCP_PERMISSIONS.len());

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        let allow = settings["permissions"]["allow"].as_array().unwrap();
        assert_eq!(allow.len(), BASELINE_MCP_PERMISSIONS.len());
        for entry in BASELINE_MCP_PERMISSIONS {
            assert!(
                allow.iter().any(|v| v.as_str() == Some(*entry)),
                "missing baseline entry: {entry}"
            );
        }
        // Explicitly confirm nothing destructive is pre-approved.
        assert!(!allow
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.contains("delete")
                || s.contains("adr_decide")
                || s.contains("dispatch_resolve")
                || s.contains("sk_update"))));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_baseline_permissions_is_idempotent_on_rerun() {
        let dir = temp_dir("permissions-merge-idempotent");
        let first = merge_claude_baseline_permissions(&dir).unwrap();
        assert_eq!(first, BASELINE_MCP_PERMISSIONS.len());
        let second = merge_claude_baseline_permissions(&dir).unwrap();
        assert_eq!(
            second, 0,
            "re-running against an already-merged file must not duplicate entries"
        );

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        let allow = settings["permissions"]["allow"].as_array().unwrap();
        assert_eq!(allow.len(), BASELINE_MCP_PERMISSIONS.len());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_baseline_permissions_preserves_operator_additions() {
        // An operator who already broadened their own allowlist (e.g. via
        // Claude Code's own "don't ask again" flow writing into
        // settings.json directly, or a hand edit) must keep every entry
        // they added -- this only ever raises the floor, never resets it.
        let dir = temp_dir("permissions-merge-preserve");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            r#"{
  "permissions": {
    "allow": ["mcp__nexus__task_create", "Bash(npm run *)"]
  },
  "hooks": {}
}
"#,
        )
        .unwrap();

        let appended = merge_claude_baseline_permissions(&dir).unwrap();
        assert_eq!(appended, BASELINE_MCP_PERMISSIONS.len());

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        let allow = settings["permissions"]["allow"].as_array().unwrap();
        assert!(allow.iter().any(|v| v == "mcp__nexus__task_create"));
        assert!(allow.iter().any(|v| v == "Bash(npm run *)"));
        assert_eq!(allow.len(), BASELINE_MCP_PERMISSIONS.len() + 2);
        assert!(settings["hooks"].is_object());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_merge_baseline_permissions_does_not_duplicate_operator_added_baseline_entry() {
        // If the operator already has one of the baseline entries (e.g.
        // Claude Code itself already wrote it into settings.local.json and
        // the operator copied it up, or they added it by hand), merging
        // must recognize it as already-present rather than duplicating it.
        let dir = temp_dir("permissions-merge-no-dup");
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(
            dir.join(".claude/settings.json"),
            r#"{ "permissions": { "allow": ["mcp__nexus__session_list"] } }"#,
        )
        .unwrap();

        let appended = merge_claude_baseline_permissions(&dir).unwrap();
        assert_eq!(appended, BASELINE_MCP_PERMISSIONS.len() - 1);

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(".claude/settings.json")).unwrap())
                .unwrap();
        let allow = settings["permissions"]["allow"].as_array().unwrap();
        let session_list_count = allow
            .iter()
            .filter(|v| v.as_str() == Some("mcp__nexus__session_list"))
            .count();
        assert_eq!(session_list_count, 1, "must not duplicate the entry");
        assert_eq!(allow.len(), BASELINE_MCP_PERMISSIONS.len());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_render_claude_projection_writes_hook_adapters_and_registers_hooks() {
        let dir = temp_dir("full-render-hook-adapters");
        let adapter = ClaudeHookAdapter {
            plugin_name: "routing-guard".to_string(),
            target_path: ".claude/hooks/nexus-routing-guard.mjs".to_string(),
            body: "// routing-guard adapter".to_string(),
            hook_events: vec![nexus_core::api::ClaudeHookEvent {
                event: "SessionStart".to_string(),
                matcher: None,
                timeout: None,
            }],
        };

        render_claude_projection(
            &dir,
            "Test Project",
            ".nexus",
            &[],
            &[],
            &[],
            None,
            &[adapter],
            None,
            Some(None),
            None,
            &ClaudeAgentInputs::default(),
            false,
        )
        .unwrap();

        assert!(dir.join(".claude/hooks/nexus-routing-guard.mjs").exists());
        let settings = fs::read_to_string(dir.join(".claude/settings.json")).unwrap();
        assert!(settings.contains("\"SessionStart\""));
        assert!(settings.contains("session-start"));

        let _ = fs::remove_dir_all(&dir);
    }
}
