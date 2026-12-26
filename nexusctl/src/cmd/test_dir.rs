//! A temporary directory for tests that is removed when it goes out of
//! scope, also after a failed assertion.

use std::path::{Path, PathBuf};

pub(crate) struct TestDir {
    path: PathBuf,
    _guard: tempfile::TempDir,
}

impl TestDir {
    pub(crate) fn new(name: &str) -> Self {
        let guard = tempfile::Builder::new()
            .prefix(&format!("nexus-{name}-"))
            .tempdir()
            .unwrap();
        Self {
            path: guard.path().canonicalize().unwrap(),
            _guard: guard,
        }
    }
}

impl std::ops::Deref for TestDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}
