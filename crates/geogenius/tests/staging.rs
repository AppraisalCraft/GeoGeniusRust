use geo_types::{Geometry, GeometryCollection, LineString, MultiPoint, MultiPolygon, Point};
use geo_types::{line_string, polygon};
use geogenius::Error;
use geogenius::provider::{Emit, StagedRow};
use geogenius::staging::{EmitLimits, Staging};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use tempfile::TempDir;

fn staging() -> (TempDir, PathBuf, Staging) {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("staging.db");
    let staging = Staging::create(&path).unwrap();
    (dir, path, staging)
}

fn row(payload: Value, geometry: Option<Geometry<f64>>) -> StagedRow {
    StagedRow {
        artifact: "tracts".into(),
        payload: payload.as_object().unwrap().clone(),
        geometry,
    }
}

/// A row whose payload takes exactly this many bytes.
fn sized(bytes: usize) -> StagedRow {
    row(json!({"x": "a".repeat(bytes - r#"{"x":""}"#.len())}), None)
}

fn numbered(count: usize) -> Vec<StagedRow> {
    (0..count).map(|n| row(json!({"n": n}), None)).collect()
}

fn never() -> bool {
    false
}

fn stage(staging: &mut Staging, rows: Vec<StagedRow>) {
    let mut sink = staging.sink(EmitLimits::default(), &never).unwrap();
    sink.emit(rows).unwrap();
    sink.finish().unwrap();
}

fn page_sizes(staging: &mut Staging, max_rows: usize, max_bytes: usize) -> Vec<usize> {
    let pages = staging.pages(max_rows, max_bytes).unwrap();
    pages.map(|page| page.unwrap().len()).collect()
}

#[test]
fn rows_round_trip_in_order_with_any_geometry_type() {
    let (_dir, _path, mut staging) = staging();
    let shape = polygon![
        exterior: [(x: 0.0, y: 0.0), (x: 4.0, y: 0.0), (x: 4.0, y: 4.0)],
        interiors: [[(x: 2.0, y: 1.0), (x: 3.0, y: 1.0), (x: 3.0, y: 2.0)]],
    ];
    let line: LineString<f64> = line_string![(x: 0.1, y: 0.2), (x: 0.3, y: 1e-300)];
    let point = Point::new(-179.99999999999997, 0.1 + 0.2);
    let rows = vec![
        row(
            json!({"id": "1", "n": 1.5, "deep": {"a": [null, true]}}),
            Some(shape.clone().into()),
        ),
        row(
            json!({}),
            Some(MultiPolygon(vec![shape.clone(), shape]).into()),
        ),
        row(json!({"ü": "\u{0}\n\"é"}), Some(point.into())),
        row(json!({"id": "4"}), None),
        row(json!({}), Some(line.clone().into())),
        row(json!({}), Some(MultiPoint(vec![point, point]).into())),
        row(
            json!({}),
            Some(Geometry::GeometryCollection(GeometryCollection(vec![
                point.into(),
                line.into(),
            ]))),
        ),
    ];
    stage(&mut staging, rows.clone());
    assert_eq!(staging.count().unwrap(), 7);
    let pages: Vec<_> = staging
        .pages(3, usize::MAX)
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(pages.iter().map(Vec::len).collect::<Vec<_>>(), [3, 3, 1]);
    assert_eq!(pages.concat(), rows);
}

#[test]
fn shapes_that_wkb_does_not_have_become_those_it_has() {
    let (_dir, _path, mut staging) = staging();
    let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 2.0)];
    let line = geo_types::Line::new(corners[0], corners[1]);
    let rect = geo_types::Rect::new(corners[0], corners[2]);
    let triangle = geo_types::Triangle::from(corners);
    let given: [Geometry<f64>; 3] = [line.into(), rect.into(), triangle.into()];
    let kept: [Geometry<f64>; 3] = [
        LineString::from(line).into(),
        rect.to_polygon().into(),
        triangle.to_polygon().into(),
    ];
    let nested = |shapes: [Geometry<f64>; 3]| {
        let collection = Geometry::GeometryCollection(GeometryCollection(shapes.to_vec()));
        let all = shapes.into_iter().chain([collection]);
        all.map(|shape| row(json!({}), Some(shape)))
            .collect::<Vec<_>>()
    };
    stage(&mut staging, nested(given));
    let pages: Vec<_> = staging
        .pages(10, usize::MAX)
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(pages.concat(), nested(kept));
}

#[test]
fn sink_writes_when_it_holds_enough_rows() {
    let (_dir, path, mut staging) = staging();
    let written = || {
        use diesel::prelude::*;
        let mut conn = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
        diesel::dsl::sql::<diesel::sql_types::BigInt>("SELECT count(*) FROM staged")
            .get_result::<i64>(&mut conn)
            .unwrap()
    };
    let mut sink = staging.sink(EmitLimits::default(), &never).unwrap();
    sink.emit(numbered(499)).unwrap();
    assert_eq!(written(), 0);
    sink.emit(numbered(1)).unwrap();
    assert_eq!(written(), 500);
    sink.emit(numbered(700)).unwrap();
    assert_eq!(written(), 1_000);
    assert_eq!(sink.finish().unwrap(), 1_200);
    assert_eq!(written(), 1_200);
}

#[test]
fn sink_never_holds_more_than_its_bytes() {
    let (_dir, _path, mut staging) = staging();
    let limits = EmitLimits {
        bytes: 1_000,
        ..EmitLimits::default()
    };
    // The name of the artifact, which every row holds, is 6 bytes.
    let mut sink = staging.sink(limits, &never).unwrap();
    sink.emit(vec![sized(394), sized(594)]).unwrap();
    assert_eq!(sink.peak_buffered_bytes(), 1_000);
    sink.emit((0..20).map(|_| sized(694)).collect()).unwrap();
    assert_eq!(sink.peak_buffered_bytes(), 1_000);
    // One row that is larger is held alone.
    sink.emit(vec![sized(4_994), sized(94)]).unwrap();
    assert_eq!(sink.peak_buffered_bytes(), 5_000);
    assert_eq!(sink.finish().unwrap(), 24);
    assert_eq!(staging.count().unwrap(), 24);
}

#[test]
fn oversized_feature_is_an_error_naming_artifact_and_record() {
    let limits = EmitLimits {
        max_feature_bytes: 1 << 20,
        ..EmitLimits::default()
    };
    let expected = "artifact tracts record 3 is 2097152 bytes, over the 1048576 byte limit";
    let (_dir, _path, mut staging) = staging();
    let mut sink = staging.sink(limits, &never).unwrap();
    sink.emit(vec![sized(1 << 20), sized(10)]).unwrap();
    let refused = sink.emit(vec![sized(2 << 20)]).unwrap_err();
    assert_eq!(refused.to_string(), expected);
    // Even if the provider goes on regardless.
    assert_eq!(sink.emit(numbered(1)).unwrap_err().to_string(), expected);
    assert_eq!(sink.finish().unwrap_err().to_string(), expected);

    // The geometry counts too: 2 bytes of payload, 9 and 16 for each point of a line.
    let line = LineString::from(vec![(0.0, 0.0); 10]);
    for (max_feature_bytes, fits) in [(171, true), (170, false)] {
        let limits = EmitLimits {
            max_feature_bytes,
            ..limits
        };
        let mut sink = staging.sink(limits, &never).unwrap();
        let row = row(json!({}), Some(line.clone().into()));
        assert_eq!(sink.emit(vec![row]).is_ok(), fits);
    }
}

#[test]
fn sink_stops_when_cancelled() {
    let (_dir, _path, mut staging) = staging();
    let asked = AtomicUsize::new(0);
    let cancelled = || asked.fetch_add(1, Ordering::SeqCst) >= 3;
    let mut sink = staging.sink(EmitLimits::default(), &cancelled).unwrap();
    assert!(sink.emit(numbered(10)).is_err());
    assert_eq!(asked.load(Ordering::SeqCst), 4);
    assert!(matches!(sink.finish(), Err(Error::Cancelled)));
    // After the last row, too.
    let asked = AtomicUsize::new(0);
    let cancelled = || asked.fetch_add(1, Ordering::SeqCst) >= 3;
    let mut sink = staging.sink(EmitLimits::default(), &cancelled).unwrap();
    sink.emit(numbered(3)).unwrap();
    assert!(matches!(sink.finish(), Err(Error::Cancelled)));
    assert_eq!(staging.count().unwrap(), 0);
}

#[test]
fn pages_respect_row_and_byte_limits() {
    let (_dir, _path, mut staging) = staging();
    assert_eq!(page_sizes(&mut staging, 10, 10), [0; 0]);
    let sizes = [100, 100, 100, 900, 100, 250, 50, 101];
    // With the 6 bytes of the name.
    let sizes = sizes.map(|size| sized(size - 6));
    stage(&mut staging, sizes.to_vec());
    assert_eq!(page_sizes(&mut staging, 500, 300), [3, 1, 1, 2, 1]);
    assert_eq!(page_sizes(&mut staging, 2, 300), [2, 1, 1, 1, 2, 1]);
    assert_eq!(page_sizes(&mut staging, 500, 1), [1; 8]);
    assert_eq!(page_sizes(&mut staging, 500, usize::MAX), [8]);
}

#[test]
fn zero_limits_are_refused() {
    let (_dir, _path, mut staging) = staging();
    let fine = EmitLimits::default();
    fine.validate().unwrap();
    for limits in [
        EmitLimits { rows: 0, ..fine },
        EmitLimits { bytes: 0, ..fine },
        EmitLimits {
            max_feature_bytes: 0,
            ..fine
        },
    ] {
        assert!(matches!(limits.validate(), Err(Error::InvalidArgument(_))));
        assert!(matches!(
            staging.sink(limits, &never),
            Err(Error::InvalidArgument(_))
        ));
    }
    assert!(matches!(
        staging.pages(0, 1),
        Err(Error::InvalidArgument(_))
    ));
    assert!(matches!(
        staging.pages(1, 0),
        Err(Error::InvalidArgument(_))
    ));
}

#[test]
fn create_refuses_an_existing_file() {
    let (_dir, path, _staging) = staging();
    assert!(matches!(
        Staging::create(&path),
        Err(Error::InvalidArgument(_))
    ));
}
