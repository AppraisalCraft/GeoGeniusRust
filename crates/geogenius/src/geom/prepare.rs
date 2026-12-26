//! Accept, repair, orient and round a boundary.

use crate::error::GeometryError;
use geo::orient::Direction;
use geo::{Area, InteriorPoint, MakeValid, Orient, Validation};
use geo_types::{Geometry, MultiPolygon, Polygon};

/// A boundary after acceptance.
#[derive(Clone, Debug, PartialEq)]
pub struct Accepted {
    pub geom: MultiPolygon<f64>,
    pub display: MultiPolygon<f64>,
    pub repaired: bool,
    pub display_repaired: bool,
    pub display_fell_back: bool,
    pub interior_point: (f64, f64),
}

/// Accept a polygonal geometry, or refuse it with the spec 8.1 message.
pub fn accept(input: &Geometry<f64>) -> Result<Accepted, GeometryError> {
    let mut geom = polygonal(input)?;
    if is_empty(&geom) {
        return Err(GeometryError::Empty);
    }
    check_range(&geom)?;

    let mut repaired = false;
    if !geom.is_valid() {
        geom = repair(&geom)?;
        repaired = true;
    }
    if is_empty(&geom) || !geom.is_valid() || geom.unsigned_area() == 0.0 {
        return Err(GeometryError::Unrepairable);
    }
    geom = geom.orient(Direction::Default);

    let rounded = round6(&geom);
    let mut display_repaired = false;
    let mut display_fell_back = false;
    let display = if rounded.is_valid() && rounded.unsigned_area() > 0.0 {
        rounded.orient(Direction::Default)
    } else {
        display_repaired = true;
        match repair(&rounded) {
            Ok(fixed) if !is_empty(&fixed) && fixed.is_valid() && fixed.unsigned_area() > 0.0 => {
                fixed.orient(Direction::Default)
            }
            _ => {
                display_fell_back = true;
                geom.clone()
            }
        }
    };

    let point = geom.interior_point().ok_or(GeometryError::Unrepairable)?;
    Ok(Accepted {
        geom,
        display,
        repaired,
        display_repaired,
        display_fell_back,
        interior_point: (point.x(), point.y()),
    })
}

/// Round every coordinate to six decimal places.
pub fn round6(geom: &MultiPolygon<f64>) -> MultiPolygon<f64> {
    MultiPolygon(
        geom.0
            .iter()
            .map(|polygon| {
                Polygon::new(
                    round_ring(polygon.exterior()),
                    polygon.interiors().iter().map(round_ring).collect(),
                )
            })
            .collect(),
    )
}

fn round_ring(ring: &geo_types::LineString<f64>) -> geo_types::LineString<f64> {
    geo_types::LineString(
        ring.0
            .iter()
            .map(|coord| geo_types::Coord {
                x: (coord.x * 1_000_000.0).round() / 1_000_000.0,
                y: (coord.y * 1_000_000.0).round() / 1_000_000.0,
            })
            .collect(),
    )
}

fn polygonal(input: &Geometry<f64>) -> Result<MultiPolygon<f64>, GeometryError> {
    match input {
        Geometry::Polygon(polygon) => Ok(MultiPolygon(vec![polygon.clone()])),
        Geometry::MultiPolygon(multi) => Ok(multi.clone()),
        other => Err(GeometryError::NotPolygonal(
            geometry_type_name(other).to_string(),
        )),
    }
}

fn geometry_type_name(geometry: &Geometry<f64>) -> &'static str {
    match geometry {
        Geometry::Point(_) => "POINT",
        Geometry::Line(_) => "LINESTRING",
        Geometry::LineString(_) => "LINESTRING",
        Geometry::Polygon(_) => "POLYGON",
        Geometry::MultiPoint(_) => "MULTIPOINT",
        Geometry::MultiLineString(_) => "MULTILINESTRING",
        Geometry::MultiPolygon(_) => "MULTIPOLYGON",
        Geometry::GeometryCollection(_) => "GEOMETRYCOLLECTION",
        Geometry::Rect(_) => "POLYGON",
        Geometry::Triangle(_) => "POLYGON",
    }
}

fn is_empty(geom: &MultiPolygon<f64>) -> bool {
    geom.0.is_empty() || geom.0.iter().all(|polygon| polygon.exterior().0.is_empty())
}

fn check_range(geom: &MultiPolygon<f64>) -> Result<(), GeometryError> {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for polygon in &geom.0 {
        for coord in polygon
            .exterior()
            .0
            .iter()
            .chain(polygon.interiors().iter().flat_map(|ring| ring.0.iter()))
        {
            min_x = min_x.min(coord.x);
            max_x = max_x.max(coord.x);
            min_y = min_y.min(coord.y);
            max_y = max_y.max(coord.y);
        }
    }
    if min_x < -180.0 || max_x > 180.0 || min_y < -90.0 || max_y > 90.0 {
        return Err(GeometryError::OutOfRange {
            min_x,
            max_x,
            min_y,
            max_y,
        });
    }
    Ok(())
}

fn repair(geom: &MultiPolygon<f64>) -> Result<MultiPolygon<f64>, GeometryError> {
    let fixed = geom.make_valid().map_err(|_| GeometryError::Unrepairable)?;
    let kept: Vec<Polygon<f64>> = fixed
        .0
        .into_iter()
        .filter(|polygon| polygon.unsigned_area() > 0.0)
        .collect();
    if kept.is_empty() {
        Err(GeometryError::Unrepairable)
    } else {
        Ok(MultiPolygon(kept))
    }
}
