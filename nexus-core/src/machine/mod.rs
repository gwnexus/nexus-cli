//! Machine identity module.
//!
//! Generates and persists a unique machine identifier at
//! `~/.config/nexus/machine.toml`. The ID is a UUID v4 created on first use
//! and reused for the lifetime of the installation.
//!
//! This ID is sent with session-related API calls to correlate work across
//! sessions to a specific development machine.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

use crate::Error;

/// Stored machine identity.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineIdentity {
    /// Unique machine identifier (UUID v4).
    pub machine_id: String,
}

impl MachineIdentity {
    /// Returns the machine identity file path: `~/.config/nexus/machine.toml`.
    pub fn path() -> Result<PathBuf, Error> {
        let home = dirs::home_dir()
            .ok_or_else(|| Error::Config("unable to determine home directory".to_string()))?;
        Ok(home.join(".config").join("nexus").join("machine.toml"))
    }

    /// Load or create the machine identity.
    ///
    /// If the file exists, loads and returns the stored ID.
    /// If the file does not exist, generates a new UUID v4 and persists it.
    pub fn load_or_create() -> Result<Self, Error> {
        Self::load_or_create_at(&Self::path()?)
    }

    fn load_or_create_at(path: &Path) -> Result<Self, Error> {
        if !path.exists() {
            let id = Uuid::new_v4().to_string();
            let content = toml::to_string_pretty(&Self {
                machine_id: id.clone(),
            })?;
            // Complete under its own name first, then published only if no
            // other process was faster: both use the identity on disk.
            let own = path.with_extension(format!("{id}.tmp"));
            crate::fsutil::write_private_atomic(&own, content.as_bytes())?;
            let published = std::fs::hard_link(&own, path);
            let _ = std::fs::remove_file(&own);
            if published.is_err() && !path.exists() {
                // A file system without hard links.
                crate::fsutil::write_private_atomic(path, content.as_bytes())?;
            }
        }
        Ok(toml::from_str(&std::fs::read_to_string(path)?)?)
    }

    /// Load the machine identity from disk.
    /// Returns `None` if the file does not exist.
    pub fn load() -> Result<Option<Self>, Error> {
        let path = Self::path()?;
        if !path.exists() {
            return Ok(None);
        }
        let content = std::fs::read_to_string(&path)?;
        let identity: MachineIdentity = toml::from_str(&content)?;
        Ok(Some(identity))
    }

    /// Save the machine identity to disk with restrictive permissions (0600 on Unix).
    pub fn save(&self) -> Result<(), Error> {
        let content = toml::to_string_pretty(self)?;
        crate::fsutil::write_private_atomic(&Self::path()?, content.as_bytes())?;
        Ok(())
    }

    /// Returns the machine ID string.
    pub fn id(&self) -> &str {
        &self.machine_id
    }
}

/// Resolve the machine ID, creating it if necessary.
///
/// This is the primary entry point for consumers. Always returns a valid
/// machine ID string.
pub fn resolve_machine_id() -> Result<String, Error> {
    let identity = MachineIdentity::load_or_create()?;
    Ok(identity.machine_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_concurrent_first_starts_share_one_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nexus/machine.toml");
        let go = std::sync::Barrier::new(8);
        let ids: std::collections::BTreeSet<String> = std::thread::scope(|s| {
            let all: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        go.wait();
                        MachineIdentity::load_or_create_at(&path)
                            .unwrap()
                            .machine_id
                    })
                })
                .collect();
            all.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(ids.len(), 1, "{ids:?}");
        let left = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(left, 1, "a temporary file stayed");
    }
}
