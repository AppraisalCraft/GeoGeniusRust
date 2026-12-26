//! Writing one release file.

mod areas;
mod boundaries;
mod finalize;
mod relations;

pub use finalize::FinalizedRelease;

use crate::error::{Error, Result};
use crate::ids::{ReleaseId, RunId};
use crate::keys::{require_non_blank, validate_key};
use crate::store::conn::{FORMAT_VERSION, create_release_file};
use crate::store::schema_release;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub use areas::{AreaInput, CodeInput, NameInput, NameKind};
pub use boundaries::{BoundaryInput, BoundaryStats, PreparedBoundary, prepare_boundary};
pub use relations::{ArtifactObservation, ArtifactOrigin, AssertedRelation, MeasuredRelation};

/// Identity written into a new release file.
#[derive(Clone, Debug)]
pub struct ReleaseMeta {
    pub release_id: ReleaseId,
    pub run_id: RunId,
    pub collection_key: String,
    pub release_key: String,
    pub manifest_sha256: String,
}

/// Declared authority.
#[derive(Clone, Debug)]
pub struct AuthorityDecl {
    pub key: String,
    pub name: String,
}

/// Declared area type. `requires_geometry` is NULL when the manifest did not say.
#[derive(Clone, Debug)]
pub struct AreaTypeDecl {
    pub key: String,
    pub rank: i32,
    pub requires_geometry: Option<bool>,
}

/// One artifact declared by a source.
#[derive(Clone, Debug)]
pub struct ArtifactInput {
    pub logical_name: String,
    pub format: String,
    pub url: Option<String>,
    pub operator_supplied: bool,
    pub sha256: String,
    pub bytes: i64,
    pub required: bool,
    pub members: Vec<String>,
    pub cache_key: Option<String>,
}

/// One source and its artifacts.
#[derive(Clone, Debug)]
pub struct SourceInput {
    pub source_key: String,
    pub provider: String,
    pub license: String,
    pub attribution: Option<String>,
    pub release_key: String,
    pub source_date: Option<String>,
    pub artifacts: Vec<ArtifactInput>,
}

/// Reference to a source release already written.
#[derive(Clone, Debug)]
pub struct SourceRef {
    pub source_key: String,
    pub release_key: String,
}

/// The single writer of one release file.
pub struct ReleaseWriter {
    conn: SqliteConnection,
    in_transaction: bool,
    path: std::path::PathBuf,
    meta: ReleaseMeta,
}

impl ReleaseWriter {
    /// Create a release file and record its identity.
    pub fn create(path: &Path, meta: &ReleaseMeta) -> Result<Self> {
        validate_key(&meta.collection_key, "collection key")?;
        crate::keys::validate_file_name(&meta.release_key, "release key")?;
        let mut conn = create_release_file(path)?;
        conn.batch_execute(schema_release::DDL)?;
        let mut writer = Self {
            conn,
            in_transaction: false,
            path: path.to_path_buf(),
            meta: meta.clone(),
        };
        writer.write_meta(meta)?;
        Ok(writer)
    }

    /// Borrow the open connection.
    pub fn connection(&mut self) -> &mut SqliteConnection {
        &mut self.conn
    }

    /// Declare authorities, area types and the collection geometry policy.
    pub fn declare(
        &mut self,
        authorities: &[AuthorityDecl],
        area_types: &[AreaTypeDecl],
        requires_geometry: bool,
    ) -> Result<()> {
        self.with_transaction(|writer| {
            writer.declare_inner(authorities, area_types, requires_geometry)
        })
    }

    /// Write sources, source releases and artifacts.
    pub fn put_sources(&mut self, sources: &[SourceInput]) -> Result<()> {
        self.with_transaction(|writer| writer.put_sources_inner(sources))
    }

    /// Insert or update areas. A slice is reduced per key before it is written.
    pub fn upsert_areas(&mut self, areas: &[AreaInput]) -> Result<()> {
        self.with_transaction(|writer| areas::upsert_areas(writer, areas))
    }

    /// Write names, their trigrams, and each area's official name.
    pub fn put_names(&mut self, names: &[NameInput]) -> Result<()> {
        self.with_transaction(|writer| areas::put_names(writer, names))
    }

    /// Write codes.
    pub fn put_codes(&mut self, codes: &[CodeInput]) -> Result<()> {
        self.with_transaction(|writer| areas::put_codes(writer, codes))
    }

    /// Write prepared tier-0 boundaries and their geographic envelopes.
    pub fn put_boundaries(&mut self, prepared: &[PreparedBoundary]) -> Result<BoundaryStats> {
        self.with_transaction(|writer| boundaries::put_boundaries(writer, prepared))
    }

    /// Write asserted relations. Duplicates converge. Returns rows written.
    pub fn put_asserted_relations(&mut self, edges: &[AssertedRelation]) -> Result<u64> {
        self.with_transaction(|writer| relations::put_asserted_relations(writer, edges))
    }

    /// Delete measured relations and leave asserted ones.
    pub fn delete_measured_relations(&mut self) -> Result<u64> {
        self.with_transaction(relations::delete_measured_relations)
    }

    /// Write measured relations.
    pub fn put_measured_relations(&mut self, rows: &[MeasuredRelation]) -> Result<u64> {
        self.with_transaction(|writer| relations::put_measured_relations(writer, rows))
    }

    /// Retire an area.
    pub fn retire_area(
        &mut self,
        area_key: &str,
        retired_at: &str,
        successor_area_key: Option<&str>,
    ) -> Result<()> {
        self.with_transaction(|writer| {
            relations::retire_area(writer, area_key, retired_at, successor_area_key)
        })
    }

    /// Record observed artifact digests and sizes.
    pub fn record_observations(&mut self, observations: &[ArtifactObservation]) -> Result<()> {
        self.with_transaction(|writer| relations::record_observations(writer, observations))
    }

    /// Analyze, switch to a delete journal, close and sync the file.
    pub fn finalize(self) -> Result<FinalizedRelease> {
        if self.in_transaction {
            return Err(Error::InvalidArgument(
                "cannot finalize while a transaction is open".into(),
            ));
        }
        finalize::finalize(self)
    }

    /// Run `f` in one transaction. Writes inside it commit together or not at all.
    pub fn transaction<T>(&mut self, f: impl FnOnce(&mut ReleaseWriter) -> Result<T>) -> Result<T> {
        if self.in_transaction {
            return f(self);
        }
        self.conn.batch_execute("BEGIN")?;
        self.in_transaction = true;
        match f(self) {
            Ok(value) => {
                self.conn.batch_execute("COMMIT")?;
                self.in_transaction = false;
                Ok(value)
            }
            Err(error) => {
                let _ = self.conn.batch_execute("ROLLBACK");
                self.in_transaction = false;
                Err(error)
            }
        }
    }

    pub(crate) fn with_transaction<T>(
        &mut self,
        f: impl FnOnce(&mut ReleaseWriter) -> Result<T>,
    ) -> Result<T> {
        self.transaction(f)
    }

    fn write_meta(&mut self, meta: &ReleaseMeta) -> Result<()> {
        let rows = [
            ("format_version", FORMAT_VERSION.to_string()),
            ("collection_key", meta.collection_key.clone()),
            ("release_key", meta.release_key.clone()),
            ("release_id", meta.release_id.to_string()),
            ("run_id", meta.run_id.to_string()),
            ("manifest_sha256", meta.manifest_sha256.clone()),
            ("built_at", utc_now()),
            ("library_version", env!("CARGO_PKG_VERSION").to_string()),
        ];
        self.transaction(|writer| {
            for (key, value) in rows {
                diesel::sql_query("INSERT INTO meta (key, value) VALUES (?, ?)")
                    .bind::<Text, _>(key)
                    .bind::<Text, _>(&value)
                    .execute(&mut writer.conn)?;
            }
            Ok(())
        })
    }

    fn declare_inner(
        &mut self,
        authorities: &[AuthorityDecl],
        area_types: &[AreaTypeDecl],
        requires_geometry: bool,
    ) -> Result<()> {
        for authority in authorities {
            validate_key(&authority.key, "authority")?;
            require_non_blank(&authority.name, "authority name")?;
            diesel::sql_query(
                "INSERT INTO authority (key, name) VALUES (?, ?)
                 ON CONFLICT(key) DO UPDATE SET name = excluded.name",
            )
            .bind::<Text, _>(&authority.key)
            .bind::<Text, _>(&authority.name)
            .execute(&mut self.conn)?;
        }
        for area_type in area_types {
            validate_key(&area_type.key, "area type")?;
            if area_type.rank <= 0 {
                return Err(Error::InvalidArgument(
                    "area type rank must be positive".into(),
                ));
            }
            diesel::sql_query(
                "INSERT INTO area_type (key, rank, requires_geometry) VALUES (?, ?, ?)
                 ON CONFLICT(key) DO UPDATE SET rank = excluded.rank, requires_geometry = excluded.requires_geometry",
            )
            .bind::<Text, _>(&area_type.key)
            .bind::<diesel::sql_types::Integer, _>(area_type.rank)
            .bind::<Nullable<diesel::sql_types::Integer>, _>(
                area_type.requires_geometry.map(i32::from),
            )
            .execute(&mut self.conn)?;
        }
        diesel::sql_query(
            "INSERT INTO policy (id, requires_geometry) VALUES (1, ?)
             ON CONFLICT(id) DO UPDATE SET requires_geometry = excluded.requires_geometry",
        )
        .bind::<diesel::sql_types::Integer, _>(i32::from(requires_geometry))
        .execute(&mut self.conn)?;
        Ok(())
    }

    fn put_sources_inner(&mut self, sources: &[SourceInput]) -> Result<()> {
        for source in sources {
            require_non_blank(&source.source_key, "source key")?;
            require_non_blank(&source.provider, "provider")?;
            require_non_blank(&source.license, "license")?;
            diesel::sql_query(
                "INSERT INTO source (source_key, provider, license, attribution) VALUES (?, ?, ?, ?)
                 ON CONFLICT(source_key) DO UPDATE SET provider = excluded.provider, license = excluded.license, attribution = excluded.attribution",
            )
            .bind::<Text, _>(&source.source_key)
            .bind::<Text, _>(&source.provider)
            .bind::<Text, _>(&source.license)
            .bind::<Nullable<Text>, _>(source.attribution.as_deref())
            .execute(&mut self.conn)?;
            let source_id = scalar_i64(
                &mut self.conn,
                "SELECT id AS v FROM source WHERE source_key = ?",
                &source.source_key,
            )?;
            diesel::sql_query(
                "INSERT INTO source_release (source_id, release_key, source_date) VALUES (?, ?, ?)
                 ON CONFLICT(source_id, release_key) DO UPDATE SET source_date = excluded.source_date",
            )
            .bind::<BigInt, _>(source_id)
            .bind::<Text, _>(&source.release_key)
            .bind::<Nullable<Text>, _>(source.source_date.as_deref())
            .execute(&mut self.conn)?;
            let release_id = {
                #[derive(QueryableByName)]
                struct Row {
                    #[diesel(sql_type = BigInt)]
                    v: i64,
                }
                diesel::sql_query(
                    "SELECT id AS v FROM source_release WHERE source_id = ? AND release_key = ?",
                )
                .bind::<BigInt, _>(source_id)
                .bind::<Text, _>(&source.release_key)
                .load::<Row>(&mut self.conn)?
                .into_iter()
                .next()
                .ok_or_else(|| Error::NotFound("source release".into()))?
                .v
            };
            for artifact in &source.artifacts {
                if artifact.bytes < 1 {
                    return Err(Error::InvalidArgument(
                        "artifact bytes must be at least 1".into(),
                    ));
                }
                let members = serde_json::to_string(&artifact.members)
                    .map_err(|error| Error::InvalidArgument(error.to_string()))?;
                diesel::sql_query(
                    "INSERT INTO artifact (
                        source_release_id, logical_name, format, url, operator_supplied,
                        expected_sha256, expected_bytes, required, members, cache_key
                     ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                     ON CONFLICT(logical_name) DO UPDATE SET
                        source_release_id = excluded.source_release_id,
                        format = excluded.format,
                        url = excluded.url,
                        operator_supplied = excluded.operator_supplied,
                        expected_sha256 = excluded.expected_sha256,
                        expected_bytes = excluded.expected_bytes,
                        required = excluded.required,
                        members = excluded.members,
                        cache_key = excluded.cache_key",
                )
                .bind::<BigInt, _>(release_id)
                .bind::<Text, _>(&artifact.logical_name)
                .bind::<Text, _>(&artifact.format)
                .bind::<Nullable<Text>, _>(artifact.url.as_deref())
                .bind::<diesel::sql_types::Integer, _>(i32::from(artifact.operator_supplied))
                .bind::<Text, _>(&artifact.sha256)
                .bind::<BigInt, _>(artifact.bytes)
                .bind::<diesel::sql_types::Integer, _>(i32::from(artifact.required))
                .bind::<Text, _>(&members)
                .bind::<Nullable<Text>, _>(artifact.cache_key.as_deref())
                .execute(&mut self.conn)?;
            }
        }
        Ok(())
    }
}

pub(crate) fn scalar_i64(conn: &mut SqliteConnection, sql: &str, key: &str) -> Result<i64> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }
    diesel::sql_query(sql)
        .bind::<Text, _>(key)
        .load::<Row>(conn)?
        .into_iter()
        .next()
        .map(|row| row.v)
        .ok_or_else(|| Error::NotFound(key.to_string()))
}

fn utc_now() -> String {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = duration.as_secs() as i64;
    let micros = duration.subsec_micros();
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = tod / 3600;
    let minute = (tod % 3600) / 60;
    let second = tod % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}Z")
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year as i32, m as u32, d as u32)
}

/// JSON text with sorted keys and one spelling per number. A host can turn on `serde_json`
/// features that keep the input's key order and number text, and those must not reach the
/// file or its digest.
fn canonical_json(object: serde_json::Map<String, serde_json::Value>) -> String {
    fn plain_numbers(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Number(number) => {
                if number.as_i64().is_none()
                    && number.as_u64().is_none()
                    && let Some(plain) = number.as_f64().and_then(serde_json::Number::from_f64)
                {
                    *number = plain;
                }
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(plain_numbers),
            serde_json::Value::Object(object) => object.values_mut().for_each(plain_numbers),
            _ => {}
        }
    }
    let mut value = serde_json::Value::Object(object);
    value.sort_all_objects();
    plain_numbers(&mut value);
    value.to_string()
}
