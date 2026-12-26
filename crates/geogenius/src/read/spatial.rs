//! Reading by point, shape and distance.

use super::{AreaMatch, Filter, Hit, Limit, MatchMethod, Open, Snapshot, required};
use crate::error::{Error, Result};
use crate::geom::covers::covers_point;
use crate::geom::envelope::{BBox, geographic_envelope, radius_boxes};
use crate::geom::geodesic::{area_m2, distance_to_m, inverse_m};
use crate::geom::overlay::intersection_area_m2;
use crate::geom::prepare::accept;
use crate::geom::wkb::decode;
use diesel::connection::DefaultLoadingMode;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Double, Integer, Text};
use geo::Intersects;
use geo_types::{Geometry, MultiPolygon};
use std::collections::HashSet;

/// Farther than any two points on Earth are apart, in metres.
const WHOLE_EARTH_M: f64 = 20_100_000.0;

/// The boundary of one area.
#[derive(Clone, Debug, PartialEq)]
pub struct BoundaryGeometry {
    pub area_key: String,
    pub geom: MultiPolygon<f64>,
    /// The same shape at six decimal places, for drawing.
    pub display: MultiPolygon<f64>,
    /// Whether the source's shape was invalid and had to be repaired.
    pub repaired: bool,
    pub area_m2: f64,
}

impl Snapshot {
    /// The areas whose boundary contains a point, edges included, by area key.
    pub fn areas_for_point(&self, lon: f64, lat: f64, filter: &Filter) -> Result<Vec<AreaMatch>> {
        require_position(lon, lat)?;
        let probe = BBox {
            min_x: lon,
            min_y: lat,
            max_x: lon,
            max_y: lat,
        };
        let hits = self.find(filter, |release, conditions| {
            let mut hits = Vec::new();
            release.each_boundary(probe, conditions, |row, geom| {
                if covers_point(&geom, lon, lat) {
                    hits.push(row.hit());
                }
            })?;
            Ok(hits)
        })?;
        self.rows_by_key(hits, MatchMethod::Containment)
    }

    /// The areas that share some surface with a polygon or multipolygon, by area key. The
    /// shape is checked and repaired the way an imported boundary is.
    pub fn areas_for_geometry(
        &self,
        geometry: &Geometry<f64>,
        filter: &Filter,
    ) -> Result<Vec<AreaMatch>> {
        let input = accept(geometry)?.geom;
        let input_area = area_m2(&input);
        let envelope = geographic_envelope(&input);
        let hits = self.find(filter, |release, conditions| {
            let mut hits = Vec::new();
            release.each_boundary(envelope, conditions, |row, geom| {
                if !geom.intersects(&input) {
                    return;
                }
                let shared = intersection_area_m2(&geom, &input);
                if shared > 0.0 {
                    let percent = |whole: f64| Some((100.0 * shared / whole).clamp(0.0, 100.0));
                    hits.push(Hit {
                        intersection_area_m2: Some(shared),
                        coverage_of_input: percent(input_area),
                        coverage_of_area: percent(row.area_m2),
                        ..row.hit()
                    });
                }
            })?;
            Ok(hits)
        })?;
        self.rows_by_key(hits, MatchMethod::Overlap)
    }

    /// The areas within a distance of a point, nearest first. An area without a boundary is
    /// measured to its centroid.
    pub fn areas_near(
        &self,
        lon: f64,
        lat: f64,
        radius_m: f64,
        limit: Limit,
        filter: &Filter,
    ) -> Result<Vec<AreaMatch>> {
        require_position(lon, lat)?;
        if radius_m.is_nan() || radius_m <= 0.0 {
            return Err(Error::InvalidArgument("radius must be positive".into()));
        }
        let boxes = radius_boxes(lon, lat, radius_m.min(WHOLE_EARTH_M));
        let mut hits = self.find(filter, |release, conditions| {
            let mut hits = Vec::new();
            let mut keep = |hit: Hit, distance: f64| {
                if distance <= radius_m {
                    hits.push(Hit {
                        distance_m: Some(distance),
                        ..hit
                    });
                }
            };
            // An area can meet both boxes of a circle that crosses the antimeridian.
            let mut seen = HashSet::new();
            for bbox in &boxes {
                release.each_boundary(*bbox, conditions, |row, geom| {
                    if seen.insert(row.id) {
                        keep(row.hit(), distance_to_m(&geom, lon, lat));
                    }
                })?;
                for row in release.centroids(*bbox, conditions)? {
                    if seen.insert(row.id) {
                        let distance = inverse_m((lon, lat), (row.lon, row.lat));
                        let hit = Hit {
                            area_id: row.id,
                            area_key: row.area_key,
                            ..Hit::default()
                        };
                        keep(hit, distance);
                    }
                }
            }
            Ok(hits)
        })?;
        hits.sort_by(|a, b| {
            let distance = |hit: &Hit| hit.distance_m.unwrap_or(f64::INFINITY);
            distance(a)
                .total_cmp(&distance(b))
                .then_with(|| a.area_key.cmp(&b.area_key))
        });
        limit.cut(&mut hits);
        self.rows(hits, MatchMethod::Proximity)
    }

    /// The boundary of an area. `None` when the filter finds no such area or it has none.
    pub fn boundary(&self, area_key: &str, filter: &Filter) -> Result<Option<BoundaryGeometry>> {
        #[derive(QueryableByName)]
        struct Row {
            #[diesel(sql_type = Binary)]
            geom: Vec<u8>,
            #[diesel(sql_type = Binary)]
            display_geom: Vec<u8>,
            #[diesel(sql_type = Integer)]
            repaired: i32,
            #[diesel(sql_type = Double)]
            area_m2: f64,
        }
        required(area_key, "area key is required")?;
        let mut found = None;
        self.find(filter, |release, conditions| {
            let rows: Vec<Row> = diesel::sql_query(format!(
                "SELECT geom, display_geom, repaired, area_m2
                 FROM area JOIN boundary ON boundary.area_id = area.id AND display_tier = 0
                 WHERE area.area_key = ?{conditions}"
            ))
            .bind::<Text, _>(area_key)
            .load(&mut release.conn)?;
            for row in rows {
                found = Some(BoundaryGeometry {
                    area_key: area_key.into(),
                    geom: decode(&row.geom)?,
                    display: decode(&row.display_geom)?,
                    repaired: row.repaired != 0,
                    area_m2: row.area_m2,
                });
            }
            Ok(Vec::new())
        })?;
        Ok(found)
    }
}

fn require_position(lon: f64, lat: f64) -> Result<()> {
    // Neither range contains NaN.
    if (-180.0..=180.0).contains(&lon) && (-90.0..=90.0).contains(&lat) {
        Ok(())
    } else {
        Err(Error::InvalidArgument(
            "longitude and latitude are out of range".into(),
        ))
    }
}

#[derive(QueryableByName)]
struct BoundaryRow {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Text)]
    area_key: String,
    #[diesel(sql_type = Double)]
    area_m2: f64,
    #[diesel(sql_type = Binary)]
    geom: Vec<u8>,
}

impl BoundaryRow {
    fn hit(&self) -> Hit {
        Hit {
            area_id: self.id,
            area_key: self.area_key.clone(),
            ..Hit::default()
        }
    }
}

#[derive(QueryableByName)]
struct CentroidRow {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Text)]
    area_key: String,
    #[diesel(sql_type = Double)]
    lon: f64,
    #[diesel(sql_type = Double)]
    lat: f64,
}

const MEETS_BOX: &str = "min_x <= ? AND max_x >= ? AND min_y <= ? AND max_y >= ?";

impl Open {
    /// Visit every boundary whose envelope meets the box, holding one at a time.
    fn each_boundary(
        &mut self,
        bbox: BBox,
        conditions: &str,
        mut visit: impl FnMut(&BoundaryRow, MultiPolygon<f64>),
    ) -> Result<()> {
        // CROSS JOIN makes SQLite start at the R*Tree.
        let rows = diesel::sql_query(format!(
            "SELECT area.id, area.area_key, boundary.area_m2, boundary.geom
             FROM boundary_rtree AS envelope
             CROSS JOIN area ON area.id = envelope.id
             CROSS JOIN boundary ON boundary.area_id = envelope.id AND display_tier = 0
             WHERE {MEETS_BOX}{conditions}"
        ))
        .bind::<Double, _>(bbox.max_x)
        .bind::<Double, _>(bbox.min_x)
        .bind::<Double, _>(bbox.max_y)
        .bind::<Double, _>(bbox.min_y)
        .load_iter::<BoundaryRow, DefaultLoadingMode>(&mut self.conn)?;
        for row in rows {
            let row = row?;
            let geom = decode(&row.geom)?;
            visit(&row, geom);
        }
        Ok(())
    }

    /// The areas without a boundary whose centroid is in the box.
    fn centroids(&mut self, bbox: BBox, conditions: &str) -> Result<Vec<CentroidRow>> {
        Ok(diesel::sql_query(format!(
            "SELECT area.id, area.area_key, area.centroid_lon AS lon, area.centroid_lat AS lat
             FROM centroid_rtree AS envelope
             CROSS JOIN area ON area.id = envelope.id
             WHERE {MEETS_BOX}{conditions}"
        ))
        .bind::<Double, _>(bbox.max_x)
        .bind::<Double, _>(bbox.min_x)
        .bind::<Double, _>(bbox.max_y)
        .bind::<Double, _>(bbox.min_y)
        .load(&mut self.conn)?)
    }
}
