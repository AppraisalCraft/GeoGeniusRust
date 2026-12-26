//! The `geometry` of a GeoJSON feature.
//!
//! The `geojson` crate (1.0) is not used, because it cannot read a decimal when a host turns on
//! `arbitrary_precision` in serde_json, and panics on a position that is too short.

use geo_types::{Coord, Geometry, GeometryCollection, LineString, MultiLineString, MultiPoint};
use geo_types::{MultiPolygon, Point, Polygon};
use serde::Deserialize;
use serde::de::value::MapAccessDeserializer;
use serde::de::{Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::fmt;

/// For `deserialize_with`. Null is no geometry.
pub(super) fn optional<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Geometry<f64>>, D::Error> {
    struct Optional;

    impl<'de> Visitor<'de> for Optional {
        type Value = Option<Geometry<f64>>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("\"geometry\" to be a JSON object or null")
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            let wrong = |reason: String| A::Error::custom(format!("invalid geometry: {reason}"));
            Shape::deserialize(MapAccessDeserializer::new(map))
                .map_err(|error| wrong(error.to_string()))?
                .geometry()
                .map(Some)
                .map_err(wrong)
        }
    }

    deserializer.deserialize_any(Optional)
}

/// Its members can come in any order.
#[derive(Deserialize)]
struct Shape {
    #[serde(rename = "type")]
    kind: String,
    coordinates: Option<Coordinates>,
    geometries: Option<Vec<Shape>>,
}

/// Positions in lists of any depth.
enum Coordinates {
    Position(Coord<f64>),
    List(Vec<Coordinates>),
}

impl Shape {
    fn geometry(self) -> Result<Geometry<f64>, String> {
        let kind = self.kind;
        if kind == "GeometryCollection" {
            let shapes = self.geometries.ok_or("it has no geometries")?;
            let geometries = shapes.into_iter().map(Shape::geometry);
            return Ok(Geometry::GeometryCollection(GeometryCollection(
                geometries.collect::<Result<_, _>>()?,
            )));
        }
        let coordinates = self.coordinates.ok_or("it has no coordinates")?;
        let geometry = match kind.as_str() {
            "Point" => coordinates.position().map(|at| Point(at).into()),
            "MultiPoint" => coordinates
                .list(|item| item.position().map(Point))
                .map(|points| MultiPoint(points).into()),
            "LineString" => coordinates.line().map(Geometry::from),
            "MultiLineString" => coordinates
                .list(Coordinates::line)
                .map(|lines| MultiLineString(lines).into()),
            "Polygon" => coordinates.polygon().map(Geometry::from),
            "MultiPolygon" => coordinates
                .list(Coordinates::polygon)
                .map(|polygons| MultiPolygon(polygons).into()),
            _ => return Err(format!("unknown type {kind:?}")),
        };
        geometry.ok_or_else(|| format!("its coordinates are not those of a {kind}"))
    }
}

impl Coordinates {
    fn position(self) -> Option<Coord<f64>> {
        match self {
            Coordinates::Position(position) => Some(position),
            Coordinates::List(_) => None,
        }
    }

    fn list<T>(self, item: impl Fn(Coordinates) -> Option<T>) -> Option<Vec<T>> {
        match self {
            Coordinates::Position(_) => None,
            Coordinates::List(items) => items.into_iter().map(item).collect(),
        }
    }

    fn line(self) -> Option<LineString<f64>> {
        self.list(Coordinates::position).map(LineString)
    }

    fn polygon(self) -> Option<Polygon<f64>> {
        let mut rings = self.list(Coordinates::line)?.into_iter();
        let exterior = rings.next().unwrap_or_else(|| LineString(Vec::new()));
        Some(Polygon::new(exterior, rings.collect()))
    }
}

/// What a list of coordinates can hold.
enum Element {
    Number(f64),
    Nested(Coordinates),
}

impl<'de> Deserialize<'de> for Coordinates {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Element::deserialize(deserializer)? {
            Element::Nested(coordinates) => Ok(coordinates),
            Element::Number(_) => Err(D::Error::custom("coordinates must be a list")),
        }
    }
}

impl<'de> Deserialize<'de> for Element {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ElementVisitor)
    }
}

struct ElementVisitor;

impl<'de> Visitor<'de> for ElementVisitor {
    type Value = Element;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a number or a list")
    }

    fn visit_f64<E>(self, number: f64) -> Result<Element, E> {
        Ok(Element::Number(number))
    }

    fn visit_i64<E>(self, number: i64) -> Result<Element, E> {
        Ok(Element::Number(number as f64))
    }

    fn visit_u64<E>(self, number: u64) -> Result<Element, E> {
        Ok(Element::Number(number as f64))
    }

    /// This is how a number arrives with `arbitrary_precision`.
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Element, A::Error> {
        serde_json::Number::deserialize(MapAccessDeserializer::new(map))
            .ok()
            .and_then(|number| number.as_f64())
            .map(Element::Number)
            .ok_or_else(|| A::Error::custom("coordinates must be numbers"))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Element, A::Error> {
        let mut list = match items.next_element()? {
            None => return Ok(Element::Nested(Coordinates::List(Vec::new()))),
            Some(Element::Nested(first)) => vec![first],
            Some(Element::Number(x)) => {
                let Some(Element::Number(y)) = items.next_element()? else {
                    return Err(A::Error::custom(
                        "a position needs a longitude and a latitude",
                    ));
                };
                // A height, and whatever else there is.
                while items.next_element::<IgnoredAny>()?.is_some() {}
                return Ok(Element::Nested(Coordinates::Position(Coord { x, y })));
            }
        };
        while let Some(next) = items.next_element()? {
            list.push(next);
        }
        Ok(Element::Nested(Coordinates::List(list)))
    }
}
