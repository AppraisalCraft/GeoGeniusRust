use diesel::prelude::*;
use geogenius::geom::overlay::{Measurement, RelationType};
use geogenius::ids::{ReleaseId, RunId};
use geogenius::writer::{
    AreaInput, AreaTypeDecl, ArtifactInput, ArtifactObservation, ArtifactOrigin, AssertedRelation,
    AuthorityDecl, MeasuredRelation, ReleaseMeta, ReleaseWriter, SourceInput,
};
use tempfile::TempDir;

fn ready() -> (TempDir, ReleaseWriter) {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("r1.ggr");
    let mut writer = ReleaseWriter::create(
        &path,
        &ReleaseMeta {
            release_id: ReleaseId::new(),
            run_id: RunId::new(),
            collection_key: "demo".into(),
            release_key: "r1".into(),
            manifest_sha256: "abc".into(),
        },
    )
    .unwrap();
    writer
        .declare(
            &[AuthorityDecl {
                key: "census".into(),
                name: "Census".into(),
            }],
            &[
                AreaTypeDecl {
                    key: "state".into(),
                    rank: 10,
                    requires_geometry: Some(false),
                },
                AreaTypeDecl {
                    key: "county".into(),
                    rank: 20,
                    requires_geometry: Some(false),
                },
            ],
            false,
        )
        .unwrap();
    writer
        .upsert_areas(&[
            AreaInput {
                authority_key: "census".into(),
                area_type_key: "state".into(),
                code: "TX".into(),
                centroid: None,
                attributes: serde_json::Map::new(),
            },
            AreaInput {
                authority_key: "census".into(),
                area_type_key: "county".into(),
                code: "201".into(),
                centroid: None,
                attributes: serde_json::Map::new(),
            },
        ])
        .unwrap();
    writer
        .put_sources(&[SourceInput {
            source_key: "src".into(),
            provider: "csv".into(),
            license: "public".into(),
            attribution: None,
            release_key: "1".into(),
            source_date: None,
            artifacts: vec![
                ArtifactInput {
                    logical_name: "required".into(),
                    format: "csv".into(),
                    url: None,
                    operator_supplied: true,
                    sha256: "abcd".into(),
                    bytes: 4,
                    required: true,
                    members: vec![],
                    cache_key: None,
                },
                ArtifactInput {
                    logical_name: "optional".into(),
                    format: "csv".into(),
                    url: None,
                    operator_supplied: false,
                    sha256: "ffff".into(),
                    bytes: 2,
                    required: false,
                    members: vec![],
                    cache_key: None,
                },
            ],
        }])
        .unwrap();
    (dir, writer)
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

fn area_id(conn: &mut SqliteConnection, key: &str) -> i64 {
    scalar_i64(
        conn,
        &format!("SELECT id AS v FROM area WHERE area_key = '{key}'"),
    )
}

#[test]
fn asserted_relation_has_no_measurements() {
    let (_dir, mut writer) = ready();
    let written = writer
        .put_asserted_relations(&[AssertedRelation {
            parent_area_key: "census:state:TX".into(),
            child_area_key: "census:county:201".into(),
            relation_type: RelationType::Contains,
        }])
        .unwrap();
    assert_eq!(written, 1);
    assert_eq!(
        scalar_i64(
            writer.connection(),
            "SELECT count(*) AS v FROM relation WHERE intersection_area_m2 IS NULL AND parent_coverage IS NULL AND child_coverage IS NULL"
        ),
        1
    );
}

#[test]
fn assertion_overwrites_measurement_for_the_same_pair() {
    let (_dir, mut writer) = ready();
    let parent = area_id(writer.connection(), "census:state:TX");
    let child = area_id(writer.connection(), "census:county:201");
    writer
        .put_measured_relations(&[MeasuredRelation {
            parent_area_id: parent,
            child_area_id: child,
            measurement: Measurement {
                intersection_area_m2: 10.0,
                parent_coverage: 0.2,
                child_coverage: 0.8,
                relation_type: RelationType::MostlyContains,
            },
        }])
        .unwrap();
    writer
        .put_asserted_relations(&[AssertedRelation {
            parent_area_key: "census:state:TX".into(),
            child_area_key: "census:county:201".into(),
            relation_type: RelationType::Contains,
        }])
        .unwrap();
    let conn = writer.connection();
    assert_eq!(scalar_i64(conn, "SELECT count(*) AS v FROM relation"), 1);
    assert_eq!(
        scalar_i64(
            conn,
            "SELECT count(*) AS v FROM relation WHERE relation_type = 'contains' AND intersection_area_m2 IS NULL"
        ),
        1
    );
}

#[test]
fn a_measurement_never_replaces_an_assertion() {
    let (_dir, mut writer) = ready();
    let parent = area_id(writer.connection(), "census:state:TX");
    let child = area_id(writer.connection(), "census:county:201");
    writer
        .put_asserted_relations(&[AssertedRelation {
            parent_area_key: "census:state:TX".into(),
            child_area_key: "census:county:201".into(),
            relation_type: RelationType::Contains,
        }])
        .unwrap();
    let written = writer
        .put_measured_relations(&[MeasuredRelation {
            parent_area_id: parent,
            child_area_id: child,
            measurement: Measurement {
                intersection_area_m2: 10.0,
                parent_coverage: 0.2,
                child_coverage: 0.4,
                relation_type: RelationType::Overlaps,
            },
        }])
        .unwrap();
    assert_eq!(written, 0);
    assert_eq!(
        scalar_i64(
            writer.connection(),
            "SELECT count(*) AS v FROM relation
             WHERE relation_type = 'contains' AND intersection_area_m2 IS NULL"
        ),
        1
    );
}

#[test]
fn artifact_origins_round_trip_as_text() {
    use geogenius::writer::ArtifactOrigin;
    for (origin, text) in [
        (ArtifactOrigin::Downloaded, "downloaded"),
        (ArtifactOrigin::Cached, "cached"),
        (ArtifactOrigin::OperatorSupplied, "operator_supplied"),
    ] {
        assert_eq!(origin.as_str(), text);
        assert_eq!(text.parse::<ArtifactOrigin>().unwrap(), origin);
    }
    assert!("elsewhere".parse::<ArtifactOrigin>().is_err());
}

#[test]
fn repeated_assertions_converge_to_one_row() {
    let (_dir, mut writer) = ready();
    let edge = AssertedRelation {
        parent_area_key: "census:state:TX".into(),
        child_area_key: "census:county:201".into(),
        relation_type: RelationType::Contains,
    };
    let written = writer
        .put_asserted_relations(&[edge.clone(), edge.clone(), edge])
        .unwrap();
    assert_eq!(written, 1);
    assert_eq!(
        scalar_i64(writer.connection(), "SELECT count(*) AS v FROM relation"),
        1
    );
}

/// As in the Elixir version, whatever the page size.
#[test]
fn a_pair_asserted_twice_in_one_batch_keeps_the_last_type() {
    let (_dir, mut writer) = ready();
    let edge = |relation_type| AssertedRelation {
        parent_area_key: "census:state:TX".into(),
        child_area_key: "census:county:201".into(),
        relation_type,
    };
    let written = writer
        .put_asserted_relations(&[edge(RelationType::Overlaps), edge(RelationType::Contains)])
        .unwrap();
    assert_eq!(written, 1);
    assert_eq!(
        scalar_i64(
            writer.connection(),
            "SELECT count(*) AS v FROM relation WHERE relation_type = 'contains'"
        ),
        1
    );
}

#[test]
fn delete_measured_leaves_asserted() {
    let (_dir, mut writer) = ready();
    let parent = area_id(writer.connection(), "census:state:TX");
    let child = area_id(writer.connection(), "census:county:201");
    writer
        .put_measured_relations(&[MeasuredRelation {
            parent_area_id: parent,
            child_area_id: child,
            measurement: Measurement {
                intersection_area_m2: 10.0,
                parent_coverage: 0.2,
                child_coverage: 0.8,
                relation_type: RelationType::MostlyContains,
            },
        }])
        .unwrap();
    writer
        .upsert_areas(&[AreaInput {
            authority_key: "census".into(),
            area_type_key: "county".into(),
            code: "202".into(),
            centroid: None,
            attributes: serde_json::Map::new(),
        }])
        .unwrap();
    writer
        .put_asserted_relations(&[AssertedRelation {
            parent_area_key: "census:state:TX".into(),
            child_area_key: "census:county:202".into(),
            relation_type: RelationType::Overlaps,
        }])
        .unwrap();
    let deleted = writer.delete_measured_relations().unwrap();
    assert_eq!(deleted, 1);
    assert_eq!(
        scalar_i64(writer.connection(), "SELECT count(*) AS v FROM relation"),
        1
    );
    assert_eq!(
        scalar_i64(
            writer.connection(),
            "SELECT count(*) AS v FROM relation WHERE intersection_area_m2 IS NULL"
        ),
        1
    );
}

#[test]
fn relation_to_unknown_area_names_the_key() {
    let (_dir, mut writer) = ready();
    for (parent, child, unknown) in [
        (
            "census:state:TX",
            "census:county:missing",
            "census:county:missing",
        ),
        (
            "census:state:missing",
            "census:county:201",
            "census:state:missing",
        ),
    ] {
        let err = writer
            .put_asserted_relations(&[AssertedRelation {
                parent_area_key: parent.into(),
                child_area_key: child.into(),
                relation_type: RelationType::Contains,
            }])
            .unwrap_err()
            .to_string();
        assert!(err.contains(unknown), "{err}");
    }
}

#[test]
fn self_relation_is_refused() {
    let (_dir, mut writer) = ready();
    assert!(
        writer
            .put_asserted_relations(&[AssertedRelation {
                parent_area_key: "census:state:TX".into(),
                child_area_key: "census:state:TX".into(),
                relation_type: RelationType::Contains,
            }])
            .is_err()
    );
}

#[test]
fn retire_area_sets_fields_and_refuses_self_successor() {
    let (_dir, mut writer) = ready();
    writer
        .retire_area(
            "census:county:201",
            "2026-01-02T00:00:00.000000Z",
            Some("census:state:TX"),
        )
        .unwrap();
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Text)]
        v: String,
    }
    let retired =
        diesel::sql_query("SELECT retired_at AS v FROM area WHERE area_key = 'census:county:201'")
            .load::<Row>(writer.connection())
            .unwrap()
            .remove(0)
            .v;
    assert_eq!(retired, "2026-01-02T00:00:00.000000Z");
    let successor = diesel::sql_query(
        "SELECT successor_area_key AS v FROM area WHERE area_key = 'census:county:201'",
    )
    .load::<Row>(writer.connection())
    .unwrap()
    .remove(0)
    .v;
    assert_eq!(successor, "census:state:TX");
    assert!(
        writer
            .retire_area(
                "census:state:TX",
                "2026-01-02T00:00:00.000000Z",
                Some("census:state:TX"),
            )
            .is_err()
    );
}

#[test]
fn observations_are_recorded_per_artifact() {
    let (_dir, mut writer) = ready();
    assert!(
        writer
            .record_observations(&[ArtifactObservation {
                logical_name: "missing".into(),
                sha256: "abcd".into(),
                bytes: 4,
                origin: ArtifactOrigin::Downloaded,
            }])
            .is_err()
    );
    assert!(
        writer
            .record_observations(&[ArtifactObservation {
                logical_name: "required".into(),
                sha256: "nope".into(),
                bytes: 4,
                origin: ArtifactOrigin::Downloaded,
            }])
            .is_err()
    );
    assert!(
        writer
            .record_observations(&[ArtifactObservation {
                logical_name: "required".into(),
                sha256: "abcd".into(),
                bytes: 9,
                origin: ArtifactOrigin::Downloaded,
            }])
            .is_err()
    );
    writer
        .record_observations(&[ArtifactObservation {
            logical_name: "required".into(),
            sha256: "abcd".into(),
            bytes: 4,
            origin: ArtifactOrigin::Cached,
        }])
        .unwrap();
    writer
        .record_observations(&[ArtifactObservation {
            logical_name: "required".into(),
            sha256: "abcd".into(),
            bytes: 4,
            origin: ArtifactOrigin::Cached,
        }])
        .unwrap();
    assert!(
        writer
            .record_observations(&[ArtifactObservation {
                logical_name: "required".into(),
                sha256: "abcd".into(),
                bytes: 4,
                origin: ArtifactOrigin::Downloaded,
            }])
            .is_err()
    );
    assert_eq!(
        scalar_i64(
            writer.connection(),
            "SELECT count(*) AS v FROM artifact WHERE logical_name = 'optional' AND observed_sha256 IS NULL"
        ),
        1
    );
    assert!(
        writer
            .record_observations(&[
                ArtifactObservation {
                    logical_name: "optional".into(),
                    sha256: "ffff".into(),
                    bytes: 2,
                    origin: ArtifactOrigin::OperatorSupplied,
                },
                ArtifactObservation {
                    logical_name: "required".into(),
                    sha256: "wrong".into(),
                    bytes: 4,
                    origin: ArtifactOrigin::Downloaded,
                },
            ])
            .is_err()
    );
    assert_eq!(
        scalar_i64(
            writer.connection(),
            "SELECT count(*) AS v FROM artifact WHERE logical_name = 'optional' AND observed_sha256 IS NULL"
        ),
        1
    );
}
