//! Removal of the runtime projection a project no longer uses (v0.28.4).
//!
//! A project's `agent_owner` selects exactly one runtime projection:
//! OpenCode (`.opencode/`, `opencode.json`) or Claude Code (`.claude/`,
//! `.mcp.json`, the `CLAUDE.md` managed block, the CCX lock). The owner can
//! be switched at any time; `nexus pull` then removes what Nexus itself put
//! on disk for the runtime that is no longer selected, after the selected
//! projection has been written:
//!
//! - Files Nexus wrote and nobody edited since (per the sync manifest, the
//!   pull manifest, the CCX lock, the `source: nexus-platform` marker, or
//!   the content the current export renders) are deleted, together with
//!   OpenCode install artifacts (`node_modules/`, lock files).
//! - Locally modified Nexus files are kept and listed; `--force` /
//!   `--force-unmanaged` removes them too (never `-y` alone).
//! - Files Nexus never wrote are kept. Under `.opencode/`, `--force`
//!   removes the whole directory; under `.claude/` they are never touched,
//!   and neither is `.claude/settings.local.json`.
//! - Mixed files (`.claude/settings.json`, `.mcp.json`, `CLAUDE.md`) lose
//!   only their Nexus parts and are deleted once nothing else remains.
//!
//! [`plan`] only reads, so `nexus status` uses it to report leftovers;
//! [`apply`] performs the plan and prunes the manifests and the CCX lock.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use console::style;
use nexus_core::hash::{hash_matches, sha256_hex, sha256_hex_bytes};

use super::ccx;
use super::claude_render;

/// A runtime projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Projection {
    OpenCode,
    Claude,
}

impl Projection {
    /// The projection a project with this runtime does not use.
    pub fn unselected(is_claude: bool) -> Self {
        if is_claude {
            Projection::OpenCode
        } else {
            Projection::Claude
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Projection::OpenCode => "OpenCode",
            Projection::Claude => "Claude Code",
        }
    }

    /// The projection's own directory, as shown in `nexus status`.
    pub fn dir(self) -> &'static str {
        match self {
            Projection::OpenCode => ".opencode/",
            Projection::Claude => ".claude/",
        }
    }
}

/// OpenCode install artifacts (created by OpenCode / its package manager,
/// never user content) directly under `.opencode/`.
const OPENCODE_ARTIFACTS: &[&str] = &[".opencode/package-lock.json", ".opencode/bun.lock"];

/// Rules OpenCode writes into `.opencode/.gitignore`. A file with any other
/// rule was customized and is kept without `--force`.
const OPENCODE_GITIGNORE_RULES: &[&str] = &[
    "node_modules",
    "node_modules/",
    "/node_modules",
    "package.json",
    "package-lock.json",
    "bun.lock",
    "bun.lockb",
    ".gitignore",
];

/// Whether `content` is a `.opencode/.gitignore` as OpenCode generates it.
fn is_generated_opencode_gitignore(content: &str) -> bool {
    content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .all(|l| OPENCODE_GITIGNORE_RULES.contains(&l))
}

/// Root files of the OpenCode projection (token-bearing, git-excluded).
const OPENCODE_ROOT_FILES: &[&str] = &["opencode.json", "opencode.jsonc"];

/// Everything the cleanup needs from the current pull.
#[derive(Debug, Clone, Default)]
pub struct CleanupContext {
    pub agentic_root: String,
    pub project_name: String,
    /// Paths the current pull materializes; never removed.
    pub keep: HashSet<String>,
    /// Hashes (raw or `generated_at`-normalized) of content Nexus writes at
    /// a path, rendered from the current export. A path listed here is a
    /// Nexus path even when the local content differs.
    pub known: BTreeMap<String, Vec<String>>,
    /// File names of registry-downloaded OpenCode plugins.
    pub plugin_filenames: Vec<String>,
    /// Plugin MCP server names Nexus adds to `opencode.json` and `.mcp.json`.
    pub mcp_server_names: Vec<String>,
    /// The `.mcp.json` entries Nexus renders for those plugin servers: an
    /// entry whose local definition differs was replaced by the operator
    /// and is kept without `--force`.
    pub mcp_server_entries: BTreeMap<String, serde_json::Value>,
    /// `--force` / `--force-unmanaged` (never `-y` alone).
    pub force: bool,
    /// `nexus deinit`: also removes what a lock from an older CLI records
    /// (it cannot tell Nexus's entries from identical operator entries). A
    /// runtime switch keeps those unless `force`.
    pub deinit: bool,
}

impl CleanupContext {
    /// Whether records without ownership (older lock) are removed.
    fn legacy_removal(&self) -> bool {
        self.deinit || self.force
    }

    /// Record `content` as what Nexus writes at `path`.
    pub fn add_known(&mut self, path: &str, content: &str) {
        let hashes = self.known.entry(path.to_string()).or_default();
        for h in [
            sha256_hex(content),
            nexus_core::hash::sha256_hex_normalized(content),
        ] {
            if !hashes.contains(&h) {
                hashes.push(h);
            }
        }
    }
}

/// Why a file is left in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum KeepReason {
    /// Written by Nexus, edited since.
    Modified,
    /// Not written by Nexus.
    Unmanaged,
    /// Tracked in git (only for root files Nexus does not track itself).
    Tracked,
    /// Holds git metadata (a nested repository); never removed whole.
    GitMetadata,
    /// Its path crosses a symlink; left alone.
    Linked,
    /// Carries the Nexus marker, but no record says what Nexus wrote, so a
    /// local edit cannot be ruled out.
    Unrecorded,
    /// A hook script that a hook kept in `.claude/settings.json` still runs.
    InUse,
}

impl KeepReason {
    fn text(self) -> &'static str {
        match self {
            KeepReason::Modified => "modified locally",
            KeepReason::Unmanaged => "not managed by Nexus",
            KeepReason::Tracked => "tracked in git",
            KeepReason::GitMetadata => "contains a nested git repository",
            KeepReason::Linked => "path crosses a symlink",
            KeepReason::Unrecorded => "no record of the Nexus version",
            KeepReason::InUse => "a hook in .claude/settings.json still runs it",
        }
    }
}

/// One step of a cleanup plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Delete a file.
    RemoveFile { path: String, note: &'static str },
    /// Delete a directory tree (`.opencode/node_modules/`, or `.opencode/`
    /// itself with `--force`).
    RemoveDir { path: String, note: &'static str },
    /// Rewrite a mixed file without its Nexus parts.
    Rewrite {
        path: String,
        content: String,
        note: &'static str,
    },
    /// Leave a file in place.
    Keep { path: String, reason: KeepReason },
}

/// What happens to the CCX lock after a Claude Code cleanup.
#[derive(Debug, Clone, PartialEq)]
pub enum LockAfter {
    Untouched,
    Delete,
    /// Kept files stay recorded, so a switch back reports them as drifted
    /// instead of as unmanaged.
    Save(Box<ccx::CcxLock>),
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub projection: Projection,
    pub actions: Vec<Action>,
    pub lock_after: LockAfter,
}

impl Plan {
    /// Whether anything of the projection is left that Nexus removes now or
    /// with `--force`. Files Nexus never wrote under `.claude/` are not
    /// part of a plan at all, so they never count.
    pub fn has_leftovers(&self) -> bool {
        self.lock_after != LockAfter::Untouched || !self.actions.is_empty()
    }
}

/// What [`apply`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanupReport {
    /// Removed files/directories (directories end with `/`), with a note.
    pub removed: Vec<(String, &'static str)>,
    /// Mixed files rewritten without their Nexus parts.
    pub rewritten: Vec<(String, &'static str)>,
    pub kept: Vec<(String, KeepReason)>,
}

impl CleanupReport {
    pub fn is_empty(&self) -> bool {
        self.removed.is_empty() && self.rewritten.is_empty() && self.kept.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Planning
// ---------------------------------------------------------------------------

/// Where the file at `rel` comes from by the Nexus records (or what `ctx`
/// renders); `None` when it cannot be read. Only `Pristine` is evidence on
/// which a file outside a projection plan is deleted without `--force`.
pub(crate) fn file_origin(workspace: &Path, ctx: &CleanupContext, rel: &str) -> Option<Origin> {
    let Ok(bytes) = read_regular(&workspace.join(rel)) else {
        return None;
    };
    let sync_manifest = super::sync::load_manifest_pub(workspace);
    let pull_manifest = super::pull::load_pull_manifest(workspace, &ctx.agentic_root);
    let records = Records {
        ctx,
        sync_manifest: &sync_manifest,
        pull_manifest: &pull_manifest,
    };
    Some(records.origin(rel, &bytes, false))
}

/// Plan the removal of `projection` from `workspace`. Reads only.
pub fn plan(workspace: &Path, projection: Projection, ctx: &CleanupContext) -> Plan {
    let sync_manifest = super::sync::load_manifest_pub(workspace);
    let pull_manifest = super::pull::load_pull_manifest(workspace, &ctx.agentic_root);
    let records = Records {
        ctx,
        sync_manifest: &sync_manifest,
        pull_manifest: &pull_manifest,
    };
    match projection {
        Projection::OpenCode => Plan {
            projection,
            actions: plan_opencode(workspace, ctx, &records),
            lock_after: LockAfter::Untouched,
        },
        Projection::Claude => {
            let (actions, lock_after) = plan_claude(workspace, ctx, &records, &sync_manifest);
            Plan {
                projection,
                actions,
                lock_after,
            }
        }
    }
}

/// Where Nexus recorded what it wrote.
struct Records<'a> {
    ctx: &'a CleanupContext,
    sync_manifest: &'a serde_json::Value,
    pull_manifest: &'a BTreeMap<String, String>,
}

/// Origin of one file on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    /// Recorded (or rendered) by Nexus and unchanged.
    Pristine,
    /// Recorded (or rendered) by Nexus, content differs.
    Modified,
    /// Carries the `source: nexus-platform` marker (or is a registry plugin)
    /// but has no hash record, so an edit cannot be told apart: removed
    /// only with `--force`.
    Owned,
    /// Not written by Nexus.
    Unknown,
}

impl Records<'_> {
    fn origin(&self, rel: &str, bytes: &[u8], owned_by_name: bool) -> Origin {
        let content = String::from_utf8_lossy(bytes);
        let mut hashes: Vec<&str> = Vec::new();
        if let Some(known) = self.ctx.known.get(rel) {
            hashes.extend(known.iter().map(String::as_str));
        }
        if let Some(h) = self.pull_manifest.get(rel) {
            hashes.push(h);
        }
        let sync_hash = ccx::sync_manifest_hash(self.sync_manifest, rel);
        if let Some(ref h) = sync_hash {
            hashes.push(h);
        }
        if !hashes.is_empty() {
            let raw = sha256_hex_bytes(bytes);
            return if hashes
                .iter()
                .any(|h| *h == raw || hash_matches(h, &content))
            {
                Origin::Pristine
            } else {
                Origin::Modified
            };
        }
        if owned_by_name || content.contains(super::pull::MANAGED_MARKER) {
            Origin::Owned
        } else {
            Origin::Unknown
        }
    }
}

/// The content of a regular file: a named pipe would wait for a writer.
fn read_regular(path: &Path) -> std::io::Result<Vec<u8>> {
    if !fs::metadata(path)?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    fs::read(path)
}

/// All files below `dir` (workspace-relative, `/`-separated), skipping
/// symlinked directories. Directories named in `stop` are returned as
/// directories (with a trailing `/`) instead of being descended into.
fn walk(workspace: &Path, dir: &str, stop: &[&str], out: &mut Vec<String>) {
    if through_symlink(workspace, &format!("{dir}/x")) {
        return;
    }
    let Ok(entries) = fs::read_dir(workspace.join(dir)) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("{dir}/{name}");
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if stop.contains(&rel.as_str()) {
                out.push(format!("{rel}/"));
            } else {
                walk(workspace, &rel, stop, out);
            }
        } else {
            out.push(rel);
        }
    }
}

/// Whether `rel` is reached through a symlinked directory inside the
/// workspace (e.g. a `.claude/skills` linked to a shared dotfiles tree).
/// The cleanup never deletes or rewrites anything outside the workspace.
fn through_symlink(workspace: &Path, rel: &str) -> bool {
    let mut current = workspace.to_path_buf();
    let parts: Vec<&str> = rel.trim_end_matches('/').split('/').collect();
    for part in &parts[..parts.len().saturating_sub(1)] {
        current.push(part);
        if fs::symlink_metadata(&current).is_ok_and(|m| m.file_type().is_symlink()) {
            return true;
        }
    }
    false
}

/// Whether git may track `rel`: a check git cannot answer counts as
/// tracked, so the file is kept.
fn is_git_tracked(workspace: &Path, rel: &str) -> bool {
    nexus_core::config::trust::is_git_tracked(&workspace.join(rel))
}

/// Whether the tree at `dir` holds git metadata (`.git` in any spelling)
/// at any depth. Symlinks are not followed; an unreadable directory
/// counts as holding it, so nothing is removed blindly.
fn contains_git_metadata(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir());
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return true;
        };
        if super::pull::is_git_dir_name(&entry.file_name().to_string_lossy()) {
            return true;
        }
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if is_dir && contains_git_metadata(&entry.path()) {
            return true;
        }
    }
    false
}

fn plan_opencode(workspace: &Path, ctx: &CleanupContext, records: &Records) -> Vec<Action> {
    let mut actions = Vec::new();
    let kept_by_pull = |rel: &str| ctx.keep.contains(rel);

    if workspace.join(".opencode").is_dir() {
        if ctx.force && !ctx.keep.iter().any(|k| k.starts_with(".opencode/")) {
            actions.push(Action::RemoveDir {
                path: ".opencode/".into(),
                note: "projection removed (--force)",
            });
        } else {
            let mut files = Vec::new();
            walk(
                workspace,
                ".opencode",
                &[".opencode/node_modules"],
                &mut files,
            );
            for rel in files {
                if kept_by_pull(&rel) {
                    continue;
                }
                if rel.ends_with('/') {
                    // A subtree holding a path the pull keeps is never
                    // removed whole.
                    if ctx.keep.iter().any(|k| k.starts_with(rel.as_str())) {
                        continue;
                    }
                    actions.push(Action::RemoveDir {
                        path: rel,
                        note: "install artifact",
                    });
                    continue;
                }
                let name = rel.rsplit('/').next().unwrap_or(&rel);
                if OPENCODE_ARTIFACTS.contains(&rel.as_str()) || name == ".DS_Store" {
                    actions.push(Action::RemoveFile {
                        path: rel,
                        note: "install artifact",
                    });
                    continue;
                }
                let Ok(bytes) = read_regular(&workspace.join(&rel)) else {
                    continue;
                };
                if rel == ".opencode/.gitignore" {
                    actions.push(
                        if ctx.force
                            || is_generated_opencode_gitignore(&String::from_utf8_lossy(&bytes))
                        {
                            Action::RemoveFile {
                                path: rel,
                                note: "install artifact",
                            }
                        } else {
                            Action::Keep {
                                path: rel,
                                reason: KeepReason::Modified,
                            }
                        },
                    );
                    continue;
                }
                let registry_plugin = rel.starts_with(".opencode/plugins/")
                    && ctx.plugin_filenames.iter().any(|f| f == name);
                actions.push(match records.origin(&rel, &bytes, registry_plugin) {
                    Origin::Pristine => Action::RemoveFile {
                        path: rel,
                        note: "projection removed",
                    },
                    // The directory stays (a kept path inside): --force
                    // still removes the other Nexus files one by one.
                    Origin::Owned | Origin::Modified if ctx.force => Action::RemoveFile {
                        path: rel,
                        note: "projection removed",
                    },
                    Origin::Modified | Origin::Owned => Action::Keep {
                        path: rel,
                        reason: KeepReason::Modified,
                    },
                    Origin::Unknown => Action::Keep {
                        path: rel,
                        reason: KeepReason::Unmanaged,
                    },
                });
            }
        }
    }

    // opencode.json: rebuilt by Nexus on every pull and git-excluded (it
    // carries the token). Only the operator's own `mcp` servers and
    // `instructions` survive a pull, so only those are kept; a committed
    // file is left alone without --force. Nexus never writes
    // opencode.jsonc, so it is removed only with --force.
    for rel in OPENCODE_ROOT_FILES {
        if !workspace.join(rel).is_file() || kept_by_pull(rel) {
            continue;
        }
        if ctx.force {
            actions.push(Action::RemoveFile {
                path: (*rel).into(),
                note: "projection removed",
            });
            continue;
        }
        if is_git_tracked(workspace, rel) {
            actions.push(Action::Keep {
                path: (*rel).into(),
                reason: KeepReason::Tracked,
            });
            continue;
        }
        if *rel != "opencode.json" {
            actions.push(Action::Keep {
                path: (*rel).into(),
                reason: KeepReason::Unmanaged,
            });
            continue;
        }
        let Ok(bytes) = read_regular(&workspace.join(rel)) else {
            actions.push(Action::Keep {
                path: (*rel).into(),
                reason: KeepReason::Modified,
            });
            continue;
        };
        let Ok(current) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            actions.push(Action::Keep {
                path: (*rel).into(),
                reason: KeepReason::Modified,
            });
            continue;
        };
        // Positive evidence that Nexus wrote it: a hash record, or the
        // `nexus` MCP server Nexus puts into every opencode.json it writes.
        // Without it the file is the operator's.
        let recorded = records.origin(rel, &bytes, false) != Origin::Unknown;
        let nexus_server = current.get("mcp").and_then(|m| m.get("nexus")).is_some();
        if !recorded && !nexus_server {
            // Not a leftover of the projection at all.
            continue;
        }
        match opencode_json_user_part(&current, ctx) {
            None => actions.push(Action::RemoveFile {
                path: (*rel).into(),
                note: "projection removed",
            }),
            Some(user) if user != current => actions.push(Action::Rewrite {
                path: (*rel).into(),
                content: serde_json::to_string_pretty(&user).unwrap_or_default() + "\n",
                note: "Nexus entries removed",
            }),
            // Only the operator's own entries are left: not a leftover.
            Some(_) => {}
        }
    }
    actions
}

/// The operator's part of an `opencode.json`: their own `mcp` servers
/// (not `nexus` or a Nexus plugin server) and `instructions` outside the
/// agentic root. Everything else is rebuilt by Nexus on every pull. `None`
/// when nothing of the operator's is left.
fn opencode_json_user_part(
    current: &serde_json::Value,
    ctx: &CleanupContext,
) -> Option<serde_json::Value> {
    let root_prefix = format!("{}/", ctx.agentic_root.trim_end_matches('/'));
    let mcp: serde_json::Map<String, serde_json::Value> = current
        .get("mcp")
        .and_then(|m| m.as_object())
        .map(|m| {
            m.iter()
                .filter(|(name, _)| {
                    name.as_str() != "nexus" && !ctx.mcp_server_names.contains(name)
                })
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default();
    let instructions: Vec<serde_json::Value> = current
        .get("instructions")
        .and_then(|i| i.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|v| v.as_str().is_some_and(|p| !p.starts_with(&root_prefix)))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    if mcp.is_empty() && instructions.is_empty() {
        return None;
    }
    let mut out = serde_json::Map::new();
    if let Some(schema) = current.get("$schema") {
        out.insert("$schema".into(), schema.clone());
    }
    if !mcp.is_empty() {
        out.insert("mcp".into(), serde_json::Value::Object(mcp));
    }
    if !instructions.is_empty() {
        out.insert(
            "instructions".into(),
            serde_json::Value::Array(instructions),
        );
    }
    Some(serde_json::Value::Object(out))
}

fn plan_claude(
    workspace: &Path,
    ctx: &CleanupContext,
    records: &Records,
    sync_manifest: &serde_json::Value,
) -> (Vec<Action>, LockAfter) {
    let root = ctx.agentic_root.as_str();
    let mut actions: Vec<Action> = Vec::new();
    let mut planned: HashSet<String> = HashSet::new();
    // A lock reached through a symlink is not read (see `apply`).
    let lock_linked = through_symlink(workspace, &ccx::lock_rel(root))
        || fs::symlink_metadata(ccx::lock_path(workspace, root))
            .is_ok_and(|m| m.file_type().is_symlink());
    let lock = if lock_linked {
        None
    } else {
        ccx::load_lock(workspace, root)
    };
    let mut kept_lock = lock.clone().map(|mut l| {
        l.files.clear();
        l.hooks.clear();
        l.settings = None;
        l.settings_owned = None;
        l.settings_legacy = None;
        l.claude_md_block_sha256 = None;
        l
    });
    let mut keep_any_lock_entry = false;
    // A linked mixed file is never rewritten (see `apply`): plan it as
    // kept, and keep what its later cleanup needs (the lock records, and
    // the hook adapters its registrations point to).
    let linked = |rel: &str| {
        through_symlink(workspace, rel)
            || fs::symlink_metadata(workspace.join(rel)).is_ok_and(|m| m.file_type().is_symlink())
    };
    let settings_linked = linked(".claude/settings.json");

    let remove_or_keep = |path: String, pristine: bool| {
        if pristine || ctx.force {
            Action::RemoveFile {
                path,
                note: "projection removed",
            }
        } else {
            Action::Keep {
                path,
                reason: KeepReason::Modified,
            }
        }
    };

    // Hook script removals run after the settings.json rewrite, so a
    // failed rewrite never leaves a registration pointing at a deleted
    // script.
    let mut script_actions: Vec<Action> = Vec::new();
    if let Some(ref lock) = lock {
        // CCX files: every locked file is orphaned now (existing orphan
        // rule: pristine -> delete, modified -> kept unless --force).
        let plans = ccx::plan_files(workspace, &[], Some(lock), sync_manifest).unwrap_or_default();
        for p in plans {
            if ctx.keep.contains(&p.target_path) {
                continue;
            }
            planned.insert(p.target_path.clone());
            let Some(local) = p.local else { continue };
            let pristine = p.locked.as_deref() == Some(sha256_hex_bytes(&local).as_str());
            let action = remove_or_keep(p.target_path.clone(), pristine);
            if matches!(action, Action::Keep { .. }) {
                if let (Some(kl), Some(entry)) =
                    (kept_lock.as_mut(), lock.files.get(&p.target_path))
                {
                    kl.files.insert(p.target_path.clone(), entry.clone());
                    keep_any_lock_entry = true;
                }
            }
            actions.push(action);
        }
        // Hook adapter scripts (their settings.json registrations are
        // removed with the settings below). The settings as that cleanup
        // leaves them: a script a kept hook still runs stays. `None`: the
        // file exists but cannot be parsed, so any hook may run it.
        let settings_rel = ".claude/settings.json";
        let settings_after: Option<serde_json::Value> =
            match fs::read_to_string(workspace.join(settings_rel)) {
                Err(_) if !workspace.join(settings_rel).exists() => Some(serde_json::json!({})),
                Err(_) => None,
                Ok(raw) => {
                    serde_json::from_str::<serde_json::Value>(&raw)
                        .ok()
                        .map(|mut settings| {
                            if !ctx.keep.contains(settings_rel) {
                                strip_nexus_settings(
                                    &mut settings,
                                    Some(lock),
                                    ctx.force,
                                    ctx.legacy_removal(),
                                );
                            }
                            settings
                        })
                }
            };
        for entry in lock.hooks.values() {
            if ctx.keep.contains(&entry.target_path)
                || super::pull::validate_agent_file_target_path(workspace, &entry.target_path)
                    .is_err()
            {
                continue;
            }
            planned.insert(entry.target_path.clone());
            if settings_linked {
                // Its registration stays in the linked settings file.
                if let Some(kl) = kept_lock.as_mut() {
                    kl.hooks.insert(entry.target_path.clone(), entry.clone());
                    keep_any_lock_entry = true;
                }
                script_actions.push(Action::Keep {
                    path: entry.target_path.clone(),
                    reason: KeepReason::Linked,
                });
                continue;
            }
            let Ok(bytes) = read_regular(&workspace.join(&entry.target_path)) else {
                continue;
            };
            let pristine = sha256_hex_bytes(&bytes) == entry.file_sha256;
            let in_use = settings_after.as_ref().is_none_or(|settings| {
                claude_render::any_hook_runs_script(settings, &entry.target_path)
            });
            let action = if in_use {
                Action::Keep {
                    path: entry.target_path.clone(),
                    reason: KeepReason::InUse,
                }
            } else {
                remove_or_keep(entry.target_path.clone(), pristine)
            };
            if matches!(action, Action::Keep { .. }) {
                if let Some(kl) = kept_lock.as_mut() {
                    let mut kept = entry.clone();
                    // A kept hook still runs it: its registrations stay
                    // recorded for a later forced cleanup.
                    if !in_use {
                        kept.registrations.clear();
                    }
                    kl.hooks.insert(entry.target_path.clone(), kept);
                    keep_any_lock_entry = true;
                }
            }
            script_actions.push(action);
        }
    }

    // Skills, agents and other files Nexus wrote under .claude/: the
    // skills/agents directories plus every .claude/ path Nexus recorded or
    // renders. Nothing else under .claude/ is looked at (it may hold the
    // operator's own files, worktrees, local settings). With the legacy
    // agentic root ".claude" the canonical skills live there too, so only
    // the Claude-only agents directory is walked.
    let mut files = Vec::new();
    walk(workspace, ".claude/agents", &[], &mut files);
    if root != ".claude" {
        walk(workspace, ".claude/skills", &[], &mut files);
        let recorded = records
            .pull_manifest
            .keys()
            .cloned()
            .chain(ctx.known.keys().cloned())
            .chain(
                sync_manifest
                    .as_object()
                    .into_iter()
                    .flat_map(|m| m.values())
                    .filter_map(|e| e.get("target_path")?.as_str().map(str::to_string)),
            )
            .filter(|p| p.starts_with(".claude/"));
        files.extend(recorded);
    }
    files.sort();
    files.dedup();
    for rel in files {
        if planned.contains(&rel)
            || ctx.keep.contains(&rel)
            || rel == ".claude/settings.json"
            || rel == ".claude/settings.local.json"
        {
            continue;
        }
        if super::pull::validate_agent_file_target_path(workspace, &rel).is_err() {
            continue;
        }
        let Ok(bytes) = read_regular(&workspace.join(&rel)) else {
            continue;
        };
        // Actor sub-agent files an older CLI wrote without a record: their
        // frontmatter identifies them as Nexus actors.
        let actor_file =
            rel.starts_with(".claude/agents/") && bytes.starts_with(b"---\nid: actor-");
        match records.origin(&rel, &bytes, actor_file) {
            Origin::Pristine => actions.push(Action::RemoveFile {
                path: rel,
                note: "projection removed",
            }),
            Origin::Modified | Origin::Owned => actions.push(remove_or_keep(rel, false)),
            // Never written by Nexus: not ours to touch, not reported.
            Origin::Unknown => {}
        }
    }

    // Routing-guard adapter inputs (Claude Code only): generated files,
    // removed when unchanged; an edited one stays without --force.
    for name in ["routing-catalog.json", "agent-routing.json"] {
        let rel = format!("{root}/generated/{name}");
        if planned.contains(&rel) || ctx.keep.contains(&rel) || !workspace.join(&rel).is_file() {
            continue;
        }
        let Ok(bytes) = read_regular(&workspace.join(&rel)) else {
            continue;
        };
        actions.push(match records.origin(&rel, &bytes, true) {
            Origin::Pristine => Action::RemoveFile {
                path: rel,
                note: "projection removed",
            },
            _ => remove_or_keep(rel, false),
        });
    }

    // .claude/settings.json: only the Nexus-managed parts.
    let settings_rel = ".claude/settings.json";
    if settings_linked && !ctx.keep.contains(settings_rel) {
        if workspace.join(settings_rel).exists() {
            actions.push(Action::Keep {
                path: settings_rel.into(),
                reason: KeepReason::Linked,
            });
        }
        if let (Some(kl), Some(l)) = (kept_lock.as_mut(), lock.as_ref()) {
            if l.settings.is_some() || l.settings_owned.is_some() || l.settings_legacy.is_some() {
                kl.settings = l.settings.clone();
                kl.settings_owned = l.settings_owned.clone();
                kl.settings_legacy = l.settings_legacy.clone();
                keep_any_lock_entry = true;
            }
        }
    } else if !ctx.keep.contains(settings_rel) {
        let parsed = fs::read_to_string(workspace.join(settings_rel))
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
        // Everything the lock records, also what an older lock records and
        // this cleanup keeps.
        let previous: Vec<&nexus_core::api::ClaudeSettingsSpec> = lock
            .as_ref()
            .map(|l| l.removable_settings(true))
            .unwrap_or_default();
        // Managed values the operator edited stay without --force; the lock
        // keeps their provenance, so a later --force still knows them. An
        // unreadable file keeps it too.
        if let (Some(kl), false) = (kept_lock.as_mut(), previous.is_empty()) {
            let still_there = match &parsed {
                Some(settings) if !ctx.force => {
                    let mut cleaned = settings.clone();
                    strip_nexus_settings(&mut cleaned, lock.as_ref(), false, ctx.legacy_removal());
                    previous
                        .iter()
                        .any(|spec| managed_settings_remain(&cleaned, spec))
                }
                Some(_) => false,
                None => workspace.join(settings_rel).exists(),
            };
            if still_there {
                kl.settings = lock.as_ref().and_then(|l| l.settings.clone());
                kl.settings_owned = lock.as_ref().and_then(|l| l.settings_owned.clone());
                kl.settings_legacy = lock.as_ref().and_then(|l| l.settings_legacy.clone());
                keep_any_lock_entry = true;
            }
        }
        if let Some(settings) = parsed {
            let mut cleaned = settings.clone();
            if strip_nexus_settings(&mut cleaned, lock.as_ref(), ctx.force, ctx.legacy_removal()) {
                actions.push(if settings_only_schema(&cleaned) {
                    Action::RemoveFile {
                        path: settings_rel.into(),
                        note: "only Nexus settings",
                    }
                } else {
                    Action::Rewrite {
                        path: settings_rel.into(),
                        content: serde_json::to_string_pretty(&cleaned).unwrap_or_default() + "\n",
                        note: "Nexus settings removed",
                    }
                });
            }
        }
    }

    actions.append(&mut script_actions);

    // .mcp.json: only the Nexus servers.
    if linked(".mcp.json") && workspace.join(".mcp.json").exists() {
        actions.push(Action::Keep {
            path: ".mcp.json".into(),
            reason: KeepReason::Linked,
        });
    } else if !ctx.keep.contains(".mcp.json") {
        if let Some(mcp) = fs::read_to_string(workspace.join(".mcp.json"))
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        {
            let mut cleaned = mcp.clone();
            if strip_nexus_mcp_servers(&mut cleaned, &ctx.mcp_server_entries, ctx.force) {
                actions.push(if cleaned.as_object().is_some_and(|o| o.is_empty()) {
                    Action::RemoveFile {
                        path: ".mcp.json".into(),
                        note: "only Nexus MCP servers",
                    }
                } else {
                    Action::Rewrite {
                        path: ".mcp.json".into(),
                        content: serde_json::to_string_pretty(&cleaned).unwrap_or_default() + "\n",
                        note: "Nexus MCP servers removed",
                    }
                });
            }
        }
    }

    // Root CLAUDE.md: the managed block, and the bootstrap template when
    // nothing else remains.
    if linked("CLAUDE.md") && workspace.join("CLAUDE.md").exists() {
        actions.push(Action::Keep {
            path: "CLAUDE.md".into(),
            reason: KeepReason::Linked,
        });
        if let (Some(kl), Some(l)) = (kept_lock.as_mut(), lock.as_ref()) {
            if l.claude_md_block_sha256.is_some() {
                kl.claude_md_block_sha256 = l.claude_md_block_sha256.clone();
                keep_any_lock_entry = true;
            }
        }
    } else if !ctx.keep.contains("CLAUDE.md") {
        if let Ok(content) = fs::read_to_string(workspace.join("CLAUDE.md")) {
            // Either wording may have been written, depending on whether the
            // directives rules file was exported at creation time.
            let templates = [false, true]
                .map(|rules| claude_render::render_claude_root_md(&ctx.project_name, root, rules));
            let locked = lock
                .as_ref()
                .and_then(|l| l.claude_md_block_sha256.as_deref());
            match strip_claude_md(&content, locked, &templates, ctx.force) {
                ClaudeMdCleanup::Untouched => {}
                ClaudeMdCleanup::Keep => {
                    actions.push(Action::Keep {
                        path: "CLAUDE.md".into(),
                        reason: KeepReason::Modified,
                    });
                    if let (Some(kl), Some(l)) = (kept_lock.as_mut(), lock.as_ref()) {
                        kl.claude_md_block_sha256 = l.claude_md_block_sha256.clone();
                        keep_any_lock_entry = true;
                    }
                }
                ClaudeMdCleanup::Remove => actions.push(Action::RemoveFile {
                    path: "CLAUDE.md".into(),
                    note: "only Nexus content",
                }),
                ClaudeMdCleanup::Rewrite(rest) => actions.push(Action::Rewrite {
                    path: "CLAUDE.md".into(),
                    content: rest,
                    note: "nexus-managed block removed",
                }),
            }
        }
    }

    let lock_after = match (lock, kept_lock) {
        (None, _) => LockAfter::Untouched,
        (Some(_), Some(kl)) if keep_any_lock_entry => LockAfter::Save(Box::new(kl)),
        (Some(_), _) => LockAfter::Delete,
    };
    (actions, lock_after)
}

/// Remove the Nexus-managed parts of a `.claude/settings.json` value:
/// settings keys recorded in the CCX lock (values the operator changed stay
/// unless `force`), the lock's hook registrations, the baseline MCP
/// permissions, `includeCoAuthoredBy`, the routing-guard `env` keys, and
/// containers left empty by that. Returns whether anything changed.
pub(crate) fn strip_nexus_settings(
    settings: &mut serde_json::Value,
    lock: Option<&ccx::CcxLock>,
    force: bool,
    legacy: bool,
) -> bool {
    let before = settings.clone();
    let Some(_) = settings.as_object() else {
        return false;
    };

    let mut nexus_evidence = lock.is_some();
    for previous in lock
        .map(|l| l.removable_settings(legacy))
        .unwrap_or_default()
    {
        ccx::reconcile_settings_removed_keys(settings, None, Some(previous));
        if force {
            for key in &previous.managed_keys {
                match previous.value(key) {
                    Some(v) if v.is_array() => {}
                    // Keyed maps (`enabledPlugins`, ...): only the entries
                    // Nexus wrote, even if edited; the operator's stay.
                    Some(serde_json::Value::Object(lock_map)) if ccx::is_keyed_map(key) => {
                        if let Some(map) = settings
                            .as_object_mut()
                            .and_then(|o| o.get_mut(key.as_str()))
                            .and_then(|v| v.as_object_mut())
                        {
                            map.retain(|k, _| !lock_map.contains_key(k));
                        }
                    }
                    _ => ccx::json_remove_path(settings, key),
                }
            }
        }
    }

    let obj = settings.as_object_mut().expect("checked above");
    if let Some(lock) = lock {
        if let Some(hooks) = obj.get_mut("hooks").and_then(|h| h.as_object_mut()) {
            for entry in lock.hooks.values() {
                for reg in &entry.registrations {
                    if reg.owned && !force {
                        // Only while exactly as Nexus inserted it.
                        claude_render::remove_owned_registration(hooks, reg);
                    } else if !reg.owned && !legacy {
                        // An older lock on a runtime switch: may be the
                        // operator's own identical hook, kept.
                    } else {
                        // An older lock (no ownership record), or --force:
                        // every hook running the recorded command.
                        claude_render::remove_hook_registrations(
                            hooks,
                            &ccx::CcxLockHookEntry {
                                registrations: vec![reg.clone()],
                                ..entry.clone()
                            },
                        );
                    }
                }
            }
        }
    }

    if let Some(allow) = obj
        .get_mut("permissions")
        .and_then(|p| p.get_mut("allow"))
        .and_then(|a| a.as_array_mut())
    {
        let before = allow.len();
        allow.retain(|v| {
            !v.as_str()
                .is_some_and(|s| claude_render::BASELINE_MCP_PERMISSIONS.contains(&s))
        });
        nexus_evidence |= allow.len() != before;
    }

    if let Some(env) = obj.get_mut("env").and_then(|e| e.as_object_mut()) {
        for key in claude_render::ROUTING_ENV_KEYS {
            nexus_evidence |= env.remove(key).is_some();
        }
    }

    // Written by Nexus on every Claude Code pull.
    if nexus_evidence {
        obj.remove("includeCoAuthoredBy");
    }

    // Containers emptied by the removals above; one that was empty before
    // is the operator's and stays.
    let was_empty = |v: Option<&serde_json::Value>| {
        v.is_none_or(|v| {
            v.as_array().is_some_and(|a| a.is_empty())
                || v.as_object().is_some_and(|o| o.is_empty())
        })
    };
    for container in ["hooks", "permissions"] {
        let before_map = before.get(container);
        if let Some(map) = obj.get_mut(container).and_then(|h| h.as_object_mut()) {
            map.retain(|k, v| {
                !v.as_array().is_some_and(|a| a.is_empty())
                    || was_empty(before_map.and_then(|m| m.get(k)))
            });
        }
    }
    for key in [
        "hooks",
        "permissions",
        "env",
        "attribution",
        "enabledPlugins",
        "extraKnownMarketplaces",
    ] {
        if obj
            .get(key)
            .is_some_and(|v| v.as_object().is_some_and(|o| o.is_empty()))
            && !was_empty(before.get(key))
        {
            obj.remove(key);
        }
    }

    *settings != before
}

/// Whether `settings` still holds a value the lock records as Nexus's:
/// a keyed-map entry or array entry Nexus wrote, or a managed scalar key.
fn managed_settings_remain(
    settings: &serde_json::Value,
    previous: &nexus_core::api::ClaudeSettingsSpec,
) -> bool {
    previous.managed_keys.iter().any(|key| {
        let local = ccx::json_get_path(settings, key);
        match (previous.value(key), local) {
            (_, None) => false,
            (Some(serde_json::Value::Object(lock_map)), Some(serde_json::Value::Object(map))) => {
                lock_map.keys().any(|k| map.contains_key(k))
            }
            (Some(serde_json::Value::Array(lock_arr)), Some(serde_json::Value::Array(arr))) => {
                lock_arr.iter().any(|v| arr.contains(v))
            }
            (_, Some(_)) => true,
        }
    })
}

/// Whether a settings value has nothing left but (at most) `$schema`.
fn settings_only_schema(settings: &serde_json::Value) -> bool {
    settings
        .as_object()
        .is_some_and(|o| o.keys().all(|k| k == "$schema"))
}

/// Remove the Nexus MCP servers from a `.mcp.json` value: `nexus` (it
/// carries the token), `nexus-local-tools` when unchanged (or with
/// `force`), and the plugin servers Nexus adds when their definition is
/// the one Nexus renders (or with `force`): an entry the operator replaced
/// under the same name stays. An empty `mcpServers` is removed too.
/// Returns whether anything changed.
pub(crate) fn strip_nexus_mcp_servers(
    mcp: &mut serde_json::Value,
    plugin_servers: &BTreeMap<String, serde_json::Value>,
    force: bool,
) -> bool {
    let Some(obj) = mcp.as_object_mut() else {
        return false;
    };
    let Some(servers) = obj.get_mut("mcpServers").and_then(|s| s.as_object_mut()) else {
        return false;
    };
    let before = servers.len();
    servers.remove("nexus");
    let local_default = serde_json::json!({ "command": "nexus", "args": ["mcp-local"] });
    if force || servers.get("nexus-local-tools") == Some(&local_default) {
        servers.remove("nexus-local-tools");
    }
    for (name, rendered) in plugin_servers {
        if force || servers.get(name) == Some(rendered) {
            servers.remove(name);
        }
    }
    let changed = servers.len() != before;
    if changed && servers.is_empty() {
        obj.remove("mcpServers");
    }
    changed
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClaudeMdCleanup {
    Untouched,
    /// The managed block was edited locally (kept without `force`).
    Keep,
    Remove,
    Rewrite(String),
}

/// Remove the nexus-managed block from a root `CLAUDE.md`, preserving
/// everything else. The file goes away when nothing else remains, or only
/// the untouched bootstrap template Nexus created (`template`); with
/// `force` also when a modified bootstrap template remains. A block the CCX
/// lock does not record as written unchanged is kept without `force`.
pub(crate) fn strip_claude_md(
    content: &str,
    locked_block_sha: Option<&str>,
    templates: &[String],
    force: bool,
) -> ClaudeMdCleanup {
    let begin = claude_render::CLAUDE_MD_MANAGED_BEGIN;
    let end = claude_render::CLAUDE_MD_MANAGED_END;
    let (rest, had_block) = match (content.find(begin), content.find(end)) {
        (Some(b), Some(e)) if e > b => {
            let block = &content[b + begin.len()..e];
            // Without the lock's record an edited block cannot be told
            // apart from Nexus's, so it is kept unless --force.
            if !force && locked_block_sha.is_none_or(|k| sha256_hex(block) != k) {
                return ClaudeMdCleanup::Keep;
            }
            let before = &content[..b];
            let after = &content[e + end.len()..];
            let rest = if before.trim().is_empty() {
                after.trim_start_matches(['\n', '\r']).to_string()
            } else {
                let after = after
                    .strip_prefix("\n\n")
                    .or_else(|| after.strip_prefix('\n'))
                    .unwrap_or(after);
                format!("{before}{after}")
            };
            (rest, true)
        }
        _ => (content.to_string(), false),
    };
    let is_template = rest.trim_start().starts_with("---\ntype: bootstrap")
        && rest.contains(super::pull::MANAGED_MARKER);
    // Empty only because the Nexus block went; a file that was blank
    // already is the operator's.
    if (had_block && rest.trim().is_empty()) || templates.contains(&rest) {
        return ClaudeMdCleanup::Remove;
    }
    if force && is_template {
        // Another tool's managed block (e.g. `next dev`'s
        // nextjs-agent-rules) is not Nexus content: it survives.
        let foreign = foreign_managed_blocks(&rest);
        return if foreign.is_empty() {
            ClaudeMdCleanup::Remove
        } else {
            ClaudeMdCleanup::Rewrite(foreign.join("\n\n") + "\n")
        };
    }
    if had_block {
        ClaudeMdCleanup::Rewrite(rest)
    } else {
        ClaudeMdCleanup::Untouched
    }
}

/// `<!-- BEGIN:x -->...<!-- END:x -->` blocks of other tools in `content`,
/// verbatim and in order.
fn foreign_managed_blocks(content: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut rest = content;
    while let Some(start) = rest.find("<!-- BEGIN:") {
        let after = &rest[start + "<!-- BEGIN:".len()..];
        let Some(name_end) = after.find(" -->") else {
            break;
        };
        let end_marker = format!("<!-- END:{} -->", &after[..name_end]);
        let Some(end) = rest[start..].find(&end_marker) else {
            // Unclosed: look for the next complete block after its opener.
            rest = &rest[start + "<!-- BEGIN:".len()..];
            continue;
        };
        let stop = start + end + end_marker.len();
        blocks.push(&rest[start..stop]);
        rest = &rest[stop..];
    }
    blocks
}

// ---------------------------------------------------------------------------
// Applying
// ---------------------------------------------------------------------------

/// One action of [`apply`]. A file already gone counts as removed for the
/// records (an earlier, interrupted run removed it) but is not reported.
fn apply_action(
    workspace: &Path,
    action: &Action,
    report: &mut CleanupReport,
    removed_files: &mut HashSet<String>,
    removed_dirs: &mut Vec<String>,
) -> anyhow::Result<()> {
    if let Action::RemoveFile { path, .. }
    | Action::RemoveDir { path, .. }
    | Action::Rewrite { path, .. } = action
    {
        if through_symlink(workspace, path) {
            report.kept.push((path.clone(), KeepReason::Linked));
            return Ok(());
        }
    }
    match action {
        Action::RemoveFile { path, note } => {
            match fs::remove_file(workspace.join(path)) {
                Ok(()) => report.removed.push((path.clone(), note)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            removed_files.insert(path.clone());
        }
        Action::RemoveDir { path, note } => {
            let target = workspace.join(path.trim_end_matches('/'));
            if fs::symlink_metadata(&target).is_err() {
                removed_dirs.push(path.clone());
                return Ok(());
            }
            // The directory itself a symlink: remove_dir_all would
            // not follow it, but its contents are not ours either.
            if fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) {
                report.kept.push((path.clone(), KeepReason::Linked));
                return Ok(());
            }
            if contains_git_metadata(&target) {
                report.kept.push((path.clone(), KeepReason::GitMetadata));
                return Ok(());
            }
            fs::remove_dir_all(&target)?;
            removed_dirs.push(path.clone());
            report.removed.push((path.clone(), note));
        }
        Action::Rewrite {
            path,
            content,
            note,
        } => {
            // Never write through a symlink at the file itself.
            let target = workspace.join(path);
            if fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) {
                report.kept.push((path.clone(), KeepReason::Linked));
                return Ok(());
            }
            replace_file(&target, content.as_bytes())?;
            report.rewritten.push((path.clone(), note));
        }
        Action::Keep { path, reason } => report.kept.push((path.clone(), *reason)),
    }
    Ok(())
}

/// Replace `path` with `bytes` through a temporary file in the same
/// directory: a failed write (a full disk) leaves the original intact. The
/// original's permissions carry over.
fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let permissions = fs::metadata(path).ok().map(|m| m.permissions());
    let mut attempt = 0u32;
    let (tmp, mut file) = loop {
        let tmp = dir.join(format!(".{name}.{}.{attempt}.tmp", std::process::id()));
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        // Created with the original's mode (owner-only when unknown), so the
        // content is never readable by others before the rename, even for
        // a token-bearing file.
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            opts.mode(permissions.as_ref().map_or(0o600, |p| p.mode() & 0o777));
        }
        match opts.open(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < 16 => attempt += 1,
            Err(e) => return Err(e),
        }
    };
    let result = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| match &permissions {
            Some(p) => fs::set_permissions(&tmp, p.clone()),
            None => Ok(()),
        })
        .and_then(|()| {
            drop(file);
            fs::rename(&tmp, path)
        });
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Apply `plan`: delete/rewrite files, update the CCX lock, prune the sync
/// and pull manifests for everything removed, and remove directories left
/// empty inside the projection.
pub fn apply(workspace: &Path, plan: &Plan, ctx: &CleanupContext) -> anyhow::Result<CleanupReport> {
    let mut report = CleanupReport::default();
    let mut removed_files: HashSet<String> = HashSet::new();
    let mut removed_dirs: Vec<String> = Vec::new();

    // A failure stops the remaining actions, but the records of what was
    // already removed are still pruned below, so a later run is not left
    // with records of files that are gone.
    let mut failed: Option<anyhow::Error> = None;
    for action in &plan.actions {
        if let Err(e) = apply_action(
            workspace,
            action,
            &mut report,
            &mut removed_files,
            &mut removed_dirs,
        ) {
            failed = Some(e);
            break;
        }
    }

    let root = ctx.agentic_root.as_str();
    let lock_after = if failed.is_some() {
        // Incomplete: the lock still describes files that were not removed.
        &LockAfter::Untouched
    } else {
        &plan.lock_after
    };
    match lock_after {
        LockAfter::Untouched => {}
        // A lock path through a symlink is neither read, deleted nor
        // saved; the lock stays as it is and the report says so.
        _ if through_symlink(workspace, &ccx::lock_rel(root))
            || fs::symlink_metadata(ccx::lock_path(workspace, root))
                .is_ok_and(|m| m.file_type().is_symlink()) =>
        {
            report.kept.push((ccx::lock_rel(root), KeepReason::Linked));
        }
        LockAfter::Delete => {
            let lock = ccx::lock_path(workspace, root);
            if lock.exists() {
                fs::remove_file(&lock)?;
                let rel = format!("{root}/claude/manifest.lock.json");
                removed_files.insert(rel.clone());
                report.removed.push((rel, "projection removed"));
            }
        }
        LockAfter::Save(lock) => ccx::save_lock(workspace, root, lock)?,
    }

    let removed = |path: &str| {
        removed_files.contains(path)
            || removed_dirs
                .iter()
                .any(|d| path.starts_with(d.as_str()) || path == d.trim_end_matches('/'))
    };
    // Only records of paths that are gone: a file that still exists keeps
    // its record. A failed update leaves the records for the next run.
    let gone = |path: &str| removed(path) && fs::symlink_metadata(workspace.join(path)).is_err();
    super::sync::remove_manifest_entries(workspace, gone)?;
    super::pull::remove_generated_records(workspace, root, gone)?;

    // Directories emptied by the removals, bottom-up, inside the
    // projection only (never the agentic root itself).
    let prunable: Vec<String> = match plan.projection {
        Projection::OpenCode => vec![".opencode".into()],
        Projection::Claude if root == ".claude" => vec![".claude/agents".into()],
        Projection::Claude => vec![".claude".into(), format!("{root}/claude")],
    };
    let mut dirs: Vec<String> = removed_files
        .iter()
        .cloned()
        .chain(
            removed_dirs
                .iter()
                .map(|d| d.trim_end_matches('/').to_string()),
        )
        .collect::<Vec<_>>()
        .iter()
        .flat_map(|f| {
            let mut parents = Vec::new();
            let mut p = Path::new(f).parent();
            while let Some(dir) = p {
                let d = dir.to_string_lossy().into_owned();
                if d.is_empty() {
                    break;
                }
                parents.push(d);
                p = dir.parent();
            }
            parents
        })
        .filter(|d| {
            prunable
                .iter()
                .any(|p| d == p || d.starts_with(&format!("{p}/")))
        })
        .collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.matches('/').count()));
    dirs.dedup();
    for dir in dirs {
        let path = workspace.join(&dir);
        if fs::read_dir(&path).is_ok_and(|mut e| e.next().is_none()) {
            fs::remove_dir(&path)?;
        }
    }

    match failed {
        Some(e) => Err(e),
        None => Ok(report),
    }
}

// ---------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------

/// Print the cleanup section of the pull output. `switched` names the
/// previous and new `agent_owner` when the owner changed since the last
/// pull.
pub fn print_report(
    report: &CleanupReport,
    projection: Projection,
    switched: Option<(&str, &str)>,
) {
    if report.is_empty() {
        return;
    }
    let only_kept = report.removed.is_empty() && report.rewritten.is_empty();
    // --force removes modified and unmanaged files, never a path that
    // crosses a symlink or holds a nested repository.
    let (forceable, guarded): (Vec<_>, Vec<_>) = report
        .kept
        .iter()
        .cloned()
        .partition(|(_, r)| !matches!(r, KeepReason::Linked | KeepReason::GitMetadata));
    if only_kept && switched.is_none() {
        if !forceable.is_empty() {
            println!(
                "   {} {} file(s) of the unused {} projection kept ({}); {} removes them.",
                style("!").bold().yellow(),
                forceable.len(),
                projection.label(),
                summarize_reasons(&forceable),
                style("nexus pull --force").bold()
            );
        }
        if !guarded.is_empty() {
            println!(
                "   {} {} path(s) of the unused {} projection left alone ({}); remove them by hand if wanted.",
                style("!").bold().yellow(),
                guarded.len(),
                projection.label(),
                summarize_reasons(&guarded)
            );
        }
        return;
    }
    println!();
    match switched {
        Some((from, to)) => println!(
            "{} agent_owner changed ({} -> {}): removing the {} projection",
            style("Projection cleanup:").bold(),
            from,
            to,
            projection.label()
        ),
        None => println!(
            "{} removing leftovers of the unused {} projection",
            style("Projection cleanup:").bold(),
            projection.label()
        ),
    }
    for (path, note) in &report.removed {
        println!("   {} {} ({})", style("-").bold().yellow(), path, note);
    }
    for (path, note) in &report.rewritten {
        println!("   {} {} ({})", style("~").bold().blue(), path, note);
    }
    for (path, reason) in &report.kept {
        println!(
            "   {} {} (kept: {})",
            style("!").bold().yellow(),
            path,
            reason.text()
        );
    }
    if !guarded.is_empty() {
        println!("   Paths that cross a symlink or hold a nested repository are never removed, also not with --force.");
    }
    if !forceable.is_empty() {
        let hint = match projection {
            Projection::OpenCode => "removes them (and the rest of .opencode/)",
            Projection::Claude => "removes modified Nexus files",
        };
        println!(
            "   Kept files stay in place; {} {}.",
            style("nexus pull --force").bold(),
            hint
        );
    }
}

fn summarize_reasons(kept: &[(String, KeepReason)]) -> String {
    let mut reasons: Vec<&str> = kept.iter().map(|(_, r)| r.text()).collect();
    reasons.sort();
    reasons.dedup();
    reasons.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_core::api::{
        CcxBundleInfo, ClaudeHookAdapter, ClaudeHookEvent, ClaudeSettingsSpec, ExportedActorFile,
        ExportedAgentFile, ExportedSkill,
    };
    use nexus_core::hash::sha256_hex_normalized;
    use std::path::PathBuf;

    fn temp_dir(suffix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nexus-projection-cleanup-{}-{}",
            std::process::id(),
            suffix
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(dir: &Path, rel: &str, content: &str) {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn read(dir: &Path, rel: &str) -> String {
        fs::read_to_string(dir.join(rel)).unwrap()
    }

    fn json(dir: &Path, rel: &str) -> serde_json::Value {
        serde_json::from_str(&read(dir, rel)).unwrap()
    }

    fn ctx(force: bool) -> CleanupContext {
        CleanupContext {
            agentic_root: ".nexus".into(),
            project_name: "Demo".into(),
            plugin_filenames: super::super::init::platform_plugin_filenames(),
            mcp_server_names: vec!["task-master-ai".into()],
            mcp_server_entries: [(
                "task-master-ai".to_string(),
                serde_json::json!({ "command": "npx" }),
            )]
            .into(),
            force,
            ..Default::default()
        }
    }

    fn run(dir: &Path, projection: Projection, ctx: &CleanupContext) -> CleanupReport {
        let plan = plan(dir, projection, ctx);
        apply(dir, &plan, ctx).unwrap()
    }

    fn removed(report: &CleanupReport) -> Vec<String> {
        let mut r: Vec<String> = report.removed.iter().map(|(p, _)| p.clone()).collect();
        r.sort();
        r
    }

    fn kept(report: &CleanupReport) -> Vec<(String, KeepReason)> {
        let mut k = report.kept.clone();
        k.sort();
        k
    }

    fn git_init(dir: &Path, files: &[&str]) {
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@test.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@test.com")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "commit.gpgsign", "false"]);
        git(&["config", "core.hooksPath", "/dev/null"]);
        for f in files {
            git(&["add", f]);
        }
        git(&["commit", "-q", "--allow-empty", "-m", "initial"]);
    }

    // ── OpenCode projection (project switched to claude-cli) ──────────────

    const CMD_A: &str = "---\nsource: nexus-platform\n---\nLoad a\n";
    const PLUGIN: &str = "---\ngenerated_at: 1\n---\nexport const p = 1\n";

    /// A typical OpenCode projection as earlier pulls left it.
    fn opencode_projection(dir: &Path) {
        put(dir, ".opencode/commands/a.md", CMD_A);
        put(dir, ".opencode/commands/b.md", "edited locally\n");
        put(
            dir,
            ".opencode/commands/c.md",
            "---\nsource: nexus-platform\n---\n",
        );
        put(dir, ".opencode/plugins/nexus-p.ts", PLUGIN);
        put(
            dir,
            ".opencode/plugins/nexus-cost-control.ts",
            "// downloaded\n",
        );
        put(dir, ".opencode/plugins/mine.ts", "// my own plugin\n");
        put(dir, ".opencode/package.json", "{\"dependencies\":{}}\n");
        put(dir, ".opencode/package-lock.json", "{}");
        put(dir, ".opencode/bun.lock", "{}");
        put(dir, ".opencode/.gitignore", "node_modules\n");
        put(dir, ".opencode/.DS_Store", "x");
        put(
            dir,
            ".opencode/node_modules/@opencode-ai/plugin/index.js",
            "x",
        );
        // As Nexus writes it: with the `nexus` server.
        put(dir, "opencode.json", "{\"mcp\":{\"nexus\":{}}}\n");
        // Records of earlier pulls.
        put(
            dir,
            ".nexus/generated/pull-manifest.json",
            &serde_json::to_string(&serde_json::json!({
                ".opencode/commands/a.md": sha256_hex(CMD_A),
                ".opencode/commands/b.md": sha256_hex("original\n"),
                ".nexus/skills/nx-a/SKILL.md": sha256_hex("skill"),
            }))
            .unwrap(),
        );
        put(
            dir,
            ".nexus/sync-manifest.json",
            &serde_json::to_string(&serde_json::json!({
                "opencode-plugin-nexus-p": {
                    "target_path": ".opencode/plugins/nexus-p.ts",
                    // Recorded with a different export timestamp.
                    "hash": sha256_hex_normalized("---\ngenerated_at: 2\n---\nexport const p = 1\n"),
                },
                "opencode-package-json": {
                    "target_path": ".opencode/package.json",
                    "hash": sha256_hex("{\"dependencies\":{}}\n"),
                },
                "AGENTS.md": { "target_path": ".nexus/AGENTS.md", "hash": "x" },
            }))
            .unwrap(),
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_named_pipe_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("p");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        assert!(read_regular(&pipe).is_err());
        fs::write(dir.path().join("f"), "x").unwrap();
        assert_eq!(read_regular(&dir.path().join("f")).unwrap(), b"x");
    }

    #[test]
    fn test_opencode_cleanup_removes_pristine_keeps_modified_and_unknown() {
        let dir = temp_dir("oc-default");
        opencode_projection(&dir);
        let report = run(&dir, Projection::OpenCode, &ctx(false));

        assert_eq!(
            removed(&report),
            vec![
                ".opencode/.DS_Store",
                ".opencode/.gitignore",
                ".opencode/bun.lock",
                ".opencode/commands/a.md",
                ".opencode/node_modules/",
                ".opencode/package-lock.json",
                ".opencode/package.json",
                ".opencode/plugins/nexus-p.ts",
                "opencode.json",
            ]
        );
        // Marker / registry name without a hash record: an edit cannot be
        // ruled out, so only --force removes them.
        assert_eq!(
            kept(&report),
            vec![
                (".opencode/commands/b.md".into(), KeepReason::Modified),
                (".opencode/commands/c.md".into(), KeepReason::Modified),
                (".opencode/plugins/mine.ts".into(), KeepReason::Unmanaged),
                (
                    ".opencode/plugins/nexus-cost-control.ts".into(),
                    KeepReason::Modified
                ),
            ]
        );
        assert!(dir.join(".opencode/commands/b.md").exists());
        assert!(dir.join(".opencode/plugins/mine.ts").exists());
        assert!(!dir.join(".opencode/node_modules").exists());

        // Records of removed files are pruned; kept and unrelated stay.
        let sync = super::super::sync::load_manifest_pub(&dir);
        assert!(sync.get("opencode-plugin-nexus-p").is_none());
        assert!(sync.get("opencode-package-json").is_none());
        assert!(sync.get("AGENTS.md").is_some());
        let pulled = super::super::pull::load_pull_manifest(&dir, ".nexus");
        assert!(!pulled.contains_key(".opencode/commands/a.md"));
        assert!(pulled.contains_key(".opencode/commands/b.md"));
        assert!(pulled.contains_key(".nexus/skills/nx-a/SKILL.md"));

        // Idempotent: the next pull removes nothing, only reports the rest.
        let again = plan(&dir, Projection::OpenCode, &ctx(false));
        assert!(again
            .actions
            .iter()
            .all(|a| matches!(a, Action::Keep { .. })));
        let report = apply(&dir, &again, &ctx(false)).unwrap();
        assert!(report.removed.is_empty() && report.rewritten.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_opencode_cleanup_force_removes_directory_and_records() {
        let dir = temp_dir("oc-force");
        opencode_projection(&dir);
        put(&dir, "opencode.jsonc", "{}");
        let report = run(&dir, Projection::OpenCode, &ctx(true));
        assert_eq!(
            removed(&report),
            vec![".opencode/", "opencode.json", "opencode.jsonc"]
        );
        assert!(!dir.join(".opencode").exists());
        let sync = super::super::sync::load_manifest_pub(&dir);
        assert!(sync.get("opencode-plugin-nexus-p").is_none());
        let pulled = super::super::pull::load_pull_manifest(&dir, ".nexus");
        assert!(pulled.keys().all(|k| !k.starts_with(".opencode/")));
        // Nothing left afterwards.
        assert!(!plan(&dir, Projection::OpenCode, &ctx(true)).has_leftovers());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_cleanup_keeps_a_directory_with_a_nested_repository() {
        let dir = temp_dir("oc-nested-git");
        opencode_projection(&dir);
        put(
            &dir,
            ".opencode/vendor/x/.git/HEAD",
            "ref: refs/heads/main\n",
        );
        let report = run(&dir, Projection::OpenCode, &ctx(true));
        assert!(report
            .kept
            .iter()
            .any(|(p, r)| p == ".opencode/" && *r == KeepReason::GitMetadata));
        assert!(dir.join(".opencode/vendor/x/.git/HEAD").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_cleanup_leaves_a_linked_lock_alone() {
        let dir = temp_dir("linked-lock");
        let outside = tempfile::tempdir().unwrap();
        put(outside.path(), "manifest.lock.json", "{}");
        fs::create_dir_all(dir.join(".nexus")).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.join(".nexus/claude")).unwrap();
        let plan = Plan {
            projection: Projection::Claude,
            actions: Vec::new(),
            lock_after: LockAfter::Delete,
        };
        let report = apply(&dir, &plan, &ctx(true)).unwrap();
        assert!(report
            .kept
            .iter()
            .any(|(p, r)| p == ".nexus/claude/manifest.lock.json" && *r == KeepReason::Linked));
        assert!(outside.path().join("manifest.lock.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_cleanup_does_not_rewrite_a_linked_file() {
        let dir = temp_dir("linked-rewrite");
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("mcp.json"), "{\"mcpServers\":{}}").unwrap();
        std::os::unix::fs::symlink(outside.path().join("mcp.json"), dir.join(".mcp.json")).unwrap();
        let plan = Plan {
            projection: Projection::Claude,
            actions: vec![Action::Rewrite {
                path: ".mcp.json".into(),
                content: "{}".into(),
                note: "test",
            }],
            lock_after: LockAfter::Untouched,
        };
        let report = apply(&dir, &plan, &ctx(true)).unwrap();
        assert!(report
            .kept
            .iter()
            .any(|(p, r)| p == ".mcp.json" && *r == KeepReason::Linked));
        assert_eq!(
            fs::read_to_string(outside.path().join("mcp.json")).unwrap(),
            "{\"mcpServers\":{}}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_claude_cleanup_with_linked_settings_keeps_hooks_and_lock_records() {
        let dir = temp_dir("cc-linked-settings");
        claude_projection(&dir);
        // The operator keeps settings elsewhere in the workspace and links it.
        fs::create_dir_all(dir.join("user")).unwrap();
        fs::rename(
            dir.join(".claude/settings.json"),
            dir.join("user/settings.json"),
        )
        .unwrap();
        std::os::unix::fs::symlink("../user/settings.json", dir.join(".claude/settings.json"))
            .unwrap();
        let before = read(&dir, "user/settings.json");
        let report = run(&dir, Projection::Claude, &ctx(true));
        assert_eq!(read(&dir, "user/settings.json"), before);
        assert!(dir.join(".claude/hooks/nexus-session-guard.mjs").exists());
        assert!(report
            .kept
            .iter()
            .any(|(p, r)| p == ".claude/settings.json" && *r == KeepReason::Linked));
        let lock = ccx::load_lock(&dir, ".nexus").unwrap();
        assert!(lock.settings.is_some());
        assert_eq!(lock.hooks.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Give every Nexus session-guard hook in settings.json a timeout, as an
    /// operator edit.
    fn edit_guard_hooks(dir: &Path) {
        let mut settings: serde_json::Value =
            serde_json::from_str(&read(dir, ".claude/settings.json")).unwrap();
        let mut edited = 0;
        for entries in settings["hooks"].as_object_mut().unwrap().values_mut() {
            for entry in entries.as_array_mut().unwrap() {
                for hook in entry["hooks"].as_array_mut().unwrap() {
                    if hook["command"]
                        .as_str()
                        .is_some_and(|c| c.contains("nexus-session-guard.mjs"))
                    {
                        hook["timeout"] = serde_json::json!(99);
                        edited += 1;
                    }
                }
            }
        }
        assert!(edited > 0);
        put(dir, ".claude/settings.json", &settings.to_string());
    }

    #[test]
    fn test_claude_cleanup_keeps_an_edited_hook_and_its_script() {
        let dir = temp_dir("cc-edited-hook");
        claude_projection(&dir);
        edit_guard_hooks(&dir);
        let report = run(&dir, Projection::Claude, &ctx(false));
        // The edited hook stays, and so does the script it runs.
        let settings = read(&dir, ".claude/settings.json");
        assert!(settings.contains("nexus-session-guard.mjs"));
        assert!(dir.join(".claude/hooks/nexus-session-guard.mjs").exists());
        assert!(report.kept.iter().any(|(p, r)| {
            p == ".claude/hooks/nexus-session-guard.mjs" && *r == KeepReason::InUse
        }));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_claude_cleanup_with_force_removes_an_edited_hook() {
        let dir = temp_dir("cc-edited-hook-force");
        claude_projection(&dir);
        edit_guard_hooks(&dir);
        run(&dir, Projection::Claude, &ctx(true));
        assert!(!dir.join(".claude/hooks/nexus-session-guard.mjs").exists());
        if dir.join(".claude/settings.json").exists() {
            assert!(!read(&dir, ".claude/settings.json").contains("nexus-session-guard.mjs"));
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_claude_cleanup_then_forced_cleanup_removes_an_edited_hook() {
        let dir = temp_dir("cc-edited-hook-later-force");
        claude_projection(&dir);
        edit_guard_hooks(&dir);
        run(&dir, Projection::Claude, &ctx(false));
        assert!(dir.join(".claude/hooks/nexus-session-guard.mjs").exists());
        // The kept record still names the registration for --force.
        let lock = ccx::load_lock(&dir, ".nexus").unwrap();
        assert!(!lock.hooks.values().next().unwrap().registrations.is_empty());
        run(&dir, Projection::Claude, &ctx(true));
        assert!(!dir.join(".claude/hooks/nexus-session-guard.mjs").exists());
        if dir.join(".claude/settings.json").exists() {
            assert!(!read(&dir, ".claude/settings.json").contains("nexus-session-guard.mjs"));
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// Turn the workspace's lock into one an older CLI wrote: no settings
    /// ownership, no ownership marker on hook registrations.
    fn make_lock_legacy(dir: &Path) {
        let mut lock = ccx::load_lock(dir, ".nexus").unwrap();
        lock.settings_owned = None;
        for entry in lock.hooks.values_mut() {
            for reg in &mut entry.registrations {
                reg.owned = false;
            }
        }
        ccx::save_lock(dir, ".nexus", &lock).unwrap();
    }

    #[test]
    fn test_runtime_switch_keeps_what_an_older_lock_records() {
        let dir = temp_dir("cc-legacy-switch");
        claude_projection(&dir);
        make_lock_legacy(&dir);
        let before: serde_json::Value =
            serde_json::from_str(&read(&dir, ".claude/settings.json")).unwrap();
        run(&dir, Projection::Claude, &ctx(false));
        let after: serde_json::Value =
            serde_json::from_str(&read(&dir, ".claude/settings.json")).unwrap();
        // Hooks and managed settings recorded by the older lock stay.
        assert_eq!(after["hooks"], before["hooks"]);
        for key in &settings_spec().managed_keys {
            assert_eq!(
                ccx::json_get_path(&after, key),
                ccx::json_get_path(&before, key),
                "{key}"
            );
        }
        assert!(dir.join(".claude/hooks/nexus-session-guard.mjs").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_deinit_removes_what_an_older_lock_records() {
        let dir = temp_dir("cc-legacy-deinit");
        claude_projection(&dir);
        make_lock_legacy(&dir);
        let deinit = CleanupContext {
            deinit: true,
            ..ctx(false)
        };
        run(&dir, Projection::Claude, &deinit);
        if dir.join(".claude/settings.json").exists() {
            assert!(!read(&dir, ".claude/settings.json").contains("nexus-session-guard.mjs"));
        }
        assert!(!dir.join(".claude/hooks/nexus-session-guard.mjs").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_claude_cleanup_rewrites_settings_before_removing_hook_scripts() {
        let dir = temp_dir("cc-order");
        claude_projection(&dir);
        let p = plan(&dir, Projection::Claude, &ctx(false));
        let position = |want: &str| {
            p.actions.iter().position(|a| match a {
                Action::RemoveFile { path, .. } | Action::Rewrite { path, .. } => path == want,
                _ => false,
            })
        };
        let settings = position(".claude/settings.json").expect("settings planned");
        let script = position(".claude/hooks/nexus-session-guard.mjs").expect("script planned");
        assert!(settings < script, "{:?}", p.actions);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_linked_settings_keep_a_legacy_only_record() {
        let dir = temp_dir("cc-linked-legacy");
        claude_projection(&dir);
        let mut lock = ccx::load_lock(&dir, ".nexus").unwrap();
        let legacy = lock.settings.take();
        lock.settings_owned = None;
        lock.settings_legacy = legacy.clone();
        ccx::save_lock(&dir, ".nexus", &lock).unwrap();
        fs::create_dir_all(dir.join("user")).unwrap();
        fs::rename(
            dir.join(".claude/settings.json"),
            dir.join("user/settings.json"),
        )
        .unwrap();
        std::os::unix::fs::symlink("../user/settings.json", dir.join(".claude/settings.json"))
            .unwrap();
        run(&dir, Projection::Claude, &ctx(false));
        let kept = ccx::load_lock(&dir, ".nexus").unwrap();
        assert_eq!(kept.settings_legacy, legacy);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_opencode_cleanup_all_pristine_removes_empty_directory() {
        let dir = temp_dir("oc-pristine");
        put(&dir, ".opencode/commands/a.md", CMD_A);
        put(
            &dir,
            ".nexus/generated/pull-manifest.json",
            &serde_json::json!({".opencode/commands/a.md": sha256_hex(CMD_A)}).to_string(),
        );
        put(&dir, ".opencode/package-lock.json", "{}");
        put(&dir, "opencode.json", "{\"mcp\":{\"nexus\":{}}}");
        let report = run(&dir, Projection::OpenCode, &ctx(false));
        assert!(report.kept.is_empty());
        assert!(!dir.join(".opencode").exists());
        assert!(!dir.join("opencode.json").exists());
        let second = plan(&dir, Projection::OpenCode, &ctx(false));
        assert!(second.actions.is_empty() && !second.has_leftovers());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_opencode_cleanup_keeps_opencode_json_when_git_cannot_tell() {
        let dir = temp_dir("oc-indeterminate");
        put(&dir, "opencode.json", "{}");
        // A broken repository: git cannot answer whether the file is
        // tracked, so it is kept as if it were.
        put(&dir, ".git", "gitdir: /nonexistent/repo\n");
        let report = run(&dir, Projection::OpenCode, &ctx(false));
        assert_eq!(
            kept(&report),
            vec![("opencode.json".into(), KeepReason::Tracked)]
        );
        assert!(dir.join("opencode.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_opencode_cleanup_keeps_committed_opencode_json_without_force() {
        let dir = temp_dir("oc-tracked");
        put(&dir, "opencode.json", "{}");
        git_init(&dir, &["opencode.json"]);
        let report = run(&dir, Projection::OpenCode, &ctx(false));
        assert_eq!(
            kept(&report),
            vec![("opencode.json".into(), KeepReason::Tracked)]
        );
        assert!(dir.join("opencode.json").exists());
        let report = run(&dir, Projection::OpenCode, &ctx(true));
        assert_eq!(removed(&report), vec!["opencode.json"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_opencode_cleanup_never_removes_paths_the_pull_keeps() {
        let dir = temp_dir("oc-keep");
        put(&dir, ".opencode/commands/a.md", CMD_A);
        let mut c = ctx(true);
        c.keep.insert(".opencode/commands/a.md".into());
        let report = run(&dir, Projection::OpenCode, &c);
        assert!(report.is_empty());
        assert!(dir.join(".opencode/commands/a.md").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_opencode_recreated_after_switch_back() {
        // claude-cli -> opencode: the commands are rendered again without
        // a "locally modified" prompt, since their records were pruned.
        let dir = temp_dir("oc-recreate");
        let files = vec![(".opencode/commands/a.md".to_string(), CMD_A.to_string())];
        super::super::pull::sync_generated_files(&dir, ".nexus", &files, false).unwrap();
        run(&dir, Projection::OpenCode, &ctx(false));
        assert!(!dir.join(".opencode").exists());
        let (written, skipped) =
            super::super::pull::sync_generated_files(&dir, ".nexus", &files, false).unwrap();
        assert_eq!((written, skipped.len()), (1, 0));
        assert_eq!(read(&dir, ".opencode/commands/a.md"), CMD_A);
        let _ = fs::remove_dir_all(&dir);
    }

    // ── Claude Code projection (project switched to opencode) ─────────────

    fn skill(id: &str) -> ExportedSkill {
        ExportedSkill {
            skill_id: id.into(),
            name: id.into(),
            description: Some("d".into()),
            version: 1,
            body: Some(format!("body of {id}")),
            command_slug: Some(id.into()),
            pinned: false,
            resources: vec![],
            invocation: None,
        }
    }

    fn actor(slug: &str) -> ExportedActorFile {
        ExportedActorFile {
            slug: slug.into(),
            name: slug.into(),
            role: "primary".into(),
            body: format!("# {slug}\n"),
            avatar: None,
            route_alias: None,
        }
    }

    fn adapter() -> ClaudeHookAdapter {
        ClaudeHookAdapter {
            plugin_name: "session-guard".into(),
            target_path: ".claude/hooks/nexus-session-guard.mjs".into(),
            body: "// adapter\n".into(),
            hook_events: vec![ClaudeHookEvent {
                event: "Stop".into(),
                matcher: None,
                timeout: None,
            }],
        }
    }

    fn settings_spec() -> ClaudeSettingsSpec {
        serde_json::from_value(serde_json::json!({
            "managed_keys": ["statusLine", "attribution", "permissions.deny"],
            "values": {
                "statusLine": { "type": "command", "command": "node hud.mjs" },
                "attribution": { "commit": "", "pr": "" },
                "permissions.deny": ["Read(./.env)"]
            }
        }))
        .unwrap()
    }

    fn ccx_file(path: &str, body: &str) -> ExportedAgentFile {
        ExportedAgentFile {
            file_key: format!("ccx-{path}"),
            target_path: path.into(),
            name: path.into(),
            description: None,
            category: ccx::CCX_CATEGORY.into(),
            version: 1,
            body: body.into(),
            content_hash: None,
            agent_file_id: None,
        }
    }

    const BLOCK: &str = "Nexus (managed) block";

    /// Render a full Claude Code projection exactly as `nexus pull` does
    /// for a claude-cli project (projection, CCX files and lock, .mcp.json).
    fn claude_projection(dir: &Path) {
        let runtime_spec = serde_json::json!({ "model_routes": {}, "actors": [] });
        claude_render::render_claude_projection(
            dir,
            "Demo",
            ".nexus",
            &[skill("nx-a"), skill("nexus-b")],
            &[actor("planner")],
            &[],
            Some(&runtime_spec),
            &[adapter()],
            None,
            Some(Some(&settings_spec())),
            Some(BLOCK),
            &claude_render::ClaudeAgentInputs::default(),
            false,
        )
        .unwrap();
        let files = [
            ccx_file(".claude/rules/10.md", "rule 10\n"),
            ccx_file(".claude/rules/20.md", "rule 20\n"),
            ccx_file(".nexus/claude/bundle.json", "{}\n"),
        ];
        let desired: Vec<&ExportedAgentFile> = files.iter().collect();
        let plans = ccx::plan_files(dir, &desired, None, &serde_json::json!({})).unwrap();
        let applied = ccx::apply_file_plans(dir, &plans, ccx::ForceMode::None, &Default::default());
        assert!(applied.error.is_none(), "{:?}", applied.error);
        let locked = applied.files;
        let info = CcxBundleInfo {
            bundle: "engineering".into(),
            version: "1.0.0".into(),
            revision: "r1".into(),
            compatibility: Default::default(),
        };
        ccx::record_ccx_in_lock(dir, ".nexus", &info, locked).unwrap();
        put(
            dir,
            ".mcp.json",
            &serde_json::to_string_pretty(&serde_json::json!({
                "mcpServers": {
                    "nexus": { "command": "npx", "env": { "NEXUS_PRIVATE_TOKEN": "t" } },
                    "nexus-local-tools": { "command": "nexus", "args": ["mcp-local"] },
                    "task-master-ai": { "command": "npx" }
                }
            }))
            .unwrap(),
        );
    }

    /// The operator's own additions to a Claude Code workspace.
    fn user_claude_files(dir: &Path) {
        put(dir, ".claude/settings.local.json", "{\"model\":\"opus\"}\n");
        put(dir, ".claude/skills/mine/SKILL.md", "my skill\n");
        put(dir, ".claude/agents/own.md", "my agent\n");
        let mut settings = json(dir, ".claude/settings.json");
        settings["model"] = serde_json::json!("sonnet");
        settings["permissions"]["allow"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!("Bash(ls)"));
        settings["permissions"]["deny"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!("Read(./secret)"));
        settings["env"]["USER_VAR"] = serde_json::json!("1");
        settings["hooks"]["Stop"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({ "hooks": [{ "type": "command", "command": "my-hook" }] }));
        put(
            dir,
            ".claude/settings.json",
            &serde_json::to_string_pretty(&settings).unwrap(),
        );
        let md = read(dir, "CLAUDE.md");
        put(dir, "CLAUDE.md", &format!("{md}\n## My notes\n\nkeep me\n"));
        let mut mcp = json(dir, ".mcp.json");
        mcp["mcpServers"]["mine"] = serde_json::json!({ "command": "mine" });
        put(
            dir,
            ".mcp.json",
            &serde_json::to_string_pretty(&mcp).unwrap(),
        );
    }

    fn claude_ctx(force: bool) -> CleanupContext {
        let mut c = ctx(force);
        for s in [skill("nx-a"), skill("nexus-b")] {
            for (p, content) in claude_render::render_claude_skill_files(&s) {
                c.add_known(&p, &content);
            }
        }
        for (p, content) in
            claude_render::claude_agent_files(&[actor("planner")], &[], &Default::default())
        {
            c.add_known(&p, &content);
        }
        c.keep.insert(".nexus/skills/nx-a/SKILL.md".into());
        c
    }

    #[test]
    fn test_claude_cleanup_removes_nexus_parts_preserves_user_content() {
        let dir = temp_dir("cl-default");
        claude_projection(&dir);
        user_claude_files(&dir);
        // Local edits to Nexus files.
        put(&dir, ".claude/rules/20.md", "rule 20 edited\n");
        let local_settings = read(&dir, ".claude/settings.local.json");

        let report = run(&dir, Projection::Claude, &claude_ctx(false));
        assert_eq!(
            removed(&report),
            vec![
                ".claude/agents/planner.md",
                ".claude/hooks/nexus-session-guard.mjs",
                ".claude/rules/10.md",
                ".claude/skills/nexus-a/SKILL.md",
                ".claude/skills/nexus-b/SKILL.md",
                ".nexus/claude/bundle.json",
                ".nexus/generated/agent-routing.json",
                ".nexus/generated/routing-catalog.json",
            ]
        );
        assert_eq!(
            kept(&report),
            vec![(".claude/rules/20.md".into(), KeepReason::Modified)]
        );
        let mut rewritten: Vec<&str> = report.rewritten.iter().map(|(p, _)| p.as_str()).collect();
        rewritten.sort();
        assert_eq!(
            rewritten,
            vec![".claude/settings.json", ".mcp.json", "CLAUDE.md"]
        );

        // settings.json: only the operator's keys and entries remain.
        let settings = json(&dir, ".claude/settings.json");
        assert_eq!(
            settings,
            serde_json::json!({
                "$schema": "https://json.schemastore.org/claude-code-settings.json",
                "model": "sonnet",
                "permissions": { "allow": ["Bash(ls)"], "deny": ["Read(./secret)"] },
                "env": { "USER_VAR": "1" },
                "hooks": { "Stop": [{ "hooks": [{ "type": "command", "command": "my-hook" }] }] }
            })
        );
        assert_eq!(read(&dir, ".claude/settings.local.json"), local_settings);
        // User files untouched, not even reported.
        assert_eq!(read(&dir, ".claude/skills/mine/SKILL.md"), "my skill\n");
        assert_eq!(read(&dir, ".claude/agents/own.md"), "my agent\n");
        // .mcp.json keeps only the operator's server.
        assert_eq!(
            json(&dir, ".mcp.json"),
            serde_json::json!({ "mcpServers": { "mine": { "command": "mine" } } })
        );
        // CLAUDE.md: block gone, template and notes kept.
        let md = read(&dir, "CLAUDE.md");
        assert!(!md.contains("nexus-managed") && !md.contains(BLOCK));
        assert!(md.starts_with("---\ntype: bootstrap"));
        assert!(md.ends_with("## My notes\n\nkeep me\n"));
        // The lock keeps only the kept file, so a switch back reports it.
        let lock = ccx::load_lock(&dir, ".nexus").unwrap();
        assert_eq!(
            lock.files.keys().collect::<Vec<_>>(),
            vec![".claude/rules/20.md"]
        );
        assert!(lock.hooks.is_empty() && lock.settings.is_none());
        let pulled = super::super::pull::load_pull_manifest(&dir, ".nexus");
        assert!(pulled
            .keys()
            .all(|k| !k.starts_with(".claude/skills/nexus-")));

        // Idempotent: a second run only reports the kept file.
        let again = plan(&dir, Projection::Claude, &claude_ctx(false));
        assert!(again
            .actions
            .iter()
            .all(|a| matches!(a, Action::Keep { .. })));
        let report = apply(&dir, &again, &claude_ctx(false)).unwrap();
        assert!(report.removed.is_empty() && report.rewritten.is_empty());
        assert_eq!(report.kept.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_claude_cleanup_force_removes_modified_nexus_files_only() {
        let dir = temp_dir("cl-force");
        claude_projection(&dir);
        user_claude_files(&dir);
        put(&dir, ".claude/rules/20.md", "rule 20 edited\n");
        put(&dir, ".claude/hooks/nexus-session-guard.mjs", "// edited\n");
        put(&dir, ".claude/agents/planner.md", "# planner, edited\n");
        let mut settings = json(&dir, ".claude/settings.json");
        settings["attribution"] = serde_json::json!({ "commit": "mine" });
        put(
            &dir,
            ".claude/settings.json",
            &serde_json::to_string_pretty(&settings).unwrap(),
        );

        // Without --force: the edited Nexus files and key stay.
        let dry = plan(&dir, Projection::Claude, &claude_ctx(false));
        assert!(dry.actions.contains(&Action::Keep {
            path: ".claude/agents/planner.md".into(),
            reason: KeepReason::Modified
        }));

        let report = run(&dir, Projection::Claude, &claude_ctx(true));
        assert!(report.kept.is_empty());
        for gone in [
            ".claude/rules/20.md",
            ".claude/hooks/nexus-session-guard.mjs",
            ".claude/agents/planner.md",
            ".nexus/claude/manifest.lock.json",
        ] {
            assert!(!dir.join(gone).exists(), "{gone} must be removed");
        }
        assert!(json(&dir, ".claude/settings.json")
            .get("attribution")
            .is_none());
        // Never files Nexus did not write, never settings.local.json.
        assert!(dir.join(".claude/settings.local.json").exists());
        assert!(dir.join(".claude/skills/mine/SKILL.md").exists());
        assert!(dir.join(".claude/agents/own.md").exists());
        assert!(!dir.join(".nexus/claude").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_claude_cleanup_pristine_projection_leaves_nothing() {
        let dir = temp_dir("cl-pristine");
        claude_projection(&dir);
        let report = run(&dir, Projection::Claude, &claude_ctx(false));
        assert!(report.kept.is_empty() && report.rewritten.is_empty());
        for gone in [".claude", "CLAUDE.md", ".mcp.json", ".nexus/claude"] {
            assert!(!dir.join(gone).exists(), "{gone} must be removed");
        }
        let again = plan(&dir, Projection::Claude, &claude_ctx(false));
        assert!(again.actions.is_empty() && !again.has_leftovers());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_claude_recreated_after_switch_back() {
        // claude-cli -> opencode -> claude-cli: rendering again recreates
        // everything, nothing is reported as user-managed or conflicting.
        let dir = temp_dir("cl-recreate");
        claude_projection(&dir);
        user_claude_files(&dir);
        run(&dir, Projection::Claude, &claude_ctx(false));
        claude_projection(&dir);

        for present in [
            ".claude/skills/nexus-a/SKILL.md",
            ".claude/agents/planner.md",
            ".claude/hooks/nexus-session-guard.mjs",
            ".claude/rules/10.md",
            ".nexus/claude/bundle.json",
            ".nexus/generated/routing-catalog.json",
        ] {
            assert!(dir.join(present).exists(), "{present} must be recreated");
        }
        let settings = json(&dir, ".claude/settings.json");
        assert_eq!(settings["model"], "sonnet");
        assert_eq!(settings["statusLine"]["command"], "node hud.mjs");
        assert!(settings["env"]["NEXUS_ROUTING_GUARD_CATALOG_PATH"].is_string());
        assert!(settings["hooks"]["Stop"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h.to_string().contains("nexus-session-guard.mjs")));
        assert_eq!(settings["includeCoAuthoredBy"], false);
        let md = read(&dir, "CLAUDE.md");
        assert!(md.contains(BLOCK) && md.contains("keep me"));
        let lock = ccx::load_lock(&dir, ".nexus").unwrap();
        assert_eq!(lock.files.len(), 3);
        assert_eq!(lock.hooks.len(), 1);
        assert!(lock.settings.is_some() && lock.claude_md_block_sha256.is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_claude_cleanup_only_user_files_is_not_stale() {
        let dir = temp_dir("cl-user-only");
        put(&dir, ".claude/settings.local.json", "{}");
        put(&dir, ".claude/skills/mine/SKILL.md", "mine\n");
        put(&dir, ".claude/settings.json", "{\"model\":\"opus\"}\n");
        let p = plan(&dir, Projection::Claude, &claude_ctx(true));
        assert!(p.actions.is_empty());
        assert!(!p.has_leftovers());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_claude_cleanup_unrecorded_actor_files_need_force() {
        let dir = temp_dir("cl-actors");
        let actor = "---\nid: actor-docs\nslug: docs\nsource: workspace\n---\nbody\n";
        put(&dir, ".claude/agents/docs.md", actor);
        put(&dir, ".claude/agents/mine.md", "---\nname: mine\n---\n");
        let report = run(&dir, Projection::Claude, &claude_ctx(false));
        assert_eq!(
            kept(&report),
            vec![(".claude/agents/docs.md".into(), KeepReason::Modified)]
        );
        let report = run(&dir, Projection::Claude, &claude_ctx(true));
        assert_eq!(removed(&report), vec![".claude/agents/docs.md"]);
        assert!(dir.join(".claude/agents/mine.md").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_claude_cleanup_legacy_claude_root_keeps_canonical_skills() {
        let dir = temp_dir("cl-legacy-root");
        put(
            &dir,
            ".claude/skills/nx-a/SKILL.md",
            "---\nsource: nexus-platform\n---\n",
        );
        let mut c = claude_ctx(false);
        c.agentic_root = ".claude".into();
        let report = run(&dir, Projection::Claude, &c);
        assert!(report.is_empty());
        assert!(dir.join(".claude/skills/nx-a/SKILL.md").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_opencode_json_keeps_operator_entries_only() {
        let dir = temp_dir("oc-json-user");
        let mut c = ctx(false);
        c.mcp_server_names = vec!["headroom".into()];
        put(
            &dir,
            "opencode.json",
            &serde_json::json!({
                "$schema": "https://opencode.ai/config.json",
                "mcp": {"nexus": {"type": "local"}, "headroom": {}, "mine": {"type": "remote"}},
                "provider": {"dgx": {}},
                "model": "dgx/x",
                "instructions": [".nexus/AGENTS.md", "docs/mine.md"]
            })
            .to_string(),
        );
        let report = run(&dir, Projection::OpenCode, &c);
        assert_eq!(report.rewritten.len(), 1, "{report:?}");
        let left: serde_json::Value = serde_json::from_str(&read(&dir, "opencode.json")).unwrap();
        assert_eq!(
            left,
            serde_json::json!({
                "$schema": "https://opencode.ai/config.json",
                "mcp": {"mine": {"type": "remote"}},
                "instructions": ["docs/mine.md"]
            })
        );
        // Idempotent: only the operator's part is left, nothing to do.
        assert!(!plan(&dir, Projection::OpenCode, &c).has_leftovers());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_cleanup_never_follows_symlinked_directories() {
        let dir = temp_dir("symlink");
        let shared = temp_dir("symlink-shared");
        put(
            &shared,
            "nx-a/SKILL.md",
            "---\nsource: nexus-platform\n---\nx\n",
        );
        fs::create_dir_all(dir.join(".claude")).unwrap();
        std::os::unix::fs::symlink(&shared, dir.join(".claude/skills")).unwrap();
        put(
            &dir,
            ".nexus/generated/pull-manifest.json",
            &serde_json::json!({
                ".claude/skills/nx-a/SKILL.md":
                    sha256_hex("---\nsource: nexus-platform\n---\nx\n")
            })
            .to_string(),
        );
        let report = run(&dir, Projection::Claude, &claude_ctx(false));
        assert!(report.removed.is_empty(), "{report:?}");
        assert!(shared.join("nx-a/SKILL.md").exists());
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&shared);
    }

    // ── mixed files ──────────────────────────────────────────────────────

    #[test]
    fn test_strip_claude_md_variants() {
        let templates = [false, true]
            .map(|rules| claude_render::render_claude_root_md("Demo", ".nexus", rules));
        let template = templates[0].clone();
        let block = claude_render::claude_md_desired_block_text(BLOCK);
        // The lock records the block as written unchanged.
        let ok = sha256_hex(&block);
        let with_block = |rest: &str| {
            format!("<!-- BEGIN:nexus-managed -->{block}<!-- END:nexus-managed -->\n\n{rest}")
        };
        // Block + untouched template: Nexus created it all.
        assert_eq!(
            strip_claude_md(&with_block(&template), Some(&ok), &templates, false),
            ClaudeMdCleanup::Remove
        );
        // The rules-file wording counts as the untouched template too.
        assert_eq!(
            strip_claude_md(&with_block(&templates[1]), Some(&ok), &templates, false),
            ClaudeMdCleanup::Remove
        );
        // Block only.
        assert_eq!(
            strip_claude_md(&with_block(""), Some(&ok), &templates, false),
            ClaudeMdCleanup::Remove
        );
        // User content around the block survives byte for byte.
        let user = "# Mine\n\ntext\n";
        assert_eq!(
            strip_claude_md(&with_block(user), Some(&ok), &templates, false),
            ClaudeMdCleanup::Rewrite(user.to_string())
        );
        let middle = format!(
            "# Top\n\n<!-- BEGIN:nexus-managed -->{block}<!-- END:nexus-managed -->\n\n# Bottom\n"
        );
        assert_eq!(
            strip_claude_md(&middle, Some(&ok), &templates, false),
            ClaudeMdCleanup::Rewrite("# Top\n\n# Bottom\n".into())
        );
        // Without a lock record the block is kept unless --force.
        assert_eq!(
            strip_claude_md(&with_block(user), None, &templates, false),
            ClaudeMdCleanup::Keep
        );
        assert_eq!(
            strip_claude_md(&with_block(user), None, &templates, true),
            ClaudeMdCleanup::Rewrite(user.to_string())
        );
        // A locally edited block is kept unless --force.
        let locked = sha256_hex("\nsomething else\n");
        assert_eq!(
            strip_claude_md(&with_block(user), Some(&locked), &templates, false),
            ClaudeMdCleanup::Keep
        );
        assert_eq!(
            strip_claude_md(&with_block(user), Some(&locked), &templates, true),
            ClaudeMdCleanup::Rewrite(user.to_string())
        );
        // A modified bootstrap template: kept, removed with --force.
        let edited = format!("{template}\nextra line\n");
        assert_eq!(
            strip_claude_md(&with_block(&edited), Some(&ok), &templates, false),
            ClaudeMdCleanup::Rewrite(edited.clone())
        );
        assert_eq!(
            strip_claude_md(&with_block(&edited), Some(&ok), &templates, true),
            ClaudeMdCleanup::Remove
        );
        // --force on the bootstrap template keeps another tool's block.
        let next = "<!-- BEGIN:nextjs-agent-rules -->\nrules\n<!-- END:nextjs-agent-rules -->";
        let with_next = format!("{template}\n{next}\n");
        assert_eq!(
            strip_claude_md(&with_block(&with_next), Some(&ok), &templates, true),
            ClaudeMdCleanup::Rewrite(format!("{next}\n"))
        );
        assert_eq!(
            strip_claude_md(&with_block(&with_next), Some(&ok), &templates, false),
            ClaudeMdCleanup::Rewrite(with_next.clone())
        );
        // No block, plain user file: untouched.
        assert_eq!(
            strip_claude_md(user, None, &templates, true),
            ClaudeMdCleanup::Untouched
        );
    }

    #[test]
    fn test_strip_nexus_settings_only_schema_left() {
        let mut settings = serde_json::json!({
            "$schema": "s",
            "permissions": { "allow": ["mcp__nexus__kb_get"] },
            "includeCoAuthoredBy": false,
            "env": { "NEXUS_ROUTING_GUARD_AGENTS_PATH": "x" }
        });
        assert!(strip_nexus_settings(&mut settings, None, false, true));
        assert!(settings_only_schema(&settings));
        // Nothing of Nexus in it: untouched (includeCoAuthoredBy is the
        // operator's without other Nexus evidence).
        let mut user = serde_json::json!({ "includeCoAuthoredBy": true, "model": "x" });
        assert!(!strip_nexus_settings(&mut user, None, true, true));
    }

    #[test]
    fn test_strip_nexus_settings_keeps_operator_plugins() {
        // Switching away from Claude Code removes only the
        // plugin entries Nexus wrote, with and without --force.
        let lock = ccx::CcxLock {
            schema: 1,
            bundle: None,
            version: None,
            revision: None,
            compatibility: Default::default(),
            applied_at: String::new(),
            files: Default::default(),
            settings: Some(
                serde_json::from_value(serde_json::json!({
                    "managed_keys": ["enabledPlugins"],
                    "values": { "enabledPlugins": { "nexus@m": true, "edited@m": true } }
                }))
                .unwrap(),
            ),
            settings_owned: None,
            settings_legacy: None,
            claude_md_block_sha256: None,
            hooks: Default::default(),
            plugins: Default::default(),
        };
        let fresh = || {
            serde_json::json!({ "enabledPlugins": {
                "nexus@m": true, "edited@m": false, "mine@m": true
            }})
        };
        let mut settings = fresh();
        assert!(strip_nexus_settings(
            &mut settings,
            Some(&lock),
            false,
            true
        ));
        assert_eq!(
            settings["enabledPlugins"],
            serde_json::json!({ "edited@m": false, "mine@m": true })
        );
        let mut settings = fresh();
        assert!(strip_nexus_settings(&mut settings, Some(&lock), true, true));
        assert_eq!(
            settings["enabledPlugins"],
            serde_json::json!({ "mine@m": true })
        );
        // Only Nexus entries: the emptied map is removed.
        let mut settings = serde_json::json!({ "enabledPlugins": { "nexus@m": true } });
        assert!(strip_nexus_settings(
            &mut settings,
            Some(&lock),
            false,
            true
        ));
        assert!(settings.get("enabledPlugins").is_none());
    }

    #[test]
    fn test_strip_nexus_settings_nested_lock_values() {
        // A lock recording a dotted key's value nested (as some backends
        // send it) still identifies the Nexus entries.
        let lock = ccx::CcxLock {
            schema: 1,
            bundle: None,
            version: None,
            revision: None,
            compatibility: Default::default(),
            applied_at: String::new(),
            files: Default::default(),
            settings: Some(
                serde_json::from_value(serde_json::json!({
                    "managed_keys": ["permissions.deny", "statusLine"],
                    "values": {
                        "permissions": { "deny": ["Read(./.env)"] },
                        "statusLine": { "type": "command" }
                    }
                }))
                .unwrap(),
            ),
            settings_owned: None,
            settings_legacy: None,
            claude_md_block_sha256: None,
            hooks: Default::default(),
            plugins: Default::default(),
        };
        let mut settings = serde_json::json!({
            "permissions": { "deny": ["Read(./.env)", "Read(./mine)"] },
            "statusLine": { "type": "command" },
            "model": "x"
        });
        assert!(strip_nexus_settings(
            &mut settings,
            Some(&lock),
            false,
            true
        ));
        assert_eq!(
            settings,
            serde_json::json!({ "permissions": { "deny": ["Read(./mine)"] }, "model": "x" })
        );
    }

    #[test]
    fn test_strip_nexus_mcp_servers() {
        let mut mcp = serde_json::json!({
            "mcpServers": {
                "nexus": {},
                "nexus-local-tools": { "command": "nexus", "args": ["mcp-local", "--x"] },
                "task-master-ai": {}
            }
        });
        let plugins: BTreeMap<String, serde_json::Value> =
            [("task-master-ai".to_string(), serde_json::json!({}))].into();
        assert!(strip_nexus_mcp_servers(&mut mcp, &plugins, false));
        // A customized local-tools server stays without --force.
        assert_eq!(
            mcp,
            serde_json::json!({ "mcpServers": {
                "nexus-local-tools": { "command": "nexus", "args": ["mcp-local", "--x"] }
            }})
        );
        assert!(strip_nexus_mcp_servers(&mut mcp, &plugins, true));
        assert_eq!(mcp, serde_json::json!({}));
        assert!(!strip_nexus_mcp_servers(&mut mcp, &plugins, true));
    }

    /// A plugin server the operator redefined under the same name is
    /// theirs: kept without --force, removed with it.
    #[test]
    fn test_strip_keeps_a_replaced_plugin_server() {
        let rendered = serde_json::json!({ "command": "npx", "args": ["tm"], "env": {} });
        let plugins: BTreeMap<String, serde_json::Value> =
            [("task-master-ai".to_string(), rendered.clone())].into();
        let mine = serde_json::json!({ "command": "/opt/tm", "args": [] });
        let mut mcp = serde_json::json!({ "mcpServers": { "task-master-ai": mine.clone() } });
        assert!(!strip_nexus_mcp_servers(&mut mcp, &plugins, false));
        assert_eq!(mcp["mcpServers"]["task-master-ai"], mine);
        assert!(strip_nexus_mcp_servers(&mut mcp, &plugins, true));
        let mut mcp = serde_json::json!({ "mcpServers": { "task-master-ai": rendered } });
        assert!(strip_nexus_mcp_servers(&mut mcp, &plugins, false));
        assert_eq!(mcp, serde_json::json!({}));
    }

    #[test]
    fn test_kept_descendant_protects_its_subtree() {
        let dir = temp_dir("keep-descendant");
        put(&dir, ".opencode/node_modules/pkg/file", "kept\n");
        put(&dir, ".opencode/node_modules/other/x", "x\n");
        let mut c = ctx(false);
        c.keep.insert(".opencode/node_modules/pkg/file".into());
        let p = plan(&dir, Projection::OpenCode, &c);
        assert!(!p.actions.iter().any(
            |a| matches!(a, Action::RemoveDir { path, .. } if path == ".opencode/node_modules/")
        ));
        apply(&dir, &p, &c).unwrap();
        assert!(dir.join(".opencode/node_modules/pkg/file").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_customized_opencode_gitignore_is_kept() {
        let dir = temp_dir("oc-gitignore");
        put(&dir, ".opencode/.gitignore", "node_modules\nsecrets/\n");
        let report = run(&dir, Projection::OpenCode, &ctx(false));
        assert_eq!(
            kept(&report),
            vec![(".opencode/.gitignore".into(), KeepReason::Modified)]
        );
        assert!(is_generated_opencode_gitignore(
            "node_modules\npackage.json\nbun.lock\n.gitignore\n"
        ));
        assert!(!is_generated_opencode_gitignore("node_modules\n*.env\n"));
        let report = run(&dir, Projection::OpenCode, &ctx(true));
        assert!(removed(&report).iter().any(|p| p.starts_with(".opencode")));
        let _ = fs::remove_dir_all(&dir);
    }

    /// With a kept path the directory stays, but --force still removes the
    /// other modified Nexus files.
    #[test]
    fn test_force_removes_modified_files_when_the_directory_stays() {
        let dir = temp_dir("oc-force-modified");
        opencode_projection(&dir);
        let mut c = ctx(true);
        c.keep.insert(".opencode/commands/a.md".into());
        let report = run(&dir, Projection::OpenCode, &c);
        assert!(removed(&report).contains(&".opencode/commands/b.md".to_string()));
        assert!(dir.join(".opencode/commands/a.md").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_operator_opencode_json_without_evidence_is_untouched() {
        let dir = temp_dir("oc-json-operator");
        let mine = "{\"model\":\"dgx/x\",\"provider\":{\"dgx\":{}}}\n";
        put(&dir, "opencode.json", mine);
        let p = plan(&dir, Projection::OpenCode, &ctx(false));
        assert!(p.actions.is_empty(), "{:?}", p.actions);
        apply(&dir, &p, &ctx(false)).unwrap();
        assert_eq!(read(&dir, "opencode.json"), mine);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_edited_routing_file_is_kept_without_force() {
        let dir = temp_dir("routing-edited");
        let mut c = claude_ctx(false);
        c.add_known(".nexus/generated/agent-routing.json", "{\"actors\":[]}\n");
        c.add_known(
            ".nexus/generated/routing-catalog.json",
            "{\"model_routes\":[]}\n",
        );
        put(
            &dir,
            ".nexus/generated/agent-routing.json",
            "{\"actors\":[\"mine\"]}\n",
        );
        put(
            &dir,
            ".nexus/generated/routing-catalog.json",
            "{\"model_routes\":[]}\n",
        );
        let report = run(&dir, Projection::Claude, &c);
        assert!(removed(&report).contains(&".nexus/generated/routing-catalog.json".to_string()));
        assert!(kept(&report).contains(&(
            ".nexus/generated/agent-routing.json".to_string(),
            KeepReason::Modified
        )));
        let report = run(&dir, Projection::Claude, &claude_ctx(true));
        assert!(removed(&report).contains(&".nexus/generated/agent-routing.json".to_string()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_settings_containers_empty_before_stay() {
        let mut settings = serde_json::json!({ "permissions": { "allow": [] }, "hooks": {} });
        assert!(!strip_nexus_settings(&mut settings, None, false, true));
        assert_eq!(
            settings,
            serde_json::json!({ "permissions": { "allow": [] }, "hooks": {} })
        );
        let nexus = claude_render::BASELINE_MCP_PERMISSIONS[0];
        let mut settings = serde_json::json!({
            "permissions": { "allow": [nexus], "deny": [] }
        });
        assert!(strip_nexus_settings(&mut settings, None, false, true));
        // `allow` was emptied by the removal, `deny` was empty already.
        assert_eq!(
            settings,
            serde_json::json!({ "permissions": { "deny": [] } })
        );
    }

    #[test]
    fn test_edited_managed_settings_keep_their_lock_record() {
        let dir = temp_dir("lock-settings");
        let lock = ccx::CcxLock {
            schema: 1,
            bundle: None,
            version: None,
            revision: None,
            compatibility: Default::default(),
            applied_at: String::new(),
            files: Default::default(),
            settings: Some(
                serde_json::from_value(serde_json::json!({
                    "managed_keys": ["enabledPlugins"],
                    "values": { "enabledPlugins": { "nexus@m": true } }
                }))
                .unwrap(),
            ),
            settings_owned: None,
            settings_legacy: None,
            claude_md_block_sha256: None,
            hooks: Default::default(),
            plugins: Default::default(),
        };
        ccx::save_lock(&dir, ".nexus", &lock).unwrap();
        // Edited by the operator: kept without --force, with its record.
        put(
            &dir,
            ".claude/settings.json",
            "{\"enabledPlugins\":{\"nexus@m\":false,\"mine@m\":true}}\n",
        );
        let p = plan(&dir, Projection::Claude, &claude_ctx(false));
        match &p.lock_after {
            LockAfter::Save(kept) => assert!(kept.settings.is_some()),
            other => panic!("lock must be kept: {other:?}"),
        }
        apply(&dir, &p, &claude_ctx(false)).unwrap();
        // A later --force still knows the entry: only the operator's stays.
        run(&dir, Projection::Claude, &claude_ctx(true));
        assert_eq!(
            json(&dir, ".claude/settings.json"),
            serde_json::json!({ "enabledPlugins": { "mine@m": true } })
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_blank_claude_md_without_block_is_untouched() {
        for force in [false, true] {
            assert_eq!(
                strip_claude_md("\n", None, &[], force),
                ClaudeMdCleanup::Untouched
            );
        }
    }

    #[test]
    fn test_foreign_blocks_after_an_unclosed_one_are_found() {
        let content = "<!-- BEGIN:a -->\nopen\n<!-- BEGIN:b -->\nkeep\n<!-- END:b -->\n";
        assert_eq!(
            foreign_managed_blocks(content),
            vec!["<!-- BEGIN:b -->\nkeep\n<!-- END:b -->"]
        );
    }

    /// A later failure does not lose the records of files already removed;
    /// a record whose file still exists stays.
    #[test]
    fn test_interrupted_apply_prunes_completed_records() {
        let dir = temp_dir("partial");
        put(&dir, ".opencode/commands/a.md", CMD_A);
        fs::create_dir_all(dir.join(".opencode/commands/blocked.md")).unwrap();
        put(
            &dir,
            ".nexus/generated/pull-manifest.json",
            &serde_json::json!({
                ".opencode/commands/a.md": sha256_hex(CMD_A),
                ".opencode/commands/blocked.md": "x",
            })
            .to_string(),
        );
        let p = Plan {
            projection: Projection::OpenCode,
            actions: vec![
                Action::RemoveFile {
                    path: ".opencode/commands/a.md".into(),
                    note: "projection removed",
                },
                Action::RemoveFile {
                    path: ".opencode/commands/blocked.md".into(),
                    note: "projection removed",
                },
            ],
            lock_after: LockAfter::Untouched,
        };
        assert!(apply(&dir, &p, &ctx(false)).is_err());
        let records = super::super::pull::load_pull_manifest(&dir, ".nexus");
        assert!(!records.contains_key(".opencode/commands/a.md"));
        assert!(records.contains_key(".opencode/commands/blocked.md"));
        // Reapplying the same plan: the gone file counts as removed.
        fs::remove_dir(dir.join(".opencode/commands/blocked.md")).unwrap();
        let report = apply(&dir, &p, &ctx(false)).unwrap();
        assert!(report.removed.is_empty());
        assert!(super::super::pull::load_pull_manifest(&dir, ".nexus").is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_rewrite_replaces_the_file_and_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("replace");
        put(&dir, "f.json", "old\n");
        fs::set_permissions(dir.join("f.json"), fs::Permissions::from_mode(0o640)).unwrap();
        replace_file(&dir.join("f.json"), b"new\n").unwrap();
        assert_eq!(read(&dir, "f.json"), "new\n");
        let mode = fs::metadata(dir.join("f.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o640);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no temp file left");
        // An owner-only original stays owner-only.
        fs::set_permissions(dir.join("f.json"), fs::Permissions::from_mode(0o600)).unwrap();
        replace_file(&dir.join("f.json"), b"newer\n").unwrap();
        let mode = fs::metadata(dir.join("f.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_directory_left_empty_by_a_removed_subtree_goes() {
        let dir = temp_dir("oc-only-node-modules");
        put(&dir, ".opencode/node_modules/x/index.js", "x");
        run(&dir, Projection::OpenCode, &ctx(false));
        assert!(!dir.join(".opencode").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_print_report_does_not_panic() {
        let report = CleanupReport {
            removed: vec![(".opencode/x".into(), "projection removed")],
            rewritten: vec![(".mcp.json".into(), "Nexus MCP servers removed")],
            kept: vec![(".opencode/y".into(), KeepReason::Modified)],
        };
        print_report(
            &report,
            Projection::OpenCode,
            Some(("opencode", "claude-cli")),
        );
        print_report(&report, Projection::Claude, None);
        let kept_only = CleanupReport {
            kept: report.kept.clone(),
            ..Default::default()
        };
        print_report(&kept_only, Projection::OpenCode, None);
        print_report(&CleanupReport::default(), Projection::Claude, None);
    }
}
