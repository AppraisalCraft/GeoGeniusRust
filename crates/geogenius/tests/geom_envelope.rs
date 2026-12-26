mod support;

use geo_types::{Coord, LineString, MultiPolygon, Polygon};
use geogenius::geom::envelope::{
    BBox, ENVELOPE_PAD_DEG, edge_box, geographic_envelope, planar_bbox, radius_boxes,
};
use geogenius::geom::geodesic::{distance_to_m, inverse_m};
use proptest::prelude::*;
use support::golden;

fn rect(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> MultiPolygon<f64> {
    MultiPolygon(vec![Polygon::new(
        LineString(vec![
            Coord { x: min_x, y: min_y },
            Coord { x: max_x, y: min_y },
            Coord { x: max_x, y: max_y },
            Coord { x: min_x, y: max_y },
            Coord { x: min_x, y: min_y },
        ]),
        Vec::new(),
    )])
}

#[test]
fn golden_envelope_cases() {
    let cases: Vec<serde_json::Value> = golden::load("envelope.json");
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let from = case["from"].as_array().unwrap();
        let to = case["to"].as_array().unwrap();
        let got = edge_box(
            (from[0].as_f64().unwrap(), from[1].as_f64().unwrap()),
            (to[0].as_f64().unwrap(), to[1].as_f64().unwrap()),
        );
        let expected = &case["expected"];
        let tol = case["tolerance_deg"].as_f64().unwrap();
        assert!(
            (got.min_x - expected["min_x"].as_f64().unwrap()).abs() <= tol,
            "{id} min_x {}",
            got.min_x
        );
        assert!(
            (got.max_x - expected["max_x"].as_f64().unwrap()).abs() <= tol,
            "{id} max_x {}",
            got.max_x
        );
        assert!(
            (got.min_y - expected["min_y"].as_f64().unwrap()).abs() <= tol,
            "{id} min_y {}",
            got.min_y
        );
        assert!(
            (got.max_y - expected["max_y"].as_f64().unwrap()).abs() <= tol,
            "{id} max_y {}",
            got.max_y
        );
    }
}

#[test]
fn envelope_contains_great_circle_bulge() {
    let geom = rect(-10.0, 40.0, 10.0, 45.0);
    let envelope = geographic_envelope(&geom);
    let planar = planar_bbox(&geom);
    assert!(envelope.max_y >= 45.4385485, "{}", envelope.max_y);
    assert_eq!(planar.max_y, 45.0);
}

#[test]
fn edge_crossing_the_antimeridian_gets_all_longitudes() {
    let geom = MultiPolygon(vec![Polygon::new(
        LineString(vec![
            Coord { x: 179.0, y: 0.0 },
            Coord { x: -179.0, y: 0.0 },
            Coord { x: -179.0, y: 1.0 },
            Coord { x: 179.0, y: 1.0 },
            Coord { x: 179.0, y: 0.0 },
        ]),
        Vec::new(),
    )]);
    let envelope = geographic_envelope(&geom);
    assert_eq!(envelope.min_x, -180.0);
    assert_eq!(envelope.max_x, 180.0);
    assert!(envelope.contains_point(180.0, 0.0));
}

#[test]
fn edge_touching_a_pole_gets_all_longitudes() {
    let boxed = edge_box((0.0, 89.0), (40.0, 90.0));
    assert_eq!(boxed.min_x, -180.0);
    assert_eq!(boxed.max_x, 180.0);
}

#[test]
fn envelope_is_padded_and_clamped() {
    let geom = rect(0.0, 0.0, 1.0, 1.0);
    let envelope = geographic_envelope(&geom);
    assert!((envelope.min_x - (0.0 - ENVELOPE_PAD_DEG)).abs() < 1e-15);
    assert!((envelope.max_x - (1.0 + ENVELOPE_PAD_DEG)).abs() < 1e-15);
    let polar = rect(-1.0, 89.0, 1.0, 90.0);
    let envelope = geographic_envelope(&polar);
    assert!(envelope.max_y <= 90.0);
    assert!(envelope.min_x >= -180.0 && envelope.max_x <= 180.0);
}

proptest! {
    #[test]
    fn envelope_contains_planar_bbox_always(x in -40.0f64..40.0, y in -20.0f64..20.0) {
        let geom = rect(x, y, x + 2.0, y + 1.0);
        let envelope = geographic_envelope(&geom);
        let planar = planar_bbox(&geom);
        prop_assert!(envelope.min_x <= planar.min_x && envelope.max_x >= planar.max_x);
        prop_assert!(envelope.min_y <= planar.min_y && envelope.max_y >= planar.max_y);
    }
}

fn sample_arc(a: (f64, f64), b: (f64, f64), envelope: &BBox) {
    let to_unit = |lon: f64, lat: f64| {
        let lon = lon.to_radians();
        let lat = lat.to_radians();
        [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()]
    };
    let ua = to_unit(a.0, a.1);
    let ub = to_unit(b.0, b.1);
    let dot = (ua[0] * ub[0] + ua[1] * ub[1] + ua[2] * ub[2]).clamp(-1.0, 1.0);
    let omega = dot.acos();
    for i in 0..=20 {
        let t = i as f64 / 20.0;
        let point = if omega < 1e-12 {
            ua
        } else {
            let s = omega.sin();
            let left = ((1.0 - t) * omega).sin() / s;
            let right = (t * omega).sin() / s;
            [
                left * ua[0] + right * ub[0],
                left * ua[1] + right * ub[1],
                left * ua[2] + right * ub[2],
            ]
        };
        let lat = point[2].asin().to_degrees();
        let lon = point[1].atan2(point[0]).to_degrees();
        assert!(
            envelope.contains_point(lon, lat),
            "sample {lon},{lat} outside {envelope:?}"
        );
    }
}

#[test]
fn envelope_contains_every_point_of_every_arc() {
    let cases = [
        rect(-10.0, 45.0, 10.0, 46.0),
        MultiPolygon(vec![Polygon::new(
            LineString(vec![
                Coord { x: 179.0, y: 0.0 },
                Coord { x: -179.0, y: 0.0 },
                Coord { x: -179.0, y: 1.0 },
                Coord { x: 179.0, y: 1.0 },
                Coord { x: 179.0, y: 0.0 },
            ]),
            Vec::new(),
        )]),
        rect(-1.0, 80.0, 1.0, 89.0),
    ];
    for geom in cases {
        let envelope = geographic_envelope(&geom);
        for polygon in &geom.0 {
            for edge in polygon.exterior().lines() {
                sample_arc(
                    (edge.start.x, edge.start.y),
                    (edge.end.x, edge.end.y),
                    &envelope,
                );
            }
        }
    }
}

#[test]
fn far_edge_within_radius_is_found() {
    let geom = rect(-10.0, 40.0, 10.0, 45.0);
    let envelope = geographic_envelope(&geom);
    let boxes = radius_boxes(0.0, 46.0, 70_000.0);
    assert!(boxes.iter().any(|b| b.intersects(&envelope)));
    assert!(distance_to_m(&geom, 0.0, 46.0) <= 70_000.0);
}

#[test]
fn wrapping_edge_is_found_by_a_one_metre_search() {
    let geom = MultiPolygon(vec![Polygon::new(
        LineString(vec![
            Coord { x: 179.0, y: 0.0 },
            Coord { x: -179.0, y: 0.0 },
            Coord { x: -179.0, y: 1.0 },
            Coord { x: 179.0, y: 1.0 },
            Coord { x: 179.0, y: 0.0 },
        ]),
        Vec::new(),
    )]);
    let envelope = geographic_envelope(&geom);
    assert!(
        radius_boxes(180.0, 0.0, 1.0)
            .iter()
            .any(|b| b.intersects(&envelope))
    );
}

#[test]
fn radius_boxes_split_at_antimeridian() {
    let boxes = radius_boxes(179.9, 10.0, 50_000.0);
    assert_eq!(boxes.len(), 2, "{boxes:?}");
    assert!(boxes.iter().any(|b| (b.max_x - 180.0).abs() < 1e-6));
    assert!(boxes.iter().any(|b| (b.min_x + 180.0).abs() < 1e-6));
}

#[test]
fn radius_boxes_cover_all_longitudes_near_pole() {
    let boxes = radius_boxes(10.0, 89.9, 50_000.0);
    assert_eq!(boxes.len(), 1);
    assert_eq!(boxes[0].min_x, -180.0);
    assert_eq!(boxes[0].max_x, 180.0);
    assert_eq!(boxes[0].max_y, 90.0);
}

proptest! {
    #[test]
    fn radius_boxes_never_miss(bearing in 0.0f64..360.0, fraction in 0.0f64..1.0) {
        let centre = (10.0, 20.0);
        let radius = 40_000.0;
        // A point at most `radius` away, approximated by moving a fraction of a degree.
        let point = (centre.0 + fraction * 0.2 * bearing.to_radians().cos(), centre.1 + fraction * 0.2 * bearing.to_radians().sin());
        if inverse_m(centre, point) <= radius {
            let boxes = radius_boxes(centre.0, centre.1, radius);
            prop_assert!(boxes.iter().any(|b| b.contains_point(point.0, point.1)));
        }
    }
}

/// Whole-degree bearings miss the widest longitude, by more the larger the circle.
#[test]
fn radius_boxes_cover_the_whole_rim() {
    use geographiclib_rs::{DirectGeodesic, Geodesic};
    let geodesic = Geodesic::wgs84();
    for lon in [0.0, 100.0, 179.9] {
        for lat in [0.0, 30.0, -45.0, 60.0, -75.0, 80.0, 89.0] {
            for radius in [1.0, 25_000.0, 1_000_000.0, 2_000_000.0, 9_000_000.0] {
                let boxes = radius_boxes(lon, lat, radius);
                for step in 0..3_600 {
                    let bearing = f64::from(step) * 0.1 + 0.03;
                    let (y, x): (f64, f64) = geodesic.direct(lat, lon, bearing, radius);
                    assert!(
                        boxes.iter().any(|b| b.contains_point(x, y)),
                        "centre ({lon}, {lat}) radius {radius} bearing {bearing}: ({x}, {y}) {boxes:?}"
                    );
                }
            }
        }
    }
}
