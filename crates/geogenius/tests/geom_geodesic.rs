mod support;

use geo_types::{Coord, LineString, MultiPolygon, Polygon};
use geogenius::geom::covers::covers_point;
use geogenius::geom::geodesic::{area_m2, closest_point, distance_to_m, inverse_m};
use proptest::prelude::*;
use support::golden;

fn polygon(ring: &[[f64; 2]]) -> MultiPolygon<f64> {
    MultiPolygon(vec![Polygon::new(
        LineString(ring.iter().map(|p| Coord { x: p[0], y: p[1] }).collect()),
        Vec::new(),
    )])
}

fn ring_from(value: &serde_json::Value) -> Vec<[f64; 2]> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| [pair[0].as_f64().unwrap(), pair[1].as_f64().unwrap()])
        .collect()
}

#[test]
fn golden_geodesic_cases() {
    let cases: Vec<serde_json::Value> = golden::load("geodesic.json");
    for case in cases {
        let id = case["id"].as_str().unwrap();
        match case["kind"].as_str().unwrap() {
            "distance" => {
                let from = case["from"].as_array().unwrap();
                let to = case["to"].as_array().unwrap();
                let got = inverse_m(
                    (from[0].as_f64().unwrap(), from[1].as_f64().unwrap()),
                    (to[0].as_f64().unwrap(), to[1].as_f64().unwrap()),
                );
                let expected = case["expected"].as_f64().unwrap();
                let tol = case["tolerance_m"].as_f64().unwrap();
                assert!((got - expected).abs() <= tol, "{id}: {got} vs {expected}");
            }
            "area" => {
                let rings = case["rings"].as_array().unwrap();
                let exterior = ring_from(&rings[0]);
                let holes = rings[1..].iter().map(ring_from).collect::<Vec<_>>();
                let geom = MultiPolygon(vec![Polygon::new(
                    LineString(
                        exterior
                            .iter()
                            .map(|p| Coord { x: p[0], y: p[1] })
                            .collect(),
                    ),
                    holes
                        .iter()
                        .map(|ring| {
                            LineString(ring.iter().map(|p| Coord { x: p[0], y: p[1] }).collect())
                        })
                        .collect(),
                )]);
                let got = area_m2(&geom);
                let expected = case["expected"].as_f64().unwrap();
                let rel = case["relative_tolerance"].as_f64().unwrap();
                assert!(
                    (got - expected).abs() <= expected.abs() * rel,
                    "{id}: {got} vs {expected}"
                );
            }
            other => panic!("unknown kind {other}"),
        }
    }
}

proptest! {
    #[test]
    fn winding_never_changes_an_area(reverse_exterior in any::<bool>(), reverse_hole in any::<bool>()) {
        let mut exterior = [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0], [0.0, 0.0]];
        let mut hole = [[0.5, 0.5], [1.5, 0.5], [1.5, 1.5], [0.5, 1.5], [0.5, 0.5]];
        if reverse_exterior { exterior.reverse(); }
        if reverse_hole { hole.reverse(); }
        let geom = MultiPolygon(vec![Polygon::new(
            LineString(exterior.iter().map(|p| Coord { x: p[0], y: p[1] }).collect()),
            vec![LineString(hole.iter().map(|p| Coord { x: p[0], y: p[1] }).collect())],
        )]);
        let base = area_m2(&polygon(&[[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0], [0.0, 0.0]]));
        let hole_area = area_m2(&polygon(&[[0.5, 0.5], [1.5, 0.5], [1.5, 1.5], [0.5, 1.5], [0.5, 0.5]]));
        let expected = base - hole_area;
        let got = area_m2(&geom);
        prop_assert!((got - expected).abs() <= expected.abs() * 1e-9);
    }
}

#[test]
fn band_across_the_antimeridian_measures_the_band() {
    let ring = [
        [-179.0, 0.0],
        [179.0, 0.0],
        [179.0, 1.0],
        [-179.0, 1.0],
        [-179.0, 0.0],
    ];
    let mut reversed = ring;
    reversed.reverse();
    for candidate in [ring, reversed] {
        let got = area_m2(&polygon(&candidate));
        let expected = 24_619_443_759.3;
        assert!((got - expected).abs() <= expected * 1e-6, "{got}");
        assert!(got < 1e14, "measured the rest of the planet: {got}");
    }
}

#[test]
fn hole_larger_than_its_exterior_floors_at_zero() {
    let geom = MultiPolygon(vec![Polygon::new(
        LineString(vec![
            Coord { x: 0.0, y: 0.0 },
            Coord { x: 1.0, y: 0.0 },
            Coord { x: 1.0, y: 1.0 },
            Coord { x: 0.0, y: 1.0 },
            Coord { x: 0.0, y: 0.0 },
        ]),
        vec![LineString(vec![
            Coord { x: -1.0, y: -1.0 },
            Coord { x: 3.0, y: -1.0 },
            Coord { x: 3.0, y: 3.0 },
            Coord { x: -1.0, y: 3.0 },
            Coord { x: -1.0, y: -1.0 },
        ])],
    )]);
    assert_eq!(area_m2(&geom), 0.0);
}

#[test]
fn golden_distance_cases() {
    let cases: Vec<serde_json::Value> = golden::load("distance.json");
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let geom = polygon(&ring_from(&case["ring"]));
        let probe = case["probe"].as_array().unwrap();
        let lon = probe[0].as_f64().unwrap();
        let lat = probe[1].as_f64().unwrap();
        let expected = &case["expected"];
        let distance = distance_to_m(&geom, lon, lat);
        let want = expected["distance_m"].as_f64().unwrap();
        let tol = case["distance_tolerance_m"].as_f64().unwrap();
        assert!(
            (distance - want).abs() <= tol,
            "{id}: distance {distance} vs {want}"
        );
        if let Some(closest) = expected.get("closest") {
            let got = closest_point(&geom, lon, lat);
            let tol = case["closest_tolerance_deg"].as_f64().unwrap();
            let mut dlon = (got.0 - closest[0].as_f64().unwrap()).abs();
            if dlon > 180.0 {
                dlon = 360.0 - dlon;
            }
            assert!(dlon <= tol, "{id}: closest lon {got:?}");
            assert!(
                (got.1 - closest[1].as_f64().unwrap()).abs() <= tol,
                "{id}: closest lat {got:?}"
            );
        }
        if let Some(inside) = expected.get("inside") {
            assert_eq!(
                covers_point(&geom, lon, lat),
                inside.as_bool().unwrap(),
                "{id}"
            );
        }
    }
}

#[test]
fn distance_is_zero_inside_and_on_the_boundary() {
    let geom = polygon(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.0, 0.0]]);
    assert_eq!(distance_to_m(&geom, 0.5, 0.5), 0.0);
    assert_eq!(distance_to_m(&geom, 0.0, 0.5), 0.0);
    assert_eq!(distance_to_m(&geom, 0.0, 0.0), 0.0);
}

fn haversine_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    let r = 6_371_008.8;
    let lat1 = a.1.to_radians();
    let lat2 = b.1.to_radians();
    let dlat = lat2 - lat1;
    let dlon = (b.0 - a.0).to_radians();
    let h = (dlat / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * (dlon / 2.0).sin().powi(2);
    2.0 * r * h.sqrt().asin()
}

fn unit(lon: f64, lat: f64) -> [f64; 3] {
    let lon = lon.to_radians();
    let lat = lat.to_radians();
    [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()]
}

fn oracle_closest_haversine(geom: &MultiPolygon<f64>, probe: (f64, f64)) -> f64 {
    let mut best = f64::INFINITY;
    for polygon in &geom.0 {
        for ring in std::iter::once(polygon.exterior()).chain(polygon.interiors()) {
            for edge in ring.lines() {
                let a = unit(edge.start.x, edge.start.y);
                let b = unit(edge.end.x, edge.end.y);
                let dot = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).clamp(-1.0, 1.0);
                let omega = dot.acos();
                let length_m = omega * 6_371_008.8;
                let steps = (length_m.ceil() as usize).max(1);
                for i in 0..=steps {
                    let t = i as f64 / steps as f64;
                    let point = if omega < 1e-12 {
                        a
                    } else {
                        let s = omega.sin();
                        let left = ((1.0 - t) * omega).sin() / s;
                        let right = (t * omega).sin() / s;
                        [
                            left * a[0] + right * b[0],
                            left * a[1] + right * b[1],
                            left * a[2] + right * b[2],
                        ]
                    };
                    let lat = point[2].asin().to_degrees();
                    let lon = point[1].atan2(point[0]).to_degrees();
                    best = best.min(haversine_m(probe, (lon, lat)));
                }
            }
        }
    }
    best
}

/// Probes on every side, from the tropics to 80 degrees, against a plain polygon, one with
/// a hole (probed from inside the hole as well) and one with two parts.
#[test]
fn closest_point_matches_a_spherical_oracle() {
    let square = |lon: f64, lat: f64, w: f64, h: f64| {
        LineString(vec![
            Coord { x: lon, y: lat },
            Coord { x: lon + w, y: lat },
            Coord {
                x: lon + w,
                y: lat + h,
            },
            Coord { x: lon, y: lat + h },
            Coord { x: lon, y: lat },
        ])
    };
    let mut checked = 0;
    for lat in [-80.0, -45.0, 0.0, 30.0, 60.0, 80.0] {
        let lon = 10.0;
        let plain = Polygon::new(square(lon, lat, 0.05, 0.04), Vec::new());
        let holed = Polygon::new(
            square(lon, lat, 0.05, 0.04),
            vec![square(lon + 0.01, lat + 0.01, 0.03, 0.02)],
        );
        let second = Polygon::new(square(lon + 0.07, lat, 0.02, 0.04), Vec::new());
        for geom in [
            MultiPolygon(vec![plain.clone()]),
            MultiPolygon(vec![holed]),
            MultiPolygon(vec![plain, second]),
        ] {
            for (dx, dy) in [
                (-0.02, -0.02),
                (0.02, -0.03),
                (0.063, 0.013),
                (0.11, 0.05),
                (0.031, 0.06),
                (-0.03, 0.021),
                (0.017, 0.022),
            ] {
                let probe = (lon + dx, lat + dy);
                if covers_point(&geom, probe.0, probe.1) {
                    continue;
                }
                let closest = closest_point(&geom, probe.0, probe.1);
                let err = haversine_m(probe, closest) - oracle_closest_haversine(&geom, probe);
                assert!(
                    err.abs() <= 1.0,
                    "{probe:?}: error {err} m, closest {closest:?}"
                );
                checked += 1;
            }
        }
    }
    // Six probes are outside every shape, and one more is in the hole.
    assert_eq!(checked, 6 * (6 * 3 + 1));
}

proptest! {
    #[test]
    fn distance_is_one_inverse_to_the_spherical_closest_point(dx in 0.2f64..2.0, dy in 0.2f64..2.0) {
        let geom = polygon(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.0, 0.0]]);
        let probe = (1.0 + dx, 1.0 + dy);
        prop_assert!(!covers_point(&geom, probe.0, probe.1));
        let closest = closest_point(&geom, probe.0, probe.1);
        prop_assert_eq!(distance_to_m(&geom, probe.0, probe.1), inverse_m(probe, closest));
        prop_assert_eq!(distance_to_m(&geom, 0.5, 0.5), 0.0);
    }
}

#[test]
fn competing_parts_are_compared_on_the_sphere() {
    let a = Polygon::new(
        LineString(vec![
            Coord { x: 1.0, y: 0.0 },
            Coord { x: 2.0, y: 0.0 },
            Coord { x: 2.0, y: 0.25 },
            Coord { x: 1.0, y: 0.25 },
            Coord { x: 1.0, y: 0.0 },
        ]),
        Vec::new(),
    );
    let b = Polygon::new(
        LineString(vec![
            Coord { x: 0.0, y: 1.001 },
            Coord { x: 0.25, y: 1.001 },
            Coord { x: 0.25, y: 2.0 },
            Coord { x: 0.0, y: 2.0 },
            Coord { x: 0.0, y: 1.001 },
        ]),
        Vec::new(),
    );
    for parts in [vec![a.clone(), b.clone()], vec![b, a]] {
        let geom = MultiPolygon(parts);
        let closest = closest_point(&geom, 0.0, 0.0);
        assert!(
            (closest.0 - 1.0).abs() < 1e-9 && closest.1.abs() < 1e-9,
            "{closest:?}"
        );
        let distance = distance_to_m(&geom, 0.0, 0.0);
        assert!((distance - 111_319.491).abs() <= 0.001, "{distance}");
    }
}

#[test]
fn closest_point_considers_every_ring_and_part() {
    let holed = MultiPolygon(vec![Polygon::new(
        LineString(vec![
            Coord { x: 0.0, y: 0.0 },
            Coord { x: 4.0, y: 0.0 },
            Coord { x: 4.0, y: 4.0 },
            Coord { x: 0.0, y: 4.0 },
            Coord { x: 0.0, y: 0.0 },
        ]),
        vec![LineString(vec![
            Coord { x: 1.0, y: 1.0 },
            Coord { x: 3.0, y: 1.0 },
            Coord { x: 3.0, y: 3.0 },
            Coord { x: 1.0, y: 3.0 },
            Coord { x: 1.0, y: 1.0 },
        ])],
    )]);
    let closest = closest_point(&holed, 2.0, 2.0);
    assert!(
        (closest.0 - 2.0).abs() < 1e-6
            || (closest.1 - 1.0).abs() < 1e-6
            || (closest.1 - 3.0).abs() < 1e-6
            || (closest.0 - 1.0).abs() < 1e-6
            || (closest.0 - 3.0).abs() < 1e-6
    );

    let multi = MultiPolygon(vec![
        Polygon::new(
            LineString(vec![
                Coord { x: 0.0, y: 0.0 },
                Coord { x: 1.0, y: 0.0 },
                Coord { x: 1.0, y: 1.0 },
                Coord { x: 0.0, y: 1.0 },
                Coord { x: 0.0, y: 0.0 },
            ]),
            Vec::new(),
        ),
        Polygon::new(
            LineString(vec![
                Coord { x: 5.0, y: 0.0 },
                Coord { x: 6.0, y: 0.0 },
                Coord { x: 6.0, y: 1.0 },
                Coord { x: 5.0, y: 1.0 },
                Coord { x: 5.0, y: 0.0 },
            ]),
            Vec::new(),
        ),
    ]);
    let closest = closest_point(&multi, 5.5, -0.2);
    assert!((closest.1).abs() < 1e-6, "{closest:?}");
    assert!(closest.0 >= 5.0 && closest.0 <= 6.0, "{closest:?}");
}

#[test]
fn distance_from_a_pole_is_finite() {
    let geom = polygon(&[
        [-1.0, 80.0],
        [1.0, 80.0],
        [1.0, 81.0],
        [-1.0, 81.0],
        [-1.0, 80.0],
    ]);
    let distance = distance_to_m(&geom, 0.0, 90.0);
    assert!(distance.is_finite() && distance > 0.0, "{distance}");
}
