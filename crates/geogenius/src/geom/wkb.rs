//! Little-endian ISO WKB for multipolygons.

use crate::error::GeometryError;
use geo_traits::{CoordTrait, GeometryTrait, MultiPolygonTrait};
use geo_types::{Coord, LineString, MultiPolygon, Polygon};
use wkb::Endianness;
use wkb::reader::read_wkb;
use wkb::writer::{WriteOptions, write_multi_polygon};

/// Encode a multipolygon as little-endian ISO WKB.
pub fn encode(geom: &MultiPolygon<f64>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let options = WriteOptions {
        endianness: Endianness::LittleEndian,
    };
    write_multi_polygon(&mut bytes, geom, &options).expect("WKB write to a Vec cannot fail");
    bytes
}

/// Decode little-endian or big-endian WKB into a multipolygon.
pub fn decode(bytes: &[u8]) -> Result<MultiPolygon<f64>, GeometryError> {
    let parsed = read_wkb(bytes).map_err(|error| GeometryError::Wkb(error.to_string()))?;
    multipolygon_from_wkb(&parsed)
        .ok_or_else(|| GeometryError::Wkb("WKB is not a multipolygon".into()))
}

fn multipolygon_from_wkb(parsed: &wkb::reader::Wkb<'_>) -> Option<MultiPolygon<f64>> {
    match parsed.as_type() {
        geo_traits::GeometryType::MultiPolygon(multi) => {
            let mut polygons = Vec::new();
            for polygon in multi.polygons() {
                polygons.push(polygon_from_trait(polygon)?);
            }
            Some(MultiPolygon(polygons))
        }
        geo_traits::GeometryType::Polygon(polygon) => {
            Some(MultiPolygon(vec![polygon_from_trait(polygon)?]))
        }
        _ => None,
    }
}

fn polygon_from_trait(polygon: &impl geo_traits::PolygonTrait<T = f64>) -> Option<Polygon<f64>> {
    let exterior = ring_from_trait(polygon.exterior()?)?;
    let mut holes = Vec::new();
    for hole in polygon.interiors() {
        holes.push(ring_from_trait(hole)?);
    }
    Some(Polygon::new(exterior, holes))
}

fn ring_from_trait(ring: impl geo_traits::LineStringTrait<T = f64>) -> Option<LineString<f64>> {
    let mut coords = Vec::with_capacity(ring.num_coords());
    for coord in ring.coords() {
        coords.push(Coord {
            x: coord.x(),
            y: coord.y(),
        });
    }
    Some(LineString(coords))
}
