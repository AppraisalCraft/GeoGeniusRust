//! Little-endian ISO WKB.

use crate::error::GeometryError;
#[cfg(feature = "import")]
use geo_traits::to_geo::ToGeoGeometry;
use geo_traits::{CoordTrait, GeometryTrait, MultiPolygonTrait};
#[cfg(feature = "import")]
use geo_types::Geometry;
use geo_types::{Coord, LineString, MultiPolygon, Polygon};
#[cfg(feature = "import")]
use std::borrow::Cow;
use wkb::Endianness;
use wkb::reader::read_wkb;
use wkb::writer::{WriteOptions, write_multi_polygon};
#[cfg(feature = "import")]
use wkb::writer::{geometry_wkb_size, write_geometry};

/// Encode a multipolygon as little-endian ISO WKB.
pub fn encode(geom: &MultiPolygon<f64>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let options = WriteOptions {
        endianness: Endianness::LittleEndian,
    };
    write_multi_polygon(&mut bytes, geom, &options).expect("WKB write to a Vec cannot fail");
    bytes
}

/// The `wkb` crate writes these three wrongly (0.9.3 leaves out the length of a rectangle's
/// ring), so they become the types that WKB has for them.
#[cfg(feature = "import")]
fn plain(geom: &Geometry<f64>) -> Cow<'_, Geometry<f64>> {
    match geom {
        Geometry::Line(line) => Cow::Owned(LineString::from(line).into()),
        Geometry::Rect(rect) => Cow::Owned(rect.to_polygon().into()),
        Geometry::Triangle(triangle) => Cow::Owned(triangle.to_polygon().into()),
        Geometry::GeometryCollection(items) => Cow::Owned(Geometry::GeometryCollection(
            items.iter().map(|item| plain(item).into_owned()).collect(),
        )),
        _ => Cow::Borrowed(geom),
    }
}

/// Encode a geometry of any type. Lines, rectangles and triangles come back as line strings and
/// polygons.
#[cfg(feature = "import")]
pub(crate) fn encode_any(geom: &Geometry<f64>) -> Vec<u8> {
    let geom = &*plain(geom);
    let mut bytes = Vec::with_capacity(geometry_wkb_size(geom));
    let options = WriteOptions {
        endianness: Endianness::LittleEndian,
    };
    write_geometry(&mut bytes, geom, &options).expect("WKB write to a Vec cannot fail");
    bytes
}

/// How many bytes `encode_any` gives.
#[cfg(feature = "import")]
pub(crate) fn encoded_len(geom: &Geometry<f64>) -> usize {
    geometry_wkb_size(&*plain(geom))
}

/// Decode a geometry of any type.
#[cfg(feature = "import")]
pub(crate) fn decode_any(bytes: &[u8]) -> Result<Geometry<f64>, GeometryError> {
    read_wkb(bytes)
        .map_err(|error| GeometryError::Wkb(error.to_string()))?
        .try_to_geometry()
        .ok_or_else(|| GeometryError::Wkb("WKB is an empty point".into()))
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
