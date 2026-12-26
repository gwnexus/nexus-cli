//! Preflight check command.
//!
//! Verifies the user's environment is ready for Nexus development:
//! - Required tools (git, node, npm/npx)
//! - Nexus authentication
//! - API reachability
//! - Project workspace state
//! - MCP server availability

use console::style;
use nexus_core::api::NexusClient;

use super::enc_env::Setting;
use super::machine::{exit_code, JsonOut, Report};
use super::start_gate::Answer;
use nexus_core::auth::{mask_token, resolve_token};
use nexus_core::config::Config;
use std::process::Command as Proc;

/// Result of a single preflight check.
#[derive(Debug)]
pub(crate) enum CheckResult {
    /// Informational row (counts as passed).
    Info(String),
    Pass(String),
    Warn(String),
    Fail(String),
}

impl CheckResult {
    pub(crate) fn is_fail(&self) -> bool {
        matches!(self, CheckResult::Fail(_))
    }
    pub(crate) fn is_warn(&self) -> bool {
        matches!(self, CheckResult::Warn(_))
    }
    pub(crate) fn level(&self) -> &'static str {
        match self {
            CheckResult::Info(_) => "info",
            CheckResult::Pass(_) => "pass",
            CheckResult::Warn(_) => "warn",
            CheckResult::Fail(_) => "fail",
        }
    }
    pub(crate) fn message(&self) -> &str {
        match self {
            CheckResult::Info(m)
            | CheckResult::Pass(m)
            | CheckResult::Warn(m)
            | CheckResult::Fail(m) => m,
        }
    }
}

/// Display a single check result line.
pub(crate) fn print_check(label: &str, result: &CheckResult) {
    super::machine::shown(label, result);
    let (icon, msg) = match result {
        CheckResult::Info(m) => (style("INFO").bold().blue(), m.as_str()),
        CheckResult::Pass(m) => (style("PASS").bold().green(), m.as_str()),
        CheckResult::Warn(m) => (style("WARN").bold().yellow(), m.as_str()),
        CheckResult::Fail(m) => (style("FAIL").bold().red(), m.as_str()),
    };
    println!("  {} {:<20} {}", icon, label, msg);
}

/// How long a version check may take before the program counts as missing.
const VERSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Run a command and capture stdout (first line, trimmed).
pub(crate) fn cmd_version(bin: &str, args: &[&str]) -> Option<String> {
    let out = super::bounded::output(Proc::new(bin).args(args), VERSION_TIMEOUT).ok()?;
    out.status
        .success()
        .then(|| out.stdout.trim().lines().next().unwrap_or("").to_string())
}

/// Check: git
fn check_git() -> CheckResult {
    match cmd_version("git", &["--version"]) {
        Some(v) => CheckResult::Pass(v),
        None => CheckResult::Fail("git not found -- install from https://git-scm.com".into()),
    }
}

/// Check: Node.js
fn check_node() -> CheckResult {
    match cmd_version("node", &["--version"]) {
        Some(v) => {
            // Minimum: v18
            let major = v
                .trim_start_matches('v')
                .split('.')
                .next()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            if major >= 18 {
                CheckResult::Pass(format!("node {}", v))
            } else {
                CheckResult::Warn(format!("node {} (>= v18 recommended)", v))
            }
        }
        None => CheckResult::Fail("node not found -- install from https://nodejs.org".into()),
    }
}

/// Check: npm / npx
fn check_npm() -> CheckResult {
    match cmd_version("npm", &["--version"]) {
        Some(v) => CheckResult::Pass(format!("npm {}", v)),
        None => CheckResult::Fail("npm not found".into()),
    }
}

/// Check: npx available
fn check_npx() -> CheckResult {
    match cmd_version("npx", &["--version"]) {
        Some(v) => CheckResult::Pass(format!("npx {}", v)),
        None => CheckResult::Warn("npx not found -- MCP server binary download may fail".into()),
    }
}

/// Check: Claude Code CLI.
///
/// Only meaningful for projects whose `agent_owner` includes `claude-cli`
/// OpenCode-only projects must not be told to
/// install a binary they never launch, so callers skip the check entirely by
/// passing a flavor that does not want Claude.
fn check_claude() -> CheckResult {
    match cmd_version("claude", &["--version"]) {
        Some(v) => CheckResult::Pass(v),
        None => CheckResult::Fail(
            "claude not found -- install from https://claude.com/product/claude-code".into(),
        ),
    }
}

/// Does the linked project start Claude Code? The rule of `nexus run`.
fn project_wants_claude() -> bool {
    nexus_core::config::is_claude_owner(nexus_core::config::load_agent_owner(None).as_deref())
}

/// Check: Nexus CLI config
/// `api_url` is the one the checks use, which may differ from the saved one.
fn check_config(api_url: &str) -> (CheckResult, Option<Config>) {
    match Config::load_effective(None) {
        Ok(cfg) => (
            CheckResult::Pass(format!("api_url={api_url}, mcp_source={}", cfg.mcp_source)),
            Some(cfg),
        ),
        Err(e) => (
            CheckResult::Warn(format!("Could not load config: {}", e)),
            None,
        ),
    }
}

/// Check: Nexus auth credentials (env var > credentials.toml)
fn check_credentials() -> (CheckResult, Option<String>) {
    match resolve_token() {
        Some(token) => {
            let prefix = mask_token(&token);
            let from_env = nexus_core::auth::env_token().is_some();
            let label = if from_env {
                format!("{} (env)", prefix)
            } else {
                prefix
            };
            (CheckResult::Pass(label), Some(token))
        }
        None => (
            CheckResult::Warn("Not authenticated -- run 'nexus login'".into()),
            None,
        ),
    }
}

/// What the API check learned, for the exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Api {
    Ok,
    NoToken,
    /// The token was refused: not logged in.
    Unauthorized,
    Unreachable,
    Error,
}

/// Check: API reachability (requires auth)
async fn check_api(api_url: &str, token: Option<String>) -> (CheckResult, Api) {
    if token.is_none() {
        return (
            CheckResult::Warn("Skipped (no credentials)".into()),
            Api::NoToken,
        );
    }

    match NexusClient::new(api_url, token) {
        Ok(client) => match client.auth_status().await {
            Ok(status) => (
                CheckResult::Pass(format!(
                    "{} ({})",
                    status.user.email, status.user.platform_role
                )),
                Api::Ok,
            ),
            Err(e) => {
                let api = if e.is_unreachable() {
                    Api::Unreachable
                } else if matches!(e, nexus_core::Error::Unauthorized(_)) {
                    Api::Unauthorized
                } else {
                    Api::Error
                };
                (CheckResult::Fail(format!("API error: {}", e)), api)
            }
        },
        Err(e) => (
            CheckResult::Fail(format!("Client error: {}", e)),
            Api::Error,
        ),
    }
}

/// Check: the start gate of the linked project, from the agent-files
/// export. Also returns the answer and whether Nexus could not be reached.
async fn check_start_gate(
    api_url: &str,
    token: Option<&str>,
    project_id: Option<&str>,
) -> (CheckResult, Answer, Api) {
    let (Some(token), Some(project_id)) = (token, project_id) else {
        return (
            CheckResult::Warn("Skipped (no credentials or no linked project)".into()),
            Answer::NotAsked,
            Api::Ok,
        );
    };
    let client = match NexusClient::new(api_url, Some(token.to_string())) {
        Ok(c) => c,
        Err(e) => {
            return (
                CheckResult::Fail(format!("Client error: {e}")),
                Answer::NotAsked,
                Api::Error,
            )
        }
    };
    match client.export_agent_files(project_id).await {
        Ok(export) => {
            let answer = Answer::Fresh(
                export.start_gate,
                export.export_warnings.unwrap_or_default(),
            );
            (super::start_gate::gate_check(&answer), answer, Api::Ok)
        }
        Err(e) => (
            CheckResult::Fail(format!("could not ask Nexus: {e}")),
            Answer::NotAsked,
            // Classified like the API probe: a refused token is "not
            // logged in" (20), no answer is "not reachable" (30).
            if e.is_unreachable() {
                Api::Unreachable
            } else if matches!(e, nexus_core::Error::Unauthorized(_)) {
                Api::Unauthorized
            } else {
                Api::Error
            },
        ),
    }
}

/// Check: project workspace (.nexus/ directory)
fn check_workspace() -> CheckResult {
    let cwd = std::env::current_dir().unwrap_or_default();
    let nexus_dir = cwd.join(".nexus");
    let config_file = nexus_dir.join("config.toml");

    if !nexus_dir.exists() {
        return CheckResult::Warn("No .nexus/ directory -- run 'nexus init' to scaffold".into());
    }

    match nexus_core::config::load_linked_project(None) {
        Ok(Some(project)) => CheckResult::Pass(format!("{} ({})", project.name, project.id)),
        Ok(None) => {
            if config_file.exists() {
                CheckResult::Warn(
                    "Workspace exists but no project linked -- run 'nexus link'".into(),
                )
            } else {
                CheckResult::Warn("Workspace exists but no config.toml".into())
            }
        }
        Err(e) => CheckResult::Warn(format!("Could not read project config: {}", e)),
    }
}

/// Check: MCP server config files
fn check_mcp_configs() -> CheckResult {
    let cwd = std::env::current_dir().unwrap_or_default();

    // Check common MCP config locations
    let locations = [
        (".mcp.json", "Claude Code"),
        ("opencode.json", "OpenCode"),
        (".cursor/mcp.json", "Cursor"),
    ];

    let mut found = Vec::new();
    for (path, name) in &locations {
        if cwd.join(path).is_file() {
            found.push(*name);
        }
    }

    if found.is_empty() {
        CheckResult::Warn("No MCP configs found -- run 'nexus init' to generate".into())
    } else {
        CheckResult::Pass(format!("Configured for: {}", found.join(", ")))
    }
}

/// Run all preflight checks. Ends the process with the fixed exit code
/// (see `machine`) when it is not 0; with `json` it prints one
/// `nexus.cli.preflight.v1` object on stdout and the text on stderr.
pub async fn run(api_url: &str, live: bool, json: bool) -> anyhow::Result<()> {
    let out = json.then(|| JsonOut::capture("nexus.cli.preflight.v1"));
    println!();
    println!("{} Nexus Preflight Check", style(">>").bold().cyan());
    println!();

    // ── Tool checks ──
    println!("  {}", style("Tools").bold().underlined());
    let git = check_git();
    print_check("git", &git);
    let node = check_node();
    print_check("node", &node);
    let npm = check_npm();
    print_check("npm", &npm);
    let npx = check_npx();
    print_check("npx", &npx);
    // Only surfaced for claude-cli projects: an OpenCode-only workspace
    // has no reason to require the Claude binary.
    let claude = project_wants_claude().then(check_claude);
    if let Some(ref c) = claude {
        print_check("claude", c);
    }
    println!();

    // ── Config & Auth ──
    println!("  {}", style("Configuration").bold().underlined());
    let (config_check, _config) = check_config(api_url);
    print_check("config", &config_check);
    let (creds_check, token) = check_credentials();
    print_check("credentials", &creds_check);
    let (api_check, api) = check_api(api_url, token.clone()).await;
    print_check("api", &api_check);
    println!();

    // ── Workspace ──
    println!("  {}", style("Workspace").bold().underlined());
    let workspace = check_workspace();
    print_check("project", &workspace);
    let mcp = check_mcp_configs();
    print_check("mcp-configs", &mcp);
    println!();

    // ── Plugins ──
    println!("  {}", style("Plugins").bold().underlined());
    let cwd = std::env::current_dir().unwrap_or_default();
    let project_id = nexus_core::config::load_linked_project(None)
        .ok()
        .flatten()
        .map(|p| p.id);
    let secrets = match (
        project_id.as_deref(),
        NexusClient::new(api_url, token.clone()),
    ) {
        (Some(id), Ok(client)) => Setting::fetch(&client, id, &cwd).await,
        (id, _) => Setting::recorded(&cwd, id.unwrap_or_default()),
    };
    let plugin_checks = super::plugin_env::checks(
        api_url,
        token.as_deref(),
        project_id.as_deref(),
        &cwd,
        live,
        secrets,
        None,
    )
    .await;
    for (label, c) in &plugin_checks {
        print_check(label, c);
    }
    println!();

    // ── Start gate ──
    println!("  {}", style("Start").bold().underlined());
    let (gate_check, answer, gate_api) =
        check_start_gate(api_url, token.as_deref(), project_id.as_deref()).await;
    print_check("start-gate", &gate_check);
    println!();

    // ── Summary ──
    let mut all_checks: Vec<&CheckResult> = vec![
        &git,
        &node,
        &npm,
        &npx,
        &config_check,
        &creds_check,
        &api_check,
        &workspace,
        &mcp,
    ];
    if let Some(ref c) = claude {
        all_checks.push(c);
    }
    all_checks.extend(plugin_checks.iter().map(|(_, c)| c));
    all_checks.push(&gate_check);
    let fail_count = all_checks.iter().filter(|c| c.is_fail()).count();
    let warn_count = all_checks
        .iter()
        .filter(|c| matches!(c, CheckResult::Warn(_)))
        .count();
    let pass_count = all_checks.len() - fail_count - warn_count;

    if fail_count > 0 {
        println!(
            "  {} {} passed, {} warnings, {} failed",
            style("RESULT").bold().red(),
            pass_count,
            warn_count,
            fail_count,
        );
        println!("  Fix the failures above before continuing.");
    } else if warn_count > 0 {
        println!(
            "  {} {} passed, {} warnings",
            style("RESULT").bold().yellow(),
            pass_count,
            warn_count,
        );
        println!("  Everything essential is ready. Resolve warnings for the best experience.");
    } else {
        println!(
            "  {} All {} checks passed",
            style("RESULT").bold().green(),
            pass_count,
        );
    }
    println!();

    let mut report = Report::new("nexus.cli.preflight.v1");
    report.project_id = project_id.clone();
    report.gate(&answer);
    let mut labelled: Vec<(&str, &CheckResult)> =
        vec![("git", &git), ("node", &node), ("npm", &npm), ("npx", &npx)];
    if let Some(ref c) = claude {
        labelled.push(("claude", c));
    }
    labelled.extend([
        ("config", &config_check),
        ("credentials", &creds_check),
        ("api", &api_check),
        ("project", &workspace),
        ("mcp-configs", &mcp),
    ]);
    labelled.extend(plugin_checks.iter().map(|(l, c)| (&**l, c)));
    labelled.push(("start-gate", &gate_check));
    for (label, c) in labelled {
        report.check(label, c);
    }
    report.exit_code = exit_code(
        matches!(api, Api::NoToken | Api::Unauthorized)
            || gate_api == Api::Unauthorized
            || project_id.is_none(),
        api == Api::Unreachable || gate_api == Api::Unreachable,
        report.decision == super::machine::Decision::Refuse,
        fail_count > 0,
    );
    if let Some(out) = out {
        out.finish(&report);
    }
    if report.exit_code != 0 {
        std::process::exit(report.exit_code);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_check_result_is_fail() {
        assert!(CheckResult::Fail("x".into()).is_fail());
        assert!(!CheckResult::Pass("x".into()).is_fail());
        assert!(!CheckResult::Warn("x".into()).is_fail());
    }

    #[test]
    fn test_check_git_available() {
        // git should be available in any CI/dev environment
        let result = check_git();
        assert!(matches!(result, CheckResult::Pass(_)));
    }

    #[test]
    fn test_cmd_version_returns_first_line() {
        let v = cmd_version("echo", &["hello\nworld"]);
        assert!(v.is_some());
        assert_eq!(v.unwrap(), "hello");
    }

    #[test]
    fn test_cmd_version_missing_binary() {
        let v = cmd_version("__nonexistent_binary_42__", &["--version"]);
        assert!(v.is_none());
    }
}
