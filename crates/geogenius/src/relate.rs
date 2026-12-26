//! Measured-relation rebuild.

use crate::error::{Error, Result};
use crate::geom::envelope::BBox;
use crate::geom::overlay::{MeasurePath, ParentMeasurer};
use crate::geom::wkb::decode;
use crate::writer::{MeasuredRelation, ReleaseWriter};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Double, Integer, Text};
use std::collections::BTreeSet;

/// Byte budgets for one rebuild.
#[derive(Clone, Debug)]
pub struct RelateOptions {
    pub wave_bytes: usize,
    pub chunk_bytes: usize,
}

impl Default for RelateOptions {
    fn default() -> Self {
        Self {
            wave_bytes: 256 * 1024 * 1024,
            chunk_bytes: 32 * 1024 * 1024,
        }
    }
}

/// Progress after one wave.
#[derive(Clone, Copy, Debug)]
pub struct RelateProgress {
    pub parents_done: u64,
    pub parents_total: u64,
    pub relations: u64,
}

/// Counts from one rebuild.
#[derive(Clone, Copy, Debug, Default)]
pub struct RelateStats {
    pub parents: u64,
    pub pairs: u64,
    pub no_interior_contact: u64,
    pub covered: u64,
    pub overlaid: u64,
    pub retried: u64,
    pub unresolved: u64,
    pub zero_area: u64,
    pub contains: u64,
    pub mostly_contains: u64,
    pub overlaps: u64,
    pub near_threshold: u64,
    pub peak_inflight_bytes: u64,
}

struct Boundary {
    area_id: i64,
    area_key: String,
    rank: i32,
    area_m2: f64,
    bytes: usize,
    envelope: BBox,
}

struct Unit {
    parent: usize,
    children: Vec<usize>,
    parent_bytes: Vec<u8>,
    child_bytes: Vec<Vec<u8>>,
}

/// Delete measured relations and rebuild them.
pub fn rebuild_measured(
    writer: &mut ReleaseWriter,
    pool: &rayon::ThreadPool,
    options: &RelateOptions,
    cancelled: &(dyn Fn() -> bool + Sync),
    progress: &mut dyn FnMut(RelateProgress),
) -> Result<RelateStats> {
    if options.wave_bytes == 0 || options.chunk_bytes == 0 {
        return Err(Error::InvalidArgument(
            "wave_bytes and chunk_bytes must be positive".into(),
        ));
    }
    writer.delete_measured_relations()?;
    let asserted = asserted_pairs(writer)?;
    let boundaries = load_boundaries(writer)?;
    let parents_total = boundaries.len() as u64;
    let mut stats = RelateStats {
        parents: parents_total,
        ..RelateStats::default()
    };
    let mut parents_done = 0u64;
    let mut relations = 0u64;
    let mut wave: Vec<Unit> = Vec::new();
    let mut inflight = 0usize;

    for parent_index in 0..boundaries.len() {
        let children = candidates(&boundaries, parent_index);
        if children.is_empty() {
            parents_done += 1;
            continue;
        }
        let parent_blob = load_blob(writer, boundaries[parent_index].area_id)?;
        let mut chunk_children = Vec::new();
        let mut chunk_blobs = Vec::new();
        let mut chunk_bytes = 0usize;
        for child_index in children {
            let child_len = boundaries[child_index].bytes;
            let pair_bytes = parent_blob.len() + child_len;
            let alone = pair_bytes > options.wave_bytes || pair_bytes > options.chunk_bytes;
            let chunk_full = !chunk_children.is_empty()
                && (chunk_bytes + child_len > options.chunk_bytes
                    || inflight + parent_blob.len() + chunk_bytes + child_len > options.wave_bytes);
            if chunk_full || alone {
                if !chunk_children.is_empty() {
                    push_unit(
                        &mut wave,
                        &mut inflight,
                        parent_index,
                        &parent_blob,
                        std::mem::take(&mut chunk_children),
                        std::mem::take(&mut chunk_blobs),
                    );
                    chunk_bytes = 0;
                }
                if inflight > 0 && (alone || inflight + pair_bytes > options.wave_bytes) {
                    run_wave(
                        writer,
                        pool,
                        &boundaries,
                        &asserted,
                        &mut wave,
                        &mut stats,
                        &mut relations,
                    )?;
                    inflight = 0;
                    parents_done_report(progress, parents_done, parents_total, relations);
                    if cancelled() {
                        return Err(Error::Cancelled);
                    }
                }
            }
            let child_blob = load_blob(writer, boundaries[child_index].area_id)?;
            if alone {
                push_unit(
                    &mut wave,
                    &mut inflight,
                    parent_index,
                    &parent_blob,
                    vec![child_index],
                    vec![child_blob],
                );
                run_wave(
                    writer,
                    pool,
                    &boundaries,
                    &asserted,
                    &mut wave,
                    &mut stats,
                    &mut relations,
                )?;
                inflight = 0;
                parents_done_report(progress, parents_done, parents_total, relations);
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                continue;
            }
            chunk_bytes += child_blob.len();
            chunk_children.push(child_index);
            chunk_blobs.push(child_blob);
        }
        if !chunk_children.is_empty() {
            if inflight > 0 && inflight + parent_blob.len() + chunk_bytes > options.wave_bytes {
                run_wave(
                    writer,
                    pool,
                    &boundaries,
                    &asserted,
                    &mut wave,
                    &mut stats,
                    &mut relations,
                )?;
                inflight = 0;
                parents_done_report(progress, parents_done, parents_total, relations);
                if cancelled() {
                    return Err(Error::Cancelled);
                }
            }
            push_unit(
                &mut wave,
                &mut inflight,
                parent_index,
                &parent_blob,
                chunk_children,
                chunk_blobs,
            );
        }
        stats.peak_inflight_bytes = stats.peak_inflight_bytes.max(inflight as u64);
        parents_done += 1;
    }
    if !wave.is_empty() {
        run_wave(
            writer,
            pool,
            &boundaries,
            &asserted,
            &mut wave,
            &mut stats,
            &mut relations,
        )?;
    }
    progress(RelateProgress {
        parents_done: parents_total,
        parents_total,
        relations,
    });
    if cancelled() {
        return Err(Error::Cancelled);
    }
    Ok(stats)
}

fn parents_done_report(
    progress: &mut dyn FnMut(RelateProgress),
    parents_done: u64,
    parents_total: u64,
    relations: u64,
) {
    progress(RelateProgress {
        parents_done,
        parents_total,
        relations,
    });
}

fn push_unit(
    wave: &mut Vec<Unit>,
    inflight: &mut usize,
    parent: usize,
    parent_blob: &[u8],
    children: Vec<usize>,
    child_bytes: Vec<Vec<u8>>,
) {
    let already = wave.iter().any(|unit| unit.parent == parent);
    if !already {
        *inflight += parent_blob.len();
    }
    *inflight += child_bytes.iter().map(Vec::len).sum::<usize>();
    wave.push(Unit {
        parent,
        children,
        parent_bytes: parent_blob.to_vec(),
        child_bytes,
    });
}

fn run_wave(
    writer: &mut ReleaseWriter,
    pool: &rayon::ThreadPool,
    boundaries: &[Boundary],
    asserted: &BTreeSet<(i64, i64)>,
    wave: &mut Vec<Unit>,
    stats: &mut RelateStats,
    relations: &mut u64,
) -> Result<()> {
    use rayon::prelude::*;
    let units = std::mem::take(wave);
    let measured: Vec<Vec<(Option<MeasuredRelation>, MeasurePath)>> = pool.install(|| {
        units
            .par_iter()
            .map(|unit| measure_unit(boundaries, unit))
            .collect()
    });
    let mut rows = Vec::new();
    for unit_rows in measured {
        for (row, path) in unit_rows {
            stats.pairs += 1;
            match path {
                MeasurePath::ZeroArea => stats.zero_area += 1,
                MeasurePath::NoInteriorContact => stats.no_interior_contact += 1,
                MeasurePath::Covered => stats.covered += 1,
                MeasurePath::Overlay => stats.overlaid += 1,
                MeasurePath::OverlayRetried => {
                    stats.overlaid += 1;
                    stats.retried += 1;
                }
                MeasurePath::Unresolved => stats.unresolved += 1,
            }
            let Some(row) = row else {
                continue;
            };
            if asserted.contains(&(row.parent_area_id, row.child_area_id)) {
                continue;
            }
            match row.measurement.relation_type {
                crate::geom::overlay::RelationType::Contains => stats.contains += 1,
                crate::geom::overlay::RelationType::MostlyContains => stats.mostly_contains += 1,
                crate::geom::overlay::RelationType::Overlaps => stats.overlaps += 1,
            }
            if crate::geom::overlay::near_threshold(row.measurement.child_coverage) {
                stats.near_threshold += 1;
            }
            rows.push(row);
        }
    }
    *relations += rows.len() as u64;
    if !rows.is_empty() {
        writer.put_measured_relations(&rows)?;
    }
    Ok(())
}

fn measure_unit(
    boundaries: &[Boundary],
    unit: &Unit,
) -> Vec<(Option<MeasuredRelation>, MeasurePath)> {
    let parent = decode(&unit.parent_bytes).expect("stored boundary decodes");
    let measurer = ParentMeasurer::new(&parent, boundaries[unit.parent].area_m2);
    let mut rows = Vec::new();
    for (child_index, blob) in unit.children.iter().zip(unit.child_bytes.iter()) {
        let child = decode(blob).expect("stored boundary decodes");
        let (measurement, path) = measurer.measure(&child, boundaries[*child_index].area_m2);
        rows.push((
            measurement.map(|measurement| MeasuredRelation {
                parent_area_id: boundaries[unit.parent].area_id,
                child_area_id: boundaries[*child_index].area_id,
                measurement,
            }),
            path,
        ));
    }
    rows
}

fn candidates(boundaries: &[Boundary], parent: usize) -> Vec<usize> {
    let mut found = Vec::new();
    for (index, child) in boundaries.iter().enumerate() {
        if child.rank > boundaries[parent].rank
            && boundaries[parent].envelope.intersects(&child.envelope)
        {
            found.push(index);
        }
    }
    found.sort_by(|a, b| boundaries[*a].area_key.cmp(&boundaries[*b].area_key));
    found
}

fn load_boundaries(writer: &mut ReleaseWriter) -> Result<Vec<Boundary>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        area_id: i64,
        #[diesel(sql_type = Text)]
        area_key: String,
        #[diesel(sql_type = Integer)]
        rank: i32,
        #[diesel(sql_type = Double)]
        area_m2: f64,
        #[diesel(sql_type = BigInt)]
        bytes: i64,
        #[diesel(sql_type = Double)]
        min_x: f64,
        #[diesel(sql_type = Double)]
        max_x: f64,
        #[diesel(sql_type = Double)]
        min_y: f64,
        #[diesel(sql_type = Double)]
        max_y: f64,
    }
    let rows = diesel::sql_query(
        "SELECT area.id AS area_id, area.area_key, area_type.rank, boundary.area_m2,
                length(boundary.geom) AS bytes,
                boundary_rtree.min_x, boundary_rtree.max_x, boundary_rtree.min_y, boundary_rtree.max_y
         FROM boundary
         JOIN area ON area.id = boundary.area_id
         JOIN area_type ON area_type.id = area.area_type_id
         JOIN boundary_rtree ON boundary_rtree.id = area.id
         WHERE boundary.display_tier = 0
         ORDER BY area.area_key",
    )
    .load::<Row>(writer.connection())?;
    Ok(rows
        .into_iter()
        .map(|row| Boundary {
            area_id: row.area_id,
            area_key: row.area_key,
            rank: row.rank,
            area_m2: row.area_m2,
            bytes: row.bytes as usize,
            envelope: BBox {
                min_x: row.min_x,
                min_y: row.min_y,
                max_x: row.max_x,
                max_y: row.max_y,
            },
        })
        .collect())
}

fn load_blob(writer: &mut ReleaseWriter, area_id: i64) -> Result<Vec<u8>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Binary)]
        geom: Vec<u8>,
    }
    diesel::sql_query("SELECT geom FROM boundary WHERE area_id = ? AND display_tier = 0")
        .bind::<BigInt, _>(area_id)
        .load::<Row>(writer.connection())?
        .into_iter()
        .next()
        .map(|row| row.geom)
        .ok_or_else(|| Error::NotFound(format!("boundary {area_id}")))
}

fn asserted_pairs(writer: &mut ReleaseWriter) -> Result<BTreeSet<(i64, i64)>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        parent_area_id: i64,
        #[diesel(sql_type = BigInt)]
        child_area_id: i64,
    }
    Ok(diesel::sql_query(
        "SELECT parent_area_id, child_area_id FROM relation WHERE intersection_area_m2 IS NULL",
    )
    .load::<Row>(writer.connection())?
    .into_iter()
    .map(|row| (row.parent_area_id, row.child_area_id))
    .collect())
}
