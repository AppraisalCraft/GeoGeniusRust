//! Measured-relation rebuild.

use crate::error::{Error, Result};
use crate::geom::envelope::BBox;
use crate::geom::overlay::{MeasurePath, ParentMeasurer};
use crate::geom::wkb::decode;
use crate::writer::{MeasuredRelation, ReleaseWriter};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Double, Integer, Text};
use std::collections::BTreeSet;
use std::sync::Arc;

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
    parent_bytes: Arc<Vec<u8>>,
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
    let stats = RelateStats {
        parents: boundaries.len() as u64,
        ..RelateStats::default()
    };
    let mut rebuild = Rebuild {
        writer,
        pool,
        boundaries: &boundaries,
        asserted: &asserted,
        cancelled,
        progress,
        wave: Vec::new(),
        live_bytes: 0,
        parents_done: 0,
        relations: 0,
        stats,
    };
    for parent in 0..boundaries.len() {
        rebuild.add_parent(parent, options)?;
        rebuild.parents_done += 1;
    }
    rebuild.run_wave()?;
    rebuild.report()?;
    Ok(rebuild.stats)
}

struct Rebuild<'a> {
    writer: &'a mut ReleaseWriter,
    pool: &'a rayon::ThreadPool,
    boundaries: &'a [Boundary],
    asserted: &'a BTreeSet<(i64, i64)>,
    cancelled: &'a (dyn Fn() -> bool + Sync),
    progress: &'a mut dyn FnMut(RelateProgress),
    wave: Vec<Unit>,
    /// WKB bytes held now: the parent being walked, its open chunk, and the wave.
    live_bytes: usize,
    parents_done: u64,
    relations: u64,
    stats: RelateStats,
}

impl Rebuild<'_> {
    /// Queue one parent's candidates, running the wave before a blob that would not fit is
    /// loaded. A pair over either budget by itself is measured with nothing else held.
    fn add_parent(&mut self, parent: usize, options: &RelateOptions) -> Result<()> {
        let parent_len = self.boundaries[parent].bytes;
        let mut held: Option<Arc<Vec<u8>>> = None;
        let mut chunk = Vec::new();
        let mut chunk_bytes = 0;
        for child in candidates(self.boundaries, parent) {
            let child_len = self.boundaries[child].bytes;
            let pair = parent_len + child_len;
            let alone = pair > options.wave_bytes || pair > options.chunk_bytes;
            let needed = child_len + if held.is_some() { 0 } else { parent_len };
            let full = self.live_bytes + needed > options.wave_bytes;
            if let Some(bytes) = &held
                && (alone || full || chunk_bytes + child_len > options.chunk_bytes)
            {
                self.close_chunk(parent, bytes, &mut chunk);
                chunk_bytes = 0;
            }
            if (alone || full) && !self.wave.is_empty() {
                self.run_wave()?;
                self.live_bytes = held.as_ref().map_or(0, |bytes| bytes.len());
                self.report()?;
            }
            let bytes = match &held {
                Some(bytes) => bytes.clone(),
                None => held.insert(Arc::new(self.load(parent)?)).clone(),
            };
            chunk.push((child, self.load(child)?));
            chunk_bytes += child_len;
            if alone {
                self.close_chunk(parent, &bytes, &mut chunk);
                chunk_bytes = 0;
                self.run_wave()?;
                self.live_bytes = bytes.len();
                self.report()?;
            }
        }
        if let Some(bytes) = held {
            self.close_chunk(parent, &bytes, &mut chunk);
        }
        if self.wave.is_empty() {
            self.live_bytes = 0;
        }
        Ok(())
    }

    fn load(&mut self, index: usize) -> Result<Vec<u8>> {
        let blob = load_blob(self.writer, self.boundaries[index].area_id)?;
        self.live_bytes += blob.len();
        self.stats.peak_inflight_bytes = self.stats.peak_inflight_bytes.max(self.live_bytes as u64);
        Ok(blob)
    }

    fn close_chunk(
        &mut self,
        parent: usize,
        parent_bytes: &Arc<Vec<u8>>,
        chunk: &mut Vec<(usize, Vec<u8>)>,
    ) {
        if chunk.is_empty() {
            return;
        }
        let (children, child_bytes) = chunk.drain(..).unzip();
        self.wave.push(Unit {
            parent,
            children,
            parent_bytes: Arc::clone(parent_bytes),
            child_bytes,
        });
    }

    fn report(&mut self) -> Result<()> {
        (self.progress)(RelateProgress {
            parents_done: self.parents_done,
            parents_total: self.stats.parents,
            relations: self.relations,
        });
        if (self.cancelled)() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    /// Measure the queued units on the pool and write their rows in input order.
    fn run_wave(&mut self) -> Result<()> {
        use rayon::prelude::*;
        let units = std::mem::take(&mut self.wave);
        let boundaries = self.boundaries;
        let measured: Vec<Vec<(Option<MeasuredRelation>, MeasurePath)>> = self.pool.install(|| {
            units
                .par_iter()
                .map(|unit| measure_unit(boundaries, unit))
                .collect()
        });
        let stats = &mut self.stats;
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
                if self
                    .asserted
                    .contains(&(row.parent_area_id, row.child_area_id))
                {
                    continue;
                }
                match row.measurement.relation_type {
                    crate::geom::overlay::RelationType::Contains => stats.contains += 1,
                    crate::geom::overlay::RelationType::MostlyContains => {
                        stats.mostly_contains += 1
                    }
                    crate::geom::overlay::RelationType::Overlaps => stats.overlaps += 1,
                }
                if crate::geom::overlay::near_threshold(row.measurement.child_coverage) {
                    stats.near_threshold += 1;
                }
                rows.push(row);
            }
        }
        self.relations += rows.len() as u64;
        if !rows.is_empty() {
            self.writer.put_measured_relations(&rows)?;
        }
        Ok(())
    }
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
