//! Geodesic area, inverse distance and closest point.

use crate::geom::covers::covers_point;
use geo::{Closest, Distance, GeodesicArea, Haversine, HaversineClosestPoint};
use geo_types::{LineString, MultiPolygon, Point, Polygon};
use geographiclib_rs::{Geodesic, InverseGeodesic};

/// Absolute signed geodesic area of one ring, in square metres.
pub fn ring_area_m2(ring: &LineString<f64>) -> f64 {
    let polygon = Polygon::new(ring.clone(), Vec::new());
    polygon.geodesic_area_signed().abs()
}

/// Geodesic area of a multipolygon. Holes are subtracted and the result is never negative.
pub fn area_m2(geom: &MultiPolygon<f64>) -> f64 {
    geom.0
        .iter()
        .map(|polygon| {
            let exterior = ring_area_m2(polygon.exterior());
            let holes: f64 = polygon.interiors().iter().map(ring_area_m2).sum();
            (exterior - holes).max(0.0)
        })
        .sum()
}

/// Ellipsoidal distance in metres between two `(lon, lat)` points.
pub fn inverse_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    Geodesic::wgs84().inverse(a.1, a.0, b.1, b.0)
}

/// Closest point on the sphere, compared by haversine distance.
pub fn closest_point(geom: &MultiPolygon<f64>, lon: f64, lat: f64) -> (f64, f64) {
    let probe = Point::new(lon, lat);
    let mut best: Option<(f64, (f64, f64))> = None;
    for polygon in &geom.0 {
        for ring in std::iter::once(polygon.exterior()).chain(polygon.interiors()) {
            let candidate = match ring.haversine_closest_point(&probe) {
                Closest::Intersection(point) | Closest::SinglePoint(point) => {
                    (point.x(), point.y())
                }
                Closest::Indeterminate => nearest_vertex(ring, probe),
            };
            let distance = Haversine.distance(probe, Point::new(candidate.0, candidate.1));
            if best.is_none_or(|(best_distance, _)| distance < best_distance) {
                best = Some((distance, candidate));
            }
        }
    }
    best.map(|(_, point)| point).unwrap_or((lon, lat))
}

/// Distance to a boundary. Zero when the boundary covers the point.
pub fn distance_to_m(geom: &MultiPolygon<f64>, lon: f64, lat: f64) -> f64 {
    if covers_point(geom, lon, lat) {
        0.0
    } else {
        inverse_m((lon, lat), closest_point(geom, lon, lat))
    }
}

fn nearest_vertex(ring: &LineString<f64>, probe: Point<f64>) -> (f64, f64) {
    ring.0
        .iter()
        .map(|coord| {
            let point = Point::new(coord.x, coord.y);
            (Haversine.distance(probe, point), (coord.x, coord.y))
        })
        .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(_, point)| point)
        .unwrap_or((probe.x(), probe.y()))
}
