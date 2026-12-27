//! Boundary preparation and writes.

use super::{ReleaseWriter, SourceRef};
use crate::error::{Error, Result};
use crate::geom::envelope::{BBox, geographic_envelope};
use crate::geom::geodesic::area_m2;
use crate::geom::prepare::accept;
use crate::geom::wkb;
use crate::store::cached::cached_sql;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Double, Integer, Nullable, Text};
use geo_types::{Geometry, LineString, MultiPolygon};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};

/// One boundary to prepare.
#[derive(Clone, Debug)]
pub struct BoundaryInput {
    pub area_key: String,
    pub geometry: Geometry<f64>,
    pub source: SourceRef,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub source_properties: serde_json::Map<String, serde_json::Value>,
}

/// A boundary ready to write. Safe to build on any thread.
#[derive(Clone, Debug)]
pub struct PreparedBoundary {
    area_key: String,
    geom: Vec<u8>,
    shape: u64,
    display_geom: Vec<u8>,
    repaired: bool,
    display_repaired: bool,
    display_fell_back: bool,
    interior_point: (f64, f64),
    area_m2: f64,
    envelope: BBox,
    source: SourceRef,
    valid_from: Option<String>,
    valid_to: Option<String>,
    source_properties: serde_json::Map<String, serde_json::Value>,
}

impl PreparedBoundary {
    pub(crate) fn area_key(&self) -> &str {
        &self.area_key
    }

    /// The same for the same shape. Only this process can compare it.
    pub(crate) fn shape(&self) -> u64 {
        self.shape
    }

    /// Bytes of the two stored geometries.
    pub fn bytes(&self) -> usize {
        self.geom.len() + self.display_geom.len()
    }
}

/// Counts from one `put_boundaries` call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BoundaryStats {
    pub written: u64,
    pub repaired: u64,
    pub display_repaired: u64,
    pub display_fell_back: u64,
}

impl BoundaryStats {
    pub(crate) fn count(&mut self, boundary: &PreparedBoundary) {
        self.written += 1;
        self.repaired += u64::from(boundary.repaired);
        self.display_repaired += u64::from(boundary.display_repaired);
        self.display_fell_back += u64::from(boundary.display_fell_back);
    }
}

/// Accept, measure, envelope and encode one boundary.
pub fn prepare_boundary(input: &BoundaryInput) -> Result<PreparedBoundary> {
    let accepted = accept(&input.geometry)
        .map_err(|error| Error::InvalidArgument(format!("{}: {error}", input.area_key)))?;
    Ok(PreparedBoundary {
        area_key: input.area_key.clone(),
        geom: wkb::encode(&accepted.geom),
        shape: shape_digest(&accepted.geom),
        display_geom: wkb::encode(&accepted.display),
        repaired: accepted.repaired,
        display_repaired: accepted.display_repaired,
        display_fell_back: accepted.display_fell_back,
        interior_point: accepted.interior_point,
        area_m2: area_m2(&accepted.geom),
        envelope: geographic_envelope(&accepted.geom),
        source: input.source.clone(),
        valid_from: input.valid_from.clone(),
        valid_to: input.valid_to.clone(),
        source_properties: input.source_properties.clone(),
    })
}

/// A digest of a shape whose rings already have the usual directions. Where a ring starts and
/// the order of holes and polygons say nothing about the shape, so they make no difference.
fn shape_digest(shape: &MultiPolygon<f64>) -> u64 {
    fn of(value: impl Hash) -> u64 {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }
    fn sorted(digests: impl Iterator<Item = u64>) -> Vec<u64> {
        let mut digests: Vec<u64> = digests.collect();
        digests.sort_unstable();
        digests
    }
    fn ring(ring: &LineString<f64>) -> u64 {
        // The last point is the first again.
        let points = ring.0.split_last().map_or(&[][..], |(_, points)| points);
        let start = (0..points.len())
            .min_by(|&a, &b| {
                let (a, b) = (points[a], points[b]);
                a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y))
            })
            .unwrap_or(0);
        let mut hasher = DefaultHasher::new();
        for point in points[start..].iter().chain(&points[..start]) {
            // Adding zero makes -0 the same as 0.
            ((point.x + 0.0).to_bits(), (point.y + 0.0).to_bits()).hash(&mut hasher);
        }
        hasher.finish()
    }
    of(sorted(shape.iter().map(|polygon| {
        let holes = sorted(polygon.interiors().iter().map(ring));
        of((ring(polygon.exterior()), holes))
    })))
}

pub(crate) fn put_boundaries(
    writer: &mut ReleaseWriter,
    prepared: &[PreparedBoundary],
) -> Result<BoundaryStats> {
    let mut last: BTreeMap<String, &PreparedBoundary> = BTreeMap::new();
    for boundary in prepared {
        last.insert(boundary.area_key.clone(), boundary);
    }
    let mut stats = BoundaryStats::default();
    for boundary in last.values() {
        write_one(writer, boundary)?;
        stats.count(boundary);
    }
    Ok(stats)
}

fn write_one(writer: &mut ReleaseWriter, boundary: &PreparedBoundary) -> Result<()> {
    let Some(area_id) = lookup(
        writer,
        "SELECT id AS v FROM area WHERE area_key = ?",
        &boundary.area_key,
    )?
    else {
        return Err(Error::NotFound(format!(
            "query returned no rows for area key {}",
            boundary.area_key
        )));
    };
    let Some(source_release_id) = source_release_id(writer, &boundary.source)? else {
        return Err(Error::NotFound(format!(
            "query returned no rows for source release {} {}",
            boundary.source.source_key, boundary.source.release_key
        )));
    };
    let properties = super::canonical_json(boundary.source_properties.clone());
    cached_sql("DELETE FROM boundary_rtree WHERE id = ?")
        .bind::<BigInt, _>(area_id)
        .execute(writer.connection())?;
    cached_sql("DELETE FROM boundary WHERE area_id = ? AND display_tier = 0")
        .bind::<BigInt, _>(area_id)
        .execute(writer.connection())?;
    cached_sql(
        "INSERT INTO boundary (
            area_id, display_tier, source_release_id, geom, display_geom, repaired, area_m2,
            valid_from, valid_to, source_properties
         ) VALUES (?, 0, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind::<BigInt, _>(area_id)
    .bind::<BigInt, _>(source_release_id)
    .bind::<Binary, _>(&boundary.geom)
    .bind::<Binary, _>(&boundary.display_geom)
    .bind::<Integer, _>(i32::from(boundary.repaired))
    .bind::<Double, _>(boundary.area_m2)
    .bind::<Nullable<Text>, _>(boundary.valid_from.as_deref())
    .bind::<Nullable<Text>, _>(boundary.valid_to.as_deref())
    .bind::<Text, _>(&properties)
    .execute(writer.connection())?;
    cached_sql(
        "INSERT INTO boundary_rtree (id, min_x, max_x, min_y, max_y) VALUES (?, ?, ?, ?, ?)",
    )
    .bind::<BigInt, _>(area_id)
    .bind::<Double, _>(boundary.envelope.min_x)
    .bind::<Double, _>(boundary.envelope.max_x)
    .bind::<Double, _>(boundary.envelope.min_y)
    .bind::<Double, _>(boundary.envelope.max_y)
    .execute(writer.connection())?;
    cached_sql("DELETE FROM centroid_rtree WHERE id = ?")
        .bind::<BigInt, _>(area_id)
        .execute(writer.connection())?;
    let given = centroid_given(writer, area_id)?;
    if given == 0 {
        cached_sql("UPDATE area SET centroid_lon = ?, centroid_lat = ? WHERE id = ?")
            .bind::<Double, _>(boundary.interior_point.0)
            .bind::<Double, _>(boundary.interior_point.1)
            .bind::<BigInt, _>(area_id)
            .execute(writer.connection())?;
    }
    Ok(())
}

pub(crate) fn sync_centroid_rtree(writer: &mut ReleaseWriter, area_id: i64) -> Result<()> {
    cached_sql("DELETE FROM centroid_rtree WHERE id = ?")
        .bind::<BigInt, _>(area_id)
        .execute(writer.connection())?;
    if has_boundary(writer, area_id)? {
        return Ok(());
    }
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Nullable<Double>)]
        lon: Option<f64>,
        #[diesel(sql_type = Nullable<Double>)]
        lat: Option<f64>,
        #[diesel(sql_type = Integer)]
        given: i32,
    }
    let row = cached_sql(
        "SELECT centroid_lon AS lon, centroid_lat AS lat, centroid_given AS given FROM area WHERE id = ?",
    )
    .bind::<BigInt, _>(area_id)
    .load::<Row>(writer.connection())?
    .into_iter()
    .next();
    if let Some(row) = row
        && row.given == 1
        && let (Some(lon), Some(lat)) = (row.lon, row.lat)
    {
        cached_sql(
            "INSERT INTO centroid_rtree (id, min_x, max_x, min_y, max_y) VALUES (?, ?, ?, ?, ?)",
        )
        .bind::<BigInt, _>(area_id)
        .bind::<Double, _>(lon)
        .bind::<Double, _>(lon)
        .bind::<Double, _>(lat)
        .bind::<Double, _>(lat)
        .execute(writer.connection())?;
    }
    Ok(())
}

fn has_boundary(writer: &mut ReleaseWriter, area_id: i64) -> Result<bool> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }
    let count = cached_sql("SELECT count(*) AS v FROM boundary WHERE area_id = ?")
        .bind::<BigInt, _>(area_id)
        .load::<Row>(writer.connection())?
        .into_iter()
        .next()
        .map(|row| row.v)
        .unwrap_or(0);
    Ok(count > 0)
}

fn centroid_given(writer: &mut ReleaseWriter, area_id: i64) -> Result<i32> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Integer)]
        v: i32,
    }
    Ok(
        cached_sql("SELECT centroid_given AS v FROM area WHERE id = ?")
            .bind::<BigInt, _>(area_id)
            .load::<Row>(writer.connection())?
            .into_iter()
            .next()
            .map(|row| row.v)
            .unwrap_or(0),
    )
}

fn source_release_id(writer: &mut ReleaseWriter, source: &SourceRef) -> Result<Option<i64>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }
    Ok(cached_sql(
        "SELECT source_release.id AS v
         FROM source_release
         JOIN source ON source.id = source_release.source_id
         WHERE source.source_key = ? AND source_release.release_key = ?",
    )
    .bind::<Text, _>(&source.source_key)
    .bind::<Text, _>(&source.release_key)
    .load::<Row>(writer.connection())?
    .into_iter()
    .next()
    .map(|row| row.v))
}

fn lookup(writer: &mut ReleaseWriter, sql: &'static str, key: &str) -> Result<Option<i64>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }
    Ok(cached_sql(sql)
        .bind::<Text, _>(key)
        .load::<Row>(writer.connection())?
        .into_iter()
        .next()
        .map(|row| row.v))
}
