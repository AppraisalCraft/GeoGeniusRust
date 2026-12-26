mod support;

use geo_types::{Geometry, LineString, MultiPolygon, Polygon, polygon};
use geogenius::catalog::Catalog;
use geogenius::geom::covers::covers_point;
use geogenius::geom::geodesic::area_m2;
use geogenius::read::{Filter, MatchMethod, Snapshot};
use geogenius::{Error, GeometryError};
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use support::fixture::{Spec, catalog, complete, demo, keys, serving};
use support::fixtures::{accept_geom, rect};

/// The fixture of the Elixir tests: a unit square with a quarter of it inside.
fn nested() -> Spec {
    let mut spec = Spec::empty();
    spec.shape("state", "A", "Alpha", rect(0.0, 0.0, 1.0, 1.0));
    spec.shape("county", "B", "Bravo", rect(0.0, 0.0, 0.5, 0.5));
    spec
}

fn only(types: &[&str]) -> Filter {
    Filter {
        types: types.iter().map(|t| t.to_string()).collect(),
        ..Filter::default()
    }
}

fn at(snapshot: &Snapshot, lon: f64, lat: f64) -> String {
    let rows = snapshot
        .areas_for_point(lon, lat, &Filter::default())
        .unwrap();
    keys(&rows).join(" ")
}

fn open(spec: &Spec) -> (tempfile::TempDir, Catalog, Snapshot) {
    let (dir, catalog) = serving(spec);
    let snapshot = catalog.snapshot().unwrap();
    (dir, catalog, snapshot)
}

#[test]
fn points_match_every_boundary_that_covers_them() {
    let (_dir, _catalog, snapshot) = open(&nested());
    assert_eq!(at(&snapshot, 0.25, 0.25), "county:B state:A");
    assert_eq!(at(&snapshot, 0.75, 0.75), "state:A");
    // On a corner both share, on an edge, and outside.
    assert_eq!(at(&snapshot, 0.0, 0.0), "county:B state:A");
    assert_eq!(at(&snapshot, 0.5, 0.25), "county:B state:A");
    assert_eq!(at(&snapshot, 1.0, 1.0), "state:A");
    assert_eq!(at(&snapshot, 1.0001, 0.5), "");
    let rows = snapshot
        .areas_for_point(0.25, 0.25, &only(&["county"]))
        .unwrap();
    assert_eq!(keys(&rows), ["county:B"]);
    assert_eq!(rows[0].match_method, MatchMethod::Containment);
    assert_eq!(rows[0].name.as_deref(), Some("Bravo"));
}

#[test]
fn point_on_a_shared_boundary_matches_both() {
    let (_dir, _catalog, snapshot) = open(&demo());
    assert_eq!(at(&snapshot, 2.0, 1.8), "county:001 county:002 state:AA");
}

#[test]
fn point_in_a_hole_does_not_match() {
    let mut spec = Spec::empty();
    let ring = |a: f64, b: f64| match rect(a, a, b, b) {
        Geometry::Polygon(polygon) => polygon.exterior().clone(),
        _ => unreachable!(),
    };
    let holed = Polygon::new(ring(0.0, 4.0), vec![ring(1.0, 2.0)]);
    spec.shape("state", "H", "Holed", Geometry::Polygon(holed));
    let (_dir, _catalog, snapshot) = open(&spec);
    assert_eq!(at(&snapshot, 1.5, 1.5), "");
    assert_eq!(at(&snapshot, 1.0, 1.5), "state:H");
    assert_eq!(at(&snapshot, 3.0, 3.0), "state:H");
}

#[test]
fn centroid_only_areas_never_match_a_point() {
    let mut spec = nested();
    spec.area("zip", "1", "One").centroid = Some((0.75, 0.75));
    let (_dir, _catalog, snapshot) = open(&spec);
    assert_eq!(at(&snapshot, 0.75, 0.75), "state:A");
}

#[test]
fn out_of_range_point_is_invalid_argument() {
    let (_dir, _catalog, snapshot) = open(&nested());
    for (lon, lat) in [
        (180.1, 0.0),
        (-180.1, 0.0),
        (0.0, 90.1),
        (0.0, -90.1),
        (f64::NAN, 0.0),
        (0.0, f64::NAN),
        (f64::INFINITY, 0.0),
    ] {
        let error = snapshot
            .areas_for_point(lon, lat, &Filter::default())
            .unwrap_err();
        assert!(matches!(error, Error::InvalidArgument(_)));
        assert_eq!(error.to_string(), "longitude and latitude are out of range");
    }
    assert_eq!(at(&snapshot, 180.0, 90.0), "");
}

#[test]
fn retired_area_hidden_unless_included() {
    let mut spec = nested();
    spec.retire("county:B");
    let (_dir, _catalog, snapshot) = open(&spec);
    let all = Filter {
        include_retired: true,
        ..Filter::default()
    };
    assert_eq!(at(&snapshot, 0.25, 0.25), "state:A");
    let rows = snapshot.areas_for_point(0.25, 0.25, &all).unwrap();
    assert_eq!(keys(&rows), ["county:B", "state:A"]);
    let shape = rect(0.0, 0.0, 0.2, 0.2);
    let rows = snapshot
        .areas_for_geometry(&shape, &Filter::default())
        .unwrap();
    assert_eq!(keys(&rows), ["state:A"]);
    assert_eq!(snapshot.areas_for_geometry(&shape, &all).unwrap().len(), 2);
    assert_eq!(
        snapshot
            .boundary("census:county:B", &Filter::default())
            .unwrap(),
        None
    );
    assert!(
        snapshot
            .boundary("census:county:B", &all)
            .unwrap()
            .is_some()
    );
}

#[test]
fn an_explicit_release_answers_from_its_own_shapes() {
    let (_dir, catalog) = catalog();
    let mut first = Spec::empty();
    first.shape("state", "A", "Alpha", rect(0.0, 0.0, 1.0, 1.0));
    let mut moved = Spec::empty();
    moved.shape("state", "A", "Alpha", rect(10.0, 10.0, 11.0, 11.0));
    let r1 = complete(&catalog, "demo", "r1", &first, true).release_id;
    let r2 = complete(&catalog, "demo", "r2", &moved, true).release_id;
    let snapshot = catalog.snapshot().unwrap();
    for (release, count) in [(Some(r1), 1), (Some(r2), 0), (None, 0)] {
        let filter = Filter {
            release,
            ..Filter::default()
        };
        assert_eq!(
            snapshot.areas_for_point(0.25, 0.25, &filter).unwrap().len(),
            count
        );
        let shape = rect(0.0, 0.0, 1.0, 1.0);
        assert_eq!(
            snapshot.areas_for_geometry(&shape, &filter).unwrap().len(),
            count
        );
    }
}

/// Coordinates that often land exactly on the edges and corners of `demo`.
fn coordinate(max: f64) -> impl Strategy<Value = f64> {
    let steps = (max * 10.0) as i32;
    prop_oneof![
        (-1..=steps + 1).prop_map(|i| f64::from(i) / 10.0),
        -0.1..max + 0.1
    ]
}

#[test]
fn point_lookup_matches_brute_force() {
    let spec = demo();
    let shapes: Vec<(String, MultiPolygon<f64>)> = spec
        .boundaries
        .iter()
        .map(|b| (b.area_key.clone(), accept_geom(&b.geometry)))
        .collect();
    let (_dir, _catalog, snapshot) = open(&spec);
    let mut runner = TestRunner::new(Config::with_cases(2_000));
    runner
        .run(&(coordinate(4.0), coordinate(2.0)), |(lon, lat)| {
            let mut expected: Vec<&String> = shapes
                .iter()
                .filter(|(_, geom)| covers_point(geom, lon, lat))
                .map(|(key, _)| key)
                .collect();
            expected.sort();
            let rows = snapshot
                .areas_for_point(lon, lat, &Filter::default())
                .unwrap();
            let found: Vec<&String> = rows.iter().map(|row| &row.area_key).collect();
            prop_assert_eq!(found, expected);
            Ok(())
        })
        .unwrap();
}

#[test]
fn shapes_match_only_what_they_share_surface_with() {
    let (_dir, _catalog, snapshot) = open(&nested());
    let find = |shape: Geometry<f64>| {
        let rows = snapshot
            .areas_for_geometry(&shape, &Filter::default())
            .unwrap();
        keys(&rows).join(" ")
    };
    assert_eq!(find(rect(2.0, 2.0, 3.0, 3.0)), "");
    // Only an edge in common, then only a corner.
    assert_eq!(find(rect(1.0, 0.0, 2.0, 1.0)), "");
    assert_eq!(find(rect(1.0, 1.0, 2.0, 2.0)), "");
    assert_eq!(find(rect(0.6, 0.6, 2.0, 2.0)), "state:A");
    assert_eq!(find(rect(0.4, 0.4, 0.6, 0.6)), "county:B state:A");
}

#[test]
fn overlap_reports_area_and_both_coverages() {
    let (_dir, _catalog, snapshot) = open(&nested());
    let shape = rect(0.0, 0.0, 0.5, 0.5);
    let rows = snapshot
        .areas_for_geometry(&shape, &only(&["state"]))
        .unwrap();
    let row = &rows[0];
    assert_eq!(row.match_method, MatchMethod::Overlap);
    let inner = area_m2(&accept_geom(&shape));
    let outer = area_m2(&accept_geom(&rect(0.0, 0.0, 1.0, 1.0)));
    assert!((row.intersection_area_m2.unwrap() / inner - 1.0).abs() < 1e-6);
    assert!((row.coverage_of_input.unwrap() - 100.0).abs() < 1e-4);
    assert!((row.coverage_of_area.unwrap() - 100.0 * inner / outer).abs() < 1e-4);
    let rows = snapshot
        .areas_for_geometry(&shape, &only(&["county"]))
        .unwrap();
    for coverage in [rows[0].coverage_of_input, rows[0].coverage_of_area] {
        let coverage = coverage.unwrap();
        assert!((99.9..=100.0).contains(&coverage), "{coverage}");
    }
}

#[test]
fn input_geometry_is_accepted_like_a_boundary() {
    let (_dir, _catalog, snapshot) = open(&nested());
    let find = |shape: Geometry<f64>| snapshot.areas_for_geometry(&shape, &Filter::default());
    let bowtie = polygon![(x: 0.0, y: 0.0), (x: 0.4, y: 0.4), (x: 0.4, y: 0.0), (x: 0.0, y: 0.4)];
    let repaired = accept_geom(&Geometry::Polygon(bowtie.clone()));
    let rows = find(Geometry::Polygon(bowtie)).unwrap();
    assert_eq!(rows.len(), 2);
    let shared = rows[1].intersection_area_m2.unwrap();
    assert!((shared / area_m2(&repaired) - 1.0).abs() < 1e-6);
    let line = Geometry::LineString(LineString::from(vec![(0.0, 0.0), (1.0, 1.0)]));
    match find(line).unwrap_err() {
        Error::Geometry(error) => {
            assert_eq!(error, GeometryError::NotPolygonal("LINESTRING".into()))
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        find(Geometry::MultiPolygon(MultiPolygon(vec![]))),
        Err(Error::Geometry(GeometryError::Empty))
    ));
}

#[test]
fn clockwise_input_gives_the_same_coverage() {
    let (_dir, _catalog, snapshot) = open(&nested());
    let Geometry::Polygon(shape) = rect(0.1, 0.1, 0.7, 0.7) else {
        unreachable!()
    };
    let mut ring = shape.exterior().clone();
    ring.0.reverse();
    let clockwise = Geometry::Polygon(Polygon::new(ring, vec![]));
    let find = |shape: &Geometry<f64>| snapshot.areas_for_geometry(shape, &Filter::default());
    assert_eq!(
        find(&clockwise).unwrap(),
        find(&Geometry::Polygon(shape)).unwrap()
    );
}

#[test]
fn boundary_returns_stored_and_display_geometry() {
    let mut spec = nested();
    let precise = rect(5.0, 5.0, 6.123_456_789, 6.0);
    spec.shape("place", "P", "Precise", precise.clone());
    spec.area("zip", "1", "One").centroid = Some((1.0, 1.0));
    let (_dir, _catalog, snapshot) = open(&spec);
    let all = Filter::default();
    let boundary = snapshot.boundary("census:place:P", &all).unwrap().unwrap();
    assert_eq!(boundary.area_key, "census:place:P");
    assert_eq!(boundary.geom, accept_geom(&precise));
    assert_eq!(
        boundary.display,
        accept_geom(&rect(5.0, 5.0, 6.123_457, 6.0))
    );
    assert!(!boundary.repaired);
    assert_eq!(boundary.area_m2, area_m2(&boundary.geom));
    for missing in ["census:zip:1", "census:place:nope"] {
        assert_eq!(snapshot.boundary(missing, &all).unwrap(), None);
    }
    assert_eq!(
        snapshot
            .boundary("census:place:P", &only(&["state"]))
            .unwrap(),
        None
    );
    assert!(matches!(
        snapshot.boundary("", &all),
        Err(Error::InvalidArgument(_))
    ));
}
