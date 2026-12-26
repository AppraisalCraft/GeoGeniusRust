mod support;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use geogenius::geom::overlay::near_threshold;
use geogenius::geom::overlay::{Measurement, RelationType};
use geogenius::store::conn::open_release_read;
use geogenius::verify::structural_digest;
use geogenius::writer::{
    AreaInput, AreaTypeDecl, AuthorityDecl, BoundaryInput, CodeInput, MeasuredRelation, NameInput,
    NameKind, ReleaseWriter,
};
use support::fixtures::{meta, rect, source, source_ref};
use tempfile::TempDir;

fn build(path: &std::path::Path, reverse: bool) -> ReleaseWriter {
    let mut writer = ReleaseWriter::create(path, &meta("r1")).unwrap();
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
    writer.put_sources(&[source()]).unwrap();
    let mut areas = vec![
        AreaInput {
            authority_key: "census".into(),
            area_type_key: "county".into(),
            code: "A".into(),
            centroid: Some((0.5, 0.5)),
            attributes: serde_json::Map::new(),
        },
        AreaInput {
            authority_key: "census".into(),
            area_type_key: "county".into(),
            code: "B".into(),
            centroid: None,
            attributes: serde_json::Map::new(),
        },
    ];
    if reverse {
        areas.reverse();
    }
    writer.upsert_areas(&areas).unwrap();
    writer
        .put_names(&[
            NameInput {
                area_key: "census:county:A".into(),
                name: "Alpha".into(),
                kind: NameKind::Official,
                locale: None,
            },
            NameInput {
                area_key: "census:county:B".into(),
                name: "Beta".into(),
                kind: NameKind::Official,
                locale: None,
            },
        ])
        .unwrap();
    writer
        .put_codes(&[CodeInput {
            area_key: "census:county:A".into(),
            code_type: "fips".into(),
            code_value: "01".into(),
        }])
        .unwrap();
    let mut boundaries = vec![
        geogenius::writer::prepare_boundary(&BoundaryInput {
            area_key: "census:county:A".into(),
            geometry: rect(0.0, 0.0, 1.0, 1.0),
            source: source_ref(),
            valid_from: None,
            valid_to: None,
            source_properties: serde_json::Map::new(),
        })
        .unwrap(),
        geogenius::writer::prepare_boundary(&BoundaryInput {
            area_key: "census:county:B".into(),
            geometry: rect(2.0, 2.0, 3.0, 3.0),
            source: source_ref(),
            valid_from: None,
            valid_to: None,
            source_properties: serde_json::Map::new(),
        })
        .unwrap(),
    ];
    if reverse {
        boundaries.reverse();
    }
    writer.put_boundaries(&boundaries).unwrap();
    writer
}

fn digest_of(writer: &mut ReleaseWriter) -> String {
    structural_digest(writer.connection()).unwrap()
}

#[test]
fn finalized_file_is_in_delete_journal_mode_with_no_sidecars() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let writer = build(&path, false);
    writer.finalize().unwrap();
    let mut conn = open_release_read(&path).unwrap();
    #[derive(QueryableByName)]
    struct Journal {
        #[diesel(sql_type = diesel::sql_types::Text)]
        journal_mode: String,
    }
    let mode = diesel::sql_query("PRAGMA journal_mode")
        .load::<Journal>(&mut conn)
        .unwrap()
        .remove(0)
        .journal_mode;
    assert_eq!(mode, "delete");
    for suffix in ["-wal", "-shm", "-journal"] {
        let sidecar = dir.path().join(format!("r1.ggr{suffix}"));
        assert!(!sidecar.exists(), "{}", sidecar.display());
    }
}

#[test]
fn finalized_file_opens_read_only_and_has_statistics() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let writer = build(&path, false);
    writer.finalize().unwrap();
    let mut conn = open_release_read(&path).unwrap();
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        v: i64,
    }
    let count =
        diesel::sql_query("SELECT count(*) AS v FROM sqlite_master WHERE name = 'sqlite_stat1'")
            .load::<Row>(&mut conn)
            .unwrap()
            .remove(0)
            .v;
    assert_eq!(count, 1);
}

#[test]
fn finalized_release_names_its_path_and_identity() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let writer = build(&path, false);
    let finalized = writer.finalize().unwrap();
    assert_eq!(finalized.path(), path.as_path());
    assert_eq!(finalized.meta().release_key, "r1");
    assert_eq!(finalized.meta().collection_key, "demo");
}

#[test]
fn digest_ignores_insertion_order() {
    let dir = TempDir::new().unwrap();
    let left = dir.path().join("a.ggr");
    let right = dir.path().join("b.ggr");
    let mut a = build(&left, false);
    let mut b = build(&right, true);
    assert_eq!(digest_of(&mut a), digest_of(&mut b));
}

#[test]
fn digest_ignores_run_identity_and_derived_measurements() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let mut writer = build(&path, false);
    let before = digest_of(&mut writer);
    writer
        .connection()
        .batch_execute(
            "UPDATE meta SET value = 'changed' WHERE key IN ('release_id', 'run_id', 'built_at');
             UPDATE boundary SET area_m2 = area_m2 + 1e-9;",
        )
        .unwrap();
    assert_eq!(digest_of(&mut writer), before);
}

#[test]
fn digest_changes_with_structure() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let mut writer = build(&path, false);
    let base = digest_of(&mut writer);

    writer
        .put_names(&[NameInput {
            area_key: "census:county:A".into(),
            name: "Other".into(),
            kind: NameKind::Alias,
            locale: None,
        }])
        .unwrap();
    assert_ne!(digest_of(&mut writer), base);

    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let mut writer = build(&path, false);
    writer
        .put_codes(&[CodeInput {
            area_key: "census:county:B".into(),
            code_type: "fips".into(),
            code_value: "02".into(),
        }])
        .unwrap();
    assert_ne!(digest_of(&mut writer), base);

    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let mut writer = build(&path, false);
    writer
        .connection()
        .batch_execute("UPDATE boundary SET geom = X'00' WHERE area_id = (SELECT id FROM area WHERE area_key = 'census:county:A')")
        .unwrap();
    assert_ne!(digest_of(&mut writer), base);

    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let mut writer = build(&path, false);
    let parent = id_of(&mut writer, "census:county:A");
    let child = id_of(&mut writer, "census:county:B");
    writer
        .put_measured_relations(&[MeasuredRelation {
            parent_area_id: parent,
            child_area_id: child,
            measurement: Measurement {
                intersection_area_m2: 1.0,
                parent_coverage: 0.2,
                child_coverage: 0.8,
                relation_type: RelationType::MostlyContains,
            },
        }])
        .unwrap();
    let measured = digest_of(&mut writer);
    assert_ne!(measured, base);
    writer
        .connection()
        .batch_execute("UPDATE relation SET relation_type = 'overlaps'")
        .unwrap();
    assert_ne!(digest_of(&mut writer), measured);

    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let mut writer = build(&path, false);
    writer
        .put_asserted_relations(&[geogenius::writer::AssertedRelation {
            parent_area_key: "census:county:A".into(),
            child_area_key: "census:county:B".into(),
            relation_type: RelationType::Overlaps,
        }])
        .unwrap();
    assert_ne!(digest_of(&mut writer), measured);

    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let mut writer = build(&path, false);
    writer
        .connection()
        .batch_execute("UPDATE boundary SET repaired = 1")
        .unwrap();
    assert_ne!(digest_of(&mut writer), base);

    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let mut writer = build(&path, false);
    writer
        .upsert_areas(&[AreaInput {
            authority_key: "census".into(),
            area_type_key: "county".into(),
            code: "A".into(),
            centroid: Some((0.6, 0.6)),
            attributes: serde_json::Map::new(),
        }])
        .unwrap();
    assert_ne!(digest_of(&mut writer), base);
}

#[test]
fn digest_ignores_the_class_of_a_near_threshold_relation() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let mut writer = build(&path, false);
    let parent = id_of(&mut writer, "census:county:A");
    let child = id_of(&mut writer, "census:county:B");
    assert!(near_threshold(0.9990000004));
    writer
        .put_measured_relations(&[MeasuredRelation {
            parent_area_id: parent,
            child_area_id: child,
            measurement: Measurement {
                intersection_area_m2: 1.0,
                parent_coverage: 0.5,
                child_coverage: 0.9990000004,
                relation_type: RelationType::Contains,
            },
        }])
        .unwrap();
    let contains = digest_of(&mut writer);
    writer
        .connection()
        .batch_execute(
            "UPDATE relation SET child_coverage = 0.9989999996, relation_type = 'mostly_contains'",
        )
        .unwrap();
    assert_eq!(digest_of(&mut writer), contains);

    writer
        .connection()
        .batch_execute("UPDATE relation SET child_coverage = 0.9995, relation_type = 'contains'")
        .unwrap();
    let far_contains = digest_of(&mut writer);
    writer
        .connection()
        .batch_execute(
            "UPDATE relation SET child_coverage = 0.9985, relation_type = 'mostly_contains'",
        )
        .unwrap();
    assert_ne!(digest_of(&mut writer), far_contains);
}

fn id_of(writer: &mut ReleaseWriter, key: &str) -> i64 {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        v: i64,
    }
    diesel::sql_query("SELECT id AS v FROM area WHERE area_key = ?")
        .bind::<diesel::sql_types::Text, _>(key)
        .load::<Row>(writer.connection())
        .unwrap()
        .remove(0)
        .v
}

fn digest_with(change: impl FnOnce(&mut ReleaseWriter)) -> String {
    let dir = TempDir::new().unwrap();
    let mut writer = build(&dir.path().join("r1.ggr"), false);
    change(&mut writer);
    digest_of(&mut writer)
}

fn alias(name: &str, locale: Option<&str>) -> NameInput {
    NameInput {
        area_key: "census:county:A".into(),
        name: name.into(),
        kind: NameKind::Alias,
        locale: locale.map(Into::into),
    }
}

#[test]
fn digest_tells_a_missing_value_from_a_dash() {
    let attribution = |value: &str| {
        digest_with(|writer| {
            writer
                .connection()
                .batch_execute(&format!("UPDATE source SET attribution = {value}"))
                .unwrap()
        })
    };
    assert_ne!(attribution("NULL"), attribution("'-'"));
}

#[test]
fn digest_is_not_fooled_by_separators_inside_a_value() {
    let two = digest_with(|writer| {
        writer
            .put_names(&[alias("A", None), alias("B", None)])
            .unwrap();
    });
    let one = digest_with(|writer| {
        writer
            .put_names(&[alias("A\t-\nname\tcensus:county:A\talias\tB", None)])
            .unwrap();
    });
    assert_ne!(two, one);
}

/// Tests build `serde_json` with `preserve_order` and `arbitrary_precision`, as a host may.
#[test]
fn digest_ignores_attribute_order_and_number_spelling() {
    let with = |json: &str| {
        digest_with(|writer| {
            writer
                .upsert_areas(&[AreaInput {
                    authority_key: "census".into(),
                    area_type_key: "county".into(),
                    code: "B".into(),
                    centroid: None,
                    attributes: serde_json::from_str(json).unwrap(),
                }])
                .unwrap();
        })
    };
    assert_eq!(
        with(r#"{"z": 1.50, "a": {"y": 1e2, "b": [{"d": 7, "c": null}]}}"#),
        with(r#"{"a": {"b": [{"c": null, "d": 7}], "y": 100.0}, "z": 1.5}"#)
    );
    assert_ne!(with(r#"{"a": 1}"#), with(r#"{"a": 2}"#));
}

#[test]
fn finalize_refuses_when_the_journal_mode_does_not_change() {
    let dir = TempDir::new().unwrap();
    let mut writer = build(&dir.path().join("r1.ggr"), false);
    // SQLite reports a refused change in its result row, not as an error.
    writer.connection().batch_execute("BEGIN").unwrap();
    let error = writer.finalize().unwrap_err();
    assert!(error.to_string().contains("journal_mode"), "{error}");
}

#[test]
fn digest_changes_with_one_coordinate_bit() {
    let base = digest_with(|_| {});
    let flipped = digest_with(|writer| {
        #[derive(QueryableByName)]
        struct Row {
            #[diesel(sql_type = diesel::sql_types::Binary)]
            geom: Vec<u8>,
        }
        let mut geom = diesel::sql_query("SELECT geom FROM boundary ORDER BY area_id LIMIT 1")
            .load::<Row>(writer.connection())
            .unwrap()
            .remove(0)
            .geom;
        // The lowest bit of the last little-endian coordinate.
        let at = geom.len() - 8;
        geom[at] ^= 1;
        diesel::sql_query(
            "UPDATE boundary SET geom = ? WHERE area_id = (SELECT min(area_id) FROM boundary)",
        )
        .bind::<diesel::sql_types::Binary, _>(geom)
        .execute(writer.connection())
        .unwrap();
    });
    assert_ne!(flipped, base);
}
