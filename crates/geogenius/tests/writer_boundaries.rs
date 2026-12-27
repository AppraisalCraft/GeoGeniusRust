use diesel::prelude::*;
use geo_types::{Coord, Geometry, LineString, MultiPolygon, Polygon};
use geogenius::geom::covers::covers_point;
use geogenius::geom::envelope::geographic_envelope;
use geogenius::geom::prepare::accept;
use geogenius::geom::wkb::decode;
use geogenius::ids::{ReleaseId, RunId};
use geogenius::writer::{
    AreaInput, AreaTypeDecl, ArtifactInput, AuthorityDecl, BoundaryInput, CodeInput, NameInput,
    NameKind, ReleaseMeta, ReleaseWriter, SourceInput, SourceRef, prepare_boundary,
};
use tempfile::TempDir;

fn meta() -> ReleaseMeta {
    ReleaseMeta {
        release_id: ReleaseId::new(),
        run_id: RunId::new(),
        collection_key: "demo".into(),
        release_key: "r1".into(),
        manifest_sha256: "abc".into(),
    }
}

fn writer(dir: &TempDir) -> ReleaseWriter {
    let path = dir.path().join("r1.ggr");
    let mut writer = ReleaseWriter::create(&path, &meta()).unwrap();
    writer
        .declare(
            &[AuthorityDecl {
                key: "census".into(),
                name: "Census".into(),
            }],
            &[AreaTypeDecl {
                key: "county".into(),
                rank: 10,
                requires_geometry: Some(true),
            }],
            true,
        )
        .unwrap();
    writer
        .put_sources(&[source("src_a", "a"), source("src_b", "b")])
        .unwrap();
    writer
}

fn source(key: &str, artifact: &str) -> SourceInput {
    SourceInput {
        source_key: key.into(),
        provider: "geojson".into(),
        license: "public".into(),
        attribution: None,
        release_key: "1".into(),
        source_date: None,
        artifacts: vec![ArtifactInput {
            logical_name: artifact.into(),
            format: "geojson".into(),
            url: None,
            operator_supplied: true,
            sha256: "aa".into(),
            bytes: 1,
            required: true,
            members: vec![],
            cache_key: None,
        }],
    }
}

fn area(code: &str, centroid: Option<(f64, f64)>) -> AreaInput {
    AreaInput {
        authority_key: "census".into(),
        area_type_key: "county".into(),
        code: code.into(),
        centroid,
        attributes: serde_json::Map::new(),
    }
}

fn rect(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Geometry<f64> {
    Geometry::Polygon(Polygon::new(
        LineString(vec![
            Coord { x: min_x, y: min_y },
            Coord { x: max_x, y: min_y },
            Coord { x: max_x, y: max_y },
            Coord { x: min_x, y: max_y },
            Coord { x: min_x, y: min_y },
        ]),
        Vec::new(),
    ))
}

fn boundary(code: &str, geometry: Geometry<f64>, source_key: &str) -> BoundaryInput {
    BoundaryInput {
        area_key: format!("census:county:{code}"),
        geometry,
        source: SourceRef {
            source_key: source_key.into(),
            release_key: "1".into(),
        },
        valid_from: None,
        valid_to: None,
        source_properties: serde_json::Map::new(),
    }
}

fn scalar_i64(conn: &mut SqliteConnection, sql: &str) -> i64 {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        v: i64,
    }
    diesel::sql_query(sql)
        .load::<Row>(conn)
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
        .v
}

fn scalar_f64(conn: &mut SqliteConnection, sql: &str) -> f64 {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Double)]
        v: f64,
    }
    diesel::sql_query(sql)
        .load::<Row>(conn)
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
        .v
}

fn blob(conn: &mut SqliteConnection, sql: &str) -> Vec<u8> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Binary)]
        v: Vec<u8>,
    }
    diesel::sql_query(sql)
        .load::<Row>(conn)
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
        .v
}

#[test]
fn boundary_row_and_envelope_are_written() {
    let dir = TempDir::new().unwrap();
    let mut writer = writer(&dir);
    writer.upsert_areas(&[area("06075", None)]).unwrap();
    let input = boundary("06075", rect(0.0, 0.0, 1.0, 1.0), "src_a");
    let prepared = prepare_boundary(&input).unwrap();
    assert!(prepared.bytes() > 0);
    let stats = writer.put_boundaries(&[prepared]).unwrap();
    assert_eq!(stats.written, 1);
    let conn = writer.connection();
    let geom = decode(&blob(conn, "SELECT geom AS v FROM boundary")).unwrap();
    let accepted = accept(&rect(0.0, 0.0, 1.0, 1.0)).unwrap();
    assert_eq!(geom, accepted.geom);
    assert_eq!(
        scalar_i64(conn, "SELECT count(*) AS v FROM boundary_rtree"),
        1
    );
    let envelope = geographic_envelope(&accepted.geom);
    assert!(scalar_f64(conn, "SELECT min_x AS v FROM boundary_rtree") <= envelope.min_x);
    assert!(scalar_f64(conn, "SELECT max_x AS v FROM boundary_rtree") >= envelope.max_x);
    assert!(scalar_f64(conn, "SELECT min_y AS v FROM boundary_rtree") <= envelope.min_y);
    assert!(scalar_f64(conn, "SELECT max_y AS v FROM boundary_rtree") >= envelope.max_y);
}

#[test]
fn stored_envelope_is_geographic() {
    let dir = TempDir::new().unwrap();
    let mut writer = writer(&dir);
    writer
        .upsert_areas(&[area("A", None), area("B", None)])
        .unwrap();
    let bulge = prepare_boundary(&boundary("A", rect(-10.0, 40.0, 10.0, 45.0), "src_a")).unwrap();
    let wrap = Geometry::Polygon(Polygon::new(
        LineString(vec![
            Coord { x: 179.0, y: 0.0 },
            Coord { x: -179.0, y: 0.0 },
            Coord { x: -179.0, y: 1.0 },
            Coord { x: 179.0, y: 1.0 },
            Coord { x: 179.0, y: 0.0 },
        ]),
        Vec::new(),
    ));
    let wrapped = prepare_boundary(&boundary("B", wrap, "src_a")).unwrap();
    writer.put_boundaries(&[bulge, wrapped]).unwrap();
    let conn = writer.connection();
    let max_y = scalar_f64(
        conn,
        "SELECT max_y AS v FROM boundary_rtree WHERE id = (SELECT id FROM area WHERE area_key = 'census:county:A')",
    );
    assert!(max_y >= 45.4385485, "{max_y}");
    let min_x = scalar_f64(
        conn,
        "SELECT min_x AS v FROM boundary_rtree WHERE id = (SELECT id FROM area WHERE area_key = 'census:county:B')",
    );
    let max_x = scalar_f64(
        conn,
        "SELECT max_x AS v FROM boundary_rtree WHERE id = (SELECT id FROM area WHERE area_key = 'census:county:B')",
    );
    assert!(min_x <= -180.0, "{min_x}");
    assert!(max_x >= 180.0, "{max_x}");
}

#[test]
fn boundary_source_release_is_the_named_one() {
    let dir = TempDir::new().unwrap();
    let mut writer = writer(&dir);
    writer
        .upsert_areas(&[area("A", None), area("B", None)])
        .unwrap();
    let a = prepare_boundary(&boundary("A", rect(0.0, 0.0, 1.0, 1.0), "src_a")).unwrap();
    let b = prepare_boundary(&boundary("B", rect(2.0, 2.0, 3.0, 3.0), "src_b")).unwrap();
    writer.put_boundaries(&[a, b]).unwrap();
    let conn = writer.connection();
    let a_source = scalar_i64(
        conn,
        "SELECT source_release_id AS v FROM boundary WHERE area_id = (SELECT id FROM area WHERE area_key = 'census:county:A')",
    );
    let b_source = scalar_i64(
        conn,
        "SELECT source_release_id AS v FROM boundary WHERE area_id = (SELECT id FROM area WHERE area_key = 'census:county:B')",
    );
    let src_a = scalar_i64(
        conn,
        "SELECT source_release.id AS v FROM source_release JOIN source ON source.id = source_release.source_id WHERE source.source_key = 'src_a'",
    );
    let src_b = scalar_i64(
        conn,
        "SELECT source_release.id AS v FROM source_release JOIN source ON source.id = source_release.source_id WHERE source.source_key = 'src_b'",
    );
    assert_eq!(a_source, src_a);
    assert_eq!(b_source, src_b);
    assert_ne!(a_source, b_source);
}

#[test]
fn unknown_source_ref_is_refused() {
    let dir = TempDir::new().unwrap();
    let mut writer = writer(&dir);
    writer.upsert_areas(&[area("A", None)]).unwrap();
    let prepared = prepare_boundary(&boundary("A", rect(0.0, 0.0, 1.0, 1.0), "missing")).unwrap();
    assert!(writer.put_boundaries(&[prepared]).is_err());
}

#[test]
fn unknown_area_names_the_key() {
    let dir = TempDir::new().unwrap();
    let mut writer = writer(&dir);
    let prepared =
        prepare_boundary(&boundary("missing", rect(0.0, 0.0, 1.0, 1.0), "src_a")).unwrap();
    let err = writer.put_boundaries(&[prepared]).unwrap_err().to_string();
    assert!(err.contains("census:county:missing"), "{err}");
}

#[test]
fn invalid_geometry_error_names_the_area() {
    let input = boundary(
        "06075",
        Geometry::MultiPolygon(MultiPolygon(vec![])),
        "src_a",
    );
    let err = prepare_boundary(&input).unwrap_err().to_string();
    assert_eq!(err, "census:county:06075: geometry must not be empty");
}

#[test]
fn rewriting_a_boundary_replaces_it() {
    let dir = TempDir::new().unwrap();
    let mut writer = writer(&dir);
    writer.upsert_areas(&[area("A", None)]).unwrap();
    let first = prepare_boundary(&boundary("A", rect(0.0, 0.0, 1.0, 1.0), "src_a")).unwrap();
    writer.put_boundaries(&[first]).unwrap();
    let second = prepare_boundary(&boundary("A", rect(10.0, 10.0, 11.0, 11.0), "src_a")).unwrap();
    writer.put_boundaries(&[second]).unwrap();
    let conn = writer.connection();
    assert_eq!(scalar_i64(conn, "SELECT count(*) AS v FROM boundary"), 1);
    assert_eq!(
        scalar_i64(conn, "SELECT count(*) AS v FROM boundary_rtree"),
        1
    );
    assert!(scalar_f64(conn, "SELECT min_x AS v FROM boundary_rtree") <= 10.0);
    let old = scalar_i64(
        conn,
        "SELECT count(*) AS v FROM boundary_rtree WHERE max_x >= 0.5 AND min_x <= 0.5 AND max_y >= 0.5 AND min_y <= 0.5",
    );
    assert_eq!(old, 0);
}

#[test]
fn repeated_boundary_in_one_batch_keeps_the_last() {
    let dir = TempDir::new().unwrap();
    let mut writer = writer(&dir);
    writer.upsert_areas(&[area("A", None)]).unwrap();
    let first = prepare_boundary(&boundary("A", rect(0.0, 0.0, 1.0, 1.0), "src_a")).unwrap();
    let last = prepare_boundary(&boundary("A", rect(4.0, 4.0, 5.0, 5.0), "src_a")).unwrap();
    writer.put_boundaries(&[first, last]).unwrap();
    let conn = writer.connection();
    assert_eq!(scalar_i64(conn, "SELECT count(*) AS v FROM boundary"), 1);
    assert!(scalar_f64(conn, "SELECT min_x AS v FROM boundary_rtree") <= 4.0);
    assert!(scalar_f64(conn, "SELECT min_x AS v FROM boundary_rtree") > 3.0);
}

#[test]
fn stats_count_repairs_and_display_outcomes() {
    let dir = TempDir::new().unwrap();
    let mut writer = writer(&dir);
    writer
        .upsert_areas(&[area("A", None), area("B", None), area("C", None)])
        .unwrap();
    let bowtie = Geometry::Polygon(Polygon::new(
        LineString(vec![
            Coord { x: 0.0, y: 0.0 },
            Coord { x: 1.0, y: 1.0 },
            Coord { x: 0.0, y: 1.0 },
            Coord { x: 1.0, y: 0.0 },
            Coord { x: 0.0, y: 0.0 },
        ]),
        Vec::new(),
    ));
    let broadmoor = Geometry::Polygon(Polygon::new(
        LineString(vec![
            Coord {
                x: -122.2896171,
                y: 47.6280851,
            },
            Coord {
                x: -122.2896177,
                y: 47.6279214,
            },
            Coord {
                x: -122.2896177,
                y: 47.6279215,
            },
            Coord {
                x: -122.2868289,
                y: 47.6298175,
            },
            Coord {
                x: -122.2896171,
                y: 47.6280851,
            },
        ]),
        Vec::new(),
    ));
    let collapsing = Geometry::Polygon(Polygon::new(
        LineString(vec![
            Coord {
                x: -122.2896177,
                y: 47.6279215,
            },
            Coord {
                x: -122.28961769963256,
                y: 47.627921500249805,
            },
            Coord {
                x: -122.2896177,
                y: 47.6279214,
            },
            Coord {
                x: -122.2896177,
                y: 47.6279215,
            },
        ]),
        Vec::new(),
    ));
    let inputs = [("A", bowtie), ("B", broadmoor), ("C", collapsing)];
    let mut expected_repaired = 0;
    let mut expected_display_repaired = 0;
    let mut expected_fell_back = 0;
    let mut prepared = Vec::new();
    for (code, geometry) in inputs {
        let accepted = accept(&geometry).unwrap();
        expected_repaired += u64::from(accepted.repaired);
        expected_display_repaired += u64::from(accepted.display_repaired);
        expected_fell_back += u64::from(accepted.display_fell_back);
        prepared.push(prepare_boundary(&boundary(code, geometry, "src_a")).unwrap());
    }
    let stats = writer.put_boundaries(&prepared).unwrap();
    assert_eq!(stats.written, 3);
    assert_eq!(stats.repaired, expected_repaired);
    assert_eq!(stats.display_repaired, expected_display_repaired);
    assert_eq!(stats.display_fell_back, expected_fell_back);
    assert!(stats.repaired >= 1);
    assert!(stats.display_fell_back >= 1);
}

#[test]
fn area_without_given_centroid_gets_an_interior_point() {
    let dir = TempDir::new().unwrap();
    let mut writer = writer(&dir);
    writer.upsert_areas(&[area("A", None)]).unwrap();
    let prepared = prepare_boundary(&boundary("A", rect(0.0, 0.0, 2.0, 2.0), "src_a")).unwrap();
    writer.put_boundaries(&[prepared]).unwrap();
    let conn = writer.connection();
    assert_eq!(scalar_i64(conn, "SELECT centroid_given AS v FROM area"), 0);
    let lon = scalar_f64(conn, "SELECT centroid_lon AS v FROM area");
    let lat = scalar_f64(conn, "SELECT centroid_lat AS v FROM area");
    let geom = decode(&blob(conn, "SELECT geom AS v FROM boundary")).unwrap();
    assert!(covers_point(&geom, lon, lat));
}

#[test]
fn given_centroid_survives_a_boundary_write() {
    let dir = TempDir::new().unwrap();
    let mut writer = writer(&dir);
    writer
        .upsert_areas(&[area("A", Some((0.25, 0.25)))])
        .unwrap();
    let prepared = prepare_boundary(&boundary("A", rect(0.0, 0.0, 2.0, 2.0), "src_a")).unwrap();
    writer.put_boundaries(&[prepared]).unwrap();
    let conn = writer.connection();
    assert_eq!(scalar_f64(conn, "SELECT centroid_lon AS v FROM area"), 0.25);
    assert_eq!(scalar_i64(conn, "SELECT centroid_given AS v FROM area"), 1);
}

#[test]
fn centroid_rtree_holds_only_areas_without_boundary() {
    let dir = TempDir::new().unwrap();
    let mut writer = writer(&dir);
    writer.upsert_areas(&[area("A", Some((1.0, 2.0)))]).unwrap();
    assert_eq!(
        scalar_i64(
            writer.connection(),
            "SELECT count(*) AS v FROM centroid_rtree"
        ),
        1
    );
    writer.upsert_areas(&[area("A", Some((3.0, 4.0)))]).unwrap();
    assert_eq!(
        scalar_f64(writer.connection(), "SELECT min_x AS v FROM centroid_rtree"),
        3.0
    );
    let prepared = prepare_boundary(&boundary("A", rect(0.0, 0.0, 5.0, 5.0), "src_a")).unwrap();
    writer.put_boundaries(&[prepared]).unwrap();
    assert_eq!(
        scalar_i64(
            writer.connection(),
            "SELECT count(*) AS v FROM centroid_rtree"
        ),
        0
    );
    writer.upsert_areas(&[area("A", Some((6.0, 7.0)))]).unwrap();
    assert_eq!(
        scalar_i64(
            writer.connection(),
            "SELECT count(*) AS v FROM centroid_rtree"
        ),
        0
    );
}

#[test]
fn failed_batch_writes_nothing() {
    let dir = TempDir::new().unwrap();
    let mut writer = writer(&dir);
    writer.upsert_areas(&[area("A", None)]).unwrap();
    let good = prepare_boundary(&boundary("A", rect(0.0, 0.0, 1.0, 1.0), "src_a")).unwrap();
    let bad = prepare_boundary(&boundary("missing", rect(0.0, 0.0, 1.0, 1.0), "src_a")).unwrap();
    assert!(writer.put_boundaries(&[good, bad]).is_err());
    assert_eq!(
        scalar_i64(writer.connection(), "SELECT count(*) AS v FROM boundary"),
        0
    );
}

#[test]
fn page_of_areas_and_boundaries_is_atomic() {
    let dir = TempDir::new().unwrap();
    let mut writer = writer(&dir);
    let result = writer.transaction(|writer| {
        writer.upsert_areas(&[area("A", None)])?;
        writer.put_names(&[NameInput {
            area_key: "census:county:A".into(),
            name: "Alpha".into(),
            kind: NameKind::Official,
            locale: None,
        }])?;
        writer.put_codes(&[CodeInput {
            area_key: "census:county:A".into(),
            code_type: "fips".into(),
            code_value: "1".into(),
        }])?;
        let prepared = prepare_boundary(&boundary("A", rect(0.0, 0.0, 1.0, 1.0), "missing"))?;
        writer.put_boundaries(&[prepared])?;
        Ok(())
    });
    assert!(result.is_err());
    let conn = writer.connection();
    assert_eq!(scalar_i64(conn, "SELECT count(*) AS v FROM area"), 0);
    assert_eq!(scalar_i64(conn, "SELECT count(*) AS v FROM area_name"), 0);
    assert_eq!(scalar_i64(conn, "SELECT count(*) AS v FROM area_code"), 0);
    assert_eq!(scalar_i64(conn, "SELECT count(*) AS v FROM boundary"), 0);
}

#[test]
fn prepare_boundary_is_callable_from_other_threads() {
    let inputs: Vec<BoundaryInput> = (0..4)
        .map(|i| {
            boundary(
                &format!("A{i}"),
                rect(i as f64, 0.0, i as f64 + 1.0, 1.0),
                "src_a",
            )
        })
        .collect();
    let mut results = vec![None; inputs.len()];
    std::thread::scope(|scope| {
        for (slot, input) in results.iter_mut().zip(inputs.iter()) {
            scope.spawn(move || {
                *slot = Some(prepare_boundary(input).unwrap().bytes());
            });
        }
    });
    assert!(results.iter().all(|bytes| bytes.unwrap_or(0) > 0));
}

#[test]
fn only_the_last_boundary_of_an_area_in_a_batch_counts() {
    let dir = TempDir::new().unwrap();
    let mut writer = writer(&dir);
    writer.upsert_areas(&[area("A", None)]).unwrap();
    // The first names a source that does not exist, which no longer matters.
    let mut first = boundary("A", rect(0.0, 0.0, 1.0, 1.0), "missing");
    first.source_properties = serde_json::json!({"ordinal": 1})
        .as_object()
        .unwrap()
        .clone();
    let mut last = boundary("A", rect(2.0, 2.0, 3.0, 3.0), "src_a");
    last.source_properties = serde_json::json!({"ordinal": 3})
        .as_object()
        .unwrap()
        .clone();
    let batch = [first, last].map(|input| prepare_boundary(&input).unwrap());
    writer.put_boundaries(&batch).unwrap();
    let conn = writer.connection();
    let kept = "SELECT count(*) AS v FROM boundary
        WHERE display_tier = 0 AND source_properties ->> 'ordinal' = 3";
    assert_eq!(scalar_i64(conn, kept), 1);
    assert_eq!(scalar_i64(conn, "SELECT count(*) AS v FROM boundary"), 1);
    assert_eq!(scalar_f64(conn, "SELECT centroid_lon AS v FROM area"), 2.5);
    assert_eq!(scalar_f64(conn, "SELECT centroid_lat AS v FROM area"), 2.5);
}
