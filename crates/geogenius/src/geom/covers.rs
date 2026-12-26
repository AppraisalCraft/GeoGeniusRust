//! Planar point-in-polygon, boundary inclusive.

use geo::Covers;
use geo_types::{MultiPolygon, Point};

/// Whether `geom` covers the point. Edges and vertices count as covered.
pub fn covers_point(geom: &MultiPolygon<f64>, lon: f64, lat: f64) -> bool {
    geom.covers(&Point::new(lon, lat))
}
