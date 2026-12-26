mod support;

use geo_types::{Geometry, LineString, Polygon};
use geogenius::Error;
use geogenius::geom::geodesic::{distance_to_m, inverse_m};
use geogenius::read::{Filter, Limit, MatchMethod, Snapshot};
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use support::fixture::{Spec, catalog, complete, demo, keys, serving};
use support::fixtures::{accept_geom, rect};

fn near(snapshot: &Snapshot, lon: f64, lat: f64, radius_m: f64) -> String {
    let rows = snapshot
        .areas_near(lon, lat, radius_m, Limit::Default, &Filter::default())
        .unwrap();
    keys(&rows).join(" ")
}

fn ring(points: &[(f64, f64)]) -> Geometry<f64> {
    Geometry::Polygon(Polygon::new(LineString::from(points.to_vec()), vec![]))
}

/// Shapes and points where searching by box is most likely to go wrong.
fn world() -> Spec {
    let mut spec = demo();
    spec.shape("place", "bulge", "Bulge", rect(-10.0, 40.0, 10.0, 45.0));
    spec.shape(
        "place",
        "band",
        "Unsplit band",
        ring(&[(179.0, 0.0), (-179.0, 0.0), (-179.0, 1.0), (179.0, 1.0)]),
    );
    spec.shape("place", "east", "East", rect(179.5, 20.0, 180.0, 21.0));
    spec.shape("place", "arctic", "Arctic", rect(-30.0, 80.0, 60.0, 88.0));
    spec.shape("place", "south", "South", rect(100.0, -90.0, 140.0, -85.0));
    spec.area("zip", "west", "West").centroid = Some((-179.9, 20.5));
    spec.area("zip", "pole", "Pole").centroid = Some((-120.0, 89.9));
    spec
}

#[test]
fn containing_area_has_distance_zero() {
    let (_dir, catalog) = serving(&demo());
    let rows = catalog
        .snapshot()
        .unwrap()
        .areas_near(0.7, 0.7, 100_000.0, Limit::Default, &Filter::default())
        .unwrap();
    // The three that contain it come first, by key; the ZIP is a point right there.
    assert_eq!(
        keys(&rows)[..4],
        ["county:001", "place:100", "state:AA", "zip:00001"]
    );
    assert!(rows[..4].iter().all(|row| row.distance_m == Some(0.0)));
    assert!(rows[4].distance_m.unwrap() > 0.0);
    assert!(
        rows.iter()
            .all(|row| row.match_method == MatchMethod::Proximity)
    );
}

#[test]
fn results_are_ordered_by_distance_then_area_key() {
    let mut spec = Spec::empty();
    for (code, lon) in [("c", 1.0), ("b", -1.0), ("a", 2.0), ("d", 0.5)] {
        spec.area("zip", code, code).centroid = Some((lon, 0.0));
    }
    let (_dir, catalog) = serving(&spec);
    let snapshot = catalog.snapshot().unwrap();
    assert_eq!(near(&snapshot, 0.0, 0.0, 1e6), "zip:d zip:b zip:c zip:a");
}

#[test]
fn radius_is_inclusive() {
    let mut spec = Spec::empty();
    spec.area("zip", "1", "One").centroid = Some((0.3, 0.4));
    let (_dir, catalog) = serving(&spec);
    let snapshot = catalog.snapshot().unwrap();
    let distance = inverse_m((0.0, 0.0), (0.3, 0.4));
    assert_eq!(near(&snapshot, 0.0, 0.0, distance), "zip:1");
    assert_eq!(near(&snapshot, 0.0, 0.0, distance.next_down()), "");
}

/// Sixty points in a row, as in test_result_limit.sql.
fn probes(prefix: &str, offset: f64) -> Spec {
    let mut spec = Spec::empty();
    for i in 1..=60 {
        let code = format!("{prefix}{i:02}");
        spec.area("zip", &code, &format!("Probeton {i:02}"))
            .centroid = Some((100.0 + f64::from(i) * 0.001 + offset, 40.0));
    }
    spec
}

#[test]
fn default_limit_is_fifty_and_none_removes_it() {
    let (_dir, catalog) = serving(&probes("P", 0.0));
    let snapshot = catalog.snapshot().unwrap();
    let count = |limit| {
        snapshot
            .areas_near(100.03, 40.0, 20_000.0, limit, &Filter::default())
            .unwrap()
            .len()
    };
    assert_eq!(count(Limit::Default), 50);
    assert_eq!(count(Limit::None), 60);
    assert_eq!(count(Limit::At(5)), 5);
    assert_eq!(count(Limit::At(0)), 0);
}

#[test]
fn limit_applies_across_collections_not_per_collection() {
    let (_dir, catalog) = catalog();
    complete(&catalog, "one", "r1", &probes("A", 0.0), true);
    complete(&catalog, "two", "r1", &probes("B", 0.0004), true);
    let rows = catalog
        .snapshot()
        .unwrap()
        .areas_near(100.0, 40.0, 20_000.0, Limit::Default, &Filter::default())
        .unwrap();
    let expected: Vec<String> = (1..=25)
        .flat_map(|i| [format!("zip:A{i:02}"), format!("zip:B{i:02}")])
        .collect();
    assert_eq!(keys(&rows), expected);
}

#[test]
fn centroid_only_area_is_measured_to_its_centroid() {
    let (_dir, catalog) = serving(&demo());
    let filter = Filter {
        types: vec!["zip".into()],
        ..Filter::default()
    };
    let rows = catalog
        .snapshot()
        .unwrap()
        .areas_near(3.5, 1.4, 20_000.0, Limit::Default, &filter)
        .unwrap();
    assert_eq!(keys(&rows), ["zip:00004"]);
    assert_eq!(rows[0].distance_m, Some(inverse_m((3.5, 1.4), (3.5, 1.5))));
}

#[test]
fn shapes_beyond_their_planar_box_are_found() {
    let (_dir, catalog) = serving(&world());
    let snapshot = catalog.snapshot().unwrap();
    // The northern edge bulges to latitude 45.4385, so 46 is about 62.5 km away, not 111.
    let rows = snapshot
        .areas_near(0.0, 46.0, 70_000.0, Limit::Default, &Filter::default())
        .unwrap();
    assert_eq!(keys(&rows), ["place:bulge"]);
    let distance = rows[0].distance_m.unwrap();
    assert!((62_000.0..63_000.0).contains(&distance), "{distance}");
    // On the short arc of an edge from 179 to -179, which the planar shape does not reach.
    assert_eq!(near(&snapshot, 180.0, 0.0, 1.0), "place:band");
    assert_eq!(near(&snapshot, -180.0, 0.0, 1.0), "place:band");
}

#[test]
fn search_across_the_antimeridian() {
    let (_dir, catalog) = serving(&world());
    let snapshot = catalog.snapshot().unwrap();
    assert_eq!(
        near(&snapshot, -179.9, 20.5, 50_000.0),
        "zip:west place:east"
    );
    assert_eq!(
        near(&snapshot, 179.9, 20.5, 50_000.0),
        "place:east zip:west"
    );
}

#[test]
fn search_near_a_pole() {
    let (_dir, catalog) = serving(&world());
    let snapshot = catalog.snapshot().unwrap();
    // The other side of the pole.
    assert_eq!(near(&snapshot, 60.0, 89.9, 30_000.0), "zip:pole");
    assert_eq!(
        near(&snapshot, -100.0, 89.0, 400_000.0),
        "zip:pole place:arctic"
    );
    assert_eq!(near(&snapshot, -60.0, -89.9, 12_000.0), "place:south");
}

#[test]
fn near_matches_brute_force() {
    let spec = world();
    let shapes: Vec<_> = spec
        .boundaries
        .iter()
        .map(|b| (b.area_key.clone(), accept_geom(&b.geometry)))
        .collect();
    let points: Vec<_> = spec
        .areas
        .iter()
        .filter(|a| a.area_type_key == "zip")
        .map(|a| (format!("census:zip:{}", a.code), a.centroid.unwrap()))
        .collect();
    let (_dir, catalog) = serving(&spec);
    let snapshot = catalog.snapshot().unwrap();
    let lon = prop_oneof![
        -180.0..=180.0,
        0.0..4.0,
        178.0..=180.0,
        -180.0..-178.0,
        Just(180.0)
    ];
    let lat = prop_oneof![-90.0..=90.0, 0.0..2.0, 86.0..=90.0, Just(-90.0), Just(90.0)];
    let radius = prop_oneof![
        10.0..1_000.0,
        1_000.0..100_000.0,
        100_000.0..2_000_000.0,
        Just(f64::INFINITY)
    ];
    TestRunner::new(Config::with_cases(1_000))
        .run(&(lon, lat, radius), |(lon, lat, radius)| {
            let mut expected: Vec<(f64, &String)> = shapes
                .iter()
                .map(|(key, geom)| (distance_to_m(geom, lon, lat), key))
                .chain(
                    points
                        .iter()
                        .map(|(key, point)| (inverse_m((lon, lat), *point), key)),
                )
                .filter(|(distance, _)| *distance <= radius)
                .collect();
            expected.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
            let rows = snapshot
                .areas_near(lon, lat, radius, Limit::None, &Filter::default())
                .unwrap();
            let found: Vec<(f64, &String)> = rows
                .iter()
                .map(|row| (row.distance_m.unwrap(), &row.area_key))
                .collect();
            prop_assert_eq!(found, expected);
            Ok(())
        })
        .unwrap();
}

#[test]
fn zero_or_negative_radius_is_invalid_argument() {
    let (_dir, catalog) = serving(&demo());
    let snapshot = catalog.snapshot().unwrap();
    for radius in [0.0, -1.0, f64::NAN] {
        let error = snapshot
            .areas_near(1.0, 1.0, radius, Limit::Default, &Filter::default())
            .unwrap_err();
        assert!(matches!(error, Error::InvalidArgument(_)));
        assert_eq!(error.to_string(), "radius must be positive");
    }
    let error = snapshot
        .areas_near(181.0, 1.0, 1.0, Limit::Default, &Filter::default())
        .unwrap_err();
    assert_eq!(error.to_string(), "longitude and latitude are out of range");
}
