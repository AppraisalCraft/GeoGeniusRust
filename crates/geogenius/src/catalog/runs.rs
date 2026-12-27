//! Import runs: registering a candidate, advancing it, and ending it.

use super::pins::ABANDONED;
use super::publication::{ReleaseInfo, find_release, load_release, move_pointer};
use super::{Catalog, definitions, invalid};
use crate::error::{Error, Result};
use crate::ids::{ReleaseId, RunId};
use crate::keys::{require_non_blank, validate_file_name, validate_key};
use crate::store::lock::{ExclusiveGuard, try_lock_exclusive};
use crate::test_hooks::{crash_point, point};
use crate::uri::file_uri;
use crate::verify::{ReleaseSummary, inspect_release};
use crate::writer::{
    ArtifactObservation, FinalizedRelease, ReleaseMeta, SourceInput, canonical_json, scalar_i64,
    utc_now,
};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Integer, Nullable, Text};
use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{Duration, Instant};

/// Why a candidate was refused. Nothing is written when one is.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CandidateError {
    #[error("the release is completed, published, retired or part of the publication history")]
    Protected,
    #[error("the release exists but has no import run")]
    OrphanCandidate,
    #[error("import run {run_id} is still working on this release")]
    LiveImport { run_id: RunId },
    #[error("import run {run_id} died without recording an outcome; retry it")]
    Abandoned { run_id: RunId },
    #[error("import run {run_id} failed; retry it")]
    Failed { run_id: RunId },
    #[error("import run {run_id} failed with a different manifest; retry it")]
    ManifestChanged { run_id: RunId },
    #[error("a source definition cannot change: {what} differs from the one already registered")]
    SourceDefinitionChanged { what: String },
    #[error("the manifest names another collection or release than the run")]
    CandidateMismatch,
    #[error("no such import run")]
    NotFound,
    #[error("the run is not the latest attempt at its release")]
    NotLatestAttempt,
    #[error("the run has not failed")]
    NotFailed,
}

/// A release to import, with the exact manifest it is built from.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub collection_key: String,
    pub collection_name: Option<String>,
    pub description: Option<String>,
    pub release_key: String,
    pub manifest_json: String,
    pub manifest_sha256: String,
    pub source_date: Option<String>,
    pub sources: Vec<SourceInput>,
}

impl Candidate {
    pub(super) fn validate(&self) -> Result<()> {
        validate_key(&self.collection_key, "collection key")?;
        validate_file_name(&self.collection_key, "collection key")?;
        validate_file_name(&self.release_key, "release key")?;
        require_non_blank(&self.manifest_sha256, "manifest sha256")?;
        json_object(Some(&self.manifest_json)).map_err(|error| invalid(error.to_string()))?;
        let mut names = BTreeSet::new();
        for source in &self.sources {
            require_non_blank(&source.source_key, "source key")?;
            require_non_blank(&source.provider, "provider")?;
            require_non_blank(&source.license, "license")?;
            require_non_blank(&source.release_key, "source release key")?;
            for artifact in &source.artifacts {
                validate_file_name(&artifact.logical_name, "logical name")?;
                if artifact.bytes < 1 {
                    return Err(invalid("artifact bytes must be at least 1"));
                }
                if !names.insert(&artifact.logical_name) {
                    return Err(invalid(format!(
                        "logical name {} is used twice",
                        artifact.logical_name
                    )));
                }
            }
        }
        Ok(())
    }
}

/// A run's phase, or how it ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RunStatus {
    Pending,
    Downloading,
    Validating,
    Staging,
    Normalizing,
    Relating,
    Indexing,
    Verifying,
    Publishing,
    Completed,
    Failed,
}

impl RunStatus {
    /// Every status, with the phases first and in order.
    const ALL: [(RunStatus, &'static str); 11] = [
        (Self::Pending, "pending"),
        (Self::Downloading, "downloading"),
        (Self::Validating, "validating"),
        (Self::Staging, "staging"),
        (Self::Normalizing, "normalizing"),
        (Self::Relating, "relating"),
        (Self::Indexing, "indexing"),
        (Self::Verifying, "verifying"),
        (Self::Publishing, "publishing"),
        (Self::Completed, "completed"),
        (Self::Failed, "failed"),
    ];

    pub fn as_str(self) -> &'static str {
        Self::ALL[self as usize].1
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed)
    }

    /// The phase after this one. Only finishing and failing reach the terminal statuses.
    fn next_phase(self) -> Option<RunStatus> {
        let (next, _) = *Self::ALL.get(self as usize + 1)?;
        (!next.is_terminal()).then_some(next)
    }
}

impl fmt::Display for RunStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl serde::Serialize for RunStatus {
    fn serialize<S: serde::Serializer>(&self, to: S) -> std::result::Result<S::Ok, S::Error> {
        to.serialize_str(self.as_str())
    }
}

impl FromStr for RunStatus {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        Self::ALL
            .iter()
            .find(|(_, text)| *text == value)
            .map(|(status, _)| *status)
            .ok_or_else(|| invalid(format!("unknown import phase {value}")))
    }
}

/// The right to work on one run. Holds the run's lock until dropped; dropping it before the
/// run has an outcome abandons the run.
#[derive(Debug)]
pub struct RunGuard {
    root: PathBuf,
    release_path: PathBuf,
    work_dir: PathBuf,
    meta: ReleaseMeta,
    attempt: i32,
    _lock: ExclusiveGuard,
}

impl RunGuard {
    pub fn run_id(&self) -> &RunId {
        &self.meta.run_id
    }

    pub fn release_id(&self) -> &ReleaseId {
        &self.meta.release_id
    }

    pub fn collection_key(&self) -> &str {
        &self.meta.collection_key
    }

    pub fn release_key(&self) -> &str {
        &self.meta.release_key
    }

    pub fn attempt(&self) -> i32 {
        self.attempt
    }

    /// Where this run must write its release file.
    pub fn release_path(&self) -> PathBuf {
        self.release_path.clone()
    }

    /// Private scratch space. Not created here.
    pub fn work_dir(&self) -> PathBuf {
        self.work_dir.clone()
    }

    /// The identity to give `ReleaseWriter::create`.
    pub fn meta(&self) -> ReleaseMeta {
        self.meta.clone()
    }
}

/// What the registry knows about a run.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[non_exhaustive]
pub struct RunInfo {
    pub id: RunId,
    pub release_id: ReleaseId,
    pub collection_key: String,
    pub release_key: String,
    pub attempt: i32,
    pub status: RunStatus,
    /// Not finished, and nobody is working on it.
    pub abandoned: bool,
    pub started_at: String,
    pub finished_at: Option<String>,
    /// Metrics by phase.
    pub stage_metrics: serde_json::Value,
    pub progress: serde_json::Value,
    pub error: Option<String>,
}

/// A completed run.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Finished {
    pub release_id: ReleaseId,
    pub run_id: RunId,
    pub published: bool,
    /// The release this one replaced, when it was published.
    pub previous_release_id: Option<ReleaseId>,
}

/// How long `await_run` waits unless told otherwise.
pub const DEFAULT_WAIT: Duration = Duration::from_secs(30 * 60);

const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// How long to wait for a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wait {
    /// `DEFAULT_WAIT`.
    #[default]
    Default,
    For(Duration),
    Forever,
}

/// How waiting for a run ended.
#[derive(Clone, Debug, PartialEq)]
pub enum AwaitOutcome {
    Completed(RunInfo),
    Failed(RunInfo),
    Abandoned(RunInfo),
    /// The run was still being worked on when the wait ended. It may yet finish.
    TimedOut(RunInfo),
}

impl Catalog {
    /// Register a new release and start its first attempt.
    pub fn begin_run(&self, candidate: &Candidate) -> Result<RunGuard> {
        self.writable()?;
        candidate.validate()?;
        let guard = self.write(|conn| {
            if let Some(release) =
                find_release(conn, &candidate.collection_key, &candidate.release_key)?
            {
                return Err(self.refusal(conn, &release, candidate)?.into());
            }
            let now = utc_now()?;
            register_definitions(conn, candidate, &now)?;
            let release_id = ReleaseId::new();
            diesel::sql_query(
                "INSERT INTO release (
                    id, collection_key, release_key, status, manifest, manifest_sha256,
                    source_date, created_at
                 ) VALUES (?, ?, ?, 'pending', ?, ?, ?, ?)",
            )
            .bind::<Text, _>(release_id.to_string())
            .bind::<Text, _>(&candidate.collection_key)
            .bind::<Text, _>(&candidate.release_key)
            .bind::<Text, _>(&candidate.manifest_json)
            .bind::<Text, _>(&candidate.manifest_sha256)
            .bind::<Nullable<Text>, _>(candidate.source_date.as_deref())
            .bind::<Text, _>(&now)
            .execute(conn)?;
            let guard = self.insert_run(conn, candidate, release_id, 1, &now)?;
            crash_point("begin.before_commit");
            Ok(guard)
        })?;
        crash_point("begin.after_commit");
        Ok(guard)
    }

    /// Start another attempt at a release whose latest attempt failed or was abandoned.
    /// The new attempt runs every phase again; the old one keeps its record.
    pub fn retry_run(&self, failed_run_id: &RunId, candidate: &Candidate) -> Result<RunGuard> {
        self.writable()?;
        candidate.validate()?;
        let guard = self.write(|conn| {
            let run = match load_run(conn, failed_run_id) {
                Err(Error::NotFound(_)) => return Err(CandidateError::NotFound.into()),
                run => run?,
            };
            if run.candidate_collection_key != candidate.collection_key
                || run.candidate_release_key != candidate.release_key
            {
                return Err(CandidateError::CandidateMismatch.into());
            }
            let release = load_release(conn, &parse_id(&run.release_id)?)?;
            if is_protected(conn, &release)? {
                return Err(CandidateError::Protected.into());
            }
            require_latest(conn, &run)?;
            if run.status.parse::<RunStatus>()? != RunStatus::Failed {
                if !self.is_dead(failed_run_id)? {
                    return Err(CandidateError::NotFailed.into());
                }
                record_failure(conn, failed_run_id, ABANDONED)?;
            }
            let now = utc_now()?;
            register_definitions(conn, candidate, &now)?;
            diesel::sql_query(
                "UPDATE release SET status = 'pending', manifest = ?, manifest_sha256 = ?,
                    source_date = ?
                 WHERE id = ?",
            )
            .bind::<Text, _>(&candidate.manifest_json)
            .bind::<Text, _>(&candidate.manifest_sha256)
            .bind::<Nullable<Text>, _>(candidate.source_date.as_deref())
            .bind::<Text, _>(&run.release_id)
            .execute(conn)?;
            let guard = self.insert_run(conn, candidate, release.id, run.attempt + 1, &now)?;
            crash_point("retry.before_commit");
            Ok(guard)
        })?;
        crash_point("retry.after_commit");
        // The new attempt stands whatever happens to the old one's files; `gc` finds them.
        let _ = self.clean_up(failed_run_id);
        crash_point("retry.after_cleanup");
        Ok(guard)
    }

    /// Insert an attempt and its artifact selection, holding its lock before the row can be
    /// seen, so that no one ever finds a new run without its importer.
    fn insert_run(
        &self,
        conn: &mut SqliteConnection,
        candidate: &Candidate,
        release_id: ReleaseId,
        attempt: i32,
        now: &str,
    ) -> Result<RunGuard> {
        let run_id = RunId::new();
        let lock = try_lock_exclusive(&self.layout().lock_path(&run_id))?
            .ok_or(CandidateError::LiveImport { run_id })?;
        diesel::sql_query(
            "INSERT INTO import_run (
                id, release_id, attempt, candidate_collection_key, candidate_release_key,
                status, manifest, manifest_sha256, pid, started_at
             ) VALUES (?, ?, ?, ?, ?, 'pending', ?, ?, ?, ?)",
        )
        .bind::<Text, _>(run_id.to_string())
        .bind::<Text, _>(release_id.to_string())
        .bind::<Integer, _>(attempt)
        .bind::<Text, _>(&candidate.collection_key)
        .bind::<Text, _>(&candidate.release_key)
        .bind::<Text, _>(&candidate.manifest_json)
        .bind::<Text, _>(&candidate.manifest_sha256)
        .bind::<BigInt, _>(i64::from(std::process::id()))
        .bind::<Text, _>(now)
        .execute(conn)?;
        for source in &candidate.sources {
            for artifact in &source.artifacts {
                diesel::sql_query(
                    "INSERT INTO import_run_artifact (
                        run_id, logical_name, source_key, source_release_key, url,
                        operator_supplied, format, cache_key, required, expected_sha256,
                        expected_bytes
                     ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind::<Text, _>(run_id.to_string())
                .bind::<Text, _>(&artifact.logical_name)
                .bind::<Text, _>(&source.source_key)
                .bind::<Text, _>(&source.release_key)
                .bind::<Nullable<Text>, _>(artifact.url.as_deref())
                .bind::<Integer, _>(i32::from(artifact.operator_supplied))
                .bind::<Text, _>(&artifact.format)
                .bind::<Nullable<Text>, _>(artifact.cache_key.as_deref())
                .bind::<Integer, _>(i32::from(artifact.required))
                .bind::<Text, _>(artifact.sha256.to_ascii_lowercase())
                .bind::<BigInt, _>(artifact.bytes)
                .execute(conn)?;
            }
        }
        Ok(RunGuard {
            root: self.layout().root.clone(),
            release_path: self.layout().data_path(&run_id),
            work_dir: self.layout().work_dir(&run_id),
            meta: ReleaseMeta {
                release_id,
                run_id,
                collection_key: candidate.collection_key.clone(),
                release_key: candidate.release_key.clone(),
                manifest_sha256: candidate.manifest_sha256.clone(),
            },
            attempt,
            _lock: lock,
        })
    }

    /// Why an existing release cannot be registered again.
    fn refusal(
        &self,
        conn: &mut SqliteConnection,
        release: &ReleaseInfo,
        candidate: &Candidate,
    ) -> Result<CandidateError> {
        if is_protected(conn, release)? {
            return Ok(CandidateError::Protected);
        }
        let Some(run) = latest_run(conn, &release.id.to_string())? else {
            return Ok(CandidateError::OrphanCandidate);
        };
        let run_id = parse_id(&run.id)?;
        Ok(if run.status.parse::<RunStatus>()? != RunStatus::Failed {
            if self.is_dead(&run_id)? {
                CandidateError::Abandoned { run_id }
            } else {
                CandidateError::LiveImport { run_id }
            }
        } else if run.manifest_sha256 != candidate.manifest_sha256 {
            CandidateError::ManifestChanged { run_id }
        } else {
            CandidateError::Failed { run_id }
        })
    }

    /// Enter the next phase, recording the metrics of the one that ends.
    pub fn advance_run(
        &self,
        guard: &RunGuard,
        to: RunStatus,
        previous_phase_metrics: serde_json::Value,
    ) -> Result<()> {
        self.writable()?;
        self.own(guard)?;
        self.write(|conn| {
            let run = load_run(conn, guard.run_id())?;
            let from = run.status.parse::<RunStatus>()?;
            if from.next_phase() != Some(to) {
                return Err(Error::Constraint(format!(
                    "import run {} cannot advance from {from} to {to}",
                    guard.run_id()
                )));
            }
            set_status(
                conn,
                guard,
                to,
                metrics(&run, from, previous_phase_metrics)?,
            )
        })
    }

    /// Record the digest and size of an artifact as soon as it has been checked.
    pub fn record_artifact(
        &self,
        guard: &RunGuard,
        observation: &ArtifactObservation,
    ) -> Result<()> {
        #[derive(QueryableByName)]
        struct Row {
            #[diesel(sql_type = Text)]
            expected_sha256: String,
            #[diesel(sql_type = BigInt)]
            expected_bytes: i64,
            #[diesel(sql_type = Nullable<Text>)]
            observed_sha256: Option<String>,
            #[diesel(sql_type = Nullable<BigInt>)]
            observed_bytes: Option<i64>,
        }
        self.writable()?;
        self.own(guard)?;
        let run_id = guard.run_id();
        let name = &observation.logical_name;
        let sha256 = observation.sha256.to_ascii_lowercase();
        self.write(|conn| {
            require_status(
                conn,
                run_id,
                &[RunStatus::Downloading, RunStatus::Validating],
            )?;
            let row = diesel::sql_query(
                "SELECT expected_sha256, expected_bytes, observed_sha256, observed_bytes
                 FROM import_run_artifact WHERE run_id = ? AND logical_name = ?",
            )
            .bind::<Text, _>(run_id.to_string())
            .bind::<Text, _>(name)
            .get_result::<Row>(conn)
            .optional()?
            .ok_or_else(|| {
                Error::Constraint(format!(
                    "artifact {name} is not attached to import run {run_id}"
                ))
            })?;
            if let Some(prior) = row.observed_sha256 {
                if prior == sha256 && row.observed_bytes == Some(observation.bytes) {
                    return Ok(());
                }
                return Err(Error::Constraint(format!(
                    "artifact observation for run {run_id} and artifact {name} is immutable"
                )));
            }
            if sha256 != row.expected_sha256 || observation.bytes != row.expected_bytes {
                return Err(Error::Constraint(format!(
                    "artifact {name} does not match its manifest: expected {} bytes with sha256 {}, observed {} with {sha256}",
                    row.expected_bytes, row.expected_sha256, observation.bytes
                )));
            }
            diesel::sql_query(
                "UPDATE import_run_artifact
                 SET observed_sha256 = ?, observed_bytes = ?, validated_at = ?, origin = ?
                 WHERE run_id = ? AND logical_name = ?",
            )
            .bind::<Text, _>(&sha256)
            .bind::<BigInt, _>(observation.bytes)
            .bind::<Text, _>(utc_now()?)
            .bind::<Text, _>(observation.origin.as_str())
            .bind::<Text, _>(run_id.to_string())
            .bind::<Text, _>(name)
            .execute(conn)?;
            Ok(())
        })
    }

    /// Replace the run's progress counters.
    pub fn set_progress(&self, guard: &RunGuard, progress: &serde_json::Value) -> Result<()> {
        self.writable()?;
        self.own(guard)?;
        self.write(|conn| {
            let run = load_run(conn, guard.run_id())?;
            let status = run.status.parse::<RunStatus>()?;
            if status.is_terminal() {
                return Err(wrong_status(guard.run_id(), status));
            }
            diesel::sql_query("UPDATE import_run SET progress = ? WHERE id = ?")
                .bind::<Text, _>(progress.to_string())
                .bind::<Text, _>(guard.run_id().to_string())
                .execute(conn)?;
            Ok(())
        })
    }

    /// Complete the run and its release, and publish it when asked, all at once. A refusal
    /// changes nothing and leaves the guard usable for `fail_run`.
    pub fn finish_run(
        &self,
        guard: &RunGuard,
        finalized: FinalizedRelease,
        final_metrics: serde_json::Value,
        publish: bool,
    ) -> Result<Finished> {
        self.writable()?;
        self.own(guard)?;
        let expected = finishing(publish);
        require_status(&mut self.registry(), guard.run_id(), &[expected])?;
        // Slow, so it happens before the registry is locked.
        let checked = self.check_finalized(guard, finalized)?;
        self.finish_checked(guard, &checked, final_metrics, publish, &|| false)
    }

    /// Read the file of a run and make sure that it is this run's, whole and correct. The run's
    /// lock keeps the file as it is for `finish_checked`.
    pub(crate) fn check_finalized(
        &self,
        guard: &RunGuard,
        finalized: FinalizedRelease,
    ) -> Result<CheckedRelease> {
        self.own(guard)?;
        let run_id = guard.run_id();
        let path = guard.release_path();
        if finalized.path() != path {
            return Err(invalid(format!(
                "{} is not the release file of import run {run_id}",
                finalized.path().display()
            )));
        }
        check_meta(finalized.meta(), &guard.meta)?;
        let summary = inspect_release(&path)?;
        check_meta(&summary.meta, &guard.meta)?;
        if !summary.has_statistics {
            return Err(Error::Constraint(
                "the release file has no query statistics".into(),
            ));
        }
        if !summary.report.ok {
            return Err(Error::Verification(summary.report.failures));
        }
        Ok(CheckedRelease(summary))
    }

    /// The rest of `finish_run`, given up when `cancelled` says so before the commit.
    pub(crate) fn finish_checked(
        &self,
        guard: &RunGuard,
        CheckedRelease(summary): &CheckedRelease,
        final_metrics: serde_json::Value,
        publish: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Finished> {
        self.writable()?;
        self.own(guard)?;
        let run_id = guard.run_id();
        let expected = finishing(publish);
        let path = guard.release_path();
        crash_point("finish.before_txn");
        point("finish.before_txn");
        let mut conn = self.registry();
        let result = with_release_attached(&mut conn, &path, |conn| {
            conn.immediate_transaction(|conn| {
                let finished = complete(conn, guard, expected, summary, final_metrics, publish)?;
                // The last moment, because the registry's lock may have been waited for.
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                crash_point("finish.before_commit");
                Ok(finished)
            })
        });
        let (finished, error) = match result {
            Ok(finished) => {
                crash_point("finish.after_commit");
                point("finish.after_commit");
                return Ok(finished);
            }
            // Only SQLite itself can fail to say whether a commit happened.
            Err(Error::Sqlite(error)) => (outcome(&mut conn, guard, publish), error),
            Err(error) => return Err(error),
        };
        match finished {
            Ok(Some(finished)) => Ok(finished),
            Ok(None) => Err(error.into()),
            Err(_) => Err(Error::OutcomeUnknown {
                run_id: *run_id,
                cause: error.to_string(),
            }),
        }
    }

    /// Record why the run ended. Does nothing when it has already failed.
    pub fn fail_run(&self, guard: &RunGuard, error: &str) -> Result<()> {
        self.writable()?;
        self.own(guard)?;
        self.write(|conn| {
            record_failure(conn, guard.run_id(), error)?;
            crash_point("fail.before_commit");
            Ok(())
        })?;
        crash_point("fail.after_commit");
        Ok(())
    }

    /// Wait until a run ends, or until nobody is working on it. A failed run is an outcome,
    /// not an error.
    pub fn await_run(&self, run_id: &RunId, wait: Wait) -> Result<AwaitOutcome> {
        let started = Instant::now();
        let limit = match wait {
            Wait::Default => Some(DEFAULT_WAIT),
            Wait::For(limit) => Some(limit),
            Wait::Forever => None,
        };
        loop {
            let run = self.run(run_id)?.ok_or_else(|| no_such_run(run_id))?;
            match run.status {
                RunStatus::Completed => return Ok(AwaitOutcome::Completed(run)),
                RunStatus::Failed => return Ok(AwaitOutcome::Failed(run)),
                _ if run.abandoned => return Ok(AwaitOutcome::Abandoned(run)),
                _ => {}
            }
            let left = limit.map(|limit| limit.saturating_sub(started.elapsed()));
            if left == Some(Duration::ZERO) {
                return Ok(AwaitOutcome::TimedOut(run));
            }
            std::thread::sleep(left.unwrap_or(POLL_INTERVAL).min(POLL_INTERVAL));
        }
    }

    pub fn run(&self, run_id: &RunId) -> Result<Option<RunInfo>> {
        let row = self.read(|conn| match load_run(conn, run_id) {
            Err(Error::NotFound(_)) => Ok(None),
            row => row.map(Some),
        })?;
        row.map(|row| self.run_info(row)).transpose()
    }

    /// Runs of one collection, or of all, newest first.
    pub fn runs(&self, collection: Option<&str>) -> Result<Vec<RunInfo>> {
        let rows = self.read(|conn| run_rows(conn, collection))?;
        rows.into_iter().map(|row| self.run_info(row)).collect()
    }

    /// The same, and the releases that are published, both at one moment.
    pub fn runs_and_published(
        &self,
        collection: Option<&str>,
    ) -> Result<(Vec<RunInfo>, Vec<ReleaseInfo>)> {
        loop {
            let (rows, published) = self.read(|conn| {
                let rows = run_rows(conn, collection)?;
                Ok((rows, super::publication::all_published(conn, collection)?))
            })?;
            let mut runs = Vec::with_capacity(rows.len());
            let mut changed = false;
            for row in rows {
                let status: RunStatus = row.status.parse()?;
                let run = self.run_info(row)?;
                changed |= run.status != status;
                runs.push(run);
            }
            // A run that ended meanwhile may have published its release. It cannot end twice, so
            // this comes to an end.
            if !changed {
                return Ok((runs, published));
            }
        }
    }

    fn run_info(&self, mut row: RunRow) -> Result<RunInfo> {
        let id = parse_id(&row.id)?;
        point("run.after_read");
        let mut abandoned = !row.status.parse::<RunStatus>()?.is_terminal() && self.is_dead(&id)?;
        if abandoned {
            // An importer records its outcome before it lets go of the lock, so it may have
            // finished since the row was read. Now that the lock is free, the row is final.
            row = self.read(|conn| load_run(conn, &id))?;
            abandoned = !row.status.parse::<RunStatus>()?.is_terminal();
        }
        Ok(RunInfo {
            abandoned,
            id,
            release_id: parse_id(&row.release_id)?,
            collection_key: row.candidate_collection_key,
            release_key: row.candidate_release_key,
            attempt: row.attempt,
            status: row.status.parse()?,
            started_at: row.started_at,
            finished_at: row.finished_at,
            stage_metrics: json_object(row.stage_metrics.as_deref())?.into(),
            progress: match row.progress {
                Some(text) => parse_json(&text)?,
                None => serde_json::Value::Object(serde_json::Map::new()),
            },
            error: row.error,
        })
    }

    /// A guard proves something only about the catalog that gave it out.
    fn own(&self, guard: &RunGuard) -> Result<()> {
        if guard.root == self.layout().root {
            Ok(())
        } else {
            Err(invalid(format!(
                "import run {} belongs to another catalog",
                guard.run_id()
            )))
        }
    }
}

#[derive(QueryableByName)]
pub(super) struct RunRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    pub release_id: String,
    #[diesel(sql_type = Integer)]
    attempt: i32,
    #[diesel(sql_type = Text)]
    candidate_collection_key: String,
    #[diesel(sql_type = Text)]
    candidate_release_key: String,
    #[diesel(sql_type = Text)]
    pub status: String,
    #[diesel(sql_type = Text)]
    pub manifest_sha256: String,
    #[diesel(sql_type = Text)]
    started_at: String,
    #[diesel(sql_type = Nullable<Text>)]
    finished_at: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    stage_metrics: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    progress: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    error: Option<String>,
}

/// Create or rename the collection and register the candidate's source definitions.
fn register_definitions(
    conn: &mut SqliteConnection,
    candidate: &Candidate,
    now: &str,
) -> Result<()> {
    diesel::sql_query(
        "INSERT INTO collection (key, name, description, created_at) VALUES (?, ?, ?, ?)
         ON CONFLICT(key) DO UPDATE SET
            name = excluded.name, description = excluded.description",
    )
    .bind::<Text, _>(&candidate.collection_key)
    .bind::<Text, _>(
        candidate
            .collection_name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(&candidate.collection_key),
    )
    .bind::<Nullable<Text>, _>(candidate.description.as_deref())
    .bind::<Text, _>(now)
    .execute(conn)?;
    definitions::register(conn, &candidate.collection_key, &candidate.sources)
}

/// Whether anyone may already have read the release, or could be sent back to it.
fn is_protected(conn: &mut SqliteConnection, release: &ReleaseInfo) -> Result<bool> {
    if release.retired_at.is_some() || release.status == RunStatus::Completed {
        return Ok(true);
    }
    let named = scalar_i64(
        conn,
        "SELECT count(*) AS v FROM (
                SELECT 1 FROM publication WHERE ?1 IN (release_id, previous_release_id)
                UNION ALL
                SELECT 1 FROM publication_event WHERE ?1 IN (release_id, previous_release_id)
             )",
        &release.id.to_string(),
    )?;
    Ok(named > 0)
}

fn latest_run(conn: &mut SqliteConnection, release_id: &str) -> Result<Option<RunRow>> {
    Ok(diesel::sql_query(
        "SELECT * FROM import_run WHERE release_id = ? ORDER BY attempt DESC LIMIT 1",
    )
    .bind::<Text, _>(release_id)
    .get_result(conn)
    .optional()?)
}

fn require_latest(conn: &mut SqliteConnection, run: &RunRow) -> Result<()> {
    match latest_run(conn, &run.release_id)? {
        Some(latest) if latest.id == run.id => Ok(()),
        _ => Err(CandidateError::NotLatestAttempt.into()),
    }
}

fn no_such_run(run_id: &RunId) -> Error {
    Error::NotFound(format!("import run {run_id} does not exist"))
}

pub(super) fn load_run(conn: &mut SqliteConnection, run_id: &RunId) -> Result<RunRow> {
    diesel::sql_query("SELECT * FROM import_run WHERE id = ?")
        .bind::<Text, _>(run_id.to_string())
        .get_result(conn)
        .optional()?
        .ok_or_else(|| no_such_run(run_id))
}

fn require_status(
    conn: &mut SqliteConnection,
    run_id: &RunId,
    allowed: &[RunStatus],
) -> Result<RunRow> {
    let run = load_run(conn, run_id)?;
    let status = run.status.parse()?;
    if allowed.contains(&status) {
        Ok(run)
    } else {
        Err(wrong_status(run_id, status))
    }
}

fn wrong_status(run_id: &RunId, status: RunStatus) -> Error {
    Error::Constraint(format!("import run {run_id} is {status}"))
}

/// The run's metrics with those of `phase` added.
fn metrics(run: &RunRow, phase: RunStatus, added: serde_json::Value) -> Result<String> {
    let mut all = json_object(run.stage_metrics.as_deref())?;
    if !added.is_null() {
        all.insert(phase.as_str().into(), added);
    }
    Ok(canonical_json(all))
}

fn set_status(
    conn: &mut SqliteConnection,
    guard: &RunGuard,
    status: RunStatus,
    stage_metrics: String,
) -> Result<()> {
    diesel::sql_query("UPDATE import_run SET status = ?, stage_metrics = ? WHERE id = ?")
        .bind::<Text, _>(status.as_str())
        .bind::<Text, _>(stage_metrics)
        .bind::<Text, _>(guard.run_id().to_string())
        .execute(conn)?;
    Ok(())
}

pub(super) fn record_failure(
    conn: &mut SqliteConnection,
    run_id: &RunId,
    error: &str,
) -> Result<()> {
    match load_run(conn, run_id)?.status.parse()? {
        RunStatus::Failed => return Ok(()),
        RunStatus::Completed => {
            return Err(Error::Constraint(format!(
                "import run {run_id} has completed and cannot be failed"
            )));
        }
        _ => {}
    }
    diesel::sql_query(
        "UPDATE import_run SET status = 'failed', error = ?, finished_at = ? WHERE id = ?",
    )
    .bind::<Text, _>(error)
    .bind::<Text, _>(utc_now()?)
    .bind::<Text, _>(run_id.to_string())
    .execute(conn)?;
    Ok(())
}

/// What `check_finalized` found in the file of a run, and nothing else can make.
pub(crate) struct CheckedRelease(ReleaseSummary);

#[cfg(feature = "import")]
impl CheckedRelease {
    pub(crate) fn report(&self) -> &crate::verify::VerificationReport {
        &self.0.report
    }
}

/// The status that a run is finished from.
fn finishing(publish: bool) -> RunStatus {
    if publish {
        RunStatus::Publishing
    } else {
        RunStatus::Verifying
    }
}

fn run_rows(conn: &mut SqliteConnection, collection: Option<&str>) -> Result<Vec<RunRow>> {
    Ok(diesel::sql_query(
        "SELECT * FROM import_run
         WHERE candidate_collection_key = ifnull(?, candidate_collection_key)
         ORDER BY started_at DESC, attempt DESC, id",
    )
    .bind::<Nullable<Text>, _>(collection)
    .load(conn)?)
}

pub(super) fn check_meta(found: &ReleaseMeta, expected: &ReleaseMeta) -> Result<()> {
    let fields = [
        ("run", found.run_id.to_string(), expected.run_id.to_string()),
        (
            "release",
            found.release_id.to_string(),
            expected.release_id.to_string(),
        ),
        (
            "collection",
            found.collection_key.clone(),
            expected.collection_key.clone(),
        ),
        (
            "release key",
            found.release_key.clone(),
            expected.release_key.clone(),
        ),
        (
            "manifest sha256",
            found.manifest_sha256.clone(),
            expected.manifest_sha256.clone(),
        ),
    ];
    for (field, found, expected) in fields {
        if found != expected {
            return Err(Error::Constraint(format!(
                "the release file names {field} {found}, expected {expected}"
            )));
        }
    }
    Ok(())
}

/// Run `f` with a release file attached read-only as `finished_file`.
fn with_release_attached<T>(
    conn: &mut SqliteConnection,
    path: &Path,
    f: impl FnOnce(&mut SqliteConnection) -> Result<T>,
) -> Result<T> {
    conn.attach_database(&file_uri(path, "mode=ro&immutable=1")?, "finished_file")?;
    let result = f(conn);
    // What `f` committed stands even if this fails.
    let _ = conn.detach_database("finished_file");
    result
}

/// The one transaction that completes a run.
fn complete(
    conn: &mut SqliteConnection,
    guard: &RunGuard,
    expected: RunStatus,
    summary: &ReleaseSummary,
    final_metrics: serde_json::Value,
    publish: bool,
) -> Result<Finished> {
    let run_id = guard.run_id();
    let run = require_status(conn, run_id, &[expected])?;
    require_latest(conn, &run)?;
    require_observations(conn, run_id)?;
    claim_area_keys(conn, guard.collection_key())?;

    let now = utc_now()?;
    set_status(
        conn,
        guard,
        RunStatus::Completed,
        metrics(&run, expected, final_metrics)?,
    )?;
    diesel::sql_query("UPDATE import_run SET finished_at = ? WHERE id = ?")
        .bind::<Text, _>(&now)
        .bind::<Text, _>(run_id.to_string())
        .execute(conn)?;
    diesel::sql_query(
        "UPDATE release SET status = 'completed', run_id = ?, structural_digest = ?,
            area_count = ?, boundary_count = ?, completed_at = ?
         WHERE id = ?",
    )
    .bind::<Text, _>(run_id.to_string())
    .bind::<Text, _>(&summary.structural_digest)
    .bind::<BigInt, _>(summary.report.area_count)
    .bind::<BigInt, _>(summary.report.boundary_count)
    .bind::<Text, _>(&now)
    .bind::<Text, _>(guard.release_id().to_string())
    .execute(conn)?;
    let previous_release_id = if publish {
        move_pointer(
            conn,
            guard.collection_key(),
            guard.release_id(),
            "published",
            &now,
        )?
    } else {
        None
    };
    Ok(Finished {
        release_id: *guard.release_id(),
        run_id: *run_id,
        published: publish,
        previous_release_id,
    })
}

pub(super) fn require_observations(conn: &mut SqliteConnection, run_id: &RunId) -> Result<()> {
    let missing = scalar_i64(
        conn,
        "SELECT count(*) AS v FROM import_run_artifact
             WHERE run_id = ? AND required = 1 AND validated_at IS NULL",
        &run_id.to_string(),
    )?;
    match missing {
        0 => Ok(()),
        _ => Err(Error::Constraint(format!(
            "import run {run_id} has {missing} required selected {} without validated observations",
            if missing == 1 {
                "artifact"
            } else {
                "artifacts"
            }
        ))),
    }
}

/// Take every area key of the attached file for the collection, or none.
fn claim_area_keys(conn: &mut SqliteConnection, collection_key: &str) -> Result<()> {
    #[derive(QueryableByName)]
    struct Conflict {
        #[diesel(sql_type = Text)]
        area_key: String,
        #[diesel(sql_type = Text)]
        owner: String,
        #[diesel(sql_type = BigInt)]
        conflicts: i64,
    }
    let conflict = diesel::sql_query(
        "SELECT area_key, area_key_owner.collection_key AS owner, count(*) OVER () AS conflicts
         FROM finished_file.area JOIN main.area_key_owner USING (area_key)
         WHERE area_key_owner.collection_key <> ?
         ORDER BY area_key LIMIT 1",
    )
    .bind::<Text, _>(collection_key)
    .get_result::<Conflict>(conn)
    .optional()?;
    if let Some(conflict) = conflict {
        return Err(Error::AreaKeyConflict {
            area_key: conflict.area_key,
            owner: conflict.owner,
            count: conflict.conflicts.unsigned_abs(),
        });
    }
    diesel::sql_query(
        "INSERT OR IGNORE INTO main.area_key_owner (area_key, collection_key)
         SELECT area_key, ? FROM finished_file.area",
    )
    .bind::<Text, _>(collection_key)
    .execute(conn)?;
    Ok(())
}

/// What the registry says after a commit reported an error: finished, or not.
fn outcome(
    conn: &mut SqliteConnection,
    guard: &RunGuard,
    publish: bool,
) -> Result<Option<Finished>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Nullable<Text>)]
        previous_release_id: Option<String>,
    }
    let run = load_run(conn, guard.run_id())?;
    if run.status.parse::<RunStatus>()? != RunStatus::Completed {
        return Ok(None);
    }
    let previous = diesel::sql_query(
        "SELECT previous_release_id FROM publication_event
         WHERE release_id = ? ORDER BY sequence LIMIT 1",
    )
    .bind::<Text, _>(guard.release_id().to_string())
    .get_result::<Row>(conn)
    .optional()?
    .and_then(|row| row.previous_release_id);
    Ok(Some(Finished {
        release_id: *guard.release_id(),
        run_id: *guard.run_id(),
        published: publish,
        previous_release_id: previous.as_deref().map(parse_id).transpose()?,
    }))
}

pub(super) fn parse_id<T: FromStr>(text: &str) -> Result<T> {
    text.parse()
        .map_err(|_| Error::Constraint(format!("{text} in the registry is not an id")))
}

fn parse_json(text: &str) -> Result<serde_json::Value> {
    serde_json::from_str(text).map_err(|error| Error::Constraint(format!("invalid JSON: {error}")))
}

/// Stored JSON as an object; nothing stored is an empty one.
pub(super) fn json_object(
    text: Option<&str>,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    match text.map(parse_json).transpose()? {
        None => Ok(serde_json::Map::new()),
        Some(serde_json::Value::Object(object)) => Ok(object),
        Some(_) => Err(Error::Constraint("expected a JSON object".into())),
    }
}
