mod support;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use geo_types::{Coord, Geometry, LineString, MultiPolygon, Polygon};
use geogenius::geom::wkb::encode;
use geogenius::ids::{ReleaseId, RunId};
use geogenius::store::conn::open_release_read;
use geogenius::verify::{inspect_release, verify_release};
use geogenius::writer::{
    AreaInput, AreaTypeDecl, AuthorityDecl, BoundaryInput, ReleaseMeta, ReleaseWriter,
};
use support::fixtures::{meta, rect, source, source_ref};
use tempfile::TempDir;

fn started(dir: &TempDir, collection_geom: bool, type_geom: Option<bool>) -> ReleaseWriter {
    let path = dir.path().join("r1.ggr");
    let mut writer = ReleaseWriter::create(&path, &meta("r1")).unwrap();
    writer
        .declare(
            &[AuthorityDecl {
                key: "census".into(),
                name: "Census".into(),
            }],
            &[AreaTypeDecl {
                key: "county".into(),
                rank: 10,
                requires_geometry: type_geom,
            }],
            collection_geom,
        )
        .unwrap();
    writer
}

fn with_area(writer: &mut ReleaseWriter, code: &str, centroid: Option<(f64, f64)>) {
    writer
        .upsert_areas(&[AreaInput {
            authority_key: "census".into(),
            area_type_key: "county".into(),
            code: code.into(),
            centroid,
            attributes: serde_json::Map::new(),
        }])
        .unwrap();
}

fn with_boundary(writer: &mut ReleaseWriter, code: &str, geometry: Geometry<f64>) {
    writer.put_sources(&[source()]).unwrap();
    let prepared = geogenius::writer::prepare_boundary(&BoundaryInput {
        area_key: format!("census:county:{code}"),
        geometry,
        source: source_ref(),
        valid_from: None,
        valid_to: None,
        source_properties: serde_json::Map::new(),
    })
    .unwrap();
    writer.put_boundaries(&[prepared]).unwrap();
}

fn report(writer: &mut ReleaseWriter) -> geogenius::verify::VerificationReport {
    verify_release(writer.connection()).unwrap()
}

fn assert_failure(writer: &mut ReleaseWriter, exact: &str) {
    let report = report(writer);
    assert!(!report.ok, "{:?}", report.failures);
    assert!(
        report.failures.iter().any(|failure| failure == exact),
        "missing {exact:?} in {:?}",
        report.failures
    );
}

#[test]
fn empty_release_contains_no_areas() {
    let dir = TempDir::new().unwrap();
    let mut writer = started(&dir, false, Some(false));
    writer.put_sources(&[source()]).unwrap();
    assert_failure(&mut writer, "release contains no areas");
}

#[test]
fn areas_without_required_boundary_are_reported() {
    let dir = TempDir::new().unwrap();
    let mut writer = started(&dir, true, Some(false));
    writer.put_sources(&[source()]).unwrap();
    with_area(&mut writer, "A", None);
    assert_failure(&mut writer, "1 areas lack a boundary");
}

#[test]
fn invalid_boundary_geometry_is_reported() {
    let dir = TempDir::new().unwrap();
    let mut writer = started(&dir, true, Some(true));
    with_area(&mut writer, "A", None);
    with_boundary(&mut writer, "A", rect(0.0, 0.0, 1.0, 1.0));
    let bowtie = MultiPolygon(vec![Polygon::new(
        LineString(vec![
            Coord { x: 0.0, y: 0.0 },
            Coord { x: 1.0, y: 1.0 },
            Coord { x: 0.0, y: 1.0 },
            Coord { x: 1.0, y: 0.0 },
            Coord { x: 0.0, y: 0.0 },
        ]),
        Vec::new(),
    )]);
    let bytes = encode(&bowtie);
    diesel::sql_query("UPDATE boundary SET geom = ?")
        .bind::<diesel::sql_types::Binary, _>(&bytes)
        .execute(writer.connection())
        .unwrap();
    assert_failure(&mut writer, "1 boundaries have invalid geometry");
}

#[test]
fn relations_outside_the_release_are_reported() {
    let dir = TempDir::new().unwrap();
    let mut writer = started(&dir, false, Some(false));
    writer.put_sources(&[source()]).unwrap();
    with_area(&mut writer, "A", None);
    writer
        .connection()
        .batch_execute(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO relation (parent_area_id, child_area_id, relation_type)
             VALUES (999, 1, 'contains');
             PRAGMA foreign_keys = ON;",
        )
        .unwrap();
    assert_failure(
        &mut writer,
        "1 relations reference an area outside the release",
    );
}

#[test]
fn release_with_no_source_releases_is_reported() {
    let dir = TempDir::new().unwrap();
    let mut writer = started(&dir, false, Some(false));
    with_area(&mut writer, "A", None);
    assert_failure(&mut writer, "release declares no source releases");
    // And for that alone.
    assert_eq!(report(&mut writer).failures.len(), 1);
}

#[test]
fn missing_boundary_index_entry_is_reported() {
    let dir = TempDir::new().unwrap();
    let mut writer = started(&dir, true, Some(true));
    with_area(&mut writer, "A", None);
    with_boundary(&mut writer, "A", rect(0.0, 0.0, 1.0, 1.0));
    writer
        .connection()
        .batch_execute("DELETE FROM boundary_rtree")
        .unwrap();
    assert_failure(
        &mut writer,
        "1 boundary spatial index entries are missing, extraneous or too small",
    );
}

#[test]
fn extraneous_boundary_index_entry_is_reported() {
    let dir = TempDir::new().unwrap();
    let mut writer = started(&dir, true, Some(true));
    with_area(&mut writer, "A", None);
    with_boundary(&mut writer, "A", rect(0.0, 0.0, 1.0, 1.0));
    writer
        .connection()
        .batch_execute(
            "INSERT INTO boundary_rtree (id, min_x, max_x, min_y, max_y) VALUES (999, 0, 1, 0, 1)",
        )
        .unwrap();
    assert_failure(
        &mut writer,
        "1 boundary spatial index entries are missing, extraneous or too small",
    );
}

#[test]
fn shrunk_boundary_index_bound_is_reported() {
    let dir = TempDir::new().unwrap();
    let mut writer = started(&dir, true, Some(true));
    with_area(&mut writer, "A", None);
    with_boundary(&mut writer, "A", rect(0.0, 0.0, 1.0, 1.0));
    writer
        .connection()
        .batch_execute("UPDATE boundary_rtree SET max_x = min_x")
        .unwrap();
    assert_failure(
        &mut writer,
        "1 boundary spatial index entries are missing, extraneous or too small",
    );
}

#[test]
fn missing_centroid_index_entry_is_reported() {
    let dir = TempDir::new().unwrap();
    let mut writer = started(&dir, false, Some(false));
    writer.put_sources(&[source()]).unwrap();
    with_area(&mut writer, "A", Some((1.0, 2.0)));
    writer
        .connection()
        .batch_execute("DELETE FROM centroid_rtree")
        .unwrap();
    assert_failure(
        &mut writer,
        "1 centroid spatial index entries are missing, extraneous or too small",
    );
}

#[test]
fn extraneous_centroid_index_entry_is_reported() {
    let dir = TempDir::new().unwrap();
    let mut writer = started(&dir, false, Some(false));
    writer.put_sources(&[source()]).unwrap();
    with_area(&mut writer, "A", Some((1.0, 2.0)));
    writer
        .connection()
        .batch_execute(
            "INSERT INTO centroid_rtree (id, min_x, max_x, min_y, max_y) VALUES (999, 1, 1, 2, 2)",
        )
        .unwrap();
    assert_failure(
        &mut writer,
        "1 centroid spatial index entries are missing, extraneous or too small",
    );
}

#[test]
fn shrunk_centroid_index_bound_is_reported() {
    let dir = TempDir::new().unwrap();
    let mut writer = started(&dir, false, Some(false));
    writer.put_sources(&[source()]).unwrap();
    with_area(&mut writer, "A", Some((1.0, 2.0)));
    writer
        .connection()
        .batch_execute("UPDATE centroid_rtree SET max_x = min_x - 1, min_x = min_x - 1")
        .unwrap();
    assert_failure(
        &mut writer,
        "1 centroid spatial index entries are missing, extraneous or too small",
    );
}

#[test]
fn geometry_is_required_by_collection_or_by_type() {
    let cases = [
        (true, Some(true), true),
        (true, Some(false), true),
        (true, None, true),
        (false, Some(true), true),
        (false, Some(false), false),
        (false, None, false),
    ];
    for (i, (collection, ty, required)) in cases.into_iter().enumerate() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(format!("r{i}.ggr"));
        let mut writer = ReleaseWriter::create(&path, &meta(&format!("r{i}"))).unwrap();
        writer
            .declare(
                &[AuthorityDecl {
                    key: "census".into(),
                    name: "Census".into(),
                }],
                &[AreaTypeDecl {
                    key: "county".into(),
                    rank: 10,
                    requires_geometry: ty,
                }],
                collection,
            )
            .unwrap();
        writer.put_sources(&[source()]).unwrap();
        with_area(&mut writer, "A", None);
        let report = report(&mut writer);
        let lacks = report
            .failures
            .iter()
            .any(|failure| failure == "1 areas lack a boundary");
        assert_eq!(
            lacks, required,
            "collection {collection} type {ty:?}: {report:?}"
        );
        if !required {
            assert!(report.ok, "{:?}", report.failures);
        }
    }
}

#[test]
fn counts_are_reported() {
    let dir = TempDir::new().unwrap();
    let mut writer = started(&dir, true, Some(true));
    with_area(&mut writer, "A", None);
    with_area(&mut writer, "B", None);
    with_boundary(&mut writer, "A", rect(0.0, 0.0, 1.0, 1.0));
    let prepared = geogenius::writer::prepare_boundary(&BoundaryInput {
        area_key: "census:county:B".into(),
        geometry: rect(2.0, 2.0, 3.0, 3.0),
        source: source_ref(),
        valid_from: None,
        valid_to: None,
        source_properties: serde_json::Map::new(),
    })
    .unwrap();
    writer.put_boundaries(&[prepared]).unwrap();
    let report = report(&mut writer);
    assert!(report.ok, "{:?}", report.failures);
    assert_eq!(report.area_count, 2);
    assert_eq!(report.boundary_count, 2);
}

#[test]
fn inspect_release_reads_identity_report_and_digest() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let meta = ReleaseMeta {
        release_id: ReleaseId::new(),
        run_id: RunId::new(),
        collection_key: "demo".into(),
        release_key: "r1".into(),
        manifest_sha256: "abc".into(),
    };
    let mut writer = ReleaseWriter::create(&path, &meta).unwrap();
    writer
        .declare(
            &[AuthorityDecl {
                key: "census".into(),
                name: "Census".into(),
            }],
            &[AreaTypeDecl {
                key: "county".into(),
                rank: 10,
                requires_geometry: Some(false),
            }],
            false,
        )
        .unwrap();
    writer.put_sources(&[source()]).unwrap();
    with_area(&mut writer, "A", None);
    let expected = geogenius::verify::structural_digest(writer.connection()).unwrap();
    writer.finalize().unwrap();
    let summary = inspect_release(&path).unwrap();
    assert_eq!(summary.meta.collection_key, "demo");
    assert_eq!(summary.meta.release_key, "r1");
    assert_eq!(summary.meta.release_id, meta.release_id);
    assert_eq!(summary.meta.run_id, meta.run_id);
    assert_eq!(summary.meta.manifest_sha256, "abc");
    assert!(summary.report.ok, "{:?}", summary.report.failures);
    assert_eq!(summary.report.area_count, 1);
    assert_eq!(summary.structural_digest, expected);
    assert!(summary.has_statistics);
    let _ = open_release_read(&path).unwrap();
}

#[test]
fn inspect_release_reports_missing_statistics() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let mut writer = ReleaseWriter::create(&path, &meta("r1")).unwrap();
    writer
        .declare(
            &[AuthorityDecl {
                key: "census".into(),
                name: "Census".into(),
            }],
            &[AreaTypeDecl {
                key: "county".into(),
                rank: 10,
                requires_geometry: Some(false),
            }],
            false,
        )
        .unwrap();
    writer.put_sources(&[source()]).unwrap();
    with_area(&mut writer, "A", None);
    drop(writer);
    let summary = inspect_release(&path).unwrap();
    assert!(!summary.has_statistics);
}

#[test]
fn inspect_release_refuses_a_foreign_file() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("foreign.db");
    std::fs::write(&path, b"not a geogenius file").unwrap();
    assert!(inspect_release(&path).is_err());
}

#[test]
fn only_types_that_require_a_boundary_must_have_one() {
    let dir = TempDir::new().unwrap();
    let mut writer = started(&dir, false, Some(true));
    writer
        .declare(
            &[],
            &[AreaTypeDecl {
                key: "record".into(),
                rank: 99,
                requires_geometry: Some(false),
            }],
            false,
        )
        .unwrap();
    writer.put_sources(&[source()]).unwrap();
    with_area(&mut writer, "A", None);
    writer
        .upsert_areas(&[AreaInput {
            authority_key: "census".into(),
            area_type_key: "record".into(),
            code: "R1".into(),
            centroid: None,
            attributes: serde_json::Map::new(),
        }])
        .unwrap();
    assert_eq!(report(&mut writer).failures, ["1 areas lack a boundary"]);
    with_boundary(&mut writer, "A", rect(0.0, 0.0, 1.0, 1.0));
    let report = report(&mut writer);
    assert!(report.ok, "{:?}", report.failures);
}

/// Every shape is checked, whatever the number of threads, and the caller's pool may have one.
#[test]
fn many_boundaries_are_checked_on_any_number_of_threads() {
    let dir = TempDir::new().unwrap();
    let mut writer = started(&dir, true, Some(true));
    for code in 0..200 {
        let code = format!("{code:03}");
        with_area(&mut writer, &code, None);
        with_boundary(&mut writer, &code, rect(0.0, 0.0, 1.0, 1.0));
    }
    writer
        .connection()
        .batch_execute(
            "UPDATE boundary SET geom = x'00' WHERE area_id % 50 = 1;
             DELETE FROM boundary_rtree WHERE id % 40 = 2;",
        )
        .unwrap();
    for threads in [1, 4] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        let report = pool.install(|| report(&mut writer));
        // A shape that cannot be read has no place in the index either.
        let expected = [
            "4 boundaries have invalid geometry",
            "9 boundary spatial index entries are missing, extraneous or too small",
        ];
        assert_eq!(report.failures, expected, "{threads} threads");
    }
}

/// A join leaves such a boundary out, so neither its shape nor the digest would show it.
#[test]
fn boundaries_outside_the_release_are_reported() {
    for damage in [
        "UPDATE boundary SET source_release_id = 999, display_tier = 1, geom = x'00'",
        "UPDATE boundary SET area_id = 999",
        "UPDATE source_release SET source_id = 999",
    ] {
        let dir = TempDir::new().unwrap();
        let mut writer = started(&dir, false, Some(false));
        with_area(&mut writer, "A", None);
        with_boundary(&mut writer, "A", rect(0.0, 0.0, 1.0, 1.0));
        assert!(report(&mut writer).ok);
        writer
            .connection()
            .batch_execute(&format!(
                "PRAGMA foreign_keys = OFF; {damage}; DELETE FROM boundary_rtree;"
            ))
            .unwrap();
        assert_failure(
            &mut writer,
            "1 boundaries reference an area or source release outside the release",
        );
    }
}
