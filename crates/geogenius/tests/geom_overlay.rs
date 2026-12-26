mod support;

use geo::Validation;
use geo_types::{Coord, LineString, MultiPolygon, Polygon};
use geogenius::geom::geodesic::area_m2;
use geogenius::geom::overlay::{
    MeasurePath, ParentMeasurer, RelationType, classify, intersection, measure_by_overlay,
    measure_pair, near_threshold,
};
use proptest::prelude::*;
use std::str::FromStr;
use support::golden;

fn ring(points: &[[f64; 2]]) -> LineString<f64> {
    LineString(points.iter().map(|p| Coord { x: p[0], y: p[1] }).collect())
}

fn poly(points: &[[f64; 2]]) -> MultiPolygon<f64> {
    MultiPolygon(vec![Polygon::new(ring(points), Vec::new())])
}

fn rect(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> MultiPolygon<f64> {
    poly(&[
        [min_x, min_y],
        [max_x, min_y],
        [max_x, max_y],
        [min_x, max_y],
        [min_x, min_y],
    ])
}

fn ring_from(value: &serde_json::Value) -> Vec<[f64; 2]> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| [pair[0].as_f64().unwrap(), pair[1].as_f64().unwrap()])
        .collect()
}

fn wkt_polygon(wkt: &str) -> MultiPolygon<f64> {
    let body = wkt.trim().strip_prefix("POLYGON").unwrap();
    let cleaned = body.replace(['(', ')'], "");
    let points: Vec<[f64; 2]> = cleaned
        .split(',')
        .map(|pair| {
            let mut nums = pair.split_whitespace();
            [
                nums.next().unwrap().parse().unwrap(),
                nums.next().unwrap().parse().unwrap(),
            ]
        })
        .collect();
    poly(&points)
}

fn measured(
    parent: &MultiPolygon<f64>,
    child: &MultiPolygon<f64>,
) -> (Option<geogenius::geom::overlay::Measurement>, MeasurePath) {
    measure_pair(parent, area_m2(parent), child, area_m2(child))
}

#[test]
fn golden_classification_cases() {
    let cases: Vec<serde_json::Value> = golden::load("classification.json");
    for case in cases {
        let id = case["id"].as_str().unwrap();
        if let Some(raw) = case.get("child_coverage") {
            let coverage: f64 = raw.to_string().parse().unwrap();
            if let Some(class) = case["expected"].as_str() {
                assert_eq!(classify(coverage).as_str(), class, "{id}");
            } else {
                assert_eq!(
                    near_threshold(coverage),
                    case["expected"]["near_threshold"].as_bool().unwrap(),
                    "{id}"
                );
            }
            continue;
        }
        let parent = wkt_polygon(case["parent"].as_str().unwrap());
        let child = wkt_polygon(case["child"].as_str().unwrap());
        let (measurement, _) = measured(&parent, &child);
        if case["expected"].get("relation") == Some(&serde_json::Value::Bool(false)) {
            assert!(measurement.is_none(), "{id}");
        } else {
            let measurement = measurement.expect(id);
            assert_eq!(
                measurement.relation_type.as_str(),
                case["expected"]["class"].as_str().unwrap(),
                "{id}"
            );
            assert_eq!(
                measurement.child_coverage,
                case["expected"]["child_coverage"].as_f64().unwrap(),
                "{id}"
            );
        }
    }
    assert_eq!(
        RelationType::from_str("contains").unwrap(),
        RelationType::Contains
    );
    assert_eq!(
        RelationType::from_str("mostly_contains").unwrap(),
        RelationType::MostlyContains
    );
    assert_eq!(
        RelationType::from_str("overlaps").unwrap(),
        RelationType::Overlaps
    );
}

#[test]
fn golden_overlay_cases() {
    let cases: Vec<serde_json::Value> = golden::load("overlay.json");
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let a = poly(&ring_from(&case["a"]));
        let b = poly(&ring_from(&case["b"]));
        let (measurement, _) = measured(&a, &b);
        if case["expected"]["relation"].as_bool().unwrap() {
            let measurement = measurement.expect(id);
            let expected = case["expected"]["intersection_area_m2"].as_f64().unwrap();
            let tol = if let Some(relative) = case["expected"]["relative_tolerance"].as_f64() {
                expected.abs() * relative
            } else {
                case["expected"]["area_tolerance_m2"].as_f64().unwrap()
            };
            assert!(
                (measurement.intersection_area_m2 - expected).abs() <= tol,
                "{id}: {} vs {expected}",
                measurement.intersection_area_m2
            );
        } else {
            assert!(measurement.is_none(), "{id}");
        }
    }
}

#[test]
fn tiny_real_overlap_is_detected() {
    let cases: Vec<serde_json::Value> = golden::load("overlay.json");
    for id in [
        "overlap-strip",
        "overlap-strip-wide",
        "overlap-strip-shifted",
    ] {
        let case = cases.iter().find(|case| case["id"] == id).unwrap();
        let a = poly(&ring_from(&case["a"]));
        let b = poly(&ring_from(&case["b"]));
        let (measurement, _) = measured(&a, &b);
        let measurement = measurement.expect(id);
        let expected = case["expected"]["intersection_area_m2"].as_f64().unwrap();
        let tol = case["expected"]["area_tolerance_m2"].as_f64().unwrap();
        assert!(
            (measurement.intersection_area_m2 - expected).abs() <= tol,
            "{id}"
        );
    }
}

#[test]
fn exact_touch_and_tiny_gap_yield_nothing() {
    let cases: Vec<serde_json::Value> = golden::load("overlay.json");
    for id in [
        "exact-touch",
        "exact-touch-wide",
        "exact-touch-shifted",
        "gap",
        "gap-wide",
        "gap-shifted",
    ] {
        let case = cases.iter().find(|case| case["id"] == id).unwrap();
        let a = poly(&ring_from(&case["a"]));
        let b = poly(&ring_from(&case["b"]));
        let (measurement, path) = measured(&a, &b);
        assert!(measurement.is_none(), "{id}");
        assert_eq!(path, MeasurePath::NoInteriorContact, "{id}");
        assert!(
            measure_by_overlay(&a, area_m2(&a), &b, area_m2(&b)).is_none(),
            "{id}"
        );
    }
}

#[test]
fn covered_child_is_contains_by_definition() {
    let parent = wkt_polygon("POLYGON((-11 30,11 30,11 45,0 45,-11 45,-11 30))");
    let child = wkt_polygon("POLYGON((-10 40,10 40,10 45,-10 45,-10 40))");
    let child_area = area_m2(&child);
    let (measurement, path) = measured(&parent, &child);
    assert_eq!(path, MeasurePath::Covered);
    let measurement = measurement.unwrap();
    assert_eq!(measurement.relation_type, RelationType::Contains);
    assert_eq!(measurement.child_coverage, 1.0);
    assert_eq!(measurement.intersection_area_m2, child_area);
    let overlay = measure_by_overlay(&parent, area_m2(&parent), &child, child_area).unwrap();
    println!(
        "covered example overlay child coverage {}",
        overlay.child_coverage
    );
    assert!(overlay.child_coverage < 0.999);
}

#[test]
fn child_sharing_an_edge_inside_parent_is_covered() {
    let parent = rect(0.0, 0.0, 2.0, 2.0);
    let child = rect(0.0, 0.0, 1.0, 1.0);
    let (measurement, path) = measured(&parent, &child);
    assert_eq!(path, MeasurePath::Covered);
    assert_eq!(measurement.unwrap().child_coverage, 1.0);
}

#[test]
fn child_equal_to_parent_is_covered() {
    let parent = rect(0.0, 0.0, 1.0, 1.0);
    let (measurement, path) = measured(&parent, &parent);
    assert_eq!(path, MeasurePath::Covered);
    assert_eq!(measurement.unwrap().relation_type, RelationType::Contains);
}

#[test]
fn partial_overlap_takes_overlay_path() {
    let parent = rect(0.0, 0.0, 2.0, 1.0);
    let child = rect(1.0, 0.0, 3.0, 1.0);
    let (measurement, path) = measured(&parent, &child);
    assert_eq!(path, MeasurePath::Overlay);
    assert!(measurement.is_some());
}

#[test]
fn overlap_lost_by_the_first_grid_is_recovered() {
    let parent = poly(&[
        [0.0, 44.0],
        [10.0, 44.0],
        [10.0, 45.0 + 2f64.powi(-47)],
        [0.0, 45.0 + 2f64.powi(-47)],
        [0.0, 44.0],
    ]);
    let child = poly(&[
        [0.0, 45.0],
        [5.0, 45.0],
        [10.0, 45.0],
        [10.0, 46.0],
        [0.0, 46.0],
        [0.0, 45.0],
    ]);
    let (measurement, path) = measured(&parent, &child);
    assert_eq!(path, MeasurePath::OverlayRetried);
    let measurement = measurement.unwrap();
    assert!(measurement.intersection_area_m2 > 0.0);
}

#[test]
fn intersection_keeps_collinear_vertices() {
    let a = poly(&[
        [0.0, 0.0],
        [2.0, 0.0],
        [2.0, 1.0],
        [2.0, 2.0],
        [0.0, 2.0],
        [0.0, 0.0],
    ]);
    let b = rect(1.0, 0.0, 3.0, 2.0);
    let result = intersection(&a, &b);
    let kept = result.0.iter().any(|polygon| {
        polygon
            .exterior()
            .0
            .iter()
            .any(|coord| (coord.x - 2.0).abs() < 1e-9 && (coord.y - 1.0).abs() < 1e-9)
    });
    assert!(kept, "collinear vertex (2, 1) missing from {result:?}");
}

#[test]
fn intersection_result_is_oriented_and_valid() {
    let mut runner = proptest::test_runner::TestRunner::default();
    runner
        .run(
            &(0.2f64..2.0, 0.2f64..2.0, 0.0f64..1.5, 0.0f64..1.5),
            |(aw, ah, dx, dy)| {
                let a = rect(0.0, 0.0, aw, ah);
                let b = rect(dx, dy, dx + aw, dy + ah);
                let result = intersection(&a, &b);
                prop_assert!(result.is_valid());
                for polygon in &result.0 {
                    prop_assert!(geo::Winding::is_ccw(polygon.exterior()));
                }
                Ok(())
            },
        )
        .unwrap();
}

#[test]
fn coverages_are_clamped() {
    let parent = rect(0.0, 0.0, 2.0, 1.0);
    let child = rect(1.0, 0.0, 3.0, 1.0);
    let (measurement, _) = measured(&parent, &child);
    let measurement = measurement.unwrap();
    assert!((0.0..=1.0).contains(&measurement.parent_coverage));
    assert!((0.0..=1.0).contains(&measurement.child_coverage));
}

#[test]
fn zero_area_inputs_yield_none() {
    let parent = rect(0.0, 0.0, 1.0, 1.0);
    let child = rect(0.0, 0.0, 0.5, 0.5);
    let (measurement, path) = measure_pair(&parent, 0.0, &child, area_m2(&child));
    assert!(measurement.is_none());
    assert_eq!(path, MeasurePath::ZeroArea);
    let (measurement, path) = measure_pair(&parent, area_m2(&parent), &child, 0.0);
    assert!(measurement.is_none());
    assert_eq!(path, MeasurePath::ZeroArea);
}

#[test]
fn classification_uses_the_raw_coverage() {
    assert_eq!(classify(0.9989999996), RelationType::MostlyContains);
}

#[test]
fn prepared_and_unprepared_agree_exactly() {
    let pairs = [
        (rect(0.0, 0.0, 2.0, 2.0), rect(0.5, 0.5, 1.0, 1.0)),
        (rect(0.0, 0.0, 2.0, 1.0), rect(1.0, 0.0, 3.0, 1.0)),
        (rect(0.0, 0.0, 1.0, 1.0), rect(1.0, 0.0, 2.0, 1.0)),
        (
            wkt_polygon("POLYGON((-11 30,11 30,11 45,0 45,-11 45,-11 30))"),
            wkt_polygon("POLYGON((-10 40,10 40,10 45,-10 45,-10 40))"),
        ),
    ];
    for (parent, child) in pairs {
        let parent_area = area_m2(&parent);
        let child_area = area_m2(&child);
        let prepared = ParentMeasurer::new(&parent, parent_area).measure(&child, child_area);
        let plain = measure_pair(&parent, parent_area, &child, child_area);
        assert_eq!(prepared, plain);
    }
}

fn rules_case(
    parent: MultiPolygon<f64>,
    child: MultiPolygon<f64>,
) -> Result<(), proptest::test_runner::TestCaseError> {
    let parent_area = area_m2(&parent);
    let child_area = area_m2(&child);
    let (measurement, path) = measure_pair(&parent, parent_area, &child, child_area);
    let overlay = measure_by_overlay(&parent, parent_area, &child, child_area);
    match path {
        MeasurePath::NoInteriorContact => {
            let under = overlay
                .as_ref()
                .is_none_or(|m| m.intersection_area_m2 < 1.0);
            prop_assert!(under);
        }
        MeasurePath::Overlay | MeasurePath::OverlayRetried => {
            prop_assert_eq!(measurement, overlay);
        }
        MeasurePath::Unresolved => prop_assert!(overlay.is_none()),
        MeasurePath::Covered => {
            let measurement = measurement.unwrap();
            prop_assert_eq!(measurement.relation_type, RelationType::Contains);
            prop_assert_eq!(measurement.child_coverage, 1.0);
            prop_assert_eq!(measurement.intersection_area_m2, child_area);
            prop_assert_eq!(
                measurement.parent_coverage,
                (child_area / parent_area).clamp(0.0, 1.0)
            );
        }
        MeasurePath::ZeroArea => {}
    }
    Ok(())
}

#[test]
fn rules_agree_with_plain_overlay_where_they_must() {
    let parent = rect(-1.0 / 2048.0, 45.0 - 2f64.powi(-10), 17.0 / 2048.0, 45.0);
    let parent = {
        let mut geom = parent;
        geom.0[0].exterior_mut(|ring| {
            ring.0.insert(
                3,
                Coord {
                    x: 1.0 / 256.0,
                    y: 45.0,
                },
            );
        });
        geom
    };
    let child = rect(0.0, 45.0 - 2f64.powi(-17), 1.0 / 128.0, 45.0);
    let (measurement, path) = measured(&parent, &child);
    assert_eq!(path, MeasurePath::Covered);
    assert_eq!(measurement.unwrap().child_coverage, 1.0);
    let overlay = measure_by_overlay(&parent, area_m2(&parent), &child, area_m2(&child)).unwrap();
    assert!((overlay.child_coverage - 0.99562).abs() < 0.001);

    let mut runner = proptest::test_runner::TestRunner::default();
    runner
        .run(&(0u8..6, 0.1f64..1.5), |(kind, shift)| {
            let parent = rect(0.0, 0.0, 2.0, 2.0);
            let child = match kind {
                0 => rect(0.4, 0.4, 1.2, 1.2),
                1 => rect(0.0, 0.0, 1.0, 1.0),
                2 => rect(shift, 0.0, shift + 1.0, 1.0),
                3 => rect(2.0, 0.0, 3.0, 1.0),
                4 => rect(3.0, 3.0, 4.0, 4.0),
                _ => MultiPolygon(vec![Polygon::new(
                    ring(&[[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0], [0.0, 0.0]]),
                    vec![ring(&[
                        [0.5, 0.5],
                        [0.5, 1.5],
                        [1.5, 1.5],
                        [1.5, 0.5],
                        [0.5, 0.5],
                    ])],
                )]),
            };
            // The holed square as a child, and as a parent of a square over its hole.
            let over_hole = rect(shift, 0.7, shift + 0.5, 1.2);
            if kind == 5 {
                rules_case(child.clone(), over_hole)?;
            }
            rules_case(parent, child)
        })
        .unwrap();
}

#[test]
fn parent_measurer_is_usable_from_many_threads_when_each_builds_its_own() {
    let parent = rect(0.0, 0.0, 2.0, 2.0);
    let child = rect(0.5, 0.5, 1.5, 1.5);
    let parent_area = area_m2(&parent);
    let child_area = area_m2(&child);
    let expected = measure_pair(&parent, parent_area, &child, child_area);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let got = ParentMeasurer::new(&parent, parent_area).measure(&child, child_area);
                assert_eq!(got, expected);
            });
        }
    });
}
