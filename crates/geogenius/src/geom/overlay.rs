//! Planar intersection, relation classification and pair measurement.

use crate::error::Error;
use crate::geom::geodesic::area_m2;
use geo::coordinate_position::CoordPos;
use geo::dimensions::Dimensions;
use geo::orient::Direction;
use geo::relate::IntersectionMatrix;
use geo::{Orient, PreparedGeometry, Relate};
use geo_types::{Coord, LineString, MultiPolygon, Polygon};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay::{ContourDirection, IntOverlayOptions, Overlay};
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::i_float::int::point::IntPoint;
use std::str::FromStr;

/// Fixed overlay scale: 2^45 units per degree.
pub const SCALE_UNITS_PER_DEGREE: f64 = 35_184_372_088_832.0;

/// Retry overlay scale: 2^53 units per degree.
pub const RETRY_UNITS_PER_DEGREE: f64 = 9_007_199_254_740_992.0;

/// Relation class from child coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationType {
    Contains,
    MostlyContains,
    Overlaps,
}

impl RelationType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Contains => "contains",
            Self::MostlyContains => "mostly_contains",
            Self::Overlaps => "overlaps",
        }
    }
}

impl FromStr for RelationType {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "contains" => Ok(Self::Contains),
            "mostly_contains" => Ok(Self::MostlyContains),
            "overlaps" => Ok(Self::Overlaps),
            _ => Err(Error::InvalidArgument(format!(
                "unknown relation type {value:?}: expected contains, mostly_contains or overlaps"
            ))),
        }
    }
}

/// Classify a raw child coverage. Thresholds are compared without rounding.
pub fn classify(child_coverage: f64) -> RelationType {
    if child_coverage >= 0.999 {
        RelationType::Contains
    } else if child_coverage >= 0.50 {
        RelationType::MostlyContains
    } else {
        RelationType::Overlaps
    }
}

/// Whether coverage is within 1e-9 of 0.999 or of 0.50.
pub fn near_threshold(child_coverage: f64) -> bool {
    (child_coverage - 0.999).abs() <= 1e-9 || (child_coverage - 0.50).abs() <= 1e-9
}

/// One measured parent/child pair.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measurement {
    pub intersection_area_m2: f64,
    pub parent_coverage: f64,
    pub child_coverage: f64,
    pub relation_type: RelationType,
}

/// Which rule decided a pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeasurePath {
    ZeroArea,
    NoInteriorContact,
    Covered,
    Overlay,
    OverlayRetried,
    Unresolved,
}

/// Planar intersection. Collinear vertices are kept. An empty first grid is retried.
pub fn intersection(a: &MultiPolygon<f64>, b: &MultiPolygon<f64>) -> MultiPolygon<f64> {
    let first = intersect_at(a, b, SCALE_UNITS_PER_DEGREE);
    if area_m2(&first) > 0.0 {
        first
    } else {
        intersect_at(a, b, RETRY_UNITS_PER_DEGREE)
    }
}

/// Geodesic area of the planar intersection.
pub fn intersection_area_m2(a: &MultiPolygon<f64>, b: &MultiPolygon<f64>) -> f64 {
    area_m2(&intersection(a, b))
}

/// Measure a pair by intersection only.
pub fn measure_by_overlay(
    parent: &MultiPolygon<f64>,
    parent_area_m2: f64,
    child: &MultiPolygon<f64>,
    child_area_m2: f64,
) -> Option<Measurement> {
    overlay_measurement(parent, parent_area_m2, child, child_area_m2).0
}

/// Measure a pair with the spec 8.4 rules, without a prepared parent.
pub fn measure_pair(
    parent: &MultiPolygon<f64>,
    parent_area_m2: f64,
    child: &MultiPolygon<f64>,
    child_area_m2: f64,
) -> (Option<Measurement>, MeasurePath) {
    measure_with(
        parent,
        parent_area_m2,
        child,
        child_area_m2,
        parent.relate(child),
    )
}

/// Parent prepared once for a chunk of children. Not `Sync`.
pub struct ParentMeasurer<'a> {
    parent: &'a MultiPolygon<f64>,
    prepared: PreparedGeometry<'a, &'a MultiPolygon<f64>>,
    parent_area_m2: f64,
}

impl<'a> ParentMeasurer<'a> {
    pub fn new(parent: &'a MultiPolygon<f64>, parent_area_m2: f64) -> Self {
        Self {
            parent,
            prepared: PreparedGeometry::from(parent),
            parent_area_m2,
        }
    }

    pub fn measure(
        &self,
        child: &MultiPolygon<f64>,
        child_area_m2: f64,
    ) -> (Option<Measurement>, MeasurePath) {
        measure_with(
            self.parent,
            self.parent_area_m2,
            child,
            child_area_m2,
            self.prepared.relate(child),
        )
    }
}

fn measure_with(
    parent: &MultiPolygon<f64>,
    parent_area_m2: f64,
    child: &MultiPolygon<f64>,
    child_area_m2: f64,
    matrix: IntersectionMatrix,
) -> (Option<Measurement>, MeasurePath) {
    if parent_area_m2 <= 0.0 || child_area_m2 <= 0.0 {
        return (None, MeasurePath::ZeroArea);
    }
    if matrix.get(CoordPos::Inside, CoordPos::Inside) == Dimensions::Empty {
        return (None, MeasurePath::NoInteriorContact);
    }
    // The same test as `Covers::covers`, on the matrix already at hand.
    if matrix.is_covers() {
        let parent_coverage = (child_area_m2 / parent_area_m2).clamp(0.0, 1.0);
        return (
            Some(Measurement {
                intersection_area_m2: child_area_m2,
                parent_coverage,
                child_coverage: 1.0,
                relation_type: RelationType::Contains,
            }),
            MeasurePath::Covered,
        );
    }
    let (measurement, retried) = overlay_measurement(parent, parent_area_m2, child, child_area_m2);
    match measurement {
        Some(measurement) if retried => (Some(measurement), MeasurePath::OverlayRetried),
        Some(measurement) => (Some(measurement), MeasurePath::Overlay),
        None => (None, MeasurePath::Unresolved),
    }
}

fn overlay_measurement(
    parent: &MultiPolygon<f64>,
    parent_area_m2: f64,
    child: &MultiPolygon<f64>,
    child_area_m2: f64,
) -> (Option<Measurement>, bool) {
    if parent_area_m2 <= 0.0 || child_area_m2 <= 0.0 {
        return (None, false);
    }
    let first = intersect_at(parent, child, SCALE_UNITS_PER_DEGREE);
    let first_area = area_m2(&first);
    let (geom, retried) = if first_area > 0.0 {
        (first, false)
    } else {
        (intersect_at(parent, child, RETRY_UNITS_PER_DEGREE), true)
    };
    let intersection_area = area_m2(&geom);
    if intersection_area <= 0.0 {
        return (None, retried);
    }
    let parent_coverage = (intersection_area / parent_area_m2).clamp(0.0, 1.0);
    let child_coverage = (intersection_area / child_area_m2).clamp(0.0, 1.0);
    (
        Some(Measurement {
            intersection_area_m2: intersection_area,
            parent_coverage,
            child_coverage,
            relation_type: classify(child_coverage),
        }),
        retried,
    )
}

fn intersect_at(a: &MultiPolygon<f64>, b: &MultiPolygon<f64>, scale: f64) -> MultiPolygon<f64> {
    let subject = to_int(a, scale);
    let clip = to_int(b, scale);
    let options = IntOverlayOptions {
        preserve_input_collinear: true,
        output_direction: ContourDirection::CounterClockwise,
        preserve_output_collinear: true,
        min_output_area: 0,
        ogc: true,
    };
    let mut overlay =
        Overlay::<i64>::from_subj_and_clip_custom(&subject, &clip, options, Default::default());
    let shapes = overlay.overlay(OverlayRule::Intersect, FillRule::EvenOdd);
    from_int(&shapes, scale).orient(Direction::Default)
}

fn to_int(geom: &MultiPolygon<f64>, scale: f64) -> Vec<Vec<Vec<IntPoint<i64>>>> {
    geom.0
        .iter()
        .map(|polygon| {
            std::iter::once(polygon.exterior())
                .chain(polygon.interiors())
                .map(|ring| {
                    let coords = if ring.0.len() > 1 && ring.0.first() == ring.0.last() {
                        &ring.0[..ring.0.len() - 1]
                    } else {
                        &ring.0[..]
                    };
                    coords
                        .iter()
                        .map(|coord| IntPoint {
                            x: (coord.x * scale).round() as i64,
                            y: (coord.y * scale).round() as i64,
                        })
                        .collect()
                })
                .collect()
        })
        .collect()
}

fn from_int(shapes: &[Vec<Vec<IntPoint<i64>>>], scale: f64) -> MultiPolygon<f64> {
    let polygons = shapes
        .iter()
        .filter(|shape| !shape.is_empty())
        .map(|shape| {
            let mut rings = shape.iter().map(|contour| {
                let mut coords: Vec<Coord<f64>> = contour
                    .iter()
                    .map(|point| Coord {
                        x: point.x as f64 / scale,
                        y: point.y as f64 / scale,
                    })
                    .collect();
                if let Some(first) = coords.first().copied()
                    && coords.last() != Some(&first)
                {
                    coords.push(first);
                }
                LineString(coords)
            });
            let exterior = rings.next().unwrap_or_else(LineString::empty);
            Polygon::new(exterior, rings.collect())
        })
        .collect();
    MultiPolygon(polygons)
}
