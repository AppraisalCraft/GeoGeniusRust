//! Releases: which exist, which is published, and which are kept.

use super::runs::{RunStatus, check_meta, parse_id, require_observations};
use super::{Catalog, display_all, invalid};
use crate::error::{Error, Result};
use crate::ids::{ReleaseId, RunId};
use crate::test_hooks::crash_point;
use crate::verify::inspect_release;
use crate::writer::{ReleaseMeta, stored_time, utc_now};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use serde::Serialize;
use std::path::PathBuf;

/// What the registry knows about a release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ReleaseInfo {
    pub id: ReleaseId,
    pub collection_key: String,
    pub release_key: String,
    pub status: RunStatus,
    /// The attempt whose file this release is. Set when it completes.
    pub run_id: Option<RunId>,
    pub structural_digest: Option<String>,
    pub area_count: Option<i64>,
    pub boundary_count: Option<i64>,
    pub source_date: Option<String>,
    pub created_at: String,
    pub completed_at: Option<String>,
    pub retired_at: Option<String>,
}

/// What publishing did, or would do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct PublishOutcome {
    pub release: ReleaseInfo,
    /// The release it replaced.
    pub previous: Option<ReleaseInfo>,
    /// It was the published release already, so nothing changed.
    pub already_published: bool,
}

/// What rolling back did, or would do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct RollbackOutcome {
    pub now: ReleaseInfo,
    pub was: ReleaseInfo,
}

/// What retention did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct RetireOutcome {
    pub retired: Vec<ReleaseInfo>,
    #[serde(serialize_with = "display_all")]
    pub files_deleted: Vec<PathBuf>,
    /// Still being read. `Catalog::gc` removes them later.
    #[serde(serialize_with = "display_all")]
    pub files_deferred: Vec<PathBuf>,
}

impl ReleaseInfo {
    /// The run whose file can be read, or why there is none.
    pub(super) fn readable(&self) -> Result<RunId> {
        if self.retired_at.is_some() {
            return Err(Error::ReleaseRetired {
                release_id: self.id,
            });
        }
        match self.run_id {
            Some(run_id) if self.status == RunStatus::Completed => Ok(run_id),
            _ => Err(Error::Constraint(format!(
                "release {} is {}, not completed",
                self.id, self.status
            ))),
        }
    }
}

impl Catalog {
    /// Make a completed release the one its collection serves.
    pub fn publish(&self, release_id: &ReleaseId) -> Result<PublishOutcome> {
        self.writable()?;
        let _pin = self.check_publishable(release_id)?;
        self.write(|conn| {
            let outcome = publish_outcome(conn, release_id)?;
            if !outcome.already_published {
                move_pointer(
                    conn,
                    &outcome.release.collection_key,
                    release_id,
                    "published",
                    &utc_now()?,
                )?;
            }
            Ok(outcome)
        })
    }

    /// Check a release as `publish` does and say what it would do.
    pub fn plan_publish(&self, release_id: &ReleaseId) -> Result<PublishOutcome> {
        let _pin = self.check_publishable(release_id)?;
        self.read(|conn| publish_outcome(conn, release_id))
    }

    /// The slow checks, with the file pinned and the registry free.
    fn check_publishable(&self, release_id: &ReleaseId) -> Result<super::ReleasePin> {
        let pin = self.pin_release(release_id)?;
        let info = pin.info();
        let run_id = info.readable()?;
        self.read(|conn| require_observations(conn, &run_id))?;
        let summary = inspect_release(pin.path())?;
        if !summary.report.ok {
            return Err(Error::Verification(summary.report.failures));
        }
        check_meta(&summary.meta, &self.expected_meta(info)?)?;
        if Some(&summary.structural_digest) != info.structural_digest.as_ref() {
            return Err(Error::Constraint(format!(
                "the file of release {release_id} has changed since it was completed"
            )));
        }
        Ok(pin)
    }

    /// Serve the previously published release again, after the checks that `publish` makes.
    pub fn rollback(&self, collection: &str) -> Result<RollbackOutcome> {
        self.writable()?;
        let planned = self.read(|conn| rollback_outcome(conn, collection))?;
        let _pin = self.check_publishable(&planned.now.id)?;
        self.write(|conn| {
            let outcome = rollback_outcome(conn, collection)?;
            if outcome.now.id != planned.now.id {
                return Err(Error::Constraint(format!(
                    "another release of {collection} was published meanwhile; nothing was changed"
                )));
            }
            move_pointer(
                conn,
                collection,
                &outcome.now.id,
                "rolled_back",
                &utc_now()?,
            )?;
            Ok(outcome)
        })
    }

    /// Check the previous release as `rollback` does and say what it would do.
    pub fn plan_rollback(&self, collection: &str) -> Result<RollbackOutcome> {
        let planned = self.read(|conn| rollback_outcome(conn, collection))?;
        self.check_publishable(&planned.now.id)?;
        Ok(planned)
    }

    /// What the file of a completed release has to say about itself.
    pub(super) fn expected_meta(&self, info: &ReleaseInfo) -> Result<ReleaseMeta> {
        let run_id = info.readable()?;
        let run = self.read(|conn| super::runs::load_run(conn, &run_id))?;
        Ok(ReleaseMeta {
            release_id: info.id,
            run_id,
            collection_key: info.collection_key.clone(),
            release_key: info.release_key.clone(),
            manifest_sha256: run.manifest_sha256,
        })
    }

    /// Keep `keep` releases: the published one, if there is one, and the newest others. Retire
    /// the rest and delete their files. Their registry rows and history stay.
    pub fn retire_releases(&self, collection: &str, keep: u32) -> Result<RetireOutcome> {
        let mut retired = self.write(|conn| {
            let releases = to_retire(conn, collection, keep)?;
            let now = utc_now()?;
            for release in &releases {
                diesel::sql_query("UPDATE release SET retired_at = ? WHERE id = ?")
                    .bind::<Text, _>(&now)
                    .bind::<Text, _>(release.id.to_string())
                    .execute(conn)?;
            }
            diesel::sql_query(
                "UPDATE publication SET previous_release_id = NULL
                 WHERE collection_key = ? AND previous_release_id IN
                    (SELECT id FROM release WHERE retired_at IS NOT NULL)",
            )
            .bind::<Text, _>(collection)
            .execute(conn)?;
            Ok(releases
                .into_iter()
                .map(|release| ReleaseInfo {
                    retired_at: Some(now.clone()),
                    ..release
                })
                .collect::<Vec<_>>())
        })?;
        crash_point("retire.after_commit");
        let mut outcome = RetireOutcome::default();
        for run_id in retired.iter().filter_map(|release| release.run_id) {
            // The releases are retired whatever happens here, and `gc` finishes the job.
            match self.clean_up(&run_id) {
                Ok(done) if !done.in_use => outcome.files_deleted.extend(done.release_file),
                _ => outcome
                    .files_deferred
                    .push(self.layout().data_path(&run_id)),
            }
        }
        outcome.retired.append(&mut retired);
        Ok(outcome)
    }

    /// The releases `retire_releases` would retire.
    pub fn plan_retire(&self, collection: &str, keep: u32) -> Result<Vec<ReleaseInfo>> {
        self.read(|conn| to_retire(conn, collection, keep))
    }

    /// The release that was published at a moment given as RFC 3339.
    pub fn release_at(&self, collection: &str, as_of: &str) -> Result<Option<ReleaseInfo>> {
        let as_of =
            time::OffsetDateTime::parse(as_of, &time::format_description::well_known::Rfc3339)
                .map_err(|error| invalid(format!("{as_of} is not an RFC 3339 time: {error}")))?;
        let as_of = stored_time(as_of)?;
        self.read(|conn| {
            first(
                diesel::sql_query(
                    "SELECT release.* FROM publication_event AS event
                     JOIN release ON release.id = event.release_id
                     WHERE event.collection_key = ? AND event.occurred_at <= ?
                     ORDER BY event.occurred_at DESC, event.sequence DESC LIMIT 1",
                )
                .bind::<Text, _>(collection)
                .bind::<Text, _>(&as_of)
                .load(conn)?,
            )
        })
    }

    pub fn published_release(&self, collection: &str) -> Result<Option<ReleaseInfo>> {
        self.read(|conn| published(conn, collection))
    }

    /// The collections that serve a release.
    pub(crate) fn published_collections(&self) -> Result<Vec<String>> {
        #[derive(QueryableByName)]
        struct Row {
            #[diesel(sql_type = Text)]
            collection_key: String,
        }
        let rows: Vec<Row> = self.read(|conn| {
            Ok(
                diesel::sql_query("SELECT collection_key FROM publication ORDER BY collection_key")
                    .load(conn)?,
            )
        })?;
        Ok(rows.into_iter().map(|row| row.collection_key).collect())
    }

    /// Every release that has a file, by collection and newest first.
    pub(super) fn readable_releases(&self) -> Result<Vec<ReleaseInfo>> {
        self.read(|conn| {
            diesel::sql_query(
                "SELECT * FROM release WHERE status = 'completed' AND retired_at IS NULL
                 ORDER BY collection_key, created_at DESC, id DESC",
            )
            .load::<ReleaseRow>(conn)?
            .into_iter()
            .map(ReleaseInfo::try_from)
            .collect()
        })
    }

    pub fn release(&self, collection: &str, release_key: &str) -> Result<Option<ReleaseInfo>> {
        self.read(|conn| find_release(conn, collection, release_key))
    }

    /// Every release of a collection, newest first.
    pub fn releases(&self, collection: &str) -> Result<Vec<ReleaseInfo>> {
        self.read(|conn| {
            diesel::sql_query(
                "SELECT * FROM release WHERE collection_key = ? ORDER BY created_at DESC, id DESC",
            )
            .bind::<Text, _>(collection)
            .load::<ReleaseRow>(conn)?
            .into_iter()
            .map(ReleaseInfo::try_from)
            .collect()
        })
    }
}

fn publish_outcome(conn: &mut SqliteConnection, release_id: &ReleaseId) -> Result<PublishOutcome> {
    let release = load_release(conn, release_id)?;
    release.readable()?;
    let current = published(conn, &release.collection_key)?;
    let already_published = current.as_ref().is_some_and(|c| c.id == release.id);
    Ok(PublishOutcome {
        release,
        previous: current.filter(|_| !already_published),
        already_published,
    })
}

fn rollback_outcome(conn: &mut SqliteConnection, collection: &str) -> Result<RollbackOutcome> {
    require_collection(conn, collection)?;
    let previous = first(
        diesel::sql_query(
            "SELECT release.* FROM publication
             JOIN release ON release.id = publication.previous_release_id
             WHERE publication.collection_key = ?",
        )
        .bind::<Text, _>(collection)
        .load(conn)?,
    )?;
    match (previous, published(conn, collection)?) {
        (Some(now), Some(was)) => Ok(RollbackOutcome { now, was }),
        _ => Err(Error::Constraint(format!(
            "collection {collection} has no previous release to roll back to"
        ))),
    }
}

pub(super) fn all_published(
    conn: &mut SqliteConnection,
    collection: Option<&str>,
) -> Result<Vec<ReleaseInfo>> {
    diesel::sql_query(
        "SELECT release.* FROM publication JOIN release ON release.id = publication.release_id
         WHERE publication.collection_key = ifnull(?, publication.collection_key)
         ORDER BY publication.collection_key",
    )
    .bind::<Nullable<Text>, _>(collection)
    .load::<ReleaseRow>(conn)?
    .into_iter()
    .map(ReleaseInfo::try_from)
    .collect()
}

fn to_retire(conn: &mut SqliteConnection, collection: &str, keep: u32) -> Result<Vec<ReleaseInfo>> {
    if keep < 1 {
        return Err(invalid("keep must be at least 1"));
    }
    require_collection(conn, collection)?;
    diesel::sql_query(
        "SELECT * FROM release
         WHERE collection_key = ?1 AND status = 'completed' AND retired_at IS NULL
           AND id NOT IN (SELECT release_id FROM publication WHERE collection_key = ?1)
         ORDER BY completed_at DESC, id DESC LIMIT -1
         OFFSET ?2 - (SELECT count(*) FROM publication WHERE collection_key = ?1)",
    )
    .bind::<Text, _>(collection)
    .bind::<BigInt, _>(i64::from(keep))
    .load::<ReleaseRow>(conn)?
    .into_iter()
    .map(ReleaseInfo::try_from)
    .collect()
}

fn require_collection(conn: &mut SqliteConnection, collection: &str) -> Result<()> {
    let known = crate::writer::scalar_i64(
        conn,
        "SELECT count(*) AS v FROM collection WHERE key = ?",
        collection,
    )?;
    if known == 0 {
        return Err(Error::NotFound(format!(
            "collection {collection} does not exist"
        )));
    }
    Ok(())
}

pub(super) fn published(
    conn: &mut SqliteConnection,
    collection: &str,
) -> Result<Option<ReleaseInfo>> {
    first(
        diesel::sql_query(
            "SELECT release.* FROM publication
             JOIN release ON release.id = publication.release_id
             WHERE publication.collection_key = ?",
        )
        .bind::<Text, _>(collection)
        .load(conn)?,
    )
}

pub(super) fn find_release(
    conn: &mut SqliteConnection,
    collection: &str,
    release_key: &str,
) -> Result<Option<ReleaseInfo>> {
    first(
        diesel::sql_query("SELECT * FROM release WHERE collection_key = ? AND release_key = ?")
            .bind::<Text, _>(collection)
            .bind::<Text, _>(release_key)
            .load(conn)?,
    )
}

pub(super) fn load_release(
    conn: &mut SqliteConnection,
    release_id: &ReleaseId,
) -> Result<ReleaseInfo> {
    first(
        diesel::sql_query("SELECT * FROM release WHERE id = ?")
            .bind::<Text, _>(release_id.to_string())
            .load(conn)?,
    )?
    .ok_or_else(|| Error::NotFound(format!("release {release_id} does not exist")))
}

/// Point a collection at a release and append the event. Returns the release it pointed at.
pub(super) fn move_pointer(
    conn: &mut SqliteConnection,
    collection: &str,
    release_id: &ReleaseId,
    kind: &str,
    now: &str,
) -> Result<Option<ReleaseId>> {
    let previous = published(conn, collection)?.map(|release| release.id);
    let previous_text = previous.map(|id| id.to_string());
    diesel::sql_query(
        "INSERT INTO publication (collection_key, release_id, previous_release_id, published_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(collection_key) DO UPDATE SET
            release_id = excluded.release_id,
            previous_release_id = excluded.previous_release_id,
            published_at = excluded.published_at",
    )
    .bind::<Text, _>(collection)
    .bind::<Text, _>(release_id.to_string())
    .bind::<Nullable<Text>, _>(previous_text.as_deref())
    .bind::<Text, _>(now)
    .execute(conn)?;
    diesel::sql_query(
        "INSERT INTO publication_event
            (collection_key, release_id, previous_release_id, kind, occurred_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind::<Text, _>(collection)
    .bind::<Text, _>(release_id.to_string())
    .bind::<Nullable<Text>, _>(previous_text.as_deref())
    .bind::<Text, _>(kind)
    .bind::<Text, _>(now)
    .execute(conn)?;
    Ok(previous)
}

#[derive(QueryableByName)]
struct ReleaseRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    collection_key: String,
    #[diesel(sql_type = Text)]
    release_key: String,
    #[diesel(sql_type = Text)]
    status: String,
    #[diesel(sql_type = Nullable<Text>)]
    run_id: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    structural_digest: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    area_count: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    boundary_count: Option<i64>,
    #[diesel(sql_type = Nullable<Text>)]
    source_date: Option<String>,
    #[diesel(sql_type = Text)]
    created_at: String,
    #[diesel(sql_type = Nullable<Text>)]
    completed_at: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    retired_at: Option<String>,
}

fn first(rows: Vec<ReleaseRow>) -> Result<Option<ReleaseInfo>> {
    rows.into_iter()
        .next()
        .map(ReleaseInfo::try_from)
        .transpose()
}

impl TryFrom<ReleaseRow> for ReleaseInfo {
    type Error = Error;

    fn try_from(row: ReleaseRow) -> Result<Self> {
        Ok(ReleaseInfo {
            id: parse_id(&row.id)?,
            collection_key: row.collection_key,
            release_key: row.release_key,
            status: row.status.parse()?,
            run_id: row.run_id.as_deref().map(parse_id).transpose()?,
            structural_digest: row.structural_digest,
            area_count: row.area_count,
            boundary_count: row.boundary_count,
            source_date: row.source_date,
            created_at: row.created_at,
            completed_at: row.completed_at,
            retired_at: row.retired_at,
        })
    }
}
