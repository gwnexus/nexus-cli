//! The workspace fork a workspace was last synced with (`nexus pull`, or
//! the last `nexus push`): its id and content revision, kept in local,
//! git-excluded state. `nexus push` sends it so the backend refuses a push
//! when the fork was changed in the meantime (in the hub or by a push from
//! another machine) instead of overwriting that change.

use std::fs;
use std::path::Path;

use nexus_core::api::WorkspacePushBase;
use serde::{Deserialize, Serialize};

pub(crate) const FORK_BASE: &str = ".nexus/workspace-base.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    project_id: String,
    fork_id: String,
    revision: String,
}

/// The recorded base for `project_id`. `Ok(None)` when none is recorded or
/// it belongs to another project; an error when the file cannot be read.
pub(crate) fn load(
    workspace: &Path,
    project_id: &str,
) -> anyhow::Result<Option<WorkspacePushBase>> {
    let path = workspace.join(FORK_BASE);
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => anyhow::bail!("could not read {FORK_BASE}: {e}"),
    };
    let record: Record = serde_json::from_str(&raw)
        .map_err(|e| anyhow::anyhow!("{FORK_BASE} cannot be parsed ({e})"))?;
    Ok(
        (record.project_id == project_id).then_some(WorkspacePushBase {
            fork_id: record.fork_id,
            revision: record.revision,
        }),
    )
}

/// Record the fork the workspace is now synced with. Without an id or a
/// revision (no fork, or a backend that does not send revisions) the
/// recorded base is removed, so no outdated base is sent later.
pub(crate) fn record(
    workspace: &Path,
    project_id: &str,
    fork_id: Option<&str>,
    revision: Option<&str>,
) -> anyhow::Result<()> {
    let path = workspace.join(FORK_BASE);
    let (Some(fork_id), Some(revision)) = (fork_id, revision) else {
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(anyhow::anyhow!("could not remove {FORK_BASE}: {e}"))
            }
            _ => Ok(()),
        };
    };
    let record = Record {
        project_id: project_id.to_string(),
        fork_id: fork_id.to_string(),
        revision: revision.to_string(),
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    super::shadow::ensure_git_excluded_in(workspace, &[FORK_BASE], "Nexus workspace state");
    let content = serde_json::to_string_pretty(&record)? + "\n";
    nexus_core::fsutil::write_private_atomic(&path, content.as_bytes())
        .map_err(|e| anyhow::anyhow!("could not write {FORK_BASE}: {e}"))
}

/// [`record`] for a pull or push that already succeeded: a failed write
/// is reported, not an error (the next push then goes without a base).
pub(crate) fn record_or_warn(
    workspace: &Path,
    project_id: &str,
    fork_id: Option<&str>,
    revision: Option<&str>,
) {
    if let Err(e) = record(workspace, project_id, fork_id, revision) {
        println!("   {} {e}", console::style("!").yellow());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_base_round_trip_and_project_scope() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        assert_eq!(load(ws, "p1").unwrap(), None);
        record(ws, "p1", Some("f1"), Some("r1")).unwrap();
        assert_eq!(
            load(ws, "p1").unwrap(),
            Some(WorkspacePushBase {
                fork_id: "f1".into(),
                revision: "r1".into()
            })
        );
        // Another project's base is not sent.
        assert_eq!(load(ws, "p2").unwrap(), None);
        // No revision (older backend): the base goes.
        record(ws, "p1", Some("f2"), None).unwrap();
        assert!(!ws.join(FORK_BASE).exists());
        record(ws, "p1", None, None).unwrap();
    }

    #[test]
    fn test_unreadable_base_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(".nexus")).unwrap();
        fs::write(dir.path().join(FORK_BASE), "not json").unwrap();
        assert!(load(dir.path(), "p").is_err());
    }
}
