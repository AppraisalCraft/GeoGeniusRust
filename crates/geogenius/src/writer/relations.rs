//! Relations, retirement and artifact observations.

use super::ReleaseWriter;
use crate::error::{Error, Result};
use crate::geom::overlay::{Measurement, RelationType};
use crate::store::cached::cached_sql;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Double, Nullable, Text};

/// A relation a provider asserts.
#[derive(Clone, Debug)]
pub struct AssertedRelation {
    pub parent_area_key: String,
    pub child_area_key: String,
    pub relation_type: RelationType,
}

/// A measured relation row.
#[derive(Clone, Debug)]
pub struct MeasuredRelation {
    pub parent_area_id: i64,
    pub child_area_id: i64,
    pub measurement: Measurement,
}

/// Where an artifact's bytes came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtifactOrigin {
    Downloaded,
    Cached,
    OperatorSupplied,
}

impl ArtifactOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Downloaded => "downloaded",
            Self::Cached => "cached",
            Self::OperatorSupplied => "operator_supplied",
        }
    }
}

impl serde::Serialize for ArtifactOrigin {
    fn serialize<S: serde::Serializer>(&self, to: S) -> std::result::Result<S::Ok, S::Error> {
        to.serialize_str(self.as_str())
    }
}

impl std::str::FromStr for ArtifactOrigin {
    type Err = crate::error::Error;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value {
            "downloaded" => Ok(Self::Downloaded),
            "cached" => Ok(Self::Cached),
            "operator_supplied" => Ok(Self::OperatorSupplied),
            _ => Err(crate::error::Error::InvalidArgument(format!(
                "unknown artifact origin {value:?}"
            ))),
        }
    }
}

/// Observed digest and size of one artifact.
#[derive(Clone, Debug)]
pub struct ArtifactObservation {
    pub logical_name: String,
    pub sha256: String,
    pub bytes: i64,
    pub origin: ArtifactOrigin,
}

pub(crate) fn put_asserted_relations(
    writer: &mut ReleaseWriter,
    edges: &[AssertedRelation],
) -> Result<u64> {
    // The last type wins within a batch, as it does across batches.
    let mut last = std::collections::BTreeMap::new();
    for edge in edges {
        if edge.parent_area_key == edge.child_area_key {
            return Err(Error::InvalidArgument(
                "a relation cannot name the same area twice".into(),
            ));
        }
        let parent = area_id(writer, &edge.parent_area_key)?;
        let child = area_id(writer, &edge.child_area_key)?;
        last.insert((parent, child), edge.relation_type);
    }
    for ((parent, child), relation_type) in &last {
        cached_sql(
            "INSERT INTO relation (
                parent_area_id, child_area_id, relation_type,
                intersection_area_m2, parent_coverage, child_coverage
             ) VALUES (?, ?, ?, NULL, NULL, NULL)
             ON CONFLICT(parent_area_id, child_area_id) DO UPDATE SET
                relation_type = excluded.relation_type,
                intersection_area_m2 = NULL,
                parent_coverage = NULL,
                child_coverage = NULL",
        )
        .bind::<BigInt, _>(parent)
        .bind::<BigInt, _>(child)
        .bind::<Text, _>(relation_type.as_str())
        .execute(writer.connection())?;
    }
    Ok(last.len() as u64)
}

pub(crate) fn delete_measured_relations(writer: &mut ReleaseWriter) -> Result<u64> {
    let deleted = cached_sql("DELETE FROM relation WHERE intersection_area_m2 IS NOT NULL")
        .execute(writer.connection())?;
    Ok(deleted as u64)
}

pub(crate) fn put_measured_relations(
    writer: &mut ReleaseWriter,
    rows: &[MeasuredRelation],
) -> Result<u64> {
    let mut written = 0;
    for row in rows {
        if row.parent_area_id == row.child_area_id {
            return Err(Error::InvalidArgument(
                "a relation cannot name the same area twice".into(),
            ));
        }
        // An asserted relation has no measurements and always wins.
        written += cached_sql(
            "INSERT INTO relation (
                parent_area_id, child_area_id, relation_type,
                intersection_area_m2, parent_coverage, child_coverage
             ) VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(parent_area_id, child_area_id) DO UPDATE SET
                relation_type = excluded.relation_type,
                intersection_area_m2 = excluded.intersection_area_m2,
                parent_coverage = excluded.parent_coverage,
                child_coverage = excluded.child_coverage
             WHERE relation.intersection_area_m2 IS NOT NULL",
        )
        .bind::<BigInt, _>(row.parent_area_id)
        .bind::<BigInt, _>(row.child_area_id)
        .bind::<Text, _>(row.measurement.relation_type.as_str())
        .bind::<Double, _>(row.measurement.intersection_area_m2)
        .bind::<Double, _>(row.measurement.parent_coverage)
        .bind::<Double, _>(row.measurement.child_coverage)
        .execute(writer.connection())? as u64;
    }
    Ok(written)
}

pub(crate) fn retire_area(
    writer: &mut ReleaseWriter,
    area_key: &str,
    retired_at: &str,
    successor_area_key: Option<&str>,
) -> Result<()> {
    if successor_area_key == Some(area_key) {
        return Err(Error::InvalidArgument(
            "successor must not be the area itself".into(),
        ));
    }
    let changed =
        cached_sql("UPDATE area SET retired_at = ?, successor_area_key = ? WHERE area_key = ?")
            .bind::<Text, _>(retired_at)
            .bind::<Nullable<Text>, _>(successor_area_key)
            .bind::<Text, _>(area_key)
            .execute(writer.connection())?;
    if changed == 0 {
        return Err(Error::NotFound(format!(
            "query returned no rows for area key {area_key}"
        )));
    }
    Ok(())
}

pub(crate) fn record_observations(
    writer: &mut ReleaseWriter,
    observations: &[ArtifactObservation],
) -> Result<()> {
    for observation in observations {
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
            #[diesel(sql_type = Nullable<Text>)]
            origin: Option<String>,
        }
        let row = cached_sql(
            "SELECT expected_sha256, expected_bytes, observed_sha256, observed_bytes, origin
             FROM artifact WHERE logical_name = ?",
        )
        .bind::<Text, _>(&observation.logical_name)
        .load::<Row>(writer.connection())?
        .into_iter()
        .next()
        .ok_or_else(|| {
            Error::NotFound(format!(
                "query returned no rows for artifact {}",
                observation.logical_name
            ))
        })?;
        if observation.sha256 != row.expected_sha256 || observation.bytes != row.expected_bytes {
            return Err(Error::Constraint(format!(
                "observation of {} does not match the declared digest and size",
                observation.logical_name
            )));
        }
        if let Some(existing) = row.observed_sha256 {
            if existing == observation.sha256
                && row.observed_bytes == Some(observation.bytes)
                && row.origin.as_deref() == Some(observation.origin.as_str())
            {
                continue;
            }
            return Err(Error::Constraint(format!(
                "artifact {} already has a different observation",
                observation.logical_name
            )));
        }
        cached_sql(
            "UPDATE artifact SET observed_sha256 = ?, observed_bytes = ?, origin = ? WHERE logical_name = ?",
        )
        .bind::<Text, _>(&observation.sha256)
        .bind::<BigInt, _>(observation.bytes)
        .bind::<Text, _>(observation.origin.as_str())
        .bind::<Text, _>(&observation.logical_name)
        .execute(writer.connection())?;
    }
    Ok(())
}

fn area_id(writer: &mut ReleaseWriter, area_key: &str) -> Result<i64> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }
    cached_sql("SELECT id AS v FROM area WHERE area_key = ?")
        .bind::<Text, _>(area_key)
        .load::<Row>(writer.connection())?
        .into_iter()
        .next()
        .map(|row| row.v)
        .ok_or_else(|| Error::NotFound(format!("query returned no rows for area key {area_key}")))
}
