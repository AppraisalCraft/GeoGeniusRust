//! Holding release files while they are read, and deleting what nobody needs.

use super::publication::{ReleaseInfo, load_release, published};
use super::runs::{RunStatus, load_run, parse_id, record_failure};
use super::{Catalog, display_all, display_one};
use crate::error::{Error, Result};
use crate::ids::{ReleaseId, RunId};
use crate::store::lock::{
    ShareGuard, is_free, is_live, lock_shared, lock_shared_existing, try_lock_exclusive,
};
use crate::test_hooks::{crash_point, point};
use crate::writer::ArtifactOrigin;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Integer, Nullable, Text};
use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// What an importer that died is recorded as having failed with.
pub(super) const ABANDONED: &str = "executor process terminated before recording an outcome";

/// A completed release whose file cannot be deleted while this exists.
#[derive(Debug)]
pub struct ReleasePin {
    info: ReleaseInfo,
    path: PathBuf,
    _lock: Option<ShareGuard>,
}

impl ReleasePin {
    pub fn info(&self) -> &ReleaseInfo {
        &self.info
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// What garbage collection did, or would do.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct GcPlan {
    #[serde(serialize_with = "display_all")]
    pub release_files: Vec<PathBuf>,
    #[serde(serialize_with = "display_all")]
    pub work_dirs: Vec<PathBuf>,
    /// Runs whose importer died, recorded as failed.
    pub abandoned_runs: Vec<RunId>,
    /// Runs left alone because someone is importing or reading them.
    pub in_use: Vec<RunId>,
}

/// Which release to look at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReleaseSelector {
    /// The published release of a collection.
    Published(String),
    Release(ReleaseId),
}

/// One source file of a release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ReleaseArtifact {
    pub logical_name: String,
    pub source_key: String,
    pub source_release_key: String,
    pub url: Option<String>,
    pub operator_supplied: bool,
    pub format: String,
    pub cache_key: Option<String>,
    pub required: bool,
    pub expected_sha256: String,
    pub expected_bytes: i64,
    pub observed_sha256: Option<String>,
    pub observed_bytes: Option<i64>,
    pub validated_at: Option<String>,
    pub origin: Option<ArtifactOrigin>,
    /// Where the cache keeps the file, or would.
    #[serde(serialize_with = "display_one")]
    pub path: PathBuf,
    pub present: bool,
}

/// What `clean_up` did for one run.
#[derive(Default)]
pub(super) struct CleanedUp {
    pub in_use: bool,
    pub abandoned: bool,
    pub work_dir: Option<PathBuf>,
    pub release_file: Option<PathBuf>,
}

impl Catalog {
    /// Pin the release a collection serves. `None` when it serves none.
    pub fn pin_published(&self, collection: &str) -> Result<Option<ReleasePin>> {
        // Retention never retires the published release, so a second look nearly always
        // settles it.
        for _ in 0..3 {
            let Some(info) = self.read(|conn| published(conn, collection))? else {
                return Ok(None);
            };
            point("pin.after_pointer_read");
            match self.pin(info) {
                Err(Error::ReleaseRetired { .. }) => {}
                pinned => return pinned.map(Some),
            }
        }
        Err(Error::Constraint(format!(
            "the published release of {collection} kept being retired while it was opened"
        )))
    }

    /// Pin a completed release, published or not.
    pub fn pin_release(&self, release_id: &ReleaseId) -> Result<ReleasePin> {
        let info = self.read(|conn| load_release(conn, release_id))?;
        self.pin(info)
    }

    /// Lock first, then make sure the release was not retired before the lock was held.
    /// No registry transaction is open while this waits.
    fn pin(&self, info: ReleaseInfo) -> Result<ReleasePin> {
        let run_id = info.readable()?;
        let lock_path = self.layout().lock_path(&run_id);
        let lock = if self.read_only {
            lock_shared_existing(&lock_path)?
        } else {
            Some(lock_shared(&lock_path)?)
        };
        let info = self.read(|conn| load_release(conn, &info.id))?;
        if info.readable()? != run_id {
            return Err(Error::Constraint(format!(
                "release {} changed while it was opened",
                info.id
            )));
        }
        Ok(ReleasePin {
            path: self.layout().data_path(&run_id),
            info,
            _lock: lock,
        })
    }

    /// Delete what failed, abandoned, finished and retired runs left behind. Files that the
    /// registry does not know are left alone.
    pub fn gc(&self) -> Result<GcPlan> {
        self.writable()?;
        let mut done = GcPlan::default();
        for (run_id, _) in self.leftovers()? {
            let cleaned = self.clean_up(&run_id)?;
            if cleaned.in_use {
                done.in_use.push(run_id);
            }
            if cleaned.abandoned {
                done.abandoned_runs.push(run_id);
            }
            done.work_dirs.extend(cleaned.work_dir);
            done.release_files.extend(cleaned.release_file);
        }
        Ok(done)
    }

    /// What `gc` would do now.
    pub fn plan_gc(&self) -> Result<GcPlan> {
        let mut plan = GcPlan::default();
        let mut free = HashSet::new();
        for (run_id, _) in self.leftovers()? {
            if is_free(&self.layout().lock_path(&run_id))? {
                free.insert(run_id);
            }
        }
        // Read again, because a run may have finished between the first look and its lock.
        for (run_id, run) in self.leftovers()? {
            if !free.contains(&run_id) {
                plan.in_use.push(run_id);
                continue;
            }
            if !run.terminal {
                plan.abandoned_runs.push(run_id);
            }
            plan.work_dirs.extend(run.work_dir);
            plan.release_files.extend(run.release_file);
        }
        Ok(plan)
    }

    /// Runs with something to clean up, oldest first.
    fn leftovers(&self) -> Result<Vec<(RunId, Leftover)>> {
        #[derive(QueryableByName)]
        struct Row {
            #[diesel(sql_type = Text)]
            id: String,
            #[diesel(sql_type = Text)]
            status: String,
            #[diesel(sql_type = Integer)]
            kept: i32,
        }
        let rows: Vec<Row> = self.read(|conn| {
            Ok(diesel::sql_query(
                "SELECT import_run.id, import_run.status,
                    (release.run_id IS import_run.id AND release.status = 'completed'
                        AND release.retired_at IS NULL) AS kept
                 FROM import_run JOIN release ON release.id = import_run.release_id
                 ORDER BY import_run.started_at, import_run.id",
            )
            .load(conn)?)
        })?;
        let mut found = Vec::new();
        for row in rows {
            let run_id: RunId = parse_id(&row.id)?;
            let exists = |path: PathBuf| path.exists().then_some(path);
            let run = Leftover {
                terminal: row.status.parse::<RunStatus>()?.is_terminal(),
                work_dir: exists(self.layout().work_dir(&run_id)),
                release_file: exists(self.layout().data_path(&run_id)).filter(|_| row.kept == 0),
            };
            if !run.terminal || run.work_dir.is_some() || run.release_file.is_some() {
                found.push((run_id, run));
            }
        }
        Ok(found)
    }

    /// The one place that deletes a run's files. Holding the run's lock proves that nobody
    /// is importing or reading it; what may go is then decided from a fresh registry read.
    pub(super) fn clean_up(&self, run_id: &RunId) -> Result<CleanedUp> {
        let mut done = CleanedUp::default();
        let Some(_lock) = try_lock_exclusive(&self.layout().lock_path(run_id))? else {
            done.in_use = true;
            return Ok(done);
        };
        point("cleanup.after_lock");
        let keep_file;
        (done.abandoned, keep_file) = self.write(|conn| {
            let run = load_run(conn, run_id)?;
            let abandoned = !run.status.parse::<RunStatus>()?.is_terminal();
            if abandoned {
                record_failure(conn, run_id, ABANDONED)?;
            }
            let release = load_release(conn, &parse_id(&run.release_id)?)?;
            Ok((abandoned, release.readable().ok() == Some(*run_id)))
        })?;
        let work_dir = self.layout().work_dir(run_id);
        if work_dir.exists() {
            match std::fs::remove_dir_all(&work_dir) {
                Ok(()) => done.work_dir = Some(work_dir),
                Err(error) => done.in_use = still_open(error)?,
            }
        }
        crash_point("cleanup.after_work_dir");
        let file = self.layout().data_path(run_id);
        if !keep_file && file.exists() {
            match std::fs::remove_file(&file) {
                Ok(()) => done.release_file = Some(file),
                Err(error) => done.in_use = still_open(error)?,
            }
        }
        Ok(done)
    }

    /// Whether a run that is not finished has nobody working on it.
    pub(super) fn is_dead(&self, run_id: &RunId) -> Result<bool> {
        Ok(!is_live(&self.layout().lock_path(run_id))?)
    }

    /// The source files of a release, by logical name. What was observed of them is shown only
    /// once the release is completed, because until then it belongs to an attempt.
    pub fn release_artifacts(&self, release: &ReleaseSelector) -> Result<Vec<ReleaseArtifact>> {
        let (completed, rows): (bool, Vec<ArtifactRow>) = self.read(|conn| {
            let release = match release {
                ReleaseSelector::Release(id) => load_release(conn, id)?,
                ReleaseSelector::Published(collection) => {
                    published(conn, collection)?.ok_or_else(|| {
                        Error::NotFound(format!("collection {collection} has no published release"))
                    })?
                }
            };
            // A release that is not completed has no run of its own yet.
            let rows = diesel::sql_query(
                "SELECT * FROM import_run_artifact WHERE run_id = ifnull(
                    (SELECT run_id FROM release WHERE id = ?1),
                    (SELECT id FROM import_run WHERE release_id = ?1 ORDER BY attempt DESC LIMIT 1))
                 ORDER BY logical_name",
            )
            .bind::<Text, _>(release.id.to_string())
            .load(conn)?;
            Ok((release.run_id.is_some(), rows))
        })?;
        rows.into_iter()
            .map(|mut row| {
                if !completed {
                    row.observed_sha256 = None;
                    row.observed_bytes = None;
                    row.validated_at = None;
                    row.origin = None;
                }
                let path = self.layout().cache_object_path(&row.expected_sha256);
                Ok(ReleaseArtifact {
                    logical_name: row.logical_name,
                    source_key: row.source_key,
                    source_release_key: row.source_release_key,
                    url: row.url,
                    operator_supplied: row.operator_supplied != 0,
                    format: row.format,
                    cache_key: row.cache_key,
                    required: row.required != 0,
                    expected_sha256: row.expected_sha256,
                    expected_bytes: row.expected_bytes,
                    observed_sha256: row.observed_sha256,
                    observed_bytes: row.observed_bytes,
                    validated_at: row.validated_at,
                    origin: row.origin.map(|origin| origin.parse()).transpose()?,
                    present: path.is_file(),
                    path,
                })
            })
            .collect()
    }

    /// Where a source file of a release is, when the cache still has it.
    pub fn artifact_path(&self, release: &ReleaseSelector, logical_name: &str) -> Result<PathBuf> {
        let artifact = self
            .release_artifacts(release)?
            .into_iter()
            .find(|artifact| artifact.logical_name == logical_name)
            .ok_or_else(|| {
                Error::NotFound(format!("the release has no artifact {logical_name}"))
            })?;
        if !artifact.present {
            return Err(Error::NotFound(format!(
                "artifact {logical_name} with sha256 {} is not in the cache at {}",
                artifact.expected_sha256,
                artifact.path.display()
            )));
        }
        Ok(artifact.path)
    }
}

/// Windows refuses to delete a file that a program outside this library has open.
fn still_open(error: std::io::Error) -> Result<bool> {
    match error.kind() {
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ResourceBusy => Ok(true),
        _ => Err(error.into()),
    }
}

struct Leftover {
    terminal: bool,
    work_dir: Option<PathBuf>,
    release_file: Option<PathBuf>,
}

#[derive(QueryableByName)]
struct ArtifactRow {
    #[diesel(sql_type = Text)]
    logical_name: String,
    #[diesel(sql_type = Text)]
    source_key: String,
    #[diesel(sql_type = Text)]
    source_release_key: String,
    #[diesel(sql_type = Nullable<Text>)]
    url: Option<String>,
    #[diesel(sql_type = Integer)]
    operator_supplied: i32,
    #[diesel(sql_type = Text)]
    format: String,
    #[diesel(sql_type = Nullable<Text>)]
    cache_key: Option<String>,
    #[diesel(sql_type = Integer)]
    required: i32,
    #[diesel(sql_type = Text)]
    expected_sha256: String,
    #[diesel(sql_type = BigInt)]
    expected_bytes: i64,
    #[diesel(sql_type = Nullable<Text>)]
    observed_sha256: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    observed_bytes: Option<i64>,
    #[diesel(sql_type = Nullable<Text>)]
    validated_at: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    origin: Option<String>,
}
