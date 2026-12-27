use diesel::prelude::*;
use geogenius::geom::overlay::RelationType;
use geogenius::ids::{ReleaseId, RunId};
use geogenius::trigram::trigrams;
use geogenius::writer::{
    AreaInput, AreaTypeDecl, ArtifactInput, AssertedRelation, AuthorityDecl, CodeInput, NameInput,
    NameKind, ReleaseMeta, ReleaseWriter, SourceInput,
};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn meta() -> ReleaseMeta {
    ReleaseMeta {
        release_id: ReleaseId::new(),
        run_id: RunId::new(),
        collection_key: "demo".into(),
        release_key: "r1".into(),
        manifest_sha256: "abc123".into(),
    }
}

fn open_writer(dir: &TempDir) -> (ReleaseWriter, PathBuf) {
    let path = dir.path().join("demo").join("r1.ggr");
    let writer = ReleaseWriter::create(&path, &meta()).unwrap();
    (writer, path)
}

fn declare(writer: &mut ReleaseWriter) {
    writer
        .declare(
            &[AuthorityDecl {
                key: "acme".into(),
                name: "Acme".into(),
            }],
            &[AreaTypeDecl {
                key: "county".into(),
                rank: 10,
                requires_geometry: None,
            }],
            false,
        )
        .unwrap();
}

fn area(code: &str, centroid: Option<(f64, f64)>, attributes: serde_json::Value) -> AreaInput {
    AreaInput {
        authority_key: "acme".into(),
        area_type_key: "county".into(),
        code: code.into(),
        centroid,
        attributes: attributes.as_object().unwrap().clone(),
    }
}

fn scalar_text(conn: &mut SqliteConnection, sql: &str) -> String {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Text)]
        v: String,
    }
    diesel::sql_query(sql)
        .load::<Row>(conn)
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
        .v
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

fn reopen(path: &Path) -> SqliteConnection {
    geogenius::store::conn::open_release_read(path).unwrap()
}

#[test]
fn meta_records_identity_and_manifest_digest() {
    let dir = TempDir::new().unwrap();
    let expected = meta();
    let path = dir.path().join("r1.ggr");
    let mut writer = ReleaseWriter::create(&path, &expected).unwrap();
    let conn = writer.connection();
    assert_eq!(
        scalar_text(
            conn,
            "SELECT value AS v FROM meta WHERE key = 'collection_key'"
        ),
        "demo"
    );
    assert_eq!(
        scalar_text(
            conn,
            "SELECT value AS v FROM meta WHERE key = 'release_key'"
        ),
        "r1"
    );
    assert_eq!(
        scalar_text(
            conn,
            "SELECT value AS v FROM meta WHERE key = 'manifest_sha256'"
        ),
        "abc123"
    );
    assert_eq!(
        scalar_text(conn, "SELECT value AS v FROM meta WHERE key = 'release_id'"),
        expected.release_id.to_string()
    );
    assert_eq!(
        scalar_text(conn, "SELECT value AS v FROM meta WHERE key = 'run_id'"),
        expected.run_id.to_string()
    );
    assert_eq!(
        scalar_text(
            conn,
            "SELECT value AS v FROM meta WHERE key = 'format_version'"
        ),
        "1"
    );
    let built = scalar_text(conn, "SELECT value AS v FROM meta WHERE key = 'built_at'");
    assert!(built.contains('T') && built.ends_with('Z'), "{built}");
    assert!(
        !scalar_text(
            conn,
            "SELECT value AS v FROM meta WHERE key = 'library_version'"
        )
        .is_empty()
    );
}

#[test]
fn area_key_is_composed_and_unique() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    writer
        .upsert_areas(&[area("06075", None, serde_json::json!({}))])
        .unwrap();
    let conn = writer.connection();
    assert_eq!(
        scalar_text(conn, "SELECT area_key AS v FROM area"),
        "acme:county:06075"
    );
    writer
        .upsert_areas(&[area("06075", None, serde_json::json!({}))])
        .unwrap();
    assert_eq!(
        scalar_i64(writer.connection(), "SELECT count(*) AS v FROM area"),
        1
    );
}

#[test]
fn repeated_area_in_one_batch_converges() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    writer
        .upsert_areas(&[
            area("A", None, serde_json::json!({})),
            area("A", None, serde_json::json!({})),
            area("A", None, serde_json::json!({})),
        ])
        .unwrap();
    assert_eq!(
        scalar_i64(writer.connection(), "SELECT count(*) AS v FROM area"),
        1
    );
}

#[test]
fn batch_reduction_is_field_by_field() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    writer
        .upsert_areas(&[
            area("A", None, serde_json::json!({})),
            area("A", Some((1.0, 2.0)), serde_json::json!({"a": 1})),
            area("A", None, serde_json::json!({"b": 2})),
        ])
        .unwrap();
    let conn = writer.connection();
    assert_eq!(scalar_f64(conn, "SELECT centroid_lon AS v FROM area"), 1.0);
    assert_eq!(scalar_f64(conn, "SELECT centroid_lat AS v FROM area"), 2.0);
    assert_eq!(scalar_i64(conn, "SELECT centroid_given AS v FROM area"), 1);
    assert_eq!(
        scalar_text(conn, "SELECT attributes AS v FROM area"),
        "{\"b\":2}"
    );
}

#[test]
fn latest_given_centroid_wins() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    writer
        .upsert_areas(&[
            area("A", Some((1.0, 2.0)), serde_json::json!({})),
            area("A", Some((3.0, 4.0)), serde_json::json!({})),
        ])
        .unwrap();
    assert_eq!(
        scalar_f64(writer.connection(), "SELECT centroid_lon AS v FROM area"),
        3.0
    );
    writer
        .upsert_areas(&[area("A", Some((5.0, 6.0)), serde_json::json!({}))])
        .unwrap();
    assert_eq!(
        scalar_f64(writer.connection(), "SELECT centroid_lon AS v FROM area"),
        5.0
    );
    assert_eq!(
        scalar_f64(writer.connection(), "SELECT centroid_lat AS v FROM area"),
        6.0
    );
}

#[test]
fn centroid_is_not_removed_by_a_later_row_without_one() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    writer
        .upsert_areas(&[area("A", Some((1.0, 2.0)), serde_json::json!({}))])
        .unwrap();
    writer
        .upsert_areas(&[area("A", None, serde_json::json!({}))])
        .unwrap();
    let conn = writer.connection();
    assert_eq!(scalar_f64(conn, "SELECT centroid_lon AS v FROM area"), 1.0);
    assert_eq!(scalar_i64(conn, "SELECT centroid_given AS v FROM area"), 1);
}

#[test]
fn an_area_without_attributes_keeps_those_it_has() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    let full = area("A", None, serde_json::json!({"a": 1}));
    let implied = area("A", None, serde_json::json!({}));
    let kept = |writer: &mut ReleaseWriter| {
        scalar_text(writer.connection(), "SELECT attributes AS v FROM area")
    };
    writer
        .upsert_areas(&[full.clone(), implied.clone()])
        .unwrap();
    assert_eq!(kept(&mut writer), "{\"a\":1}");
    writer.upsert_areas(&[implied]).unwrap();
    assert_eq!(kept(&mut writer), "{\"a\":1}");
}

#[test]
fn attributes_last_write_wins() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    writer
        .upsert_areas(&[area("A", None, serde_json::json!({"a": 1}))])
        .unwrap();
    writer
        .upsert_areas(&[area("A", None, serde_json::json!({"b": 2}))])
        .unwrap();
    assert_eq!(
        scalar_text(writer.connection(), "SELECT attributes AS v FROM area"),
        "{\"b\":2}"
    );
}

#[test]
fn undeclared_authority_names_the_key() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    let mut bad = area("A", None, serde_json::json!({}));
    bad.authority_key = "nobody".into();
    let err = writer.upsert_areas(&[bad]).unwrap_err().to_string();
    assert!(err.contains("authority key nobody"), "{err}");
}

#[test]
fn undeclared_area_type_names_the_key() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    let mut bad = area("A", None, serde_json::json!({}));
    bad.area_type_key = "nosuchtype".into();
    let err = writer.upsert_areas(&[bad]).unwrap_err().to_string();
    assert!(err.contains("area type key nosuchtype"), "{err}");
}

#[test]
fn blank_code_and_blank_name_are_refused() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    assert!(
        writer
            .upsert_areas(&[area("  ", None, serde_json::json!({}))])
            .is_err()
    );
    writer
        .upsert_areas(&[area("A", None, serde_json::json!({}))])
        .unwrap();
    let err = writer
        .put_names(&[NameInput {
            area_key: "acme:county:A".into(),
            name: "  ".into(),
            kind: NameKind::Official,
            locale: None,
        }])
        .unwrap_err();
    let _ = err;
}

#[test]
fn failed_batch_writes_nothing() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    let mut bad = area("B", None, serde_json::json!({}));
    bad.authority_key = "nobody".into();
    assert!(
        writer
            .upsert_areas(&[area("A", None, serde_json::json!({})), bad])
            .is_err()
    );
    assert_eq!(
        scalar_i64(writer.connection(), "SELECT count(*) AS v FROM area"),
        0
    );
}

#[test]
fn transaction_commits_several_writes_together() {
    let dir = TempDir::new().unwrap();
    let (mut writer, path) = open_writer(&dir);
    declare(&mut writer);
    writer
        .transaction(|writer| {
            writer.upsert_areas(&[area("A", None, serde_json::json!({}))])?;
            writer.put_names(&[NameInput {
                area_key: "acme:county:A".into(),
                name: "Alpha".into(),
                kind: NameKind::Official,
                locale: None,
            }])?;
            writer.put_codes(&[CodeInput {
                area_key: "acme:county:A".into(),
                code_type: "fips".into(),
                code_value: "48201".into(),
            }])?;
            Ok(())
        })
        .unwrap();
    drop(writer);
    let mut conn = reopen(&path);
    assert_eq!(scalar_i64(&mut conn, "SELECT count(*) AS v FROM area"), 1);
    assert_eq!(
        scalar_i64(&mut conn, "SELECT count(*) AS v FROM area_name"),
        1
    );
    assert_eq!(
        scalar_i64(&mut conn, "SELECT count(*) AS v FROM area_code"),
        1
    );
}

#[test]
fn transaction_rolls_back_everything_when_the_last_write_fails() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    let result = writer.transaction(|writer| {
        writer.upsert_areas(&[area("A", None, serde_json::json!({}))])?;
        writer.put_names(&[NameInput {
            area_key: "acme:county:A".into(),
            name: "Alpha".into(),
            kind: NameKind::Official,
            locale: None,
        }])?;
        writer.put_codes(&[CodeInput {
            area_key: "acme:county:A".into(),
            code_type: "fips".into(),
            code_value: "48201".into(),
        }])?;
        writer.put_codes(&[CodeInput {
            area_key: "acme:county:missing".into(),
            code_type: "fips".into(),
            code_value: "1".into(),
        }])?;
        Ok(())
    });
    assert!(result.is_err());
    let conn = writer.connection();
    assert_eq!(scalar_i64(conn, "SELECT count(*) AS v FROM area"), 0);
    assert_eq!(scalar_i64(conn, "SELECT count(*) AS v FROM area_name"), 0);
    assert_eq!(scalar_i64(conn, "SELECT count(*) AS v FROM area_code"), 0);
}

#[test]
fn name_for_unknown_area_names_the_key() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    let err = writer
        .put_names(&[NameInput {
            area_key: "acme:county:missing".into(),
            name: "Alpha".into(),
            kind: NameKind::Official,
            locale: None,
        }])
        .unwrap_err()
        .to_string();
    assert!(err.contains("area key acme:county:missing"), "{err}");
}

#[test]
fn duplicate_names_converge_with_null_locale_equal() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    writer
        .upsert_areas(&[area("A", None, serde_json::json!({}))])
        .unwrap();
    let name = NameInput {
        area_key: "acme:county:A".into(),
        name: "Alpha".into(),
        kind: NameKind::Official,
        locale: None,
    };
    writer.put_names(&[name.clone(), name]).unwrap();
    assert_eq!(
        scalar_i64(writer.connection(), "SELECT count(*) AS v FROM area_name"),
        1
    );
}

#[test]
fn name_writes_trigrams_and_count() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    writer
        .upsert_areas(&[area("A", None, serde_json::json!({}))])
        .unwrap();
    writer
        .put_names(&[NameInput {
            area_key: "acme:county:A".into(),
            name: "Harris County".into(),
            kind: NameKind::Official,
            locale: None,
        }])
        .unwrap();
    let conn = writer.connection();
    assert_eq!(
        scalar_text(conn, "SELECT name_norm AS v FROM area_name"),
        "harris county"
    );
    let expected = trigrams("Harris County").len() as i64;
    assert_eq!(
        scalar_i64(conn, "SELECT trigram_count AS v FROM area_name"),
        expected
    );
    assert_eq!(
        scalar_i64(conn, "SELECT count(*) AS v FROM name_trigram"),
        expected
    );
}

fn official(writer: &mut ReleaseWriter, code: &str) -> Option<String> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
        v: Option<String>,
    }
    let key = format!("acme:county:{code}");
    diesel::sql_query(format!(
        "SELECT official_name AS v FROM area WHERE area_key = '{key}'"
    ))
    .load::<Row>(writer.connection())
    .unwrap()
    .into_iter()
    .next()
    .unwrap()
    .v
}

fn put_name(
    writer: &mut ReleaseWriter,
    code: &str,
    name: &str,
    kind: NameKind,
    locale: Option<&str>,
) {
    writer
        .put_names(&[NameInput {
            area_key: format!("acme:county:{code}"),
            name: name.into(),
            kind,
            locale: locale.map(str::to_string),
        }])
        .unwrap();
}

#[test]
fn official_name_follows_elixir_rule() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    writer
        .upsert_areas(&[
            area("A", None, serde_json::json!({})),
            area("B", None, serde_json::json!({})),
        ])
        .unwrap();
    assert_eq!(official(&mut writer, "A"), None);
    put_name(&mut writer, "A", "Alpha", NameKind::Official, None);
    assert_eq!(official(&mut writer, "A").as_deref(), Some("Alpha"));
    put_name(&mut writer, "A", "Aaaa", NameKind::Alias, None);
    assert_eq!(official(&mut writer, "A").as_deref(), Some("Alpha"));
    put_name(&mut writer, "A", "Aaa", NameKind::Official, Some("aa"));
    assert_eq!(official(&mut writer, "A").as_deref(), Some("Alpha"));
    put_name(&mut writer, "B", "Zulu", NameKind::Official, Some("en"));
    put_name(&mut writer, "B", "Bravo", NameKind::Official, Some("aa"));
    put_name(&mut writer, "B", "Bee", NameKind::Alias, None);
    assert_eq!(official(&mut writer, "B").as_deref(), Some("Bravo"));

    let path2 = dir.path().join("r2.ggr");
    let mut second_meta = meta();
    second_meta.release_key = "r2".into();
    let mut second = ReleaseWriter::create(&path2, &second_meta).unwrap();
    declare(&mut second);
    second
        .upsert_areas(&[
            area("A", None, serde_json::json!({})),
            area("B", None, serde_json::json!({})),
        ])
        .unwrap();
    assert_eq!(official(&mut second, "A"), None);
    assert_eq!(official(&mut writer, "A").as_deref(), Some("Alpha"));
    put_name(
        &mut second,
        "A",
        "Candidate Alpha",
        NameKind::Official,
        None,
    );
    assert_eq!(official(&mut writer, "A").as_deref(), Some("Alpha"));
    assert_eq!(
        official(&mut second, "A").as_deref(),
        Some("Candidate Alpha")
    );
    assert_eq!(
        scalar_i64(second.connection(), "SELECT count(*) AS v FROM area_name"),
        1
    );
}

#[test]
fn codes_are_idempotent_and_indexed() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    writer
        .upsert_areas(&[area("A", None, serde_json::json!({}))])
        .unwrap();
    let code = CodeInput {
        area_key: "acme:county:A".into(),
        code_type: "fips".into(),
        code_value: "48201".into(),
    };
    writer.put_codes(&[code.clone(), code]).unwrap();
    assert_eq!(
        scalar_i64(writer.connection(), "SELECT count(*) AS v FROM area_code"),
        1
    );
    #[derive(QueryableByName)]
    struct Plan {
        #[diesel(sql_type = diesel::sql_types::Text)]
        detail: String,
    }
    let plan = diesel::sql_query(
        "EXPLAIN QUERY PLAN SELECT area_id FROM area_code WHERE code_type = 'fips' AND code_value = '48201'",
    )
    .load::<Plan>(writer.connection())
    .unwrap();
    let detail = plan
        .iter()
        .map(|row| row.detail.as_str())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(detail.contains("SEARCH"), "{detail}");
    assert!(detail.contains("area_code"), "{detail}");
    assert!(!detail.contains("SCAN area_code"), "{detail}");
}

#[test]
fn key_formats_are_enforced() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    assert!(
        writer
            .declare(
                &[AuthorityDecl {
                    key: "Census".into(),
                    name: "Census".into(),
                }],
                &[AreaTypeDecl {
                    key: "county".into(),
                    rank: 1,
                    requires_geometry: Some(false),
                }],
                false,
            )
            .is_err()
    );
    let (mut writer, _) = open_writer_named(&dir, "r-type.ggr");
    assert!(
        writer
            .declare(
                &[AuthorityDecl {
                    key: "census".into(),
                    name: "Census".into(),
                }],
                &[AreaTypeDecl {
                    key: "County".into(),
                    rank: 1,
                    requires_geometry: Some(false),
                }],
                false,
            )
            .is_err()
    );
    let (mut writer, _) = open_writer_named(&dir, "r-code.ggr");
    declare(&mut writer);
    writer
        .upsert_areas(&[area("A", None, serde_json::json!({}))])
        .unwrap();
    assert!(
        writer
            .put_codes(&[CodeInput {
                area_key: "acme:county:A".into(),
                code_type: "Fips".into(),
                code_value: "1".into(),
            }])
            .is_err()
    );
}

fn open_writer_named(dir: &TempDir, name: &str) -> (ReleaseWriter, PathBuf) {
    let path = dir.path().join(name);
    let writer = ReleaseWriter::create(&path, &meta()).unwrap();
    (writer, path)
}

#[test]
fn sources_record_every_declared_field() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    writer
        .put_sources(&[SourceInput {
            source_key: "census:tiger".into(),
            provider: "shapefile".into(),
            license: "public".into(),
            attribution: Some("Census".into()),
            release_key: "2025".into(),
            source_date: Some("2025-01-01".into()),
            artifacts: vec![ArtifactInput {
                logical_name: "counties".into(),
                format: "shapefile".into(),
                url: Some("https://example.test/counties.zip".into()),
                operator_supplied: true,
                sha256: "deadbeef".into(),
                bytes: 12,
                required: true,
                members: vec!["counties.shp".into(), "counties.dbf".into()],
                cache_key: Some("cache-1".into()),
            }],
        }])
        .unwrap();
    let conn = writer.connection();
    assert_eq!(
        scalar_text(conn, "SELECT attribution AS v FROM source"),
        "Census"
    );
    assert_eq!(
        scalar_text(conn, "SELECT members AS v FROM artifact"),
        "[\"counties.shp\",\"counties.dbf\"]"
    );
    assert_eq!(
        scalar_text(conn, "SELECT cache_key AS v FROM artifact"),
        "cache-1"
    );
    assert_eq!(
        scalar_i64(conn, "SELECT operator_supplied AS v FROM artifact"),
        1
    );
    assert!(
        writer
            .put_sources(&[SourceInput {
                source_key: "other".into(),
                provider: "csv".into(),
                license: "public".into(),
                attribution: None,
                release_key: "1".into(),
                source_date: None,
                artifacts: vec![ArtifactInput {
                    logical_name: "empty".into(),
                    format: "csv".into(),
                    url: None,
                    operator_supplied: false,
                    sha256: "00".into(),
                    bytes: 0,
                    required: true,
                    members: vec![],
                    cache_key: None,
                }],
            }])
            .is_err()
    );
}

#[test]
fn impossible_centroids_are_refused_by_area_key() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    for centroid in [
        (200.0, 40.0),
        (40.0, -100.0),
        (f64::NAN, 1.0),
        (1.0, f64::INFINITY),
    ] {
        let error = writer
            .upsert_areas(&[area("bad", Some(centroid), serde_json::json!({}))])
            .unwrap_err();
        assert!(matches!(error, geogenius::Error::InvalidArgument(_)));
        assert!(error.to_string().contains("acme:county:bad"), "{error}");
    }
}

#[test]
fn a_failed_commit_leaves_the_writer_usable() {
    use diesel::connection::SimpleConnection;
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    let failed = writer.transaction(|writer| {
        writer
            .connection()
            .batch_execute(
                "PRAGMA defer_foreign_keys = ON;
                 INSERT INTO area_code (area_id, code_type, code_value) VALUES (999, 'x', '1');",
            )
            .map_err(Into::into)
    });
    assert!(failed.is_err());
    // A writer still inside the failed transaction would refuse to finalize.
    writer.finalize().unwrap();
}

#[test]
fn built_at_is_utc_with_microseconds() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Text)]
        value: String,
        #[diesel(sql_type = diesel::sql_types::Double)]
        age_seconds: f64,
    }
    let row = diesel::sql_query(
        "SELECT value, (julianday('now') - julianday(value)) * 86400.0 AS age_seconds
         FROM meta WHERE key = 'built_at'",
    )
    .get_result::<Row>(writer.connection())
    .unwrap();
    assert_eq!(row.value.len(), "2026-01-02T03:04:05.000006Z".len());
    assert!(row.value.ends_with('Z'));
    assert!(row.age_seconds.abs() < 60.0, "{}", row.value);
}

#[test]
fn code_for_unknown_area_names_the_key() {
    let dir = TempDir::new().unwrap();
    let (mut writer, _) = open_writer(&dir);
    declare(&mut writer);
    let err = writer
        .put_codes(&[CodeInput {
            area_key: "acme:county:missing".into(),
            code_type: "fips".into(),
            code_value: "1".into(),
        }])
        .unwrap_err()
        .to_string();
    assert!(err.contains("area key acme:county:missing"), "{err}");
}

#[test]
fn one_batch_leaves_the_same_rows_as_single_writes() {
    let areas = [
        area("A", Some((1.0, 1.0)), serde_json::json!({"pass": 1})),
        area("B", Some((2.0, 2.0)), serde_json::json!({"pass": 1})),
        area("A", Some((9.0, 9.0)), serde_json::json!({"pass": 2})),
        area("C", None, serde_json::json!({})),
    ];
    let names = [
        ("A", "Alpha"),
        ("A", "Alpha"),
        ("A", "Aardvark"),
        ("B", "Bravo"),
        ("C", "Charlie"),
    ]
    .map(|(code, name)| NameInput {
        area_key: format!("acme:county:{code}"),
        name: name.into(),
        kind: NameKind::Official,
        locale: None,
    });
    let codes = [("A", "01"), ("A", "01"), ("B", "01001")].map(|(code, value)| CodeInput {
        area_key: format!("acme:county:{code}"),
        code_type: "fips".into(),
        code_value: value.into(),
    });
    let relations = [
        (RelationType::Overlaps, "B"),
        (RelationType::Contains, "B"),
        (RelationType::Overlaps, "C"),
    ]
    .map(|(relation_type, child)| AssertedRelation {
        parent_area_key: "acme:county:A".into(),
        child_area_key: format!("acme:county:{child}"),
        relation_type,
    });
    let rows = |size: usize| {
        let dir = TempDir::new().unwrap();
        let (mut writer, _) = open_writer(&dir);
        declare(&mut writer);
        for part in areas.chunks(size) {
            writer.upsert_areas(part).unwrap();
        }
        for part in names.chunks(size) {
            writer.put_names(part).unwrap();
        }
        for part in codes.chunks(size) {
            writer.put_codes(part).unwrap();
        }
        for part in relations.chunks(size) {
            writer.put_asserted_relations(part).unwrap();
        }
        let conn = writer.connection();
        [
            "SELECT group_concat(v, ' ') AS v FROM (SELECT code || '=' || official_name || '@' ||
                ifnull(centroid_lon, '-') || attributes AS v FROM area ORDER BY code)",
            "SELECT group_concat(v, ' ') AS v FROM (SELECT code || '=' || name || '/' || kind AS v
                FROM area_name JOIN area ON area.id = area_id ORDER BY v)",
            "SELECT group_concat(v, ' ') AS v FROM (SELECT code || '=' || code_type || '/' ||
                code_value AS v FROM area_code JOIN area ON area.id = area_id ORDER BY v)",
            "SELECT group_concat(v, ' ') AS v FROM (SELECT parent.code || '>' || child.code || '=' ||
                relation_type AS v FROM relation
                JOIN area AS parent ON parent.id = parent_area_id
                JOIN area AS child ON child.id = child_area_id ORDER BY v)",
        ]
        .map(|sql| scalar_text(conn, sql))
    };
    let batched = rows(10);
    assert_eq!(
        batched,
        [
            r#"A=Aardvark@9.0{"pass":2} B=Bravo@2.0{"pass":1} C=Charlie@-{}"#,
            "A=Aardvark/official A=Alpha/official B=Bravo/official C=Charlie/official",
            "A=fips/01 B=fips/01001",
            "A>B=contains A>C=overlaps",
        ]
    );
    assert_eq!(rows(1), batched);
}
