//! Finalizing a release file.

use super::{ReleaseMeta, ReleaseWriter};
use crate::error::{Error, Result};
use crate::store::conn::pragma_text;
use diesel::connection::SimpleConnection;
#[cfg(unix)]
use std::fs::File;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};

/// A release file whose finalize steps all succeeded.
#[derive(Debug)]
pub struct FinalizedRelease {
    path: PathBuf,
    meta: ReleaseMeta,
}

impl FinalizedRelease {
    /// Path of the finalized file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Identity written into the file.
    pub fn meta(&self) -> &ReleaseMeta {
        &self.meta
    }
}

pub(crate) fn finalize(writer: ReleaseWriter) -> Result<FinalizedRelease> {
    let ReleaseWriter {
        mut conn,
        path,
        meta,
        ..
    } = writer;
    conn.batch_execute("ANALYZE")?;
    conn.batch_execute("PRAGMA journal_mode = DELETE")?;
    // SQLite reports a refused change in the result row, not as an error.
    let mode = pragma_text(&mut conn, "journal_mode")?;
    if mode != "delete" {
        return Err(Error::Constraint(format!(
            "journal_mode is {mode}, expected delete"
        )));
    }
    drop(conn);
    sync_file(&path)?;
    #[cfg(unix)]
    sync_dir(&path)?;
    Ok(FinalizedRelease { path, meta })
}

fn sync_file(path: &Path) -> Result<()> {
    #[cfg(test)]
    if FAIL_FILE_SYNC.with(|flag| flag.get()) {
        return Err(Error::Io(std::io::Error::other("file sync failed")));
    }
    let file = OpenOptions::new().write(true).open(path)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(unix)]
fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(test)]
    if FAIL_DIR_SYNC.with(|flag| flag.get()) {
        return Err(Error::Io(std::io::Error::other("directory sync failed")));
    }
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
thread_local! {
    static FAIL_FILE_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FAIL_DIR_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{ReleaseId, RunId};
    use crate::writer::ReleaseMeta;

    fn writer(dir: &tempfile::TempDir) -> ReleaseWriter {
        ReleaseWriter::create(
            &dir.path().join("r1.ggr"),
            &ReleaseMeta {
                release_id: ReleaseId::new(),
                run_id: RunId::new(),
                collection_key: "demo".into(),
                release_key: "r1".into(),
                manifest_sha256: "abc".into(),
            },
        )
        .unwrap()
    }

    #[test]
    fn failed_file_sync_returns_no_finalized_release() {
        let dir = tempfile::TempDir::new().unwrap();
        FAIL_FILE_SYNC.with(|flag| flag.set(true));
        let result = writer(&dir).finalize();
        FAIL_FILE_SYNC.with(|flag| flag.set(false));
        assert!(result.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn failed_directory_sync_returns_no_finalized_release() {
        let dir = tempfile::TempDir::new().unwrap();
        FAIL_DIR_SYNC.with(|flag| flag.set(true));
        let result = writer(&dir).finalize();
        FAIL_DIR_SYNC.with(|flag| flag.set(false));
        assert!(result.is_err());
    }
}
