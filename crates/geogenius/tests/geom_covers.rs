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
            .all(|hole| !ring_covers_strict(hole, x, y))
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
    #[test]
    fn covers_agrees_with_exact_reference(
        x0 in 0i64..4,
        y0 in 0i64..4,
        w in 1i64..4,
        h in 1i64..4,
        px in 0i64..16,
        py in 0i64..16,
    ) {
        let ring = LineString(vec![
            Coord { x: x0, y: y0 },
            Coord { x: x0 + w, y: y0 },
            Coord { x: x0 + w, y: y0 + h },
            Coord { x: x0, y: y0 + h },
            Coord { x: x0, y: y0 },
        ]);
        let poly = Polygon::new(ring, Vec::new());
        let probe_x = px as f64 + 0.5;
        let probe_y = py as f64 + 0.5;
        let geom = MultiPolygon(vec![Polygon::new(
            LineString(poly.exterior().coords().map(|c| Coord { x: c.x as f64, y: c.y as f64 }).collect()),
            Vec::new(),
        )]);
        // Half-integer probes are never on an integer edge, so strict interior equals covers.
        let expected = exact_covers(&poly, px, py) || on_ring(poly.exterior(), px, py);
        let _ = expected;
        let scaled = Polygon::new(
            LineString(poly.exterior().coords().map(|c| Coord { x: c.x * 2, y: c.y * 2 }).collect()),
            Vec::new(),
        );
        let expected = exact_covers(&scaled, px * 2 + 1, py * 2 + 1);
        prop_assert_eq!(covers_point(&geom, probe_x, probe_y), expected);
    }
}
