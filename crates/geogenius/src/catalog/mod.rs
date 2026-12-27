//! A catalog directory: the registry, its runs and its releases.

mod check;
mod definitions;
mod pins;
mod publication;
mod runs;

pub use check::CheckReport;
pub use pins::{GcPlan, ReleaseArtifact, ReleasePin, ReleaseSelector};
pub use publication::{PublishOutcome, ReleaseInfo, RetireOutcome, RollbackOutcome};
pub use runs::{
    AwaitOutcome, Candidate, CandidateError, DEFAULT_WAIT, Finished, RunGuard, RunInfo, RunStatus,
    Wait,
};

use crate::error::{Error, Result};
use crate::store::conn::{open_registry, open_registry_read_only};
use crate::store::layout::Layout;
use diesel::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// An open catalog. Share it between threads by reference, or clone it: clones use the same
/// registry connection.
#[derive(Clone)]
pub struct Catalog {
    layout: Layout,
    registry: Arc<Mutex<SqliteConnection>>,
    read_only: bool,
}

impl Catalog {
    /// Open the catalog in `root`, creating it when it does not exist.
    pub fn open(root: impl AsRef<Path>) -> Result<Catalog> {
        Self::open_with(Layout::new(root)?)
    }

    /// Open a catalog whose artifact cache is somewhere else.
    pub fn open_with(layout: Layout) -> Result<Catalog> {
        let registry = Arc::new(Mutex::new(open_registry(&layout)?));
        Ok(Catalog {
            layout,
            registry,
            read_only: false,
        })
    }

    /// Open an existing catalog to look at it. Nothing under `root` is created or changed,
    /// and every method that would change something returns `Error::ReadOnly`.
    pub fn inspect(root: impl AsRef<Path>) -> Result<Catalog> {
        Self::inspect_with(Layout::new(root)?)
    }

    /// `inspect` a catalog whose artifact cache is somewhere else.
    pub fn inspect_with(layout: Layout) -> Result<Catalog> {
        let registry = open_registry_read_only(&layout)
            .map_err(recovery)?
            .ok_or_else(|| {
                Error::NotFound(format!("there is no catalog in {}", layout.root.display()))
            })?;
        Ok(Catalog {
            layout,
            registry: Arc::new(Mutex::new(registry)),
            read_only: true,
        })
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// The registry connection. A panic elsewhere cannot leave a transaction half done,
    /// because Diesel rolls it back, so a poisoned lock is still usable.
    fn registry(&self) -> MutexGuard<'_, SqliteConnection> {
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn writable(&self) -> Result<()> {
        if self.read_only {
            Err(Error::ReadOnly)
        } else {
            Ok(())
        }
    }

    /// Run `f` against one consistent state of the registry.
    fn read<T>(&self, f: impl FnOnce(&mut SqliteConnection) -> Result<T>) -> Result<T> {
        let result = self.registry().transaction(f);
        if self.read_only {
            result.map_err(recovery)
        } else {
            result
        }
    }

    /// Run `f` in one `BEGIN IMMEDIATE` transaction. An error rolls everything back.
    fn write<T>(&self, f: impl FnOnce(&mut SqliteConnection) -> Result<T>) -> Result<T> {
        self.writable()?;
        self.registry().immediate_transaction(f)
    }
}

/// Paths as they are shown to people. JSON has no way to write one that is not Unicode.
fn display_one<S: serde::Serializer>(path: &Path, to: S) -> std::result::Result<S::Ok, S::Error> {
    to.collect_str(&path.display())
}

fn display_all<S: serde::Serializer>(
    paths: &[PathBuf],
    to: S,
) -> std::result::Result<S::Ok, S::Error> {
    to.collect_seq(paths.iter().map(|path| path.display().to_string()))
}

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

/// A read-only connection asks to write only when a crash left a journal to roll back.
/// Diesel passes on SQLite's message but not its extended code.
fn recovery(error: Error) -> Error {
    match &error {
        Error::Sqlite(diesel::result::Error::DatabaseError(_, info))
            if info.message() == "attempt to write a readonly database" =>
        {
            Error::RecoveryRequired
        }
        _ => error,
    }
}
