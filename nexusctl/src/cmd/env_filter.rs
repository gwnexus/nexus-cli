//! Which env-file variables reach the agent: an allow-list on top of the
//! refused names (`run::refused_env_var`).
//!
//! `nexus run` passes every agent, hook and MCP server what it exports, so a
//! secret left in `.env.nexus.local` would reach all of them. Only names the
//! CLI and the runtime plugins need are allowed by default; the operator adds
//! more per workspace:
//!
//! ```toml
//! [env]
//! allow = ["MY_TOKEN", "MYAPP_*"]
//! ```
//!
//! in an untracked `.nexus/config.toml`. A refused name stays refused even
//! when it is listed. The filter knows nothing about where a variable was
//! read, only whether the operator or the platform supplied it, so any other
//! source of env variables can use it as well.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use nexus_core::config::{self, trust};

use super::preflight::CheckResult;

/// Exact names allowed by default: what the CLI itself reads for the plugins.
const DEFAULT_ALLOW: &[&str] = &[
    "HELICONE_API_KEY",
    "HELICONE_SESSION_ID",
    "SENTRY_ACCESS_TOKEN",
];

/// Prefixes allowed by default. `ANTHROPIC_*` (and `*_BASE_URL`) from the
/// platform are refused before this list is asked.
const DEFAULT_ALLOW_PREFIXES: &[&str] = &["HEADROOM_", "NEXUS_", "ANTHROPIC_", "CLAUDE_CODE_"];

/// What happens to a variable that is not on the allow-list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Exported, with a warning that names it.
    Warn,
    /// Not exported, with the same warning.
    #[allow(dead_code)] // the mode of the release after the transition
    Enforce,
}

/// The mode of this version. The transition is one release in `Warn`.
pub(crate) const MODE: Mode = Mode::Warn;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Allowed,
    NotAllowed,
    /// Never exported, whatever the allow-list says.
    Refused(&'static str),
}

impl Verdict {
    pub fn exported(self, mode: Mode) -> bool {
        match self {
            Verdict::Allowed => true,
            Verdict::NotAllowed => mode == Mode::Warn,
            Verdict::Refused(_) => false,
        }
    }
}

/// The allow-list of one workspace.
#[derive(Debug, Default)]
pub(crate) struct EnvFilter {
    allow: Vec<String>,
    /// Entries that are neither a name nor `PREFIX_*`.
    invalid: usize,
    /// `[env] allow` is set in a config file git tracks, so it is ignored.
    tracked: bool,
}

/// `NAME` or `PREFIX_*`.
fn valid_entry(entry: &str) -> bool {
    let name = match entry.strip_suffix('*') {
        Some(prefix) if prefix.len() > 1 && prefix.ends_with('_') => prefix,
        Some(_) => return false,
        None => entry,
    };
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether `key` is allowed without an entry in the workspace config.
pub(crate) fn allowed_by_default(key: &str) -> bool {
    DEFAULT_ALLOW.contains(&key)
        || DEFAULT_ALLOW_PREFIXES.iter().any(|p| key.starts_with(p))
        || key.ends_with("_BASE_URL")
}

impl EnvFilter {
    pub fn new(entries: Vec<String>) -> Self {
        let total = entries.len();
        let allow: Vec<String> = entries.into_iter().filter(|e| valid_entry(e)).collect();
        Self {
            invalid: total - allow.len(),
            allow,
            tracked: false,
        }
    }

    /// The filter with the workspace's `[env] allow`. A config file tracked
    /// by git was written by the repository, not by the operator: it must
    /// not decide which of the operator's variables reach the agent.
    pub fn load(workspace: &Path) -> Self {
        let entries = config::load_env_allow(Some(workspace));
        if entries.is_empty() {
            return Self::default();
        }
        let tracked = config::project_config_path(Some(workspace))
            .map(|p| link_or_target_tracked(&p))
            .unwrap_or(true);
        if tracked {
            return Self {
                tracked,
                ..Self::default()
            };
        }
        Self::new(entries)
    }

    /// `from_user`: the value comes from the operator, not the platform.
    pub fn verdict(&self, key: &str, value: &str, from_user: bool) -> Verdict {
        if let Some(reason) = super::run::refused_env_var(key, value, from_user) {
            return Verdict::Refused(reason);
        }
        let listed = self.allow.iter().any(|e| match e.strip_suffix('*') {
            Some(prefix) => key.starts_with(prefix),
            None => e == key,
        });
        if listed || allowed_by_default(key) {
            Verdict::Allowed
        } else {
            Verdict::NotAllowed
        }
    }

    /// The report for the variables with [`Verdict::NotAllowed`].
    pub fn report<'a>(&self, keys: impl IntoIterator<Item = &'a str>) -> Report {
        let mut names = BTreeSet::new();
        let mut other = 0;
        for key in keys {
            if printable_name(key) {
                names.insert(key.to_string());
            } else {
                other += 1;
            }
        }
        Report {
            names: names.into_iter().collect(),
            other,
            invalid: self.invalid,
            tracked: self.tracked,
        }
    }

    /// The report for the env files of `workspace` and the platform's
    /// `platform` variables, as `nexus run` would see them in this shell.
    pub fn inspect(&self, workspace: &Path, platform: &HashMap<String, String>) -> Report {
        let mut vars: HashMap<String, (String, bool)> = HashMap::new();
        let mut add = |map: HashMap<String, String>, from_user: bool| {
            vars.extend(map.into_iter().map(|(k, v)| (k, (v, from_user))));
        };
        let root = super::run::resolve_agentic_root(workspace);
        add(read_untracked(&workspace.join(root).join("env")), false);
        add(platform.clone(), false);
        let encrypted = super::enc_env::exists(workspace);
        if !encrypted {
            add(read_untracked(&workspace.join(".env.nexus.local")), true);
        }
        let enc = super::enc_env::inspect(workspace).ok().flatten();
        let enc_names = enc.iter().flat_map(|e| &e.names);
        vars.retain(|k, _| !enc.as_ref().is_some_and(|e| e.names.contains(k)));
        let dropped = vars
            .iter()
            .filter(|(k, _)| std::env::var(k).is_err())
            .filter(|(k, (v, user))| self.verdict(k, v, *user) == Verdict::NotAllowed)
            .map(|(k, _)| k.as_str())
            .chain(
                enc_names
                    .filter(|k| std::env::var(k).is_err())
                    .filter(|k| super::enc_env::verdict(self, k, "") == Verdict::NotAllowed)
                    .map(String::as_str),
            );
        self.report(dropped)
    }
}

/// Whether git tracks `path` or the file it links to: an untracked link must
/// not bring in a file the repository ships. Unresolvable counts as tracked.
fn link_or_target_tracked(path: &Path) -> bool {
    trust::is_git_tracked(path)
        || std::fs::canonicalize(path).map_or(true, |real| trust::is_git_tracked(&real))
}

fn read_untracked(path: &Path) -> HashMap<String, String> {
    if !path.is_file() || trust::is_git_tracked(path) {
        return HashMap::new();
    }
    super::run::parse_env_file(path)
}

/// Whether a key may be shown. The env file is read line by line, so a
/// continuation line of a multi-line secret (base64 ending in `=`) can look
/// like a key; only the usual upper-case form is printed, the rest counted.
fn printable_name(key: &str) -> bool {
    key.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
        && key
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// What the filter found: names only, never values.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Report {
    names: Vec<String>,
    other: usize,
    invalid: usize,
    tracked: bool,
}

impl Report {
    /// The `env_filter` field of the JSON output.
    pub fn json(&self, mode: Mode) -> serde_json::Value {
        serde_json::json!({
            "mode": match mode { Mode::Warn => "warn", Mode::Enforce => "enforce" },
            "not_allowed": self.names,
            "not_allowed_unnamed": self.other,
        })
    }

    /// One warning for the whole run, or `None` with nothing to say.
    pub fn check(&self, mode: Mode) -> Option<CheckResult> {
        let mut parts = Vec::new();
        if !self.names.is_empty() || self.other > 0 {
            let mut what = self.names.clone();
            if self.other > 0 {
                what.push(format!("{} with an unusual name (not shown)", self.other));
            }
            let state = match mode {
                Mode::Warn => "still exported, but the next minor release stops exporting them",
                Mode::Enforce => "not exported to the agent",
            };
            parts.push(format!(
                "not on the allow-list, {state}: {}. Allow a name with [env] allow = [\"NAME\"] \
                 in .nexus/config.toml, or move it to the env file of its own layer",
                what.join(", ")
            ));
        }
        if self.tracked {
            parts.push(
                "[env] allow is ignored: .nexus/config.toml is tracked by git; keep it local"
                    .into(),
            );
        }
        if self.invalid > 0 {
            parts.push(format!(
                "{} entries of [env] allow ignored: use NAME or PREFIX_*",
                self.invalid
            ));
        }
        (!parts.is_empty()).then(|| CheckResult::Warn(parts.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(allow: &[&str]) -> EnvFilter {
        EnvFilter::new(allow.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn test_unknown_key_is_exported_only_in_warn_mode() {
        let v = filter(&[]).verdict("FOO_SECRET", "x", true);
        assert_eq!(v, Verdict::NotAllowed);
        assert!(v.exported(Mode::Warn));
        assert!(!v.exported(Mode::Enforce));
    }

    #[test]
    fn test_default_names_are_exported_when_enforced() {
        let f = filter(&[]);
        for key in [
            "HEADROOM_MODE",
            "NEXUS_PROJECT_TOKEN",
            "SENTRY_ACCESS_TOKEN",
            "ANTHROPIC_API_KEY",
            "OPENAI_BASE_URL",
            "CLAUDE_CODE_OAUTH_TOKEN",
        ] {
            assert!(f.verdict(key, "x", true).exported(Mode::Enforce), "{key}");
        }
        // Model endpoints only from the operator's own file.
        for key in ["ANTHROPIC_API_KEY", "OPENAI_BASE_URL"] {
            assert!(!f.verdict(key, "x", false).exported(Mode::Warn), "{key}");
        }
        for key in ["SENTRY_AUTH_TOKEN_PAT_RO", "OPENAI_API_KEY", "MY_NEXUS_X"] {
            assert_eq!(f.verdict(key, "x", true), Verdict::NotAllowed, "{key}");
        }
    }

    #[test]
    fn test_listed_names_and_prefixes_are_exported_when_enforced() {
        let f = filter(&["SENTRY_AUTH_TOKEN_PAT_RO", "MYAPP_*"]);
        for key in ["SENTRY_AUTH_TOKEN_PAT_RO", "MYAPP_A", "MYAPP_B_C"] {
            assert!(f.verdict(key, "x", true).exported(Mode::Enforce), "{key}");
        }
        for key in ["SENTRY_AUTH_TOKEN_PAT_RO2", "MYAPPX", "myapp_a"] {
            assert_eq!(f.verdict(key, "x", true), Verdict::NotAllowed, "{key}");
        }
    }

    #[test]
    fn test_refused_key_stays_refused_when_listed() {
        let f = filter(&["NODE_OPTIONS", "NEXUS_PRIVATE_TOKEN", "GIT_*", "LD_*"]);
        for key in [
            "NODE_OPTIONS",
            "NEXUS_PRIVATE_TOKEN",
            "GIT_SSH_COMMAND",
            "LD_PRELOAD",
        ] {
            let v = f.verdict(key, "x", true);
            assert!(matches!(v, Verdict::Refused(_)), "{key}");
            assert!(!v.exported(Mode::Warn), "{key}");
        }
    }

    #[test]
    fn test_invalid_entries_are_ignored_and_not_echoed() {
        let f = filter(&[
            "*",
            "_*",
            "MY*",
            "A=sk-secret",
            "1X",
            "",
            "A B",
            "OK_*",
            "OK",
        ]);
        assert_eq!(f.allow, ["OK_*", "OK"]);
        assert_eq!(f.verdict("FOO", "x", true), Verdict::NotAllowed);
        let check = f.report([]).check(MODE).unwrap();
        assert!(check.message().contains("7 entries"));
        assert!(!check.message().contains("sk-secret"));
    }

    #[test]
    fn test_report_lists_names_and_hides_what_may_be_a_value() {
        let r = filter(&[]).report(["B_KEY", "A_KEY", "abcAbcAbc", "x y"]);
        for mode in [Mode::Warn, Mode::Enforce] {
            let check = r.check(mode).unwrap();
            assert!(check.is_warn());
            assert!(check.message().contains("A_KEY, B_KEY, 2 with"));
            assert!(check.message().contains("[env] allow"));
            assert!(!check.message().contains("abcAbcAbc"));
        }
        let json = r.json(Mode::Warn);
        assert_eq!(json["mode"], "warn");
        assert_eq!(json["not_allowed"], serde_json::json!(["A_KEY", "B_KEY"]));
        assert_eq!(json["not_allowed_unnamed"], 2);
        assert!(filter(&["A"]).report([]).check(MODE).is_none());
    }
}
