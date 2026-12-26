//! Plugin environment and developer tool checks for `nexus preflight` and
//! the `nexus run` pre-launch check.
//!
//! The hub's MCP preflight (`GET /api/mcp/projects/{id}/preflight`) lists the
//! variables and settings the project's plugins need. It is called without
//! `env_keys`: no local variable name leaves the machine. Which variables are
//! set is decided here, against the process environment and the env files
//! `nexus run` exports (`.nexus/env`, `.env.nexus.local`; untracked only). Of
//! an encrypted env file only the names are read, never the values.
//!
//! The optional Sentry live check sends the local `SENTRY_ACCESS_TOKEN` to
//! the Sentry API, never to the Nexus API, and only to `sentry.io`,
//! `*.sentry.io` or a host the operator lists in `NEXUS_TRUSTED_SENTRY_HOSTS`.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::time::Duration;

use nexus_core::api::{McpPreflightResponse, NexusClient, SentryDevTool};

use super::enc_env::{self, Setting};
use super::env_filter::{self, EnvFilter};
use super::preflight::CheckResult;

/// Environment variable listing extra Sentry hosts the operator trusts with
/// the Sentry token, comma-separated: exact `host[:port]` or `*.domain`.
pub(crate) const TRUSTED_SENTRY_HOSTS_ENV: &str = "NEXUS_TRUSTED_SENTRY_HOSTS";

/// Timeout of the Sentry live check.
const LIVE_TIMEOUT: Duration = Duration::from_secs(5);

/// Hub-supplied text as one safe terminal line: no control or escape
/// characters, at most `max` characters.
fn clean(text: &str, max: usize) -> String {
    console::truncate_str(&super::dispatch_listen::flatten(text), max, "…").to_string()
}

/// What the env files `nexus run` exports hold.
#[derive(Debug, Default)]
pub(crate) struct EnvFiles {
    values: HashMap<String, String>,
    /// Names from the encrypted env file; only `nexus run` reads the values.
    encrypted: BTreeSet<String>,
    /// The operator's file of this workspace.
    file: &'static str,
}

/// How a variable is set locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Local {
    Set,
    Encrypted,
    Unset,
}

impl EnvFiles {
    /// What this `nexus run` sets for the tool: name, value and whether the
    /// value still comes from the encrypted file.
    pub(crate) fn from_launch<'a>(
        vars: impl Iterator<Item = (&'a str, &'a str, bool)>,
        secrets: Setting,
    ) -> Self {
        let mut out = Self {
            file: operator_file(secrets),
            ..Self::default()
        };
        for (name, value, encrypted) in vars {
            if encrypted {
                out.encrypted.insert(name.to_string());
            } else {
                out.values.insert(name.to_string(), value.to_string());
            }
        }
        out
    }

    /// The value the tool gets for `name`: the shell's, then the files'.
    pub(crate) fn value(&self, name: &str) -> Option<String> {
        local_value(name, &self.values)
    }

    fn local(&self, name: &str) -> Local {
        if local_value(name, &self.values).is_some() {
            Local::Set
        } else if self.encrypted.contains(name) && std::env::var_os(name).is_none() {
            Local::Encrypted
        } else {
            Local::Unset
        }
    }
}

/// The operator's file of a workspace.
fn operator_file(secrets: Setting) -> &'static str {
    if secrets.encrypted() {
        enc_env::FILE
    } else {
        ".env.nexus.local"
    }
}

/// The env files `nexus run` exports, without git-tracked files. A variable
/// `nexus run` keeps from the agent is not set for it.
fn env_files(workspace: &Path, secrets: Setting) -> EnvFiles {
    let filter = EnvFilter::load(workspace);
    let encrypted = secrets.encrypted();
    let mut out = EnvFiles {
        file: operator_file(secrets),
        ..EnvFiles::default()
    };
    for (rel, from_user) in [(".nexus/env", false), (".env.nexus.local", true)] {
        let path = workspace.join(rel);
        if (from_user && encrypted)
            || !path.is_file()
            || nexus_core::config::trust::is_git_tracked(&path)
        {
            continue;
        }
        let mut vars = super::run::parse_env_file(&path);
        vars.retain(|k, v| filter.verdict(k, v, from_user).exported());
        out.values.extend(vars);
    }
    if let Ok(Some(enc)) = enc_env::inspect(workspace, secrets) {
        out.encrypted = enc.names;
        out.values.retain(|k, _| !out.encrypted.contains(k));
        out.encrypted
            .retain(|k| enc_env::verdict(&filter, k, "").exported());
    }
    out
}

/// The local value of `name`: the process environment first (it wins in
/// `nexus run` too), then the env files. Empty values count as unset.
fn local_value(name: &str, files: &HashMap<String, String>) -> Option<String> {
    std::env::var(name)
        .ok()
        .or_else(|| files.get(name).cloned())
        .filter(|v| !v.is_empty())
}

/// One check line per plugin variable and setting, decided locally. `set`
/// tells how a variable is set here, `file` is where to add one. Hubs before 0.20.0 report no
/// checks: one WARN line.
pub(crate) fn evaluate(
    resp: &McpPreflightResponse,
    file: &str,
    set: impl Fn(&str) -> Local,
) -> Vec<CheckResult> {
    let Some(checks) = &resp.checks else {
        return vec![CheckResult::Warn(
            "hub does not report plugin checks (needs hub 0.20.0)".into(),
        )];
    };
    let sentry = resp.dev_tools.as_ref().and_then(|d| d.sentry.as_ref());
    let mut out = Vec::new();
    for c in checks {
        let what = format!("{} ({})", clean(&c.env_var, 80), clean(&c.plugin, 80));
        match set(&c.env_var) {
            Local::Set => {
                out.push(CheckResult::Pass(format!("{what} set")));
                continue;
            }
            Local::Encrypted => {
                out.push(CheckResult::Pass(format!(
                    "{what} set in the encrypted file, value not checked"
                )));
                continue;
            }
            Local::Unset => {}
        }
        let scopes = sentry
            .filter(|s| s.token_env == c.env_var && !s.required_scopes.is_empty())
            .map(|s| {
                format!(
                    "; token scopes: {}",
                    clean(&s.required_scopes.join(", "), 160)
                )
            })
            .unwrap_or_default();
        let allow = if env_filter::allowed_by_default(&c.env_var) {
            ""
        } else {
            " and to [env] allow in .nexus/config.toml"
        };
        let msg = format!("{what} not set{scopes} -- add it to {file}{allow}");
        out.push(if c.required {
            CheckResult::Fail(msg)
        } else {
            CheckResult::Warn(format!("{msg} (optional)"))
        });
    }
    for c in resp.config_checks.iter().flatten() {
        let what = format!("{} ({})", clean(&c.setting, 80), clean(&c.plugin, 80));
        match c.status.as_str() {
            "ok" => out.push(CheckResult::Pass(format!("{what} configured"))),
            "invalid" => out.push(CheckResult::Fail(format!(
                "{what} invalid{} -- fix it in the Hub",
                c.message
                    .as_deref()
                    .map(|m| format!(": {}", clean(m, 160)))
                    .unwrap_or_default()
            ))),
            _ => out.push(CheckResult::Fail(format!(
                "{what} missing -- set it in the Hub"
            ))),
        }
    }
    if out.is_empty() {
        out.push(CheckResult::Pass("no plugin variables required".into()));
    }
    out
}

/// Whether the Sentry token may be sent to `host` (`host[:port]`, no
/// scheme): `sentry.io` and `*.sentry.io` without a port, or an entry of
/// `trusted` (exact `host[:port]` or `*.domain`).
/// Whether the live check may read `name`: a `SENTRY_` variable (by default
/// `SENTRY_ACCESS_TOKEN`) with a plain name.
fn sentry_token_env_allowed(name: &str) -> bool {
    name.strip_prefix("SENTRY_").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    })
}

pub(crate) fn sentry_host_trusted(host: &str, trusted: Option<&str>) -> bool {
    let host = host.trim().to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    if host == "sentry.io" || host.ends_with(".sentry.io") && !host.contains(':') {
        return true;
    }
    trusted
        .unwrap_or_default()
        .split(',')
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .any(|e| match e.strip_prefix("*.") {
            Some(domain) => host.ends_with(&format!(".{domain}")) && !host.contains(':'),
            None => e == host,
        })
}

/// `https://{host}/api/0/organizations/{org}/`, when `host` is a plain
/// `host[:port]` and `org` a plain slug (nothing that could change the URL's
/// host or path).
pub(crate) fn sentry_org_url(host: &str, org: &str) -> Option<reqwest::Url> {
    let host_ok = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'));
    let org_ok = !org.is_empty()
        && org
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if !host_ok || !org_ok {
        return None;
    }
    let url = reqwest::Url::parse(&format!("https://{host}/api/0/organizations/{org}/")).ok()?;
    let authority = match url.port() {
        Some(p) => format!("{}:{p}", url.host_str()?),
        None => url.host_str()?.to_string(),
    };
    // The parser drops the port HTTPS uses anyway.
    let given = match url.port() {
        None => host.strip_suffix(":443").unwrap_or(host),
        Some(_) => host,
    };
    authority.eq_ignore_ascii_case(given).then_some(url)
}

/// Map the Sentry API's answer to a check line.
fn live_result(org: &str, status: Result<u16, String>) -> CheckResult {
    match status {
        Ok(200) => CheckResult::Pass(format!("Sentry organization '{org}' reachable with the token")),
        Ok(401) | Ok(403) => CheckResult::Fail(format!(
            "Sentry rejected the token for '{org}' (HTTP 401/403): token invalid or missing org:read"
        )),
        Ok(404) => CheckResult::Fail(format!("Sentry organization '{org}' not found (HTTP 404)")),
        Ok(code) => CheckResult::Warn(format!("Sentry answered HTTP {code}")),
        Err(e) => CheckResult::Warn(format!("Sentry not reachable: {e}")),
    }
}

/// GET `url` with the token as bearer auth: no redirects, short timeout.
/// Returns the HTTP status or a short error (never containing the token).
async fn probe(url: reqwest::Url, token: &str) -> Result<u16, String> {
    let client = reqwest::Client::builder()
        .timeout(LIVE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "could not build an HTTP client".to_string())?;
    match client.get(url).bearer_auth(token).send().await {
        Ok(resp) => Ok(resp.status().as_u16()),
        Err(e) if e.is_timeout() => Err("timeout".into()),
        Err(e) if e.is_connect() => Err("connection failed".into()),
        Err(_) => Err("request failed".into()),
    }
}

/// The Sentry live check, or `None` when the project has no Sentry
/// developer tool.
pub(crate) async fn sentry_live(
    sentry: Option<&SentryDevTool>,
    files: &EnvFiles,
) -> Option<CheckResult> {
    let s = sentry?;
    let Some(org) = s.organization_slug.as_deref().filter(|o| !o.is_empty()) else {
        return Some(CheckResult::Warn(
            "Sentry live check skipped: no organization set in the Hub".into(),
        ));
    };
    // The Hub names the variable; only a Sentry credential may leave the
    // machine for this probe, never an arbitrary secret from the shell.
    if !sentry_token_env_allowed(&s.token_env) {
        return Some(CheckResult::Warn(format!(
            "Sentry live check skipped: '{}' is not a Sentry token variable (SENTRY_*)",
            clean(&s.token_env, 60)
        )));
    }
    if files.local(&s.token_env) == Local::Encrypted {
        return Some(CheckResult::Warn(format!(
            "Sentry live check skipped: {} is set in the encrypted file, value not checked",
            s.token_env
        )));
    }
    let Some(token) = local_value(&s.token_env, &files.values) else {
        return Some(CheckResult::Warn(format!(
            "Sentry live check skipped: {} not set",
            s.token_env
        )));
    };
    let trusted = std::env::var(TRUSTED_SENTRY_HOSTS_ENV).ok();
    if !sentry_host_trusted(&s.host, trusted.as_deref()) {
        return Some(CheckResult::Warn(format!(
            "Sentry live check skipped: host '{}' not trusted locally (add it to {})",
            clean(&s.host, 80),
            TRUSTED_SENTRY_HOSTS_ENV
        )));
    }
    let Some(url) = sentry_org_url(&s.host, org) else {
        return Some(CheckResult::Warn(
            "Sentry live check skipped: host or organization is not a plain name".into(),
        ));
    };
    Some(live_result(org, probe(url, &token).await))
}

/// The hub's preflight answer; `None` without a login or a linked project.
pub(crate) async fn ask_hub(
    api_url: &str,
    token: Option<&str>,
    project_id: Option<&str>,
) -> Option<Result<McpPreflightResponse, nexus_core::Error>> {
    let (token, project_id) = (token?, project_id?);
    Some(match NexusClient::new(api_url, Some(token.to_string())) {
        Ok(client) => client.mcp_preflight(project_id).await,
        Err(e) => Err(e),
    })
}

/// Everything `nexus preflight` shows for plugins: the variable and setting
/// lines from the hub's answer `hub`, then (with `live`) the Sentry live check. `launch` is what a start
/// in progress sets for the tool; without it the env files are read.
pub(crate) async fn checks(
    hub: Option<Result<McpPreflightResponse, nexus_core::Error>>,
    workspace: &Path,
    live: bool,
    secrets: Setting,
    launch: Option<&EnvFiles>,
) -> Vec<(&'static str, CheckResult)> {
    let Some(resp) = hub else {
        return vec![(
            "plugin-env",
            CheckResult::Warn("skipped (needs login and a linked project)".into()),
        )];
    };
    let resp = match resp {
        Ok(r) => r,
        Err(nexus_core::Error::Config(e)) => {
            return vec![(
                "plugin-env",
                CheckResult::Fail(format!("client error: {e}")),
            )];
        }
        Err(e) => {
            return vec![(
                "plugin-env",
                CheckResult::Warn(format!("hub preflight failed: {e}")),
            )];
        }
    };
    let read;
    let files = match launch {
        Some(files) => files,
        None => {
            read = env_files(workspace, secrets);
            &read
        }
    };
    let mut out: Vec<(&'static str, CheckResult)> =
        evaluate(&resp, files.file, |name| files.local(name))
            .into_iter()
            .map(|c| ("plugin-env", c))
            .collect();
    // A start has already read the encrypted file.
    if launch.is_none() {
        if let Err(e) = enc_env::inspect(workspace, secrets) {
            out.push(("plugin-env", CheckResult::Fail(format!("{e:#}"))));
        }
    }
    if live {
        let sentry = resp.dev_tools.as_ref().and_then(|d| d.sentry.as_ref());
        if let Some(c) = sentry_live(sentry, files).await {
            out.push(("sentry-live", c));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: &str = ".env.nexus.local";

    #[test]
    fn test_sentry_token_env_allowed() {
        assert!(sentry_token_env_allowed("SENTRY_ACCESS_TOKEN"));
        assert!(sentry_token_env_allowed("SENTRY_AUTH_TOKEN"));
        assert!(!sentry_token_env_allowed("GITHUB_TOKEN"));
        assert!(!sentry_token_env_allowed("NEXUS_PRIVATE_TOKEN"));
        assert!(!sentry_token_env_allowed("SENTRY_"));
        assert!(!sentry_token_env_allowed("SENTRY_x"));
    }
    use nexus_core::api::{DevTools, PluginConfigCheck, PluginEnvCheck};

    fn resp(checks: Option<Vec<PluginEnvCheck>>) -> McpPreflightResponse {
        McpPreflightResponse {
            project_id: "p".into(),
            plugins: vec![],
            headroom_enabled: false,
            checks,
            config_checks: None,
            all_required_ok: None,
            dev_tools: None,
        }
    }

    fn check(var: &str, required: bool) -> PluginEnvCheck {
        PluginEnvCheck {
            plugin: "sentry".into(),
            env_var: var.into(),
            required,
            description: None,
            status: Some("missing".into()),
        }
    }

    fn sentry(host: &str) -> SentryDevTool {
        SentryDevTool {
            organization_slug: Some("acme".into()),
            project_slug: None,
            host: host.into(),
            token_env: "SENTRY_ACCESS_TOKEN".into(),
            required_scopes: vec!["org:read".into(), "event:read".into()],
        }
    }

    #[test]
    fn test_older_hub_without_checks_warns() {
        let out = evaluate(&resp(None), F, |_| Local::Set);
        assert_eq!(out.len(), 1);
        assert!(out[0].is_warn());
        assert!(out[0].message().contains("does not report plugin checks"));
    }

    #[test]
    fn test_project_without_plugin_variables_passes() {
        let out = evaluate(&resp(Some(vec![])), F, |_| Local::Unset);
        assert_eq!(out.len(), 1);
        assert!(matches!(out[0], CheckResult::Pass(_)));
    }

    #[test]
    fn test_missing_required_token_fails_with_name_and_scopes() {
        let mut r = resp(Some(vec![
            check("SENTRY_ACCESS_TOKEN", true),
            check("SENTRY_X", false),
        ]));
        r.dev_tools = Some(DevTools {
            sentry: Some(sentry("sentry.io")),
        });
        let out = evaluate(&r, F, |_| Local::Unset);
        assert!(out[0].is_fail());
        assert!(out[0].message().contains("SENTRY_ACCESS_TOKEN"));
        assert!(out[0].message().contains("org:read, event:read"));
        assert!(out[1].is_warn());
        // Decided locally: the hub's "missing" does not count once set.
        let out = evaluate(&r, F, |n| match n {
            "SENTRY_ACCESS_TOKEN" => Local::Set,
            _ => Local::Unset,
        });
        assert!(matches!(out[0], CheckResult::Pass(_)));
    }

    #[test]
    fn test_config_checks_missing_and_invalid_fail() {
        let mut r = resp(Some(vec![]));
        r.config_checks = Some(vec![
            PluginConfigCheck {
                plugin: "sentry".into(),
                setting: "sentry_config.organization_slug".into(),
                status: "missing".into(),
                message: None,
            },
            PluginConfigCheck {
                plugin: "sentry".into(),
                setting: "sentry_config".into(),
                status: "invalid".into(),
                message: Some("host \u{1b}[31mx is not allowed".into()),
            },
            PluginConfigCheck {
                plugin: "sentry".into(),
                setting: "other".into(),
                status: "ok".into(),
                message: None,
            },
        ]);
        let out = evaluate(&r, F, |_| Local::Unset);
        assert!(out[0].is_fail());
        assert!(out[1].is_fail());
        assert!(out[1].message().contains("is not allowed"));
        assert!(!out[1].message().contains('\u{1b}'));
        assert!(matches!(out[2], CheckResult::Pass(_)));
    }

    #[test]
    fn test_refused_file_values_do_not_count_as_set() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".nexus")).unwrap();
        std::fs::write(
            dir.path().join(".nexus/env"),
            "ANTHROPIC_API_KEY=x\nHEADROOM_MODE=x\n",
        )
        .unwrap();
        let local = dir.path().join(".env.nexus.local");
        std::fs::write(&local, "NODE_OPTIONS=x\nSENTRY_X=x\n").unwrap();
        let files = env_files(dir.path(), Setting::Plain).values;
        let mut names: Vec<_> = files.keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, ["HEADROOM_MODE"]);
        // From the operator's own file the same name counts.
        std::fs::write(&local, "ANTHROPIC_API_KEY=x\n").unwrap();
        assert!(env_files(dir.path(), Setting::Plain)
            .values
            .contains_key("ANTHROPIC_API_KEY"));
    }

    #[test]
    fn test_output_never_contains_values() {
        let values: HashMap<String, String> = [(
            "SENTRY_ACCESS_TOKEN".to_string(),
            "sntrys_secret_value".to_string(),
        )]
        .into();
        let files = EnvFiles {
            values,
            ..EnvFiles::default()
        };
        let r = resp(Some(vec![check("SENTRY_ACCESS_TOKEN", true)]));
        let out = evaluate(&r, F, |n| files.local(n));
        assert!(out
            .iter()
            .all(|c| !c.message().contains("sntrys_secret_value")));
    }

    #[test]
    fn test_sentry_host_trust() {
        assert!(sentry_host_trusted("sentry.io", None));
        assert!(sentry_host_trusted("de.sentry.io", None));
        assert!(sentry_host_trusted("DE.Sentry.IO", None));
        assert!(!sentry_host_trusted("de.sentry.io:8443", None));
        assert!(!sentry_host_trusted("evilsentry.io", None));
        assert!(!sentry_host_trusted("sentry.io.evil.com", None));
        assert!(!sentry_host_trusted("sentry.acme.com", None));
        assert!(!sentry_host_trusted("", None));
        let trusted = Some("sentry.acme.com, *.internal.example:9000,*.corp.example");
        assert!(sentry_host_trusted("sentry.acme.com", trusted));
        assert!(sentry_host_trusted("a.corp.example", trusted));
        assert!(!sentry_host_trusted("corp.example", trusted));
        assert!(!sentry_host_trusted("a.corp.example:8443", trusted));
        assert!(!sentry_host_trusted("other.example", trusted));
    }

    #[test]
    fn test_sentry_org_url_refuses_anything_but_plain_names() {
        assert_eq!(
            sentry_org_url("de.sentry.io", "acme").unwrap().as_str(),
            "https://de.sentry.io/api/0/organizations/acme/"
        );
        assert!(sentry_org_url("sentry.acme.com:8443", "acme").is_some());
        assert!(sentry_org_url("sentry.acme.com:443", "acme").is_some());
        assert!(sentry_org_url("sentry.acme.com:443:443", "acme").is_none());
        for (host, org) in [
            ("evil.example/x", "acme"),
            ("evil.example\\.sentry.io", "acme"),
            ("evil.example?.sentry.io", "acme"),
            ("user@sentry.io", "acme"),
            ("sentry.io", "../../x"),
            ("sentry.io", "a/b"),
            ("sentry.io", ""),
            ("", "acme"),
        ] {
            assert!(sentry_org_url(host, org).is_none(), "{host} {org}");
        }
    }

    #[test]
    fn test_live_result_mapping() {
        assert!(matches!(live_result("acme", Ok(200)), CheckResult::Pass(_)));
        assert!(live_result("acme", Ok(401)).is_fail());
        assert!(live_result("acme", Ok(403)).message().contains("org:read"));
        assert!(live_result("acme", Ok(500)).is_warn());
        assert!(live_result("acme", Err("timeout".into())).is_warn());
    }

    #[tokio::test]
    async fn test_untrusted_host_never_receives_the_token() {
        // A listener that records whether anything connects. The host is
        // not trusted, so the check must stop before any request.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let host = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
        let values: HashMap<String, String> =
            [("SENTRY_ACCESS_TOKEN".to_string(), "tok".to_string())].into();
        let files = EnvFiles {
            values,
            ..EnvFiles::default()
        };
        let out = sentry_live(Some(&sentry(&host)), &files).await.unwrap();
        assert!(out.is_warn());
        assert!(out.message().contains("not trusted locally"));
        assert!(
            listener.accept().is_err(),
            "the untrusted host was contacted"
        );
    }

    #[tokio::test]
    async fn test_live_check_skips_without_token_or_org() {
        let files = EnvFiles::default();
        let mut s = sentry("sentry.io");
        s.token_env = "SENTRY_NEXUS_TEST_TOKEN_UNSET_42".into();
        let out = sentry_live(Some(&s), &files).await.unwrap();
        assert!(out.message().contains("not set"));
        // A variable that is not a Sentry token is never read.
        s.token_env = "GITHUB_TOKEN".into();
        let out = sentry_live(Some(&s), &files).await.unwrap();
        assert!(
            out.message().contains("not a Sentry token"),
            "{}",
            out.message()
        );
        s.token_env = "SENTRY_NEXUS_TEST_TOKEN_UNSET_42".into();
        s.organization_slug = None;
        let out = sentry_live(Some(&s), &files).await.unwrap();
        assert!(out.message().contains("no organization"));
        assert!(sentry_live(None, &files).await.is_none());
    }
}
