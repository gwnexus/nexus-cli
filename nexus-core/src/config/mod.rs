//! Nexus Core configuration module.
//!
//! Manages the CLI configuration file at `~/.config/nexus/config.toml`
//! and the project-local configuration at `.nexus/config.toml`.
//! Provides defaults and cascading resolution for CLI flags.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use crate::Error;

pub mod trust;

/// Default Nexus API base URL.
pub const DEFAULT_API_URL: &str = "https://nexus.gatewarden.eu";

/// Tool binary `nexus run` launches when neither `--tool`, an explicit
/// `run.default_tool`, nor the project's `agent_owner` selects something else.
pub const DEFAULT_RUN_TOOL: &str = "opencode";

/// Output format preference, stored in config and resolved from CLI flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputPreference {
    #[default]
    Table,
    Json,
    Plain,
}

impl fmt::Display for OutputPreference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Table => write!(f, "table"),
            Self::Json => write!(f, "json"),
            Self::Plain => write!(f, "plain"),
        }
    }
}

impl FromStr for OutputPreference {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "table" => Ok(Self::Table),
            "json" => Ok(Self::Json),
            "plain" => Ok(Self::Plain),
            other => Err(Error::Config(format!(
                "unknown output format '{}', expected: table, json, plain",
                other
            ))),
        }
    }
}

/// MCP server source preference.
///
/// Controls whether `nexus init` generates MCP configs pointing to the
/// published npm package (`npx @gwdn/nexus-mcp`) or a local checkout
/// (`node tools/nexus-mcp/dist/server.js`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum McpSource {
    /// Use the published npm package via npx (default).
    #[default]
    Npm,
    /// Use a local checkout of the MCP server.
    Local,
}

impl fmt::Display for McpSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Npm => write!(f, "npm"),
            Self::Local => write!(f, "local"),
        }
    }
}

impl FromStr for McpSource {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "npm" => Ok(Self::Npm),
            "local" => Ok(Self::Local),
            other => Err(Error::Config(format!(
                "unknown mcp_source '{}', expected: npm, local",
                other
            ))),
        }
    }
}

/// CLI configuration loaded from `~/.config/nexus/config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Nexus API base URL.
    #[serde(default = "default_api_url")]
    pub api_url: String,

    /// Default output format.
    #[serde(default)]
    pub default_output: OutputPreference,

    /// Disable colored output.
    #[serde(default)]
    pub no_color: bool,

    /// MCP server source: npm (default) or local.
    #[serde(default)]
    pub mcp_source: McpSource,

    /// Check for CLI updates on startup (default: true).
    /// Uses a local cache to avoid network calls on every invocation.
    #[serde(default = "default_check_updates")]
    pub check_updates: bool,

    /// Report code signals (marker files, extension counts) to the hub on
    /// `nexus link` and `nexus run` (default: true). `NEXUS_NO_CODE_SIGNALS=1`
    /// turns it off as well; `nexus code-report` always sends.
    #[serde(default = "default_code_signals")]
    pub code_signals: bool,

    /// Configuration for `nexus run`.
    #[serde(default)]
    pub run: RunConfig,
}

fn default_api_url() -> String {
    DEFAULT_API_URL.to_string()
}

fn default_check_updates() -> bool {
    true
}

fn default_code_signals() -> bool {
    true
}

fn default_launch_countdown_secs() -> u64 {
    5
}

/// Configuration for `nexus run` stored in `[run]` section of `~/.config/nexus/config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunConfig {
    /// Default tool binary to launch.
    ///
    /// `None` means "not configured": `nexus run` then derives the binary from
    /// the linked project's `agent_owner` (`claude` for `claude-cli`,
    /// [`DEFAULT_RUN_TOOL`] otherwise). An explicit value always wins over the
    /// derivation; `--tool` always wins over both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_tool: Option<String>,

    /// Seconds to count down after pre-launch checks before starting the tool (default: 5).
    /// Set to 0 to skip the countdown and launch immediately.
    #[serde(default = "default_launch_countdown_secs")]
    pub launch_countdown_secs: u64,
}

impl Default for RunConfig {
    fn default() -> Self {
        Self {
            default_tool: None,
            launch_countdown_secs: default_launch_countdown_secs(),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            api_url: DEFAULT_API_URL.to_string(),
            default_output: OutputPreference::default(),
            no_color: false,
            mcp_source: McpSource::default(),
            check_updates: true,
            code_signals: true,
            run: RunConfig::default(),
        }
    }
}

/// Which configuration layer supplied a resolved value.
///
/// Mirrors git's `--local` / `--global` provenance so `nexus config show`
/// can indicate at a glance which layer is in effect for each key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigSource {
    /// Supplied by the project-local `.nexus/config.toml` `[config]` section.
    Local,
    /// Supplied by the global `~/.config/nexus/config.toml`.
    Global,
    /// Neither layer set this key; compiled-in default is in effect.
    Default,
}

impl fmt::Display for ConfigSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local => write!(f, "local"),
            Self::Global => write!(f, "global"),
            Self::Default => write!(f, "default"),
        }
    }
}

/// The effective configuration merged from the project-local and global
/// layers, plus per-key provenance for display purposes.
#[derive(Debug, Clone)]
pub struct EffectiveConfig {
    /// The merged configuration (local overrides applied on top of global).
    pub config: Config,
    /// Which layer supplied `api_url`.
    pub api_url_source: ConfigSource,
    /// Which layer supplied `default_output`.
    pub default_output_source: ConfigSource,
    /// Which layer supplied `no_color`.
    pub no_color_source: ConfigSource,
    /// Path to the project-local config file, if it exists.
    pub local_path: Option<PathBuf>,
    /// Path to the global config file (may not exist yet).
    pub global_path: PathBuf,
    /// Keys the global file sets explicitly (dotted, e.g. `run.default_tool`).
    pub global_keys: std::collections::BTreeSet<String>,
}

impl Config {
    /// Returns the configuration directory path: `~/.config/nexus/`.
    pub fn dir() -> Result<PathBuf, Error> {
        let home = dirs::home_dir()
            .ok_or_else(|| Error::Config("unable to determine home directory".to_string()))?;
        Ok(home.join(".config").join("nexus"))
    }

    /// Returns the configuration file path: `~/.config/nexus/config.toml`.
    pub fn path() -> Result<PathBuf, Error> {
        Ok(Self::dir()?.join("config.toml"))
    }

    /// Load configuration from disk.
    /// Returns `Default` if the file does not exist.
    pub fn load() -> Result<Self, Error> {
        let path = Self::path()?;
        // Defaults only for a file that is confirmed absent: one that
        // cannot be checked is an error (defaults turn reports on).
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        let content = std::fs::read_to_string(&path)?;
        let config: Config = toml::from_str(&content)?;
        Ok(config)
    }

    /// Save the current configuration to disk.
    /// Creates the parent directory if it does not exist.
    pub fn save(&self) -> Result<(), Error> {
        let path = Self::path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
            }
        }
        let content = toml::to_string_pretty(self)?;
        // Atomic and owner-only: a failed save keeps the previous file.
        crate::fsutil::write_private_atomic(&path, content.as_bytes())?;
        Ok(())
    }

    /// Update a single configuration key by name.
    /// Returns an error if the key is not recognized.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), Error> {
        match key {
            "api_url" => {
                self.api_url = value.to_string();
                Ok(())
            }
            "default_output" => {
                self.default_output = value.parse()?;
                Ok(())
            }
            "no_color" => {
                self.no_color = value
                    .parse::<bool>()
                    .map_err(|_| Error::Config(format!("invalid bool value: '{}'", value)))?;
                Ok(())
            }
            "mcp_source" => {
                self.mcp_source = value.parse()?;
                Ok(())
            }
            "check_updates" => {
                self.check_updates = value
                    .parse::<bool>()
                    .map_err(|_| Error::Config(format!("invalid bool value: '{}'", value)))?;
                Ok(())
            }
            "code_signals" => {
                self.code_signals = value
                    .parse::<bool>()
                    .map_err(|_| Error::Config(format!("invalid bool value: '{}'", value)))?;
                Ok(())
            }
            "run.default_tool" => {
                self.run.default_tool = Some(value.to_string());
                Ok(())
            }
            "run.launch_countdown_secs" => {
                self.run.launch_countdown_secs = value
                    .parse::<u64>()
                    .map_err(|_| Error::Config(format!("invalid u64 value: '{}'", value)))?;
                Ok(())
            }
            other => Err(Error::Config(format!(
                "unknown config key '{}', valid keys: api_url, default_output, no_color, mcp_source, check_updates, code_signals, run.default_tool, run.launch_countdown_secs",
                other
            ))),
        }
    }

    /// Load the effective configuration for a working directory.
    ///
    /// Precedence (highest first, mirrors git's local -> global -> system model):
    /// 1. Project-local `.nexus/config.toml` `[config]` section
    /// 2. Global `~/.config/nexus/config.toml`
    /// 3. Compiled-in defaults
    ///
    /// `workspace` defaults to the current working directory when `None`.
    pub fn load_effective(workspace: Option<&std::path::Path>) -> Result<Config, Error> {
        Ok(Self::load_effective_with_provenance(workspace)?.config)
    }

    /// Same as [`load_effective`](Self::load_effective), but also reports which
    /// layer supplied each overridable key. Used by `nexus config show`.
    pub fn load_effective_with_provenance(
        workspace: Option<&std::path::Path>,
    ) -> Result<EffectiveConfig, Error> {
        let global_path = Self::path()?;
        // One read for the values and their provenance: a key the global
        // file leaves out comes from the compiled defaults, even when the
        // file exists.
        let (mut config, global_keys) = match std::fs::read_to_string(&global_path) {
            Ok(text) => {
                let config: Config = toml::from_str(&text)?;
                let mut keys = std::collections::BTreeSet::new();
                collect_keys("", &toml::from_str::<toml::Table>(&text)?, &mut keys);
                (config, keys)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (Self::default(), Default::default())
            }
            Err(e) => return Err(e.into()),
        };
        let source = |key: &str| {
            if global_keys.contains(key) {
                ConfigSource::Global
            } else {
                ConfigSource::Default
            }
        };
        let mut api_url_source = source("api_url");
        let mut default_output_source = source("default_output");
        let mut no_color_source = source("no_color");

        let local_overrides = load_project_config(workspace)?.and_then(|pc| pc.config);
        let local_path = project_config_path(workspace).ok().filter(|p| p.exists());

        if let Some(overrides) = local_overrides {
            if let Some(url) = overrides.api_url {
                config.api_url = url;
                api_url_source = ConfigSource::Local;
            }
            if let Some(fmt) = overrides.default_output {
                config.default_output = fmt;
                default_output_source = ConfigSource::Local;
            }
            if let Some(nc) = overrides.no_color {
                config.no_color = nc;
                no_color_source = ConfigSource::Local;
            }
        }

        Ok(EffectiveConfig {
            config,
            api_url_source,
            default_output_source,
            no_color_source,
            local_path,
            global_path,
            global_keys,
        })
    }
}

impl EffectiveConfig {
    /// Where a key without a local override comes from: the global file
    /// when it sets the key, otherwise the compiled default.
    pub fn global_source(&self, key: &str) -> ConfigSource {
        if self.global_keys.contains(key) {
            ConfigSource::Global
        } else {
            ConfigSource::Default
        }
    }
}

/// Every key path of `table`, dotted (`run.default_tool`).
fn collect_keys(prefix: &str, table: &toml::Table, out: &mut std::collections::BTreeSet<String>) {
    for (key, value) in table {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        if let toml::Value::Table(sub) = value {
            collect_keys(&path, sub, out);
        }
        out.insert(path);
    }
}

// ---------------------------------------------------------------------------
// Project-local configuration (.nexus/config.toml)
// ---------------------------------------------------------------------------

/// Project information stored in `.nexus/config.toml` under the `[project]` section.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectInfo {
    /// Nexus project UUID.
    pub id: String,

    /// Human-readable project name.
    #[serde(default)]
    pub name: String,

    /// URL-safe project slug.
    #[serde(default)]
    pub slug: String,

    /// Tool flavor owned by this project: `"opencode"` or `"claude-cli"`
    /// (a legacy `"both"` is treated as OpenCode). Mirrors the backend's `agent_owner` and is refreshed by
    /// `nexus link`, `nexus init`, and `nexus pull`.
    ///
    /// Cached locally so launch-time commands (`nexus run`, `nexus preflight`)
    /// can pick the right artifacts and binary without a network round-trip.
    /// `None` means "not known yet" (workspace linked before this field
    /// existed, or the backend did not supply it) and callers must fall back
    /// to OpenCode behaviour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_owner: Option<String>,

    /// Cached `af_export.env_secrets`, refreshed by `nexus pull` and
    /// `nexus run`, so a start without the backend uses the last answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_secrets: Option<String>,

    /// Cached `af_export.run_target` (what `nexus run` starts), refreshed by
    /// `nexus pull`, so `nexus run --no-db` resolves the same start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_target: Option<crate::api::RunTarget>,

    /// Cached `af_export.start_gate`, refreshed by `nexus pull` and
    /// `nexus run`, so a start without the backend honors the last answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_gate: Option<crate::api::StartGate>,
}

/// Extra MCP server definition for `[mcp_extra.<name>]` in config.toml.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtraMcpServer {
    /// Command array, e.g. ["npx", "-y", "task-master-ai@latest"]
    pub command: Vec<String>,

    /// Optional environment variables for this MCP server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<std::collections::HashMap<String, String>>,
}

/// Plugin definition for `[plugins.<name>]` in config.toml.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginDef {
    /// Source type: "github-raw", "local"
    #[serde(default = "default_plugin_source")]
    pub source: String,

    /// URL to download the plugin from (for github-raw source).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,

    /// Local path to copy from (for local source).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,

    /// Target filename inside .opencode/plugins/ (derived from URL if not set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
}

fn default_plugin_source() -> String {
    "github-raw".to_string()
}

/// Project-local overrides for a subset of global config keys, stored under
/// the `[config]` section of `.nexus/config.toml`.
///
/// Written by `nexus config set --local KEY=VALUE`. Any key left unset here
/// falls back to the global config, then to compiled-in defaults.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LocalConfigOverrides {
    /// Project-scoped override for the Nexus API base URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_url: Option<String>,

    /// Project-scoped override for the default output format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_output: Option<OutputPreference>,

    /// Project-scoped override for disabling colored output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_color: Option<bool>,
}

impl LocalConfigOverrides {
    /// Update a single local override key by name.
    /// Returns an error if the key is not supported for `--local` scope.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), Error> {
        match key {
            "api_url" => {
                self.api_url = Some(value.to_string());
                Ok(())
            }
            "default_output" => {
                self.default_output = Some(value.parse()?);
                Ok(())
            }
            "no_color" => {
                self.no_color = Some(
                    value
                        .parse::<bool>()
                        .map_err(|_| Error::Config(format!("invalid bool value: '{}'", value)))?,
                );
                Ok(())
            }
            other => Err(Error::Config(format!(
                "unknown local config key '{}', valid keys for --local: api_url, default_output, no_color",
                other
            ))),
        }
    }
}

/// The full `.nexus/config.toml` file structure.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectInfo>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<toml::Value>,

    /// Extra MCP servers to merge into opencode.json on init.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_extra: Option<std::collections::HashMap<String, ExtraMcpServer>>,

    /// Plugins to install into .opencode/plugins/ on init.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<std::collections::HashMap<String, PluginDef>>,

    /// Project-local overrides for a subset of global config keys
    /// (`api_url`, `default_output`, `no_color`). Written by
    /// `nexus config set --local`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<LocalConfigOverrides>,

    /// Personal `nexus run` preferences (`[run] workspace = "none"|"zellij"`).
    /// Never written by `nexus pull`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<ProjectRunConfig>,

    /// The operator's additions to the env allow-list of `nexus run`
    /// (`[env] allow = ["NAME", "PREFIX_*"]`). Never written by `nexus pull`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<ProjectEnvConfig>,
}

/// `[env]` section of the project-local `.nexus/config.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectEnvConfig {
    /// Env-file variables `nexus run` may export besides the default ones:
    /// exact names or `PREFIX_*`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
}

/// The local `[env] allow` entries; empty when unset.
pub fn load_env_allow(from: Option<&std::path::Path>) -> Vec<String> {
    load_project_config(from)
        .ok()
        .flatten()
        .and_then(|pc| pc.env)
        .map(|e| e.allow)
        .unwrap_or_default()
}

/// `[run]` section of the project-local `.nexus/config.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectRunConfig {
    /// Local default terminal workspace for `nexus run`, overriding the
    /// project's `run_target.workspace` (the team default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
}

/// The local `[run] workspace` preference, if set.
pub fn load_run_workspace(from: Option<&std::path::Path>) -> Option<String> {
    load_project_config(from)
        .ok()
        .flatten()
        .and_then(|pc| pc.run)
        .and_then(|r| r.workspace)
        .filter(|w| !w.is_empty())
}

/// Returns the path to the project-local `.nexus/config.toml`,
/// searching from the given directory (or cwd).
pub fn project_config_path(from: Option<&std::path::Path>) -> Result<PathBuf, Error> {
    let base = match from {
        Some(p) => p.to_path_buf(),
        None => std::env::current_dir()?,
    };
    Ok(base.join(".nexus").join("config.toml"))
}

/// Whether `id` is safe as a single file or directory name: letters,
/// digits, `-` and `_` only (project UUIDs and slugs). Server- or
/// repository-supplied ids pass this before they are joined into a path.
pub fn is_path_component_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// [`project_config_path`], refused when `.nexus` or `config.toml` is a
/// symlink that resolves outside the workspace or into `.git`: reads and
/// the cache writes would otherwise follow it to a file the repository
/// picked.
pub fn confined_project_config_path(from: Option<&std::path::Path>) -> Result<PathBuf, Error> {
    let path = project_config_path(from)?;
    let Some(base) = path.parent().and_then(|p| p.parent()) else {
        return Ok(path);
    };
    let Ok(base_real) = std::fs::canonicalize(base) else {
        return Ok(path);
    };
    // The git directory as it resolves: a symlink, or a `.git` file
    // pointing elsewhere (`gitdir: <path>`).
    let git_entry = base.join(".git");
    let git_real = if std::fs::metadata(&git_entry).is_ok_and(|m| m.is_file()) {
        std::fs::read_to_string(&git_entry)
            .ok()
            .and_then(|c| {
                // As git reads it: terminal CR/LF bytes removed, then the
                // `gitdir: ` prefix; spaces in the path are kept.
                c.trim_end_matches(['\r', '\n'])
                    .strip_prefix("gitdir: ")
                    .map(|p| base.join(p))
            })
            .and_then(|p| std::fs::canonicalize(p).ok())
    } else {
        std::fs::canonicalize(&git_entry).ok()
    };
    let escapes = |p: &std::path::Path| -> bool {
        if std::fs::symlink_metadata(p).is_err() {
            return false;
        }
        match std::fs::canonicalize(p) {
            Ok(real) => match real.strip_prefix(&base_real) {
                Ok(rel) => {
                    rel.components().any(|c| c.as_os_str() == ".git")
                        || git_real.as_deref().is_some_and(|g| real.starts_with(g))
                }
                Err(_) => true,
            },
            // A dangling symlink: nothing to read, and a write would
            // create its target wherever it points.
            Err(_) => true,
        }
    };
    // The directory and the file each: a `.nexus` outside the workspace
    // with a `config.toml` pointing back inside is refused too.
    let nexus_dir = path.parent().unwrap_or(base);
    if escapes(nexus_dir) || escapes(&path) {
        return Err(Error::Config(format!(
            "{} resolves outside the workspace or into .git; refusing to use it \
             (replace the symlink with a regular file)",
            path.display()
        )));
    }
    Ok(path)
}

/// Load the project-local config from `.nexus/config.toml`.
/// Returns `None` if the file does not exist.
pub fn load_project_config(from: Option<&std::path::Path>) -> Result<Option<ProjectConfig>, Error> {
    let path = confined_project_config_path(from)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    let content = std::fs::read_to_string(&path)?;
    let config: ProjectConfig = toml::from_str(&content)?;
    Ok(Some(config))
}

/// Save the project-local config to `.nexus/config.toml`.
/// Creates `.nexus/` if it doesn't exist.
pub fn save_project_config(
    from: Option<&std::path::Path>,
    config: &ProjectConfig,
) -> Result<(), Error> {
    let path = confined_project_config_path(from)?;
    write_project_config(&path, config)
}

/// Write `config` to `path`, keeping what the file holds beyond the typed
/// fields (unknown tables and keys, also inside known tables), atomically:
/// a failed write leaves the previous file intact.
fn write_project_config(path: &std::path::Path, config: &ProjectConfig) -> Result<(), Error> {
    let mut doc = toml::Table::try_from(config)
        .map_err(|e| Error::Config(format!("cannot serialize project config: {e}")))?;
    match std::fs::read_to_string(path) {
        Ok(old_text) => {
            let old: toml::Table = toml::from_str(&old_text)?;
            let typed: ProjectConfig = toml::from_str(&old_text)?;
            let known = toml::Table::try_from(&typed)
                .map_err(|e| Error::Config(format!("cannot serialize project config: {e}")))?;
            keep_unknown_keys(&old, &known, &mut doc);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let content = toml::to_string_pretty(&doc)?;
    crate::fsutil::write_private_atomic(path, content.as_bytes())?;
    Ok(())
}

/// Copy into `new` every key of `old` that the typed config does not know
/// (absent from `known`, the typed round trip of `old`), recursing into
/// tables both sides keep.
fn keep_unknown_keys(old: &toml::Table, known: &toml::Table, new: &mut toml::Table) {
    for (key, value) in old {
        match known.get(key) {
            None => {
                new.entry(key.clone()).or_insert_with(|| value.clone());
            }
            Some(toml::Value::Table(known_sub)) => {
                if let (toml::Value::Table(old_sub), Some(toml::Value::Table(new_sub))) =
                    (value, new.get_mut(key))
                {
                    keep_unknown_keys(old_sub, known_sub, new_sub);
                }
            }
            Some(_) => {}
        }
    }
}

/// Remove the `[project]` section from `.nexus/config.toml`.
/// Preserves other sections (e.g. `[mcp]`).
pub fn remove_project_section(from: Option<&std::path::Path>) -> Result<bool, Error> {
    let path = confined_project_config_path(from)?;
    if !path.exists() {
        return Ok(false);
    }
    let content = std::fs::read_to_string(&path)?;
    let mut config: ProjectConfig = toml::from_str(&content)?;
    if config.project.is_none() {
        return Ok(false);
    }
    config.project = None;
    write_project_config(&path, &config)?;
    Ok(true)
}

/// Load the linked project info from `.nexus/config.toml`.
/// Returns `None` if not linked.
pub fn load_linked_project(from: Option<&std::path::Path>) -> Result<Option<ProjectInfo>, Error> {
    match load_project_config(from)? {
        Some(pc) => Ok(pc.project),
        None => Ok(None),
    }
}

/// Cache the project's `agent_owner` tool flavor in `.nexus/config.toml`.
///
/// Called by `nexus link`, `nexus init`, and `nexus pull`, every command that
/// already learns the flavor from the backend, so launch-time commands can
/// read it without a network round-trip. No-op when nothing is linked, when
/// the backend supplied no value, or when the cached value already matches.
/// Returns `true` when the file was rewritten.
pub fn update_agent_owner(
    from: Option<&std::path::Path>,
    agent_owner: Option<&str>,
) -> Result<bool, Error> {
    let Some(owner) = agent_owner.filter(|v| !v.is_empty()) else {
        return Ok(false);
    };
    let Some(mut pc) = load_project_config(from)? else {
        return Ok(false);
    };
    let Some(project) = pc.project.as_mut() else {
        return Ok(false);
    };
    if project.agent_owner.as_deref() == Some(owner) {
        return Ok(false);
    }
    project.agent_owner = Some(owner.to_string());
    save_project_config(from, &pc)?;
    Ok(true)
}

/// Cache the backend's `run_target` in `.nexus/config.toml` (`None` clears
/// it, e.g. after a backend without the field answered). No-op when nothing
/// is linked or the cached value already matches. Returns `true` when the
/// file was rewritten.
pub fn update_run_target(
    from: Option<&std::path::Path>,
    run_target: Option<&crate::api::RunTarget>,
) -> Result<bool, Error> {
    let Some(mut pc) = load_project_config(from)? else {
        return Ok(false);
    };
    let Some(project) = pc.project.as_mut() else {
        return Ok(false);
    };
    if project.run_target.as_ref() == run_target {
        return Ok(false);
    }
    project.run_target = run_target.cloned();
    save_project_config(from, &pc)?;
    Ok(true)
}

/// Cache the start gate the backend sent for `project_id` in
/// `.nexus/config.toml` (`None` clears it, e.g. after a backend without the
/// field answered). No-op when nothing is linked, another project is linked
/// (a pull with `--project-id`), or the cached value already matches.
/// Returns `true` when the file was rewritten.
pub fn update_start_gate(
    from: Option<&std::path::Path>,
    project_id: &str,
    start_gate: Option<&crate::api::StartGate>,
) -> Result<bool, Error> {
    let Some(mut pc) = load_project_config(from)? else {
        return Ok(false);
    };
    let Some(project) = pc.project.as_mut() else {
        return Ok(false);
    };
    if project.id != project_id || project.start_gate.as_ref() == start_gate {
        return Ok(false);
    }
    project.start_gate = start_gate.cloned();
    save_project_config(from, &pc)?;
    Ok(true)
}

/// Cache `env_secrets` like [`update_start_gate`] caches the gate.
pub fn update_env_secrets(
    from: Option<&std::path::Path>,
    project_id: &str,
    env_secrets: Option<&str>,
) -> Result<bool, Error> {
    let Some(mut pc) = load_project_config(from)? else {
        return Ok(false);
    };
    let Some(project) = pc.project.as_mut() else {
        return Ok(false);
    };
    if project.id != project_id || project.env_secrets.as_deref() == env_secrets {
        return Ok(false);
    }
    project.env_secrets = env_secrets.map(str::to_string);
    save_project_config(from, &pc)?;
    Ok(true)
}

/// Load the cached `start_gate` for the linked project, if known.
pub fn load_start_gate(from: Option<&std::path::Path>) -> Option<crate::api::StartGate> {
    load_linked_project(from)
        .ok()
        .flatten()
        .and_then(|p| p.start_gate)
}

/// Load the cached `run_target` for the linked project, if known.
pub fn load_run_target(from: Option<&std::path::Path>) -> Option<crate::api::RunTarget> {
    load_linked_project(from)
        .ok()
        .flatten()
        .and_then(|p| p.run_target)
}

/// Load the cached `agent_owner` tool flavor for the linked project, if known.
///
/// Reads `[project].agent_owner` from `.nexus/config.toml`. Returns `None`
/// when no project is linked, the workspace predates the field, or the
/// backend never supplied a value: in which case callers must fall back to
/// OpenCode behaviour.
pub fn load_agent_owner(from: Option<&std::path::Path>) -> Option<String> {
    load_linked_project(from)
        .ok()
        .flatten()
        .and_then(|p| p.agent_owner)
        .filter(|v| !v.is_empty())
}

/// Whether a project's `agent_owner` selects Claude Code. `agent_owner` is exactly `opencode`
/// (default) or `claude-cli`; absent, unknown, and the retired `both` value all count as OpenCode,
/// so exactly one runtime projection is ever rendered.
pub fn is_claude_owner(agent_owner: Option<&str>) -> bool {
    agent_owner == Some("claude-cli")
}

/// Map an `agent_owner` tool flavor to the binary `nexus run` should launch.
///
/// Unknown values (including the retired `both`) resolve to OpenCode, which
/// stays the platform default.
pub fn tool_for_agent_owner(agent_owner: Option<&str>) -> &'static str {
    match agent_owner {
        Some("claude-cli") => "claude",
        _ => DEFAULT_RUN_TOOL,
    }
}

/// 1. Explicit CLI flag (`--project-id`)
/// 2. `.nexus/config.toml` `[project].id`
///
/// Returns an error with a helpful message if neither is set.
pub fn resolve_project_id(
    cli_project_id: Option<&str>,
    workspace: Option<&std::path::Path>,
) -> Result<String, Error> {
    // 1. CLI flag takes priority
    if let Some(id) = cli_project_id {
        if !id.is_empty() {
            return Ok(id.to_string());
        }
    }

    // 2. Check .nexus/config.toml
    if let Some(project) = load_linked_project(workspace)? {
        if !project.id.is_empty() {
            return Ok(project.id);
        }
    }

    Err(Error::Config(
        "No project ID found. Either:\n  \
         - Pass --project-id <UUID>\n  \
         - Run 'nexus link' to link this directory to a project"
            .to_string(),
    ))
}

#[cfg(test)]
mod provenance_tests {
    use super::*;

    #[test]
    fn test_global_source_is_per_key() {
        let mut keys = std::collections::BTreeSet::new();
        let table: toml::Table =
            toml::from_str("no_color = true\napi_url = \"https://nexus.example\"\n[run]\ndefault_tool = \"claude\"\n")
                .unwrap();
        collect_keys("", &table, &mut keys);
        let effective = EffectiveConfig {
            config: Config::default(),
            api_url_source: ConfigSource::Global,
            default_output_source: ConfigSource::Default,
            no_color_source: ConfigSource::Global,
            local_path: None,
            global_path: PathBuf::from("/nonexistent/config.toml"),
            global_keys: keys,
        };
        // Stored explicitly, even when equal to the compiled default.
        assert_eq!(effective.global_source("api_url"), ConfigSource::Global);
        assert_eq!(
            effective.global_source("run.default_tool"),
            ConfigSource::Global
        );
        // Left out of the file: the compiled default.
        assert_eq!(
            effective.global_source("default_output"),
            ConfigSource::Default
        );
        assert_eq!(
            effective.global_source("run.launch_countdown_secs"),
            ConfigSource::Default
        );
        assert_eq!(effective.global_source("mcp_source"), ConfigSource::Default);
    }
}
