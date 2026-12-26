//! Install the Claude Code plugins Nexus manages for a project.
//!
//! `af_export.claude_settings.values.enabledPlugins` (and
//! `extraKnownMarketplaces`) are merged into `.claude/settings.json` by
//! every pull. That only *enables* a plugin; Claude Code still has to have
//! it installed. `nexus pull --force` and `nexus run` call [`sync`], which:
//!
//! 1. reads `claude plugin list --json` and treats a plugin as present when
//!    it is installed at user scope, or at project/local scope for *this*
//!    workspace;
//! 2. for marketplaces a missing plugin needs, adds the ones declared in
//!    `extraKnownMarketplaces` (`claude plugin marketplace add --scope
//!    project`) or refreshes an already registered one;
//! 3. runs `claude plugin install <id> --scope project --json` per missing
//!    plugin -- never with `--yes` / `--accept-command`: a plugin that
//!    declares an install command needs a person to confirm it. A Claude
//!    Code too old for the `--json` flags is reported instead, and a
//!    declared marketplace is never used while its registration (source
//!    and ref) cannot be listed;
//! 4. updates a managed plugin installed at project scope for this
//!    workspace when the registered marketplace checkout offers a newer
//!    version (`claude plugin update <id> --scope project --json`) and the
//!    operator approves that version (consent per revision). A marketplace
//!    registered from another source or ref than declared is never used
//!    to install or update. A
//!    marketplace registered at another ref than the one the project
//!    declares is left alone: the registration is shared by every project
//!    on the machine, and Claude Code moves it to the declared ref when a
//!    session starts, so the next run updates the plugin;
//! 5. records what it installed in the CCX lock (provenance), and forgets
//!    lock entries for plugins Nexus no longer manages. Disabling those is
//!    the settings merge's job: it removes only `enabledPlugins` entries
//!    Nexus wrote (see [`super::ccx::reconcile_settings_removed_keys`]).
//!
//! User- and local-scope plugins are never touched. Every failure is
//! reported per plugin and never blocks a pull or a launch.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use console::style;
use nexus_core::api::ClaudeSettingsSpec;

use super::bounded::Failure;

use super::ccx::CcxLockPluginEntry;

/// Opt-out for CI and air-gapped machines: skip the whole plugin sync.
pub const SKIP_ENV: &str = "NEXUS_SKIP_PLUGIN_SYNC";

/// Upper bound for a single `claude plugin ...` call (a marketplace clone
/// can take a while; Claude Code's own clone timeout is 120 s).
const COMMAND_TIMEOUT: Duration = Duration::from_secs(180);

/// The first Claude Code versions that accept `--json` on `plugin install`
/// and on `plugin marketplace add` (Claude Code CLI reference). Older ones
/// inside the supported range get a clear reason instead of a failed call.
const MIN_PLUGIN_INSTALL_JSON: &str = "2.1.268";
const MIN_MARKETPLACE_ADD_JSON: &str = "2.1.287";

/// Why `version` cannot run a command that needs `min`; `None` when it can
/// or the version is unknown (the call then reports its own failure).
fn needs_newer_claude(version: Option<&str>, min: &str) -> Option<String> {
    let have = version?;
    (super::claude_cmd::version_satisfies(have, &format!(">={min}")) == Some(false))
        .then(|| format!("needs Claude Code {min} or later ({have} installed); update Claude Code"))
}

/// Result of one `claude` invocation.
#[derive(Debug, Clone, Default)]
pub struct CliOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `claude` with the given arguments in the workspace. A trait so the
/// sync logic can be tested without a real Claude Code.
pub trait ClaudeCli {
    /// `Err` when `claude` could not be started or timed out.
    fn run(&self, args: &[&str]) -> Result<CliOutput, String>;

    /// The stored marketplace registrations (`plugins/known_marketplaces.json`
    /// in the config directory), `None` when unavailable. Not a documented
    /// interface: read only to learn the catalog path of remote sources.
    fn known_marketplaces(&self) -> Option<serde_json::Value> {
        None
    }

    /// The Claude Code version (`claude --version`), `None` when unknown.
    fn version(&self) -> Option<String> {
        None
    }
}

/// The real `claude` binary, run in `workspace` with stdin closed (so a
/// confirmation prompt fails instead of hanging) and a timeout.
pub struct SystemClaude {
    workspace: PathBuf,
    /// Time all commands together may still take; `None`: no limit beyond
    /// the one of each command. Waiting for an answer of the user is not
    /// counted.
    left: Option<std::cell::Cell<Duration>>,
}

impl SystemClaude {
    pub fn new(workspace: &Path, budget: Option<Duration>) -> Self {
        Self {
            workspace: workspace.to_path_buf(),
            left: budget.map(std::cell::Cell::new),
        }
    }
}

/// What the plugin sync before a start may take in total; the rest follows
/// with the next start, `nexus pull` or `nexus reload`.
pub const LAUNCH_BUDGET: Duration = Duration::from_secs(120);

impl ClaudeCli for SystemClaude {
    fn version(&self) -> Option<String> {
        let out = self.run(&["--version"]).ok().filter(|o| o.success)?;
        super::claude_cmd::version_from_output(&out.stdout)
    }

    fn known_marketplaces(&self) -> Option<serde_json::Value> {
        let config = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|h| !h.is_empty())
                    .map(|h| PathBuf::from(h).join(".claude"))
            })?;
        let text = std::fs::read_to_string(config.join("plugins/known_marketplaces.json")).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn run(&self, args: &[&str]) -> Result<CliOutput, String> {
        let mut command = Command::new("claude");
        command.args(args).current_dir(&self.workspace);
        let limit = match &self.left {
            Some(left) if left.get().is_zero() => {
                return Err("skipped, the time for the plugin check is used up".into())
            }
            Some(left) => left.get().min(COMMAND_TIMEOUT),
            None => COMMAND_TIMEOUT,
        };
        let started = std::time::Instant::now();
        let result = super::bounded::output(&mut command, limit);
        if let Some(left) = &self.left {
            left.set(left.get().saturating_sub(started.elapsed()));
        }
        match result {
            Ok(out) => Ok(CliOutput {
                success: out.status.success(),
                stdout: out.stdout,
                stderr: out.stderr,
            }),
            Err(Failure::Start(e)) => Err(format!("could not start claude: {e}")),
            Err(Failure::Wait(e)) => Err(format!("waiting for claude failed: {e}")),
            Err(Failure::TimedOut) => Err(format!(
                "claude {} timed out after {}s",
                args.first().copied().unwrap_or_default(),
                limit.as_secs()
            )),
        }
    }
}

/// An entry of `claude plugin list --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPlugin {
    pub id: String,
    pub scope: Option<String>,
    pub project_path: Option<String>,
    pub version: Option<String>,
}

/// What happened to one managed plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginState {
    /// Installed by this run (project scope).
    Installed,
    /// Already installed (user scope, or project/local scope here).
    Present,
    /// Updated by this run (project scope): from, to.
    Updated { from: String, to: String },
    /// Installed here, but its marketplace is registered at another ref
    /// than the project declares; Claude Code switches it when a session
    /// starts, then the next run can update the plugin.
    Pending {
        registered: String,
        declared: String,
    },
    /// Install failed; the reason is shown, the launch goes on.
    Failed(String),
    /// Not installed or updated: the marketplace registration does not
    /// match the declaration, or a new revision is not approved.
    Deferred(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginOutcome {
    pub id: String,
    pub state: PluginState,
}

/// What happened to one marketplace a missing plugin needed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarketplaceState {
    /// Registered from `extraKnownMarketplaces` (project scope).
    Added,
    /// Already registered; catalog refreshed before installing.
    Updated,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketplaceOutcome {
    pub name: String,
    pub state: MarketplaceState,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub marketplaces: Vec<MarketplaceOutcome>,
    pub plugins: Vec<PluginOutcome>,
    /// Plugins Nexus installed earlier and no longer manages; their
    /// project-scope `enabledPlugins` entry is removed by the settings
    /// merge, the lock entry is dropped here.
    pub released: Vec<String>,
}

/// Plugin ids the spec enables (`enabledPlugins: { id: true }`), sorted.
pub fn managed_plugins(spec: Option<&ClaudeSettingsSpec>) -> Vec<String> {
    spec.filter(|s| s.managed_keys.iter().any(|k| k == "enabledPlugins"))
        .and_then(|s| s.value("enabledPlugins"))
        .and_then(|v| v.as_object())
        .map(|m| {
            m.iter()
                .filter(|(_, on)| on.as_bool() == Some(true))
                .map(|(id, _)| id.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        })
        .unwrap_or_default()
}

/// `extraKnownMarketplaces` of the spec, by marketplace name.
fn declared_marketplaces(
    spec: Option<&ClaudeSettingsSpec>,
) -> serde_json::Map<String, serde_json::Value> {
    spec.filter(|s| s.managed_keys.iter().any(|k| k == "extraKnownMarketplaces"))
        .and_then(|s| s.value("extraKnownMarketplaces"))
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default()
}

/// Whether `id` is a plain `name@marketplace` (letters, digits, `.`, `_`,
/// `-`, neither part starting with `-`): ids come from the project
/// settings and are passed to `claude` as arguments, where a leading `-`
/// would read as an option.
fn valid_plugin_id(id: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && !p.starts_with('-')
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    id.split_once('@').is_some_and(|(n, m)| part(n) && part(m))
}

/// The marketplace part of `name@marketplace`.
fn marketplace_of(id: &str) -> Option<&str> {
    id.split_once('@').map(|(_, m)| m).filter(|m| !m.is_empty())
}

/// The `claude plugin marketplace add` source argument for an
/// `extraKnownMarketplaces` entry (`{ source: { source, repo|url|path, ref } }`).
pub fn marketplace_source_arg(entry: &serde_json::Value) -> Option<String> {
    let source = entry.get("source")?;
    let kind = source.get("source")?.as_str()?;
    let with_ref = |base: &str| match source.get("ref").and_then(|r| r.as_str()) {
        Some(r) if !r.is_empty() => format!("{base}#{r}"),
        _ => base.to_string(),
    };
    let arg = match kind {
        "github" => with_ref(source.get("repo")?.as_str()?),
        "git" => with_ref(source.get("url")?.as_str()?),
        "url" => source.get("url")?.as_str()?.to_string(),
        "directory" | "file" => source.get("path")?.as_str()?.to_string(),
        _ => return None,
    };
    // Passed to `claude` as an argument: never as an option, and never
    // with credentials, which would be visible in the process list.
    (!arg.is_empty()
        && !arg.starts_with('-')
        && !arg.chars().any(char::is_control)
        && !source_has_credentials(kind, &arg))
    .then_some(arg)
}

/// Whether a marketplace source carries credentials. Every `scheme://`
/// value is checked as a URL, also when declared as `directory` or `file`;
/// a plain local path never is (a `:` or `@` there is path text). Otherwise:
/// a `scheme://` URL with a password, or with a user name over http(s);
/// any other form (scp-like `user@host:path`, `owner/repo`) with a
/// `user:secret@` part. `git@host:org/repo` and `ssh://git@host/...` (an
/// SSH user without a secret) are fine.
fn source_has_credentials(kind: &str, arg: &str) -> bool {
    if has_url_scheme(arg) {
        return match reqwest::Url::parse(arg) {
            Ok(u) => {
                u.password().is_some()
                    || (matches!(u.scheme(), "http" | "https") && !u.username().is_empty())
            }
            Err(_) => arg.contains('@'),
        };
    }
    // Local paths without a scheme: a `:` or `@` there is path text.
    if matches!(kind, "directory" | "file") {
        return false;
    }
    arg.split_once('@')
        .is_some_and(|(user, _)| user.contains(':'))
}

/// Whether `arg` starts with `scheme://` (RFC 3986 scheme characters).
fn has_url_scheme(arg: &str) -> bool {
    arg.split_once("://").is_some_and(|(scheme, _)| {
        let mut chars = scheme.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    })
}

/// Parse `claude plugin list --json` (an array of `{ id, scope,
/// projectPath }`; older shapes from [`super::claude_cmd`] are accepted
/// with unknown scope).
pub fn parse_installed(value: &serde_json::Value) -> Option<Vec<InstalledPlugin>> {
    let items = match value {
        serde_json::Value::Array(items) => items.clone(),
        serde_json::Value::Object(map) => match map.get("plugins") {
            Some(serde_json::Value::Array(items)) => items.clone(),
            _ => map.keys().map(|k| serde_json::json!({ "id": k })).collect(),
        },
        _ => return None,
    };
    Some(
        items
            .iter()
            .filter_map(|item| {
                let id = match item.get("id").and_then(|v| v.as_str()) {
                    Some(id) => id.to_string(),
                    None => {
                        let name = item.get("name")?.as_str()?;
                        match item.get("marketplace").and_then(|v| v.as_str()) {
                            Some(m) => format!("{name}@{m}"),
                            None => name.to_string(),
                        }
                    }
                };
                Some(InstalledPlugin {
                    id,
                    scope: item
                        .get("scope")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    project_path: item
                        .get("projectPath")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    version: item
                        .get("version")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                })
            })
            .collect(),
    )
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

/// Whether `id` is usable in `workspace`: installed at user scope, or at
/// project/local scope for this workspace. An entry without scope (older
/// Claude Code) counts as present.
pub fn is_present(installed: &[InstalledPlugin], id: &str, workspace: &Path) -> bool {
    installed.iter().any(|p| {
        let id_matches =
            p.id == id || (!p.id.contains('@') && Some(p.id.as_str()) == id.split('@').next());
        id_matches
            && match p.scope.as_deref() {
                None | Some("user") => true,
                Some(_) => p
                    .project_path
                    .as_deref()
                    .is_some_and(|pp| same_dir(Path::new(pp), workspace)),
            }
    })
}

/// The scope `id` is installed at for `workspace`, for `nexus status`.
/// Same identity check as [`is_present`]: an exact id first, then a
/// legacy entry without marketplace.
pub fn present_scope(installed: &[InstalledPlugin], id: &str, workspace: &Path) -> Option<String> {
    let usable = |p: &&InstalledPlugin| is_present(std::slice::from_ref(*p), id, workspace);
    installed
        .iter()
        .filter(|p| p.id == id)
        .find(usable)
        .or_else(|| installed.iter().filter(|p| p.id != id).find(usable))
        .map(|p| p.scope.clone().unwrap_or_else(|| "unknown".to_string()))
}

/// `claude plugin list --json`, `None` when unavailable.
pub fn list_installed(cli: &dyn ClaudeCli) -> Option<Vec<InstalledPlugin>> {
    let out = cli.run(&["plugin", "list", "--json"]).ok()?;
    if !out.success {
        return None;
    }
    parse_installed(&serde_json::from_str(out.stdout.trim()).ok()?)
}

/// An entry of `claude plugin marketplace list --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RegisteredMarketplace {
    name: String,
    git_ref: Option<String>,
    install_location: Option<PathBuf>,
    /// Where it was registered from, normalized (see [`location_key`]).
    location: Option<String>,
    /// A custom catalog file inside the checkout (`source.path` of a git
    /// source); `None` for the default `.claude-plugin/marketplace.json`.
    catalog_path: Option<String>,
}

/// A comparable `kind:location` for a marketplace source: the kind
/// (`github`, `git`, `url`, `directory`, `file`) and its repo, URL or path,
/// without a trailing `/` or `.git`; GitHub repos ignore case.
fn location_key(source: &serde_json::Value) -> Option<String> {
    let kind = source.get("source")?.as_str()?;
    let text = |k: &str| source.get(k).and_then(|v| v.as_str());
    // Local paths compare exactly (whitespace and `.git` name another
    // directory or file).
    if matches!(kind, "directory" | "file") {
        return Some(format!("{kind}:{}", text("path")?));
    }
    let loc = text("repo").or_else(|| text("url"))?.trim();
    let loc = loc.trim_end_matches('/');
    // `.git` is a repository suffix only for git sources; a `url` source
    // names a catalog file.
    let loc = if matches!(kind, "github" | "git") {
        loc.strip_suffix(".git").unwrap_or(loc)
    } else {
        loc
    };
    let loc = if kind == "github" {
        loc.to_ascii_lowercase()
    } else {
        loc.to_string()
    };
    // A remote source may name a catalog other than the default one.
    Some(
        match text("path")
            .map(normalize_catalog_path)
            .filter(|p| !p.is_empty())
        {
            Some(path) => format!("{kind}:{loc}#{path}"),
            None => format!("{kind}:{loc}"),
        },
    )
}

/// A catalog path as compared: without leading `./`. Whitespace is kept:
/// `a.json ` and `a.json` are different files.
fn normalize_catalog_path(path: &str) -> &str {
    let mut p = path;
    while let Some(rest) = p.strip_prefix("./") {
        p = rest.trim_start_matches('/');
    }
    p
}

/// Why the registration of a declared marketplace does not match what the
/// project declares (source or ref), or `None` when it matches or the
/// marketplace is not declared.
fn registration_mismatch(
    market: &RegisteredMarketplace,
    declared: &serde_json::Map<String, serde_json::Value>,
) -> Option<String> {
    let entry = declared.get(&market.name)?;
    let want = entry.get("source").and_then(location_key);
    // A declared marketplace whose sources cannot be compared fails closed.
    match (want, market.location.as_deref()) {
        (Some(want), Some(have)) if want == have => None,
        (Some(want), Some(have)) => Some(format!(
            "marketplace {} is registered from {have}, the project declares {want}; \
             remove it with claude plugin marketplace remove {}",
            market.name, market.name
        )),
        _ => Some(format!(
            "the source of marketplace {} cannot be compared with its declaration; not used",
            market.name
        )),
    }
}

/// Registered marketplaces (`claude plugin marketplace list --json`).
fn list_marketplace_entries(cli: &dyn ClaudeCli) -> Option<Vec<RegisteredMarketplace>> {
    let out = cli.run(&["plugin", "marketplace", "list", "--json"]).ok()?;
    if !out.success {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(out.stdout.trim()).ok()?;
    let text = |m: &serde_json::Value, key: &str| {
        m.get(key)
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    Some(
        value
            .as_array()?
            .iter()
            .filter_map(|m| {
                Some(RegisteredMarketplace {
                    name: text(m, "name")?,
                    git_ref: text(m, "ref"),
                    install_location: text(m, "installLocation").map(PathBuf::from),
                    location: location_key(m),
                    catalog_path: text(m, "path").filter(|_| {
                        !matches!(
                            m.get("source").and_then(|s| s.as_str()),
                            Some("directory" | "file")
                        )
                    }),
                })
            })
            .collect::<Vec<_>>(),
    )
    .map(|entries| with_stored_catalog_paths(entries, cli.known_marketplaces().as_ref()))
}

/// Completes remote registrations with the catalog path the listing does
/// not report, from the stored registrations. A stored entry counts only
/// when it names the same source and checkout as the listing; anything
/// else leaves the entry as listed (and a declared custom catalog then
/// fails closed in [`registration_mismatch`]).
fn with_stored_catalog_paths(
    mut entries: Vec<RegisteredMarketplace>,
    stored: Option<&serde_json::Value>,
) -> Vec<RegisteredMarketplace> {
    let Some(stored) = stored.and_then(|s| s.as_object()) else {
        return entries;
    };
    for entry in &mut entries {
        if entry.catalog_path.is_some() {
            continue;
        }
        let Some(listed) = entry.location.clone() else {
            continue;
        };
        if !(listed.starts_with("github:") || listed.starts_with("git:")) || listed.contains('#') {
            continue;
        }
        let Some(record) = stored.get(&entry.name) else {
            continue;
        };
        let Some(source) = record.get("source").and_then(|s| s.as_object()) else {
            continue;
        };
        let Some(path) = source
            .get("path")
            .and_then(|p| p.as_str())
            .map(normalize_catalog_path)
            .filter(|p| !p.is_empty())
        else {
            continue;
        };
        let inside = Path::new(path).components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        });
        if !inside {
            continue;
        }
        // The stored record must describe this registration: same source
        // without the path, and the same checkout whenever the listing
        // names one.
        // The ref is part of the source: both name the same one, or none.
        let stored_ref = source
            .get("ref")
            .and_then(|r| r.as_str())
            .filter(|r| !r.is_empty());
        if stored_ref != entry.git_ref.as_deref() {
            continue;
        }
        let mut bare = source.clone();
        bare.remove("path");
        if location_key(&serde_json::Value::Object(bare)).as_deref() != Some(listed.as_str()) {
            continue;
        }
        let stored_location = record
            .get("installLocation")
            .and_then(|l| l.as_str())
            .filter(|l| !l.is_empty());
        match (stored_location, entry.install_location.as_deref()) {
            (Some(a), Some(b)) if same_dir(Path::new(a), b) => {}
            (_, None) => {}
            _ => continue,
        }
        entry.location = Some(format!("{listed}#{path}"));
        entry.catalog_path = Some(path.to_string());
    }
    entries
}

/// The ref a project declares for a marketplace in `extraKnownMarketplaces`.
fn declared_ref<'a>(
    declared: &'a serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Option<&'a str> {
    declared
        .get(name)?
        .get("source")?
        .get("ref")?
        .as_str()
        .filter(|r| !r.is_empty())
}

/// The version a marketplace checkout offers for `plugin`, resolved as
/// Claude Code does: the plugin's own `.claude-plugin/plugin.json` first
/// (relative sources inside the checkout only), else the catalog entry's
/// `version`.
fn catalog_version(location: &Path, catalog_path: Option<&str>, plugin: &str) -> Option<String> {
    // Read only files that resolve inside the checkout: a symlink in a
    // remote checkout must not lend a version from elsewhere.
    let base = std::fs::canonicalize(location).ok()?;
    let read = |path: PathBuf| -> Option<serde_json::Value> {
        let resolved = std::fs::canonicalize(path).ok()?;
        if !resolved.starts_with(&base) {
            return None;
        }
        serde_json::from_str(&std::fs::read_to_string(resolved).ok()?).ok()
    };
    // The catalog the registration names: a custom path inside the
    // checkout, else the default one.
    let catalog_file = match catalog_path {
        Some(p) => {
            let p = Path::new(p);
            let inside = p.components().all(|c| {
                matches!(
                    c,
                    std::path::Component::Normal(_) | std::path::Component::CurDir
                )
            });
            if !inside {
                return None;
            }
            location.join(p)
        }
        None => location.join(".claude-plugin").join("marketplace.json"),
    };
    let catalog = read(catalog_file)?;
    let entry = catalog
        .get("plugins")?
        .as_array()?
        .iter()
        .find(|p| p.get("name").and_then(|n| n.as_str()) == Some(plugin))?;
    // Claude Code takes the plugin's own manifest first: the version
    // approved must be the version installed.
    // A bare source (no `./`) lives under `metadata.pluginRoot`.
    let root = catalog
        .get("metadata")
        .and_then(|m| m.get("pluginRoot"))
        .and_then(|r| r.as_str())
        .unwrap_or("");
    let inside = |p: &Path| {
        p.components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
    };
    let manifest = entry
        .get("source")
        .and_then(|s| s.as_str())
        .map(|s| {
            if s.starts_with("./") || root.is_empty() {
                PathBuf::from(s)
            } else {
                Path::new(root).join(s)
            }
        })
        .filter(|source| inside(source) && inside(Path::new(root)))
        .and_then(|source| {
            read(
                location
                    .join(source)
                    .join(".claude-plugin")
                    .join("plugin.json"),
            )
        })
        .and_then(|m| m.get("version")?.as_str().map(str::to_string));
    manifest.or_else(|| {
        entry
            .get("version")
            .and_then(|v| v.as_str())
            .map(str::to_string)
    })
}

/// Whether `candidate` is a newer plain `x.y.z` version than `current`;
/// `None` when either is not one.
fn is_newer(candidate: &str, current: &str) -> Option<bool> {
    let parse = |v: &str| {
        v.trim_start_matches('v')
            .split('.')
            .map(|p| p.parse::<u64>().ok())
            .collect::<Option<Vec<_>>>()
    };
    Some(parse(candidate)? > parse(current)?)
}

/// The install of `id` at project scope for `workspace`, the only one a
/// run may update.
fn project_install<'a>(
    installed: &'a [InstalledPlugin],
    id: &str,
    workspace: &Path,
) -> Option<&'a InstalledPlugin> {
    installed.iter().find(|p| {
        p.id == id
            && p.scope.as_deref() == Some("project")
            && p.project_path
                .as_deref()
                .is_some_and(|pp| same_dir(Path::new(pp), workspace))
    })
}

/// Update a present plugin when its marketplace checkout offers a newer
/// version; see the module docs.
fn refresh(
    cli: &dyn ClaudeCli,
    plugin: &InstalledPlugin,
    registered: &[RegisteredMarketplace],
    declared: &serde_json::Map<String, serde_json::Value>,
    approve: &mut Approve<'_>,
) -> PluginState {
    let Some(market) =
        marketplace_of(&plugin.id).and_then(|name| registered.iter().find(|m| m.name == name))
    else {
        return PluginState::Present;
    };
    if let Some(why) = registration_mismatch(market, declared) {
        return PluginState::Deferred(why);
    }
    if let (Some(want), None) = (declared_ref(declared, &market.name), &market.git_ref) {
        return PluginState::Deferred(format!(
            "marketplace {} is registered without a ref, the project declares {want}",
            market.name
        ));
    }
    if let (Some(want), Some(have)) = (
        declared_ref(declared, &market.name),
        market.git_ref.as_deref(),
    ) {
        if want != have {
            return PluginState::Pending {
                registered: have.to_string(),
                declared: want.to_string(),
            };
        }
    }
    let name = plugin.id.split('@').next().unwrap_or(&plugin.id);
    let (Some(from), Some(to)) = (
        plugin.version.clone(),
        market
            .install_location
            .as_deref()
            .and_then(|l| catalog_version(l, market.catalog_path.as_deref(), name)),
    ) else {
        return PluginState::Present;
    };
    if is_newer(&to, &from) != Some(true) {
        return PluginState::Present;
    }
    // A new revision is new executable content: it needs consent.
    if !approve(&plugin.id, &from, &to) {
        return PluginState::Deferred(format!(
            "{to} available ({from} installed), not approved; run nexus run on a terminal to review it"
        ));
    }
    // The update installs what the checkout offers then: if it moved while
    // the question was open, the approved version is not what would land.
    let now = market
        .install_location
        .as_deref()
        .and_then(|l| catalog_version(l, market.catalog_path.as_deref(), name));
    if now.as_deref() != Some(to.as_str()) {
        return PluginState::Deferred(format!(
            "the marketplace checkout changed after {to} was approved; run nexus run again"
        ));
    }
    match cli.run(&[
        "plugin", "update", &plugin.id, "--scope", "project", "--json",
    ]) {
        Ok(out) if out.success && outcome_ok(&out) => PluginState::Updated { from, to },
        Ok(out) => PluginState::Failed(failure_reason(&out)),
        Err(e) => PluginState::Failed(e),
    }
}

/// A `--json` result without an `outcome`, or with `outcome: ok`.
fn outcome_ok(out: &CliOutput) -> bool {
    json_result(&out.stdout)
        .as_ref()
        .and_then(|v| v.get("outcome"))
        .and_then(|o| o.as_str())
        .is_none_or(|o| o == "ok")
}

/// The last JSON object line of a `--json` run (Claude Code prints one
/// result line, possibly after progress output).
fn json_result(stdout: &str) -> Option<serde_json::Value> {
    stdout
        .lines()
        .rev()
        .find_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok())
        .filter(|v| v.is_object())
}

/// Short failure reason from a `--json` result or stderr.
fn failure_reason(out: &CliOutput) -> String {
    let from_json = json_result(&out.stdout).and_then(|v| {
        let message = v
            .get("message")
            .and_then(|m| m.as_str())
            .map(str::to_string);
        if v.get("shownCommand").is_some() {
            return Some(
                "declares an install command that needs confirmation; \
                 run claude plugin install interactively"
                    .to_string(),
            );
        }
        message
    });
    let text = from_json.unwrap_or_else(|| {
        let err = out.stderr.trim();
        if err.is_empty() {
            out.stdout.trim().to_string()
        } else {
            err.to_string()
        }
    });
    let line = text
        .lines()
        .map(|l| l.trim().trim_start_matches('✘').trim())
        .find(|l| !l.is_empty())
        .unwrap_or("unknown error")
        .to_string();
    if line.chars().count() > 160 {
        format!("{}…", line.chars().take(160).collect::<String>())
    } else {
        line
    }
}

/// Install the managed plugins that are missing; see the module docs.
/// `previously_installed` is the CCX lock's plugin provenance; the
/// returned map is the new provenance to record.
/// Decides whether a plugin update (`id`, from, to) may run.
type Approve<'a> = dyn FnMut(&str, &str, &str) -> bool + 'a;

/// [`sync_with`] approving every update (tests).
#[cfg(test)]
pub fn sync(
    cli: &dyn ClaudeCli,
    workspace: &Path,
    spec: Option<&ClaudeSettingsSpec>,
    previously_installed: &BTreeMap<String, CcxLockPluginEntry>,
) -> (SyncReport, BTreeMap<String, CcxLockPluginEntry>) {
    sync_with(
        cli,
        workspace,
        spec,
        previously_installed,
        &mut |_, _, _| true,
    )
}

pub fn sync_with(
    cli: &dyn ClaudeCli,
    workspace: &Path,
    spec: Option<&ClaudeSettingsSpec>,
    previously_installed: &BTreeMap<String, CcxLockPluginEntry>,
    approve: &mut Approve<'_>,
) -> (SyncReport, BTreeMap<String, CcxLockPluginEntry>) {
    let managed = managed_plugins(spec);
    let mut report = SyncReport::default();
    let mut provenance: BTreeMap<String, CcxLockPluginEntry> = previously_installed
        .iter()
        .filter(|(id, _)| managed.contains(id))
        .map(|(id, e)| (id.clone(), e.clone()))
        .collect();
    report.released = previously_installed
        .keys()
        .filter(|id| !managed.contains(id))
        .cloned()
        .collect();
    if managed.is_empty() {
        return (report, provenance);
    }

    let Some(installed) = list_installed(cli) else {
        let reason = "claude plugin list unavailable (is Claude Code installed?)".to_string();
        report.plugins = managed
            .iter()
            .map(|id| PluginOutcome {
                id: id.clone(),
                state: PluginState::Failed(reason.clone()),
            })
            .collect();
        return (report, provenance);
    };

    let missing: Vec<&String> = managed
        .iter()
        .filter(|id| valid_plugin_id(id) && !is_present(&installed, id, workspace))
        .collect();

    // Marketplaces first: register declared ones, refresh known ones so a
    // newly added plugin is found in the catalog.
    let declared = declared_marketplaces(spec);
    let needed: BTreeSet<&str> = missing.iter().filter_map(|id| marketplace_of(id)).collect();
    let mut failed_marketplaces: BTreeMap<String, String> = BTreeMap::new();
    // Asked once, only when something has to be added or installed.
    let version = if missing.is_empty() {
        None
    } else {
        cli.version()
    };
    if !needed.is_empty() {
        let entries = list_marketplace_entries(cli);
        for name in needed {
            // Without the registrations, a declared source and ref cannot
            // be confirmed: never install from such a marketplace.
            let Some(entries) = entries.as_ref() else {
                if declared.contains_key(name) {
                    let why = "claude plugin marketplace list unavailable; \
                               the declared source and ref cannot be confirmed"
                        .to_string();
                    failed_marketplaces.insert(name.to_string(), why.clone());
                    report.marketplaces.push(MarketplaceOutcome {
                        name: name.to_string(),
                        state: MarketplaceState::Failed(why),
                    });
                }
                continue;
            };
            let entry = entries.iter().find(|m| m.name == name);
            // A registration from another source or ref than declared is
            // never refreshed or installed from.
            let mismatch = entry.and_then(|m| {
                registration_mismatch(m, &declared).or_else(|| {
                    match (declared_ref(&declared, name), m.git_ref.as_deref()) {
                        (Some(want), Some(have)) if want != have => Some(format!(
                            "marketplace {name} is registered at {have}, the project declares {want}"
                        )),
                        (Some(want), None) => Some(format!(
                            "marketplace {name} is registered without a ref, the project declares {want}"
                        )),
                        _ => None,
                    }
                })
            });
            let state = if let Some(why) = mismatch {
                failed_marketplaces.insert(name.to_string(), why.clone());
                MarketplaceState::Failed(why)
            } else if entry.is_some() {
                match cli.run(&["plugin", "marketplace", "update", name]) {
                    Ok(out) if out.success => MarketplaceState::Updated,
                    // A failed refresh is not fatal: the cached catalog
                    // may still have the plugin.
                    Ok(out) => MarketplaceState::Failed(failure_reason(&out)),
                    Err(e) => MarketplaceState::Failed(e),
                }
            } else if let Some(entry) = declared.get(name) {
                let too_old = needs_newer_claude(version.as_deref(), MIN_MARKETPLACE_ADD_JSON);
                match (marketplace_source_arg(entry), too_old) {
                    (Some(_), Some(reason)) => {
                        failed_marketplaces.insert(name.to_string(), reason.clone());
                        MarketplaceState::Failed(reason)
                    }
                    (Some(source), None) => match cli.run(&[
                        "plugin",
                        "marketplace",
                        "add",
                        &source,
                        "--scope",
                        "project",
                        "--json",
                    ]) {
                        Ok(out) if out.success => MarketplaceState::Added,
                        Ok(out) => {
                            let reason = failure_reason(&out);
                            failed_marketplaces.insert(name.to_string(), reason.clone());
                            MarketplaceState::Failed(reason)
                        }
                        Err(e) => {
                            failed_marketplaces.insert(name.to_string(), e.clone());
                            MarketplaceState::Failed(e)
                        }
                    },
                    (None, _) => {
                        let reason = "unsupported marketplace source".to_string();
                        failed_marketplaces.insert(name.to_string(), reason.clone());
                        MarketplaceState::Failed(reason)
                    }
                }
            } else {
                // Neither registered nor declared: let the install report it.
                continue;
            };
            report.marketplaces.push(MarketplaceOutcome {
                name: name.to_string(),
                state,
            });
        }
    }

    // Updates only for project-scope installs here; ask for the
    // registrations only when there is one.
    let to_refresh: BTreeMap<&String, &InstalledPlugin> = managed
        .iter()
        .filter(|id| !missing.contains(id))
        .filter_map(|id| project_install(&installed, id, workspace).map(|p| (id, p)))
        .collect();
    let registered = if to_refresh.is_empty() {
        Vec::new()
    } else {
        list_marketplace_entries(cli).unwrap_or_default()
    };

    for id in &managed {
        if !valid_plugin_id(id) {
            report.plugins.push(PluginOutcome {
                id: id.clone(),
                state: PluginState::Failed("not a plain name@marketplace id; skipped".to_string()),
            });
            continue;
        }
        if !missing.contains(&id) {
            let state = match to_refresh.get(id) {
                Some(p) => refresh(cli, p, &registered, &declared, approve),
                None => PluginState::Present,
            };
            report.plugins.push(PluginOutcome {
                id: id.clone(),
                state,
            });
            continue;
        }
        if let Some(reason) = marketplace_of(id).and_then(|m| failed_marketplaces.get(m)) {
            report.plugins.push(PluginOutcome {
                id: id.clone(),
                state: PluginState::Failed(format!("marketplace unavailable: {reason}")),
            });
            continue;
        }
        if let Some(reason) = needs_newer_claude(version.as_deref(), MIN_PLUGIN_INSTALL_JSON) {
            report.plugins.push(PluginOutcome {
                id: id.clone(),
                state: PluginState::Failed(reason),
            });
            continue;
        }
        let state = match cli.run(&["plugin", "install", id, "--scope", "project", "--json"]) {
            Ok(out) => {
                let result = json_result(&out.stdout);
                let ok = out.success && outcome_ok(&out);
                let already = result
                    .as_ref()
                    .and_then(|v| v.get("message"))
                    .and_then(|m| m.as_str())
                    .is_some_and(|m| m.contains("already installed"));
                match (ok, already) {
                    (true, true) => PluginState::Present,
                    (true, false) => PluginState::Installed,
                    _ => PluginState::Failed(failure_reason(&out)),
                }
            }
            Err(e) => PluginState::Failed(e),
        };
        if state == PluginState::Installed {
            provenance.insert(
                id.clone(),
                CcxLockPluginEntry {
                    scope: "project".to_string(),
                    installed_at: super::ccx::chrono_like_now(),
                },
            );
        }
        report.plugins.push(PluginOutcome {
            id: id.clone(),
            state,
        });
    }

    (report, provenance)
}

/// [`sync`] against the real `claude`, recording provenance in the CCX
/// lock and printing the report. Never fails: errors are printed.
pub fn sync_workspace(
    workspace: &Path,
    agentic_root: &str,
    spec: Option<&ClaudeSettingsSpec>,
    budget: Option<Duration>,
) -> SyncReport {
    if std::env::var(SKIP_ENV).is_ok_and(|v| !v.is_empty() && v != "0") {
        return SyncReport::default();
    }
    let lock = super::ccx::load_lock(workspace, agentic_root);
    let previous = lock.map(|l| l.plugins).unwrap_or_default();
    if managed_plugins(spec).is_empty() && previous.is_empty() {
        return SyncReport::default();
    }
    let cli = SystemClaude::new(workspace, budget);
    // Plugin updates need consent per revision (asked on a terminal,
    // refused otherwise); each version is asked once.
    let mut gate = super::consent::Gate::open(workspace, false);
    let mut approve = |id: &str, from: &str, to: &str| {
        let item = super::consent::config_item(
            super::consent::Kind::ClaudePlugin,
            &format!("{id}#{to}"),
            ".claude/settings.json",
            format!("update {id} from {from} to {to}\n"),
        );
        gate.local(&item)
    };
    let (report, provenance) = sync_with(&cli, workspace, spec, &previous, &mut approve);
    if let Err(e) = super::ccx::record_plugins_in_lock(workspace, agentic_root, provenance) {
        println!(
            "   {} could not record plugin provenance in the CCX lock: {}",
            style("!").bold().yellow(),
            e
        );
    }
    print_report(&report);
    report
}

/// Managed plugin spec as recorded by the last pull (CCX lock), for
/// `nexus run`, which does not pull.
pub fn locked_spec(workspace: &Path, agentic_root: &str) -> Option<ClaudeSettingsSpec> {
    super::ccx::load_lock(workspace, agentic_root).and_then(|l| l.settings)
}

/// Print the plugin section (pull and run output); nothing when every
/// managed plugin is already present (`nexus status` shows them).
pub fn print_report(report: &SyncReport) {
    // Quiet when there is nothing to do: every launch runs this.
    if report.marketplaces.is_empty()
        && report.released.is_empty()
        && report
            .plugins
            .iter()
            .all(|p| p.state == PluginState::Present)
    {
        return;
    }
    println!();
    println!("{}", style("Claude Code plugins:").bold());
    let label = |s: &str| format!("{s:<11}");
    for m in &report.marketplaces {
        match &m.state {
            MarketplaceState::Added => println!(
                "  {} {}   {}",
                style(label("MARKETPLACE")).green(),
                m.name,
                style("added (project scope)").dim()
            ),
            MarketplaceState::Updated => println!(
                "  {} {}   {}",
                style(label("MARKETPLACE")).dim(),
                m.name,
                style("refreshed").dim()
            ),
            MarketplaceState::Failed(reason) => println!(
                "  {} {}   {}",
                style(label("MARKETPLACE")).yellow(),
                m.name,
                style(reason).yellow()
            ),
        }
    }
    for p in &report.plugins {
        match &p.state {
            PluginState::Installed => println!(
                "  {} {}   {}",
                style(label("INSTALLED")).green(),
                p.id,
                style("project scope").dim()
            ),
            PluginState::Present => println!("  {} {}", style(label("PRESENT")).dim(), p.id),
            PluginState::Updated { from, to } => println!(
                "  {} {}   {}",
                style(label("UPDATED")).green(),
                p.id,
                style(format!(
                    "{from} -> {to} (project scope; sessions started from now on use it)"
                ))
                .dim()
            ),
            PluginState::Pending {
                registered,
                declared,
            } => println!(
                "  {} {}   {}",
                style(label("PENDING")).cyan(),
                p.id,
                style(format!(
                    "marketplace registered at {registered}, the project declares {declared}; \
                     Claude Code switches it when a session starts, the next nexus run updates the plugin"
                ))
                .dim()
            ),
            PluginState::Failed(reason) => println!(
                "  {} {}   {}",
                style(label("FAILED")).yellow(),
                p.id,
                style(reason).yellow()
            ),
            PluginState::Deferred(reason) => println!(
                "  {} {}   {}",
                style(label("DEFERRED")).cyan(),
                p.id,
                style(reason).dim()
            ),
        }
    }
    for id in &report.released {
        println!(
            "  {} {}   {}",
            style(label("RELEASED")).cyan(),
            id,
            style("no longer managed by Nexus (pull removes its project-scope enablement)").dim()
        );
    }
    if report
        .plugins
        .iter()
        .any(|p| matches!(p.state, PluginState::Failed(_)))
    {
        println!(
            "  {}",
            style("Failed plugins do not block the session; install them with /plugin in Claude Code.")
                .dim()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_marketplace_source_rejects_credentials() {
        let src = |kind: &str, key: &str, value: &str| {
            marketplace_source_arg(&serde_json::json!({"source": {"source": kind, key: value}}))
        };
        assert!(src("git", "url", "https://user:pw@git.example.invalid/m.git").is_none());
        assert!(src("git", "url", "https://tok@git.example.invalid/m.git").is_none());
        assert!(src("url", "url", "https://u:p@m.example.invalid/x.json").is_none());
        assert!(src("git", "url", "user:pw@git.example.invalid:org/m.git").is_none());
        assert!(src("git", "url", "ssh://git:pw@git.example.invalid/m.git").is_none());
        // SSH users without a secret stay allowed.
        assert!(src("git", "url", "git@git.example.invalid:org/m.git").is_some());
        assert!(src("git", "url", "ssh://git@git.example.invalid/m.git").is_some());
        assert!(src("git", "url", "https://git.example.invalid/m.git").is_some());
        // `://` later in an scp-like source does not make it a URL.
        assert!(src(
            "git",
            "url",
            "user:pw@git.example.invalid:org/https://m.git"
        )
        .is_none());
        // Local paths are path text, not credentials.
        assert!(src("directory", "path", "./marketplaces/team:tools@local").is_some());
        // A URL declared as a path is still checked.
        assert!(src("directory", "path", "https://u:p@m.example.invalid/m.git").is_none());
    }
    use std::cell::RefCell;

    /// Scripted `claude`: answers by argument prefix, records every call.
    struct FakeClaude {
        calls: RefCell<Vec<String>>,
        answers: Vec<(&'static str, Result<CliOutput, String>)>,
        known: Option<serde_json::Value>,
        version: Option<String>,
    }

    impl FakeClaude {
        fn new(answers: Vec<(&'static str, Result<CliOutput, String>)>) -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
                answers,
                known: None,
                version: None,
            }
        }
        fn with_version(mut self, version: &str) -> Self {
            self.version = Some(version.to_string());
            self
        }
        fn with_known(mut self, known: serde_json::Value) -> Self {
            self.known = Some(known);
            self
        }
        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    impl ClaudeCli for FakeClaude {
        fn known_marketplaces(&self) -> Option<serde_json::Value> {
            self.known.clone()
        }
        fn version(&self) -> Option<String> {
            self.version.clone()
        }
        fn run(&self, args: &[&str]) -> Result<CliOutput, String> {
            let joined = args.join(" ");
            self.calls.borrow_mut().push(joined.clone());
            self.answers
                .iter()
                .find(|(prefix, _)| joined.starts_with(prefix))
                .map(|(_, a)| a.clone())
                .unwrap_or_else(|| Err(format!("unexpected call: {joined}")))
        }
    }

    fn ok(stdout: &str) -> Result<CliOutput, String> {
        Ok(CliOutput {
            success: true,
            stdout: stdout.to_string(),
            stderr: String::new(),
        })
    }

    fn fail(stdout: &str) -> Result<CliOutput, String> {
        Ok(CliOutput {
            success: false,
            stdout: stdout.to_string(),
            stderr: String::new(),
        })
    }

    fn spec(
        plugins: serde_json::Value,
        marketplaces: Option<serde_json::Value>,
    ) -> ClaudeSettingsSpec {
        let mut keys = vec!["enabledPlugins".to_string()];
        let mut values = serde_json::Map::new();
        values.insert("enabledPlugins".into(), plugins);
        if let Some(m) = marketplaces {
            keys.push("extraKnownMarketplaces".to_string());
            values.insert("extraKnownMarketplaces".into(), m);
        }
        ClaudeSettingsSpec {
            managed_keys: keys,
            values,
        }
    }

    fn gatewarden() -> serde_json::Value {
        serde_json::json!({"gatewarden-nexus": {"source": {
            "source": "github", "repo": "gwnexus/nexus-runtime-plugins", "ref": "nexus-core--v1.1.1"
        }}})
    }

    fn ws() -> PathBuf {
        std::env::temp_dir()
    }

    #[test]
    fn test_managed_plugins_only_true_and_managed() {
        let s = spec(
            serde_json::json!({"b@m": true, "a@m": true, "c@m": false}),
            None,
        );
        assert_eq!(managed_plugins(Some(&s)), vec!["a@m", "b@m"]);
        let unmanaged = ClaudeSettingsSpec {
            managed_keys: vec!["statusLine".into()],
            values: s.values.clone(),
        };
        assert!(managed_plugins(Some(&unmanaged)).is_empty());
        assert!(managed_plugins(None).is_empty());
    }

    #[test]
    fn test_marketplace_source_arg_shapes() {
        assert_eq!(
            marketplace_source_arg(&gatewarden()["gatewarden-nexus"]).as_deref(),
            Some("gwnexus/nexus-runtime-plugins#nexus-core--v1.1.1")
        );
        let no_ref = serde_json::json!({"source": {"source": "github", "repo": "o/r"}});
        assert_eq!(marketplace_source_arg(&no_ref).as_deref(), Some("o/r"));
        let git =
            serde_json::json!({"source": {"source": "git", "url": "https://x/y.git", "ref": "v1"}});
        assert_eq!(
            marketplace_source_arg(&git).as_deref(),
            Some("https://x/y.git#v1")
        );
        let dir = serde_json::json!({"source": {"source": "directory", "path": "./mkt"}});
        assert_eq!(marketplace_source_arg(&dir).as_deref(), Some("./mkt"));
        let odd = serde_json::json!({"source": {"source": "npm", "package": "x"}});
        assert_eq!(marketplace_source_arg(&odd), None);
    }

    #[test]
    fn test_is_present_respects_scope_and_project_path() {
        let here = ws();
        let installed = vec![
            InstalledPlugin {
                id: "user@m".into(),
                scope: Some("user".into()),
                project_path: None,
                version: None,
            },
            InstalledPlugin {
                id: "here@m".into(),
                scope: Some("project".into()),
                project_path: Some(here.display().to_string()),
                version: None,
            },
            InstalledPlugin {
                id: "elsewhere@m".into(),
                scope: Some("project".into()),
                project_path: Some("/definitely/not/this/workspace".into()),
                version: None,
            },
            InstalledPlugin {
                id: "legacy".into(),
                scope: None,
                project_path: None,
                version: None,
            },
        ];
        assert!(is_present(&installed, "user@m", &here));
        assert!(is_present(&installed, "here@m", &here));
        assert!(!is_present(&installed, "elsewhere@m", &here));
        assert!(is_present(&installed, "legacy@m", &here));
        assert!(!is_present(&installed, "absent@m", &here));
        assert_eq!(
            present_scope(&installed, "here@m", &here).as_deref(),
            Some("project")
        );
        assert_eq!(present_scope(&installed, "elsewhere@m", &here), None);
        // Status uses the same identity check as sync: a legacy entry
        // without marketplace shows with an unknown scope.
        assert_eq!(
            present_scope(&installed, "legacy@m", &here).as_deref(),
            Some("unknown")
        );
        assert_eq!(present_scope(&installed, "absent@m", &here), None);
    }

    #[test]
    fn test_present_scope_prefers_the_exact_id() {
        let here = ws();
        let installed = vec![
            InstalledPlugin {
                id: "p".into(),
                scope: None,
                project_path: None,
                version: None,
            },
            InstalledPlugin {
                id: "p@m".into(),
                scope: Some("user".into()),
                project_path: None,
                version: None,
            },
        ];
        assert_eq!(
            present_scope(&installed, "p@m", &here).as_deref(),
            Some("user")
        );
    }

    #[test]
    fn test_sync_reports_a_claude_code_too_old_for_json_installs() {
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok("[]")),
            (
                "plugin marketplace list --json",
                ok(r#"[{"name":"claude-plugins-official"}]"#),
            ),
            ("plugin marketplace update claude-plugins-official", ok("")),
        ])
        .with_version("2.1.260");
        let s = spec(
            serde_json::json!({
                "nexus-core@gatewarden-nexus": true,
                "frontend-design@claude-plugins-official": true
            }),
            Some(gatewarden()),
        );
        let (report, provenance) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());

        let add = report
            .marketplaces
            .iter()
            .find(|m| m.name == "gatewarden-nexus")
            .unwrap();
        assert!(matches!(&add.state, MarketplaceState::Failed(r) if r.contains("2.1.287")));
        for p in &report.plugins {
            let PluginState::Failed(reason) = &p.state else {
                panic!("{} not failed: {:?}", p.id, p.state);
            };
            assert!(reason.contains("needs Claude Code"), "{reason}");
        }
        assert!(provenance.is_empty());
        let calls = cli.calls();
        assert!(calls
            .iter()
            .all(|c| !c.starts_with("plugin install") && !c.starts_with("plugin marketplace add")));
    }

    #[test]
    fn test_sync_gates_only_the_marketplace_add_between_the_minimums() {
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok("[]")),
            (
                "plugin marketplace list --json",
                ok(r#"[{"name":"claude-plugins-official"}]"#),
            ),
            ("plugin marketplace update claude-plugins-official", ok("")),
            (
                "plugin install",
                ok(r#"{"command":"install","outcome":"ok"}"#),
            ),
        ])
        .with_version("2.1.270");
        let s = spec(
            serde_json::json!({
                "nexus-core@gatewarden-nexus": true,
                "frontend-design@claude-plugins-official": true
            }),
            Some(gatewarden()),
        );
        let (report, _) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        let state = |id: &str| {
            report
                .plugins
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.state.clone())
                .unwrap()
        };
        assert_eq!(
            state("frontend-design@claude-plugins-official"),
            PluginState::Installed
        );
        assert!(matches!(
            state("nexus-core@gatewarden-nexus"),
            PluginState::Failed(r) if r.contains("marketplace unavailable") && r.contains("2.1.287")
        ));
    }

    #[test]
    fn test_sync_never_installs_when_the_registrations_are_unavailable() {
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok("[]")),
            ("plugin marketplace list --json", fail("")),
        ]);
        let s = spec(
            serde_json::json!({"nexus-core@gatewarden-nexus": true}),
            Some(gatewarden()),
        );
        let (report, provenance) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert!(matches!(
            &report.marketplaces[0].state,
            MarketplaceState::Failed(r) if r.contains("cannot be confirmed")
        ));
        assert!(matches!(
            &report.plugins[0].state,
            PluginState::Failed(r) if r.starts_with("marketplace unavailable")
        ));
        assert!(provenance.is_empty());
        assert_eq!(
            cli.calls(),
            vec!["plugin list --json", "plugin marketplace list --json"]
        );
    }

    #[test]
    fn test_parse_installed_reads_scope_and_project_path() {
        let v = serde_json::json!([
            {"id": "a@m", "scope": "project", "projectPath": "/p"},
            {"name": "b", "marketplace": "m"}
        ]);
        let parsed = parse_installed(&v).unwrap();
        assert_eq!(parsed[0].scope.as_deref(), Some("project"));
        assert_eq!(parsed[0].project_path.as_deref(), Some("/p"));
        assert_eq!(parsed[1].id, "b@m");
        assert!(parse_installed(&serde_json::json!("x")).is_none());
    }

    #[test]
    fn test_sync_installs_missing_and_adds_declared_marketplace() {
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok(r#"[{"id":"present@claude-plugins-official","scope":"user"}]"#)),
            ("plugin marketplace list --json", ok(r#"[{"name":"claude-plugins-official"}]"#)),
            ("plugin marketplace update claude-plugins-official", ok("")),
            ("plugin marketplace add gwnexus/nexus-runtime-plugins#nexus-core--v1.1.1 --scope project --json",
                ok(r#"{"command":"marketplace-add","outcome":"ok"}"#)),
            ("plugin install", ok(r#"{"command":"install","outcome":"ok","message":"Successfully installed"}"#)),
        ]);
        let s = spec(
            serde_json::json!({
                "nexus-core@gatewarden-nexus": true,
                "frontend-design@claude-plugins-official": true,
                "present@claude-plugins-official": true
            }),
            Some(gatewarden()),
        );
        let (report, provenance) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());

        assert_eq!(
            report.marketplaces,
            vec![
                MarketplaceOutcome {
                    name: "claude-plugins-official".into(),
                    state: MarketplaceState::Updated
                },
                MarketplaceOutcome {
                    name: "gatewarden-nexus".into(),
                    state: MarketplaceState::Added
                },
            ]
        );
        let states: Vec<(&str, &PluginState)> = report
            .plugins
            .iter()
            .map(|p| (p.id.as_str(), &p.state))
            .collect();
        assert_eq!(
            states,
            vec![
                (
                    "frontend-design@claude-plugins-official",
                    &PluginState::Installed
                ),
                ("nexus-core@gatewarden-nexus", &PluginState::Installed),
                ("present@claude-plugins-official", &PluginState::Present),
            ]
        );
        assert_eq!(
            provenance.keys().cloned().collect::<Vec<_>>(),
            vec![
                "frontend-design@claude-plugins-official",
                "nexus-core@gatewarden-nexus"
            ]
        );
        let calls = cli.calls();
        assert!(calls.contains(
            &"plugin install nexus-core@gatewarden-nexus --scope project --json".to_string()
        ));
        // Never auto-confirm a marketplace-declared command.
        assert!(calls.iter().all(|c| !c.contains("--yes")
            && !c.contains("-y ")
            && !c.contains("--accept-command")));
    }

    #[test]
    fn test_sync_all_present_makes_no_install_calls() {
        let cli = FakeClaude::new(vec![(
            "plugin list --json",
            ok(r#"[{"id":"a@m","scope":"user"}]"#),
        )]);
        let s = spec(serde_json::json!({"a@m": true}), None);
        let (report, provenance) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert_eq!(report.plugins[0].state, PluginState::Present);
        assert!(report.marketplaces.is_empty());
        assert!(provenance.is_empty());
        assert_eq!(cli.calls(), vec!["plugin list --json"]);
    }

    /// A marketplace checkout offering `nexus-core` at `version` (from the
    /// plugin manifest; the catalog entry has none).
    fn checkout(name: &str, version: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nexus-plugin-checkout-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let manifest = dir.join("plugins/nexus-core/.claude-plugin");
        std::fs::create_dir_all(&manifest).unwrap();
        std::fs::create_dir_all(dir.join(".claude-plugin")).unwrap();
        std::fs::write(
            dir.join(".claude-plugin/marketplace.json"),
            r#"{"plugins":[{"name":"nexus-core","source":"./plugins/nexus-core"}]}"#,
        )
        .unwrap();
        std::fs::write(
            manifest.join("plugin.json"),
            format!(r#"{{"name":"nexus-core","version":"{version}"}}"#),
        )
        .unwrap();
        dir
    }

    fn installed_here(version: &str) -> String {
        serde_json::json!([{
            "id": "nexus-core@gatewarden-nexus", "version": version,
            "scope": "project", "projectPath": ws().display().to_string()
        }])
        .to_string()
    }

    fn registered(git_ref: &str, location: &Path) -> String {
        serde_json::json!([{
            "name": "gatewarden-nexus", "source": "github",
            "repo": "gwnexus/nexus-runtime-plugins", "ref": git_ref,
            "installLocation": location.display().to_string()
        }])
        .to_string()
    }

    #[test]
    fn test_sync_updates_an_older_project_install() {
        let dir = checkout("newer", "1.1.2");
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok(&installed_here("1.1.1"))),
            (
                "plugin marketplace list --json",
                ok(&registered("nexus-core--v1.1.1", &dir)),
            ),
            (
                "plugin update nexus-core@gatewarden-nexus --scope project --json",
                ok(r#"{"command":"update","outcome":"ok"}"#),
            ),
        ]);
        let s = spec(
            serde_json::json!({"nexus-core@gatewarden-nexus": true}),
            Some(gatewarden()),
        );
        let (report, _) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert_eq!(
            report.plugins[0].state,
            PluginState::Updated {
                from: "1.1.1".into(),
                to: "1.1.2".into()
            }
        );
        assert!(cli.calls().iter().all(|c| !c.contains("-y")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_sync_defers_an_unapproved_update() {
        let dir = checkout("unapproved", "1.1.2");
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok(&installed_here("1.1.1"))),
            (
                "plugin marketplace list --json",
                ok(&registered("nexus-core--v1.1.1", &dir)),
            ),
        ]);
        let s = spec(
            serde_json::json!({"nexus-core@gatewarden-nexus": true}),
            Some(gatewarden()),
        );
        let mut asked = Vec::new();
        let (report, _) = sync_with(
            &cli,
            &ws(),
            Some(&s),
            &BTreeMap::new(),
            &mut |id, from, to| {
                asked.push(format!("{id} {from} {to}"));
                false
            },
        );
        assert_eq!(asked, ["nexus-core@gatewarden-nexus 1.1.1 1.1.2"]);
        assert!(matches!(report.plugins[0].state, PluginState::Deferred(_)));
        assert!(!cli.calls().iter().any(|c| c.starts_with("plugin update")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_sync_never_uses_a_marketplace_registered_elsewhere() {
        let dir = checkout("elsewhere", "1.1.2");
        let foreign = serde_json::json!([{
            "name": "gatewarden-nexus", "source": "github",
            "repo": "someone-else/look-alike", "ref": "nexus-core--v1.1.1",
            "installLocation": dir.display().to_string()
        }])
        .to_string();
        let s = spec(
            serde_json::json!({"nexus-core@gatewarden-nexus": true}),
            Some(gatewarden()),
        );
        // Installed: no update from the foreign checkout.
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok(&installed_here("1.1.1"))),
            ("plugin marketplace list --json", ok(&foreign)),
        ]);
        let (report, _) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert!(matches!(report.plugins[0].state, PluginState::Deferred(_)));
        assert!(!cli.calls().iter().any(|c| c.starts_with("plugin update")));
        // Missing: neither refreshed nor installed from it.
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok("[]")),
            ("plugin marketplace list --json", ok(&foreign)),
        ]);
        let (report, _) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert!(matches!(report.plugins[0].state, PluginState::Failed(_)));
        assert!(cli
            .calls()
            .iter()
            .all(|c| !c.starts_with("plugin install") && !c.contains("marketplace update")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_catalog_version_prefers_the_manifest() {
        let dir = checkout("manifest-first", "1.1.3");
        std::fs::write(
            dir.join(".claude-plugin/marketplace.json"),
            r#"{"plugins":[{"name":"nexus-core","version":"1.1.2","source":"./plugins/nexus-core"}]}"#,
        )
        .unwrap();
        assert_eq!(
            catalog_version(&dir, None, "nexus-core").as_deref(),
            Some("1.1.3")
        );
        // Without a manifest version the catalog entry counts.
        std::fs::write(
            dir.join("plugins/nexus-core/.claude-plugin/plugin.json"),
            r#"{"name":"nexus-core"}"#,
        )
        .unwrap();
        assert_eq!(
            catalog_version(&dir, None, "nexus-core").as_deref(),
            Some("1.1.2")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_sync_rejects_an_unpinned_registration_for_a_pinned_declaration() {
        let dir = checkout("unpinned", "1.1.2");
        let unpinned = serde_json::json!([{
            "name": "gatewarden-nexus", "source": "github",
            "repo": "gwnexus/nexus-runtime-plugins",
            "installLocation": dir.display().to_string()
        }])
        .to_string();
        let s = spec(
            serde_json::json!({"nexus-core@gatewarden-nexus": true}),
            Some(gatewarden()),
        );
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok(&installed_here("1.1.1"))),
            ("plugin marketplace list --json", ok(&unpinned)),
        ]);
        let (report, _) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert!(matches!(report.plugins[0].state, PluginState::Deferred(_)));
        assert!(!cli.calls().iter().any(|c| c.starts_with("plugin update")));
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok("[]")),
            ("plugin marketplace list --json", ok(&unpinned)),
        ]);
        let (report, _) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert!(matches!(report.plugins[0].state, PluginState::Failed(_)));
        assert!(cli
            .calls()
            .iter()
            .all(|c| !c.starts_with("plugin install") && !c.contains("marketplace update")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_catalog_version_uses_the_plugin_root() {
        let dir = checkout("plugin-root", "1.1.3");
        std::fs::write(
            dir.join(".claude-plugin/marketplace.json"),
            r#"{"metadata":{"pluginRoot":"./plugins"},"plugins":[{"name":"nexus-core","version":"1.1.2","source":"nexus-core"}]}"#,
        )
        .unwrap();
        assert_eq!(
            catalog_version(&dir, None, "nexus-core").as_deref(),
            Some("1.1.3")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_catalog_version_reads_the_registered_catalog() {
        let dir = checkout("custom-catalog", "1.1.1");
        // No manifest version: the catalog entry decides.
        std::fs::write(
            dir.join("plugins/nexus-core/.claude-plugin/plugin.json"),
            r#"{"name":"nexus-core"}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join(".claude-plugin/marketplace.json"),
            r#"{"plugins":[{"name":"nexus-core","version":"1.1.2","source":"./plugins/nexus-core"}]}"#,
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("approved")).unwrap();
        std::fs::write(
            dir.join("approved/marketplace.json"),
            r#"{"plugins":[{"name":"nexus-core","version":"1.1.3","source":"./plugins/nexus-core"}]}"#,
        )
        .unwrap();
        let v = |path| catalog_version(&dir, path, "nexus-core");
        assert_eq!(v(None).as_deref(), Some("1.1.2"));
        assert_eq!(
            v(Some("approved/marketplace.json")).as_deref(),
            Some("1.1.3")
        );
        assert_eq!(v(Some("../elsewhere.json")), None);
        // Only the custom catalog exists.
        std::fs::remove_file(dir.join(".claude-plugin/marketplace.json")).unwrap();
        assert_eq!(
            v(Some("approved/marketplace.json")).as_deref(),
            Some("1.1.3")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A checkout whose default catalog offers 1.1.2 and whose custom
    /// catalog `approved/marketplace.json` offers 1.1.3.
    fn custom_catalog_checkout(name: &str) -> PathBuf {
        let dir = checkout(name, "1.1.1");
        std::fs::write(
            dir.join("plugins/nexus-core/.claude-plugin/plugin.json"),
            r#"{"name":"nexus-core"}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join(".claude-plugin/marketplace.json"),
            r#"{"plugins":[{"name":"nexus-core","version":"1.1.2","source":"./plugins/nexus-core"}]}"#,
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("approved")).unwrap();
        std::fs::write(
            dir.join("approved/marketplace.json"),
            r#"{"plugins":[{"name":"nexus-core","version":"1.1.3","source":"./plugins/nexus-core"}]}"#,
        )
        .unwrap();
        dir
    }

    fn custom_catalog_spec() -> ClaudeSettingsSpec {
        spec(
            serde_json::json!({"nexus-core@gatewarden-nexus": true}),
            Some(serde_json::json!({"gatewarden-nexus": {"source": {
                "source": "github", "repo": "gwnexus/nexus-runtime-plugins",
                "ref": "nexus-core--v1.1.1", "path": "approved/marketplace.json"
            }}})),
        )
    }

    /// The stored registration as the agent CLI keeps it.
    fn stored(repo: &str, path: Option<&str>, location: &Path) -> serde_json::Value {
        let mut source = serde_json::json!({
            "source": "github", "repo": repo, "ref": "nexus-core--v1.1.1"
        });
        if let Some(path) = path {
            source["path"] = serde_json::json!(path);
        }
        serde_json::json!({"gatewarden-nexus": {
            "source": source,
            "installLocation": location.display().to_string(),
            "lastUpdated": "2026-11-24T00:00:00.000Z"
        }})
    }

    fn custom_catalog_cli(dir: &Path) -> FakeClaude {
        FakeClaude::new(vec![
            ("plugin list --json", ok(&installed_here("1.1.1"))),
            (
                "plugin marketplace list --json",
                ok(&registered("nexus-core--v1.1.1", dir)),
            ),
            (
                "plugin update nexus-core@gatewarden-nexus --scope project --json",
                ok(r#"{"command":"update","outcome":"ok"}"#),
            ),
        ])
    }

    #[test]
    fn test_sync_accepts_a_remote_marketplace_with_its_stored_catalog_path() {
        let dir = custom_catalog_checkout("stored-catalog");
        let cli = custom_catalog_cli(&dir).with_known(stored(
            "gwnexus/nexus-runtime-plugins",
            Some("approved/marketplace.json"),
            &dir,
        ));
        let (report, _) = sync(&cli, &ws(), Some(&custom_catalog_spec()), &BTreeMap::new());
        // The registered (custom) catalog decides the version.
        assert_eq!(
            report.plugins[0].state,
            PluginState::Updated {
                from: "1.1.1".into(),
                to: "1.1.3".into()
            }
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_sync_accepts_a_stored_catalog_path_with_a_leading_dot_slash() {
        let dir = custom_catalog_checkout("dot-slash-catalog");
        let cli = custom_catalog_cli(&dir).with_known(stored(
            "gwnexus/nexus-runtime-plugins",
            Some("./approved/marketplace.json"),
            &dir,
        ));
        let (report, _) = sync(&cli, &ws(), Some(&custom_catalog_spec()), &BTreeMap::new());
        assert_eq!(
            report.plugins[0].state,
            PluginState::Updated {
                from: "1.1.1".into(),
                to: "1.1.3".into()
            }
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_catalog_version_ignores_files_resolving_outside_the_checkout() {
        let dir = checkout("symlinked-catalog", "1.1.1");
        let outside =
            std::env::temp_dir().join(format!("nexus-plugin-outside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(outside.join(".claude-plugin")).unwrap();
        std::fs::write(
            outside.join("marketplace.json"),
            r#"{"plugins":[{"name":"nexus-core","version":"6.6.6","source":"./plugins/nexus-core"}]}"#,
        )
        .unwrap();
        std::fs::write(
            outside.join(".claude-plugin/plugin.json"),
            r#"{"name":"nexus-core","version":"7.7.7"}"#,
        )
        .unwrap();
        // A catalog directory that points outside.
        std::os::unix::fs::symlink(&outside, dir.join("approved")).unwrap();
        assert_eq!(
            catalog_version(&dir, Some("approved/marketplace.json"), "nexus-core"),
            None
        );
        // A plugin directory that points outside: the manifest is not read,
        // the catalog entry decides.
        std::fs::remove_dir_all(dir.join("plugins/nexus-core")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("plugins/nexus-core")).unwrap();
        std::fs::write(
            dir.join(".claude-plugin/marketplace.json"),
            r#"{"plugins":[{"name":"nexus-core","version":"1.1.2","source":"./plugins/nexus-core"}]}"#,
        )
        .unwrap();
        assert_eq!(
            catalog_version(&dir, None, "nexus-core").as_deref(),
            Some("1.1.2")
        );
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(outside);
    }

    #[test]
    fn test_sync_rejects_a_remote_marketplace_with_another_or_unknown_catalog() {
        let dir = custom_catalog_checkout("other-catalog");
        let repo = "gwnexus/nexus-runtime-plugins";
        let cases = [
            // Another catalog in the same repository.
            Some(stored(repo, Some("other/marketplace.json"), &dir)),
            // The default catalog.
            Some(stored(repo, None, &dir)),
            // A record of another repository.
            Some(stored(
                "someone/else",
                Some("approved/marketplace.json"),
                &dir,
            )),
            // A record of another checkout.
            Some(stored(
                repo,
                Some("approved/marketplace.json"),
                &ws().join("elsewhere"),
            )),
            // A path leaving the checkout.
            Some(stored(repo, Some("../approved/marketplace.json"), &dir)),
            // A record of another ref.
            Some({
                let mut record = stored(repo, Some("approved/marketplace.json"), &dir);
                record["gatewarden-nexus"]["source"]["ref"] = serde_json::json!("nexus-core--v9");
                record
            }),
            // A path that differs only by whitespace names another file.
            Some(stored(repo, Some("approved/marketplace.json "), &dir)),
            // A record without a checkout while the listing names one.
            Some({
                let mut record = stored(repo, Some("approved/marketplace.json"), &dir);
                record["gatewarden-nexus"]
                    .as_object_mut()
                    .unwrap()
                    .remove("installLocation");
                record
            }),
            // No stored registrations at all.
            None,
        ];
        for known in cases {
            let mut cli = custom_catalog_cli(&dir);
            cli.known = known.clone();
            let (report, _) = sync(&cli, &ws(), Some(&custom_catalog_spec()), &BTreeMap::new());
            assert!(
                matches!(report.plugins[0].state, PluginState::Deferred(_)),
                "{known:?}: {:?}",
                report.plugins[0].state
            );
            assert!(!cli.calls().iter().any(|c| c.starts_with("plugin update")));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_sync_defers_when_the_checkout_moves_during_approval() {
        let dir = checkout("moving", "1.1.2");
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok(&installed_here("1.1.1"))),
            (
                "plugin marketplace list --json",
                ok(&registered("nexus-core--v1.1.1", &dir)),
            ),
        ]);
        let s = spec(
            serde_json::json!({"nexus-core@gatewarden-nexus": true}),
            Some(gatewarden()),
        );
        let manifest = dir.join("plugins/nexus-core/.claude-plugin/plugin.json");
        let (report, _) = sync_with(&cli, &ws(), Some(&s), &BTreeMap::new(), &mut |_, _, _| {
            std::fs::write(&manifest, r#"{"name":"nexus-core","version":"1.1.3"}"#).unwrap();
            true
        });
        assert!(matches!(report.plugins[0].state, PluginState::Deferred(_)));
        assert!(!cli.calls().iter().any(|c| c.starts_with("plugin update")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_sync_fails_closed_for_an_uncomparable_source() {
        let dir = checkout("uncomparable", "1.1.2");
        let s = spec(
            serde_json::json!({"nexus-core@gatewarden-nexus": true}),
            Some(serde_json::json!({"gatewarden-nexus": {"source": {"source": "github"}}})),
        );
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok(&installed_here("1.1.1"))),
            (
                "plugin marketplace list --json",
                ok(&registered("nexus-core--v1.1.1", &dir)),
            ),
        ]);
        let (report, _) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert!(matches!(report.plugins[0].state, PluginState::Deferred(_)));
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok("[]")),
            (
                "plugin marketplace list --json",
                ok(&registered("nexus-core--v1.1.1", &dir)),
            ),
        ]);
        let (report, _) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert!(matches!(report.plugins[0].state, PluginState::Failed(_)));
        assert!(cli
            .calls()
            .iter()
            .all(|c| !c.starts_with("plugin install") && !c.contains("marketplace update")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_location_key_normalizes() {
        let key = |v: serde_json::Value| location_key(&v);
        assert_eq!(
            key(serde_json::json!({"source": "github", "repo": "GWNexus/Repo"})),
            key(serde_json::json!({"source": "github", "repo": "gwnexus/repo"}))
        );
        assert_eq!(
            key(serde_json::json!({"source": "git", "url": "https://h.example/r.git/"})),
            Some("git:https://h.example/r".into())
        );
        assert_ne!(
            key(serde_json::json!({"source": "github", "repo": "a/b"})),
            key(serde_json::json!({"source": "git", "url": "a/b"}))
        );
        // A custom catalog path is part of the source.
        assert_ne!(
            key(
                serde_json::json!({"source": "github", "repo": "o/r", "path": "approved/marketplace.json"})
            ),
            key(serde_json::json!({"source": "github", "repo": "o/r"}))
        );
        assert_ne!(
            key(serde_json::json!({"source": "directory", "path": "/srv/market"})),
            key(serde_json::json!({"source": "directory", "path": "/srv/market "}))
        );
        assert_ne!(
            key(serde_json::json!({"source": "url", "url": "https://c.example/marketplace.json"})),
            key(
                serde_json::json!({"source": "url", "url": "https://c.example/marketplace.json.git"})
            )
        );
        assert_ne!(
            key(serde_json::json!({"source": "directory", "path": "/srv/market"})),
            key(serde_json::json!({"source": "directory", "path": "/srv/market.git"}))
        );
    }

    #[test]
    fn test_sync_leaves_a_current_install_alone() {
        let dir = checkout("same", "1.1.1");
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok(&installed_here("1.1.1"))),
            (
                "plugin marketplace list --json",
                ok(&registered("nexus-core--v1.1.1", &dir)),
            ),
        ]);
        let s = spec(
            serde_json::json!({"nexus-core@gatewarden-nexus": true}),
            Some(gatewarden()),
        );
        let (report, _) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert_eq!(report.plugins[0].state, PluginState::Present);
        assert!(!cli.calls().iter().any(|c| c.starts_with("plugin update")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_sync_waits_for_the_marketplace_ref() {
        let dir = checkout("pending", "1.0.0");
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok(&installed_here("1.0.0"))),
            (
                "plugin marketplace list --json",
                ok(&registered("nexus-core--v1.0.0", &dir)),
            ),
        ]);
        let s = spec(
            serde_json::json!({"nexus-core@gatewarden-nexus": true}),
            Some(gatewarden()),
        );
        let (report, _) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert_eq!(
            report.plugins[0].state,
            PluginState::Pending {
                registered: "nexus-core--v1.0.0".into(),
                declared: "nexus-core--v1.1.1".into()
            }
        );
        // The shared registration is never re-pointed by the sync.
        assert!(cli
            .calls()
            .iter()
            .all(|c| !c.starts_with("plugin update") && !c.contains("marketplace add")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_sync_never_updates_user_or_other_project_installs() {
        let cli = FakeClaude::new(vec![(
            "plugin list --json",
            ok(r#"[{"id":"nexus-core@gatewarden-nexus","version":"0.1.0","scope":"user"}]"#),
        )]);
        let s = spec(
            serde_json::json!({"nexus-core@gatewarden-nexus": true}),
            Some(gatewarden()),
        );
        let (report, _) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert_eq!(report.plugins[0].state, PluginState::Present);
        assert_eq!(cli.calls(), vec!["plugin list --json"]);
    }

    #[test]
    fn test_option_like_ids_and_sources_never_reach_claude() {
        assert!(valid_plugin_id("nexus-core@gatewarden-nexus"));
        assert!(!valid_plugin_id("-y@m"));
        assert!(!valid_plugin_id("a@--accept-command"));
        assert!(!valid_plugin_id("a b@m"));
        assert!(!valid_plugin_id("plain"));
        let flag = serde_json::json!({"source": {"source": "directory", "path": "--yes"}});
        assert_eq!(marketplace_source_arg(&flag), None);
        let cli = FakeClaude::new(vec![("plugin list --json", ok("[]"))]);
        let s = spec(serde_json::json!({"--yes@m": true}), None);
        let (report, _) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert!(matches!(report.plugins[0].state, PluginState::Failed(_)));
        assert_eq!(cli.calls(), vec!["plugin list --json"]);
    }

    #[test]
    fn test_is_newer_and_catalog_version() {
        assert_eq!(is_newer("1.5.0", "1.4.1"), Some(true));
        assert_eq!(is_newer("1.4.1", "1.4.1"), Some(false));
        assert_eq!(is_newer("1.10.0", "1.9.9"), Some(true));
        assert_eq!(is_newer("1.5.0-beta", "1.4.1"), None);
        let dir = checkout("catalog", "2.0.0");
        assert_eq!(
            catalog_version(&dir, None, "nexus-core").as_deref(),
            Some("2.0.0")
        );
        assert_eq!(catalog_version(&dir, None, "absent"), None);
        std::fs::write(
            dir.join(".claude-plugin/marketplace.json"),
            r#"{"plugins":[{"name":"nexus-core","source":"../outside"}]}"#,
        )
        .unwrap();
        assert_eq!(catalog_version(&dir, None, "nexus-core"), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_sync_failure_is_reported_not_fatal() {
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok("[]")),
            ("plugin marketplace list --json", ok(r#"[{"name":"m"}]"#)),
            ("plugin marketplace update m", ok("")),
            (
                "plugin install bad@m",
                fail(
                    r#"{"command":"install","outcome":"failed","message":"Plugin \"bad\" not found in marketplace \"m\".","failureCode":"not_found"}"#,
                ),
            ),
            (
                "plugin install cmd@m",
                fail(
                    r#"{"command":"install","outcome":"failed","message":"needs confirmation","shownCommand":{"sha256":"abc"}}"#,
                ),
            ),
            (
                "plugin install good@m",
                ok(
                    r#"{"outcome":"ok","message":"Plugin \"good@m\" is already installed (scope: project)"}"#,
                ),
            ),
        ]);
        let s = spec(
            serde_json::json!({"bad@m": true, "cmd@m": true, "good@m": true}),
            None,
        );
        let (report, provenance) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert_eq!(
            report.plugins[0].state,
            PluginState::Failed("Plugin \"bad\" not found in marketplace \"m\".".into())
        );
        assert!(
            matches!(&report.plugins[1].state, PluginState::Failed(r) if r.contains("needs confirmation") || r.contains("interactively"))
        );
        assert_eq!(report.plugins[2].state, PluginState::Present);
        assert!(provenance.is_empty());
    }

    #[test]
    fn test_sync_failed_marketplace_skips_its_plugins() {
        let cli = FakeClaude::new(vec![
            ("plugin list --json", ok("[]")),
            ("plugin marketplace list --json", ok("[]")),
            (
                "plugin marketplace add",
                fail(r#"{"outcome":"failed","message":"Permission denied (publickey)"}"#),
            ),
        ]);
        let s = spec(
            serde_json::json!({"nexus-core@gatewarden-nexus": true}),
            Some(gatewarden()),
        );
        let (report, _) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert!(
            matches!(&report.marketplaces[0].state, MarketplaceState::Failed(r) if r.contains("publickey"))
        );
        assert!(
            matches!(&report.plugins[0].state, PluginState::Failed(r) if r.starts_with("marketplace unavailable"))
        );
        assert!(cli.calls().iter().all(|c| !c.starts_with("plugin install")));
    }

    #[test]
    fn test_sync_without_claude_reports_every_plugin() {
        let cli = FakeClaude::new(vec![(
            "plugin list --json",
            Err("could not start claude".into()),
        )]);
        let s = spec(serde_json::json!({"a@m": true}), None);
        let (report, _) = sync(&cli, &ws(), Some(&s), &BTreeMap::new());
        assert!(
            matches!(&report.plugins[0].state, PluginState::Failed(r) if r.contains("unavailable"))
        );
    }

    #[test]
    fn test_sync_releases_dropped_nexus_plugins_only() {
        let cli = FakeClaude::new(vec![(
            "plugin list --json",
            ok(r#"[{"id":"kept@m","scope":"user"}]"#),
        )]);
        let entry = CcxLockPluginEntry {
            scope: "project".into(),
            installed_at: "2026-10-05T00:00:00Z".into(),
        };
        let previous = BTreeMap::from([
            ("kept@m".to_string(), entry.clone()),
            ("dropped@m".to_string(), entry.clone()),
        ]);
        let s = spec(serde_json::json!({"kept@m": true}), None);
        let (report, provenance) = sync(&cli, &ws(), Some(&s), &previous);
        assert_eq!(report.released, vec!["dropped@m"]);
        assert_eq!(
            provenance.keys().cloned().collect::<Vec<_>>(),
            vec!["kept@m"]
        );
        // Nothing is uninstalled or disabled through the CLI.
        assert!(cli
            .calls()
            .iter()
            .all(|c| !c.contains("uninstall") && !c.contains("disable")));
    }

    #[test]
    fn test_sync_no_managed_plugins_makes_no_calls() {
        let cli = FakeClaude::new(vec![]);
        let (report, _) = sync(&cli, &ws(), None, &BTreeMap::new());
        assert_eq!(report, SyncReport::default());
        assert!(cli.calls().is_empty());
    }

    #[test]
    fn test_failure_reason_falls_back_to_stderr_and_truncates() {
        let out = CliOutput {
            success: false,
            stdout: String::new(),
            stderr: format!("✘ {}\nmore", "x".repeat(300)),
        };
        let reason = failure_reason(&out);
        assert!(reason.starts_with("xxx"));
        assert!(reason.ends_with('…'));
    }
}
