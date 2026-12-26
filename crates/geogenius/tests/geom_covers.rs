mod support;

use geo_types::{Coord, LineString, MultiPolygon, Polygon};
use geogenius::geom::covers::covers_point;
use proptest::prelude::*;
use support::golden;

#[test]
fn golden_containment_cases() {
    let cases: Vec<serde_json::Value> = golden::load("containment.json");
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let point = case["point"].as_array().unwrap();
        let lon = point[0].as_f64().unwrap();
        let lat = point[1].as_f64().unwrap();
        if let Some(polygons) = case.get("polygons") {
            for (name, expected) in case["expected"].as_object().unwrap() {
                let geom = geometry_from_json(&polygons[name]);
                assert_eq!(
                    covers_point(&geom, lon, lat),
                    expected.as_bool().unwrap(),
                    "{id} {name}"
                );
            }
        } else {
            let geom = geometry_from_json(&case["geometry"]);
            assert_eq!(
                covers_point(&geom, lon, lat),
                case["expected"].as_bool().unwrap(),
                "{id}"
            );
        }
    }
}

fn geometry_from_json(value: &serde_json::Value) -> MultiPolygon<f64> {
    let kind = value["type"].as_str().unwrap();
    let coords = &value["coordinates"];
    match kind {
        "Polygon" => MultiPolygon(vec![polygon_from_json(coords)]),
        "MultiPolygon" => MultiPolygon(
            coords
                .as_array()
                .unwrap()
                .iter()
                .map(polygon_from_json)
                .collect(),
        ),
        other => panic!("unsupported geometry {other}"),
    }
}

fn polygon_from_json(value: &serde_json::Value) -> Polygon<f64> {
    let rings = value.as_array().unwrap();
    let exterior = ring_from_json(&rings[0]);
    let holes = rings[1..].iter().map(ring_from_json).collect();
    Polygon::new(exterior, holes)
}

fn ring_from_json(value: &serde_json::Value) -> LineString<f64> {
    LineString(
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| Coord {
                x: pair[0].as_f64().unwrap(),
                y: pair[1].as_f64().unwrap(),
            })
            .collect(),
    )
}

#[test]
fn point_on_shared_edge_is_covered_by_both() {
    let mut left = vec![Coord { x: 0.0, y: 0.0 }];
    let mut right = vec![Coord { x: 2.0, y: 0.0 }];
    for i in 0..=500 {
        let y = i as f64 / 500.0;
        left.push(Coord { x: 1.0, y });
        right.push(Coord { x: 1.0, y });
    }
    left.push(Coord { x: 0.0, y: 1.0 });
    left.push(Coord { x: 0.0, y: 0.0 });
    right.push(Coord { x: 2.0, y: 1.0 });
    right.push(Coord { x: 2.0, y: 0.0 });
    let a = MultiPolygon(vec![Polygon::new(LineString(left), Vec::new())]);
    let b = MultiPolygon(vec![Polygon::new(LineString(right), Vec::new())]);
    for i in 0..=500 {
        let y = i as f64 / 500.0;
        assert!(covers_point(&a, 1.0, y), "left misses vertex {y}");
        assert!(covers_point(&b, 1.0, y), "right misses vertex {y}");
        if i < 500 {
            let mid = (y + (i + 1) as f64 / 500.0) / 2.0;
            assert!(covers_point(&a, 1.0, mid), "left misses midpoint {mid}");
            assert!(covers_point(&b, 1.0, mid), "right misses midpoint {mid}");
        }
    }
}

fn exact_covers(poly: &Polygon<i64>, x: i64, y: i64) -> bool {
    ring_covers(poly.exterior(), x, y)
        && poly
            .interiors()
            .iter()
            .all(|hole| on_ring(hole, x, y) || !ring_covers_strict(hole, x, y))
}

fn ring_covers(ring: &LineString<i64>, x: i64, y: i64) -> bool {
    on_ring(ring, x, y) || ring_covers_strict(ring, x, y)
}

fn ring_covers_strict(ring: &LineString<i64>, x: i64, y: i64) -> bool {
    let mut inside = false;
    for edge in ring.lines() {
        let (x1, y1, x2, y2) = (edge.start.x, edge.start.y, edge.end.x, edge.end.y);
        if (y1 > y) != (y2 > y) {
            let cross = (x2 - x1) * (y - y1) - (x - x1) * (y2 - y1);
            if (y2 > y1 && cross > 0) || (y2 < y1 && cross < 0) {
                inside = !inside;
            }
        }
    }
    inside
}

fn on_ring(ring: &LineString<i64>, x: i64, y: i64) -> bool {
    ring.lines().any(|edge| {
        let (x1, y1, x2, y2) = (edge.start.x, edge.start.y, edge.end.x, edge.end.y);
        let cross = (x2 - x1) * (y - y1) - (x - x1) * (y2 - y1);
        cross == 0 && x >= x1.min(x2) && x <= x1.max(x2) && y >= y1.min(y2) && y <= y1.max(y2)
    })
}

proptest! {
    /// Triangles of any slope, with and without a hole, probed on a half-unit lattice that
    /// includes vertices and points exactly on edges.
    #[test]
    fn covers_agrees_with_exact_reference(
        corners in proptest::array::uniform3((0i64..12, 0i64..12)),
        hole in any::<bool>(),
        px in 0i64..26,
        py in 0i64..26,
    ) {
        let [a, b, c] = corners;
        let twice_area = (b.0 - a.0) * (c.1 - a.1) - (c.0 - a.0) * (b.1 - a.1);
        prop_assume!(twice_area != 0);
        let ring = |points: [(i64, i64); 3]| {
            let mut coords: Vec<_> = points.iter().map(|p| Coord { x: p.0, y: p.1 }).collect();
            coords.push(coords[0]);
            LineString(coords)
        };
        // Everything times six, so that a hole halfway to the centroid has whole coordinates.
        let outer = corners.map(|p| (p.0 * 6, p.1 * 6));
        let centre = (2 * (a.0 + b.0 + c.0), 2 * (a.1 + b.1 + c.1));
        let inner = corners.map(|p| (3 * p.0 + centre.0 / 2, 3 * p.1 + centre.1 / 2));
        let holes = if hole { vec![ring(inner)] } else { Vec::new() };
        let exact = Polygon::new(ring(outer), holes);
        let floats = |ring: &LineString<i64>| {
            LineString(ring.0.iter().map(|c| Coord { x: c.x as f64, y: c.y as f64 }).collect())
        };
        let geom = MultiPolygon(vec![Polygon::new(
            floats(exact.exterior()),
            exact.interiors().iter().map(floats).collect(),
        )]);
        let probe = (px * 3 - 3, py * 3 - 3);
        prop_assert_eq!(
            covers_point(&geom, probe.0 as f64, probe.1 as f64),
            exact_covers(&exact, probe.0, probe.1)
        );
    }
}
