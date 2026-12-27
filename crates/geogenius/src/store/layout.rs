//! Paths under a catalog root.

use crate::error::Result;
use crate::ids::RunId;
use crate::uri::file_uri;
use std::path::{Path, PathBuf};

/// Where a cache keeps the object with this digest.
pub(crate) fn cache_object(cache: &Path, sha256: &str) -> PathBuf {
    cache.join("sha256").join(sha256)
}

/// The error with the path it is about, which the system's own message leaves out.
pub(crate) fn at(path: &Path, error: std::io::Error) -> std::io::Error {
    std::io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

/// A catalog directory and its artifact cache.
#[derive(Clone, Debug)]
pub struct Layout {
    pub root: PathBuf,
    pub cache: PathBuf,
}

impl Layout {
    pub fn new(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref();
        // Refuses exactly the paths SQLite could not be given later.
        file_uri(root, "")?;
        let root = root.to_path_buf();
        let cache = root.join("cache");
        Ok(Self { root, cache })
    }

    pub fn with_cache(mut self, dir: impl AsRef<Path>) -> Self {
        self.cache = dir.as_ref().to_path_buf();
        self
    }

    pub fn registry_path(&self) -> PathBuf {
        self.root.join("registry.db")
    }

    pub fn data_path(&self, run_id: &RunId) -> PathBuf {
        self.root.join("data").join(format!("{run_id}.ggr"))
    }

    pub fn work_dir(&self, run_id: &RunId) -> PathBuf {
        self.root.join("work").join(run_id.to_string())
    }

    pub fn staging_path(&self, run_id: &RunId) -> PathBuf {
        self.work_dir(run_id).join("staging.db")
    }

    pub fn artifact_copy_path(&self, run_id: &RunId, n: usize) -> PathBuf {
        self.work_dir(run_id).join("artifacts").join(n.to_string())
    }

    pub fn lock_path(&self, run_id: &RunId) -> PathBuf {
        self.root.join("locks").join(format!("{run_id}.lock"))
    }

    pub fn cache_object_path(&self, sha256: &str) -> PathBuf {
        cache_object(&self.cache, sha256)
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [
            self.root.clone(),
            self.root.join("data"),
            self.root.join("work"),
            self.root.join("locks"),
            self.cache.join("sha256"),
        ] {
            std::fs::create_dir_all(&dir).map_err(|error| at(&dir, error))?;
        }
        Ok(())
    }
}
