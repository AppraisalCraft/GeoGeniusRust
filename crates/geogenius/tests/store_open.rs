use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use geogenius::store::conn::{
    FORMAT_VERSION, REGISTRY_APPLICATION_ID, RELEASE_APPLICATION_ID, assert_features,
    create_release_file, open_registry, open_registry_read_only, open_release_read,
};
use geogenius::store::layout::Layout;
use geogenius::store::schema_release;
use geogenius::{Error, keys};

fn scalar_i64(conn: &mut SqliteConnection, sql: &str) -> i64 {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        v: i64,
    }
    let aliased = if sql.to_ascii_lowercase().contains(" as v") {
        sql.to_string()
    } else if let Some(rest) = sql.strip_prefix("PRAGMA ") {
        format!("SELECT {rest} AS v FROM pragma_{rest}")
    } else {
        sql.to_string()
    };
    diesel::sql_query(aliased)
        .load::<Row>(conn)
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
        .v
}

fn scalar_text(conn: &mut SqliteConnection, sql: &str) -> String {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Text)]
        v: String,
    }
    let aliased = if sql.to_ascii_lowercase().contains(" as v") {
        sql.to_string()
    } else if let Some(rest) = sql.strip_prefix("PRAGMA ") {
        format!("SELECT {rest} AS v FROM pragma_{rest}")
    } else {
        sql.to_string()
    };
    diesel::sql_query(aliased)
        .load::<Row>(conn)
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
        .v
}

#[test]
fn registry_created_with_application_id_version_and_pragmas() {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(dir.path()).unwrap();
    let mut conn = open_registry(&layout).unwrap();
    assert_eq!(
        scalar_i64(&mut conn, "PRAGMA application_id"),
        REGISTRY_APPLICATION_ID as i64
    );
    assert_eq!(
        scalar_i64(&mut conn, "PRAGMA user_version"),
        FORMAT_VERSION as i64
    );
    assert_eq!(scalar_text(&mut conn, "PRAGMA journal_mode"), "delete");
    assert_eq!(scalar_i64(&mut conn, "PRAGMA synchronous"), 3);
}

#[test]
fn registry_reopen_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(dir.path()).unwrap();
    drop(open_registry(&layout).unwrap());
    let mut conn = open_registry(&layout).unwrap();
    assert_eq!(
        scalar_i64(&mut conn, "PRAGMA application_id"),
        REGISTRY_APPLICATION_ID as i64
    );
}

#[test]
fn open_registry_read_only_creates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(dir.path()).unwrap();
    assert!(open_registry_read_only(&layout).unwrap().is_none());
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());

    drop(open_registry(&layout).unwrap());
    let mut conn = open_registry_read_only(&layout).unwrap().expect("registry");
    let insert = conn.batch_execute(
        "INSERT INTO collection (key, name, created_at) VALUES ('us', 'US', '2026-01-01T00:00:00.000000Z')",
    );
    assert!(insert.is_err());
    assert!(!layout.registry_path().with_extension("db-journal").exists());
}

#[test]
fn release_file_roundtrip_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("one.ggr");
    {
        let mut conn = create_release_file(&path).unwrap();
        conn.batch_execute("CREATE TABLE probe (id INTEGER); INSERT INTO probe VALUES (1);")
            .unwrap();
    }
    let mut conn = open_release_read(&path).unwrap();
    assert_eq!(scalar_i64(&mut conn, "SELECT count(*) AS v FROM probe"), 1);
    assert!(conn.batch_execute("INSERT INTO probe VALUES (2)").is_err());
    assert_eq!(
        scalar_i64(&mut conn, "PRAGMA application_id"),
        RELEASE_APPLICATION_ID as i64
    );
}

#[test]
fn release_build_batch_can_roll_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("one.ggr");
    let mut conn = create_release_file(&path).unwrap();
    conn.batch_execute(
        "CREATE TABLE probe (id INTEGER);
         BEGIN;
         INSERT INTO probe VALUES (1);
         ROLLBACK;",
    )
    .unwrap();
    assert_eq!(scalar_i64(&mut conn, "SELECT count(*) AS v FROM probe"), 0);
    assert_eq!(scalar_text(&mut conn, "PRAGMA journal_mode"), "memory");
}

#[test]
fn open_refuses_newer_format() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("one.ggr");
    drop(create_release_file(&path).unwrap());
    {
        let mut conn = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
        conn.batch_execute("PRAGMA user_version = 2").unwrap();
    }
    match open_release_read(&path) {
        Err(Error::UnsupportedFormat {
            found: 2,
            supported: 1,
        }) => {}
        Err(other) => panic!("expected UnsupportedFormat, got {other:?}"),
        Ok(_) => panic!("expected UnsupportedFormat"),
    }
}

#[test]
fn open_refuses_foreign_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foreign.db");
    drop(SqliteConnection::establish(path.to_str().unwrap()).unwrap());
    match open_release_read(&path) {
        Err(Error::NotAGeoGeniusFile { .. }) => {}
        Err(other) => panic!("expected NotAGeoGeniusFile, got {other:?}"),
        Ok(_) => panic!("expected NotAGeoGeniusFile"),
    }
}

#[test]
fn create_release_file_refuses_existing_path() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("one.ggr");
    drop(create_release_file(&path).unwrap());
    assert!(create_release_file(&path).is_err());
}

#[test]
fn paths_with_spaces_unicode_and_uri_characters_open() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(windows)]
    let root = dir.path().join("r é l 50%#");
    #[cfg(not(windows))]
    let root = dir.path().join("r é l 50%#?");
    std::fs::create_dir(&root).unwrap();
    let layout = Layout::new(&root).unwrap();
    let mut conn = open_registry(&layout).unwrap();
    assert_features(&mut conn).unwrap();
    let path = layout.data_path(&geogenius::ids::RunId::new());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    drop(create_release_file(&path).unwrap());
    drop(open_release_read(&path).unwrap());
}

#[cfg(windows)]
#[test]
fn unc_root_is_refused() {
    match Layout::new(std::path::Path::new(r"\\server\share\geo")) {
        Err(Error::InvalidArgument(_)) => {}
        Err(other) => panic!("expected InvalidArgument, got {other:?}"),
        Ok(_) => panic!("expected InvalidArgument"),
    }
}

#[test]
fn generated_paths_contain_only_safe_names() {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(dir.path()).unwrap();
    let run = geogenius::ids::RunId::new();
    let paths = [
        layout.registry_path(),
        layout.data_path(&run),
        layout.work_dir(&run),
        layout.staging_path(&run),
        layout.artifact_copy_path(&run, 0),
        layout.lock_path(&run),
        layout.cache_object_path(&"a".repeat(64)),
    ];
    for path in paths {
        let relative = path.strip_prefix(&layout.root).unwrap_or(path.as_path());
        for component in relative.components() {
            let name = component.as_os_str().to_str().expect("utf-8 component");
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')),
                "unsafe component {name}"
            );
            assert!(!keys::is_windows_device_name(name), "device name {name}");
        }
    }
}

#[test]
fn windows_device_names_are_recognised() {
    for name in ["con", "CON", "nul.json", "com1", "LPT9.txt"] {
        assert!(keys::is_windows_device_name(name), "{name}");
    }
    for name in ["console", "com10", "nulls"] {
        assert!(!keys::is_windows_device_name(name), "{name}");
    }
}

fn open_release_with_schema(path: &std::path::Path) -> SqliteConnection {
    let mut conn = create_release_file(path).unwrap();
    conn.batch_execute(schema_release::DDL).unwrap();
    conn.batch_execute("PRAGMA foreign_keys = ON").unwrap();
    conn
}

fn seed_valid(conn: &mut SqliteConnection) {
    conn.batch_execute(
        "INSERT INTO authority (id, key, name) VALUES (1, 'census', 'Census');
         INSERT INTO area_type (id, key, rank, requires_geometry) VALUES (1, 'county', 200, 1);
         INSERT INTO policy (requires_geometry) VALUES (1);
         INSERT INTO source (id, source_key, provider, license) VALUES (1, 'census:counties', 'geojson', 'public-domain');
         INSERT INTO source_release (id, source_id, release_key) VALUES (1, 1, '2026');
         INSERT INTO artifact (id, source_release_id, logical_name, format, expected_sha256, expected_bytes, required, members, operator_supplied)
           VALUES (1, 1, 'counties.geojson', 'geojson', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 10, 1, '[]', 0);
         INSERT INTO area (id, area_key, authority_id, area_type_id, code, attributes, centroid_given)
           VALUES (1, 'census:county:06075', 1, 1, '06075', '{}', 0);
         INSERT INTO area (id, area_key, authority_id, area_type_id, code, attributes, centroid_given)
           VALUES (2, 'census:county:06001', 1, 1, '06001', '{}', 0);
         INSERT INTO area_name (id, area_id, name, kind, locale, name_norm, trigram_count)
           VALUES (1, 1, 'San Francisco', 'official', NULL, 'san francisco', 1);
         INSERT INTO area_code (area_id, code_type, code_value) VALUES (1, 'fips', '06075');
         INSERT INTO boundary (area_id, display_tier, source_release_id, geom, display_geom, repaired, area_m2, valid_from, valid_to, source_properties)
           VALUES (1, 0, 1, x'00', x'00', 0, 1.0, '2025-01-01', '2025-12-31', '{}');
         INSERT INTO relation (parent_area_id, child_area_id, relation_type, intersection_area_m2, parent_coverage, child_coverage)
           VALUES (1, 2, 'contains', 1.0, 0.5, 1.0);",
    )
    .expect("valid fixture");
}

fn assert_refused(conn: &mut SqliteConnection, sql: &str, constraint: &str) {
    let err = conn.batch_execute(sql).expect_err(sql);
    assert!(
        err.to_string()
            .contains(&format!("{constraint} constraint failed")),
        "expected {constraint} to fail for {sql}, got {err}"
    );
}

#[test]
fn release_ddl_enforces_constraints() {
    let dir = tempfile::tempdir().unwrap();

    let cases: &[(&str, &str)] = &[
        (
            "missing authority fk",
            "INSERT INTO area (area_key, authority_id, area_type_id, code, attributes, centroid_given) VALUES ('census:county:x', 99, 1, 'x', '{}', 0)",
        ),
        (
            "missing area type fk",
            "INSERT INTO area (area_key, authority_id, area_type_id, code, attributes, centroid_given) VALUES ('census:county:x', 1, 99, 'x', '{}', 0)",
        ),
        (
            "missing source fk",
            "INSERT INTO source_release (source_id, release_key) VALUES (99, 'x')",
        ),
        (
            "missing artifact release fk",
            "UPDATE artifact SET source_release_id = 99 WHERE id = 1",
        ),
        (
            "missing name area fk",
            "UPDATE area_name SET area_id = 99 WHERE id = 1",
        ),
        (
            "missing trigram name fk",
            "INSERT INTO name_trigram (trigram, name_id) VALUES ('abc', 99)",
        ),
        (
            "missing code area fk",
            "UPDATE area_code SET area_id = 99 WHERE area_id = 1",
        ),
        (
            "missing boundary area fk",
            "UPDATE boundary SET area_id = 99 WHERE area_id = 1",
        ),
        (
            "missing boundary source fk",
            "UPDATE boundary SET source_release_id = 99 WHERE area_id = 1",
        ),
        (
            "missing relation parent fk",
            "UPDATE relation SET parent_area_id = 99 WHERE parent_area_id = 1",
        ),
        (
            "missing relation child fk",
            "UPDATE relation SET child_area_id = 99 WHERE parent_area_id = 1",
        ),
        (
            "null required",
            "INSERT INTO authority (key, name) VALUES ('other', NULL)",
        ),
        (
            "duplicate authority type code",
            "INSERT INTO area (area_key, authority_id, area_type_id, code, attributes, centroid_given) VALUES ('census:county:dup', 1, 1, '06075', '{}', 0)",
        ),
        (
            "bad valid_from",
            "UPDATE boundary SET valid_from = '2025-13-01' WHERE area_id = 1",
        ),
        (
            "valid_from after valid_to",
            "UPDATE boundary SET valid_from = '2025-12-31', valid_to = '2025-01-01' WHERE area_id = 1",
        ),
        (
            "observed digest without size",
            "UPDATE artifact SET observed_sha256 = expected_sha256 WHERE id = 1",
        ),
        (
            "observed digest differs",
            "UPDATE artifact SET observed_sha256 = 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', observed_bytes = expected_bytes, origin = 'cached' WHERE id = 1",
        ),
        ("rank 0", "UPDATE area_type SET rank = 0 WHERE id = 1"),
        (
            "duplicate rank",
            "INSERT INTO area_type (key, rank) VALUES ('place', 200)",
        ),
        (
            "duplicate area type",
            "INSERT INTO area_type (key, rank) SELECT key, 999 FROM area_type WHERE id = 1",
        ),
        (
            "blank name",
            "INSERT INTO area_name (area_id, name, kind, name_norm, trigram_count) VALUES (1, '  ', 'alias', 'x', 1)",
        ),
        (
            "blank code",
            "INSERT INTO area_code (area_id, code_type, code_value) VALUES (1, 'fips', '  ')",
        ),
        (
            "code type Fips",
            "INSERT INTO area_code (area_id, code_type, code_value) VALUES (1, 'Fips', '1')",
        ),
        (
            "duplicate code",
            "INSERT INTO area_code (area_id, code_type, code_value) VALUES (1, 'fips', '06075')",
        ),
        (
            "display_tier 21",
            "INSERT INTO boundary (area_id, display_tier, source_release_id, geom, display_geom, repaired, area_m2, source_properties) VALUES (2, 21, 1, x'00', x'00', 0, 1.0, '{}')",
        ),
        (
            "successor self",
            "UPDATE area SET successor_area_key = area_key WHERE id = 1",
        ),
        (
            "relation near",
            "INSERT INTO relation (parent_area_id, child_area_id, relation_type) VALUES (2, 1, 'near')",
        ),
        (
            "relation self",
            "INSERT INTO relation (parent_area_id, child_area_id, relation_type) VALUES (1, 1, 'overlaps')",
        ),
        (
            "one measurement",
            "INSERT INTO relation (parent_area_id, child_area_id, relation_type, intersection_area_m2, parent_coverage, child_coverage) VALUES (2, 1, 'overlaps', 1.0, NULL, NULL)",
        ),
        (
            "intersection 0",
            "INSERT INTO relation (parent_area_id, child_area_id, relation_type, intersection_area_m2, parent_coverage, child_coverage) VALUES (2, 1, 'overlaps', 0, 0.1, 0.1)",
        ),
        (
            "parent coverage 1.5",
            "UPDATE relation SET parent_coverage = 1.5 WHERE parent_area_id = 1",
        ),
        (
            "child coverage -0.1",
            "UPDATE relation SET child_coverage = -0.1 WHERE parent_area_id = 1",
        ),
        (
            "attributes array",
            "UPDATE area SET attributes = '[]' WHERE id = 1",
        ),
        (
            "source_properties number",
            "UPDATE boundary SET source_properties = '1' WHERE area_id = 1",
        ),
    ];

    for (label, sql) in cases {
        let path = dir.path().join(format!("{}.ggr", label.replace(' ', "_")));
        let mut conn = open_release_with_schema(&path);
        assert_eq!(scalar_i64(&mut conn, "PRAGMA foreign_keys"), 1, "{label}");
        seed_valid(&mut conn);
        let fk = scalar_i64(
            &mut conn,
            "SELECT count(*) AS v FROM pragma_foreign_key_check",
        );
        assert_eq!(fk, 0, "{label}");
        let constraint = match *label {
            "null required" => "NOT NULL",
            label if label.ends_with(" fk") => "FOREIGN KEY",
            label if label.starts_with("duplicate") => "UNIQUE",
            _ => "CHECK",
        };
        assert_refused(&mut conn, sql, constraint);
    }
}

#[test]
fn registry_open_waits_for_a_busy_connection() {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(dir.path()).unwrap();
    let mut holder = open_registry(&layout).unwrap();
    holder.batch_execute("BEGIN EXCLUSIVE").unwrap();
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| open_registry(&layout).map(|_| ()));
        std::thread::sleep(std::time::Duration::from_millis(300));
        holder.batch_execute("COMMIT").unwrap();
        waiting.join().unwrap().expect("open waits for the lock");
    });
}

#[test]
fn concurrent_first_opens_all_succeed() {
    for _ in 0..10 {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path()).unwrap();
        std::thread::scope(|scope| {
            let opens: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| open_registry(&layout).map(|_| ())))
                .collect();
            for open in opens {
                open.join().unwrap().expect("concurrent first open");
            }
        });
    }
}

#[test]
fn open_registry_refuses_and_leaves_a_foreign_database() {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(dir.path()).unwrap();
    layout.ensure_dirs().unwrap();
    let path = layout.registry_path();
    let mut other = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
    other
        .batch_execute("CREATE TABLE customers (id INTEGER)")
        .unwrap();
    drop(other);
    let before = std::fs::read(&path).unwrap();
    assert!(matches!(
        open_registry(&layout),
        Err(Error::NotAGeoGeniusFile { .. })
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn relative_root_is_refused() {
    assert!(matches!(
        Layout::new("some/dir"),
        Err(Error::InvalidArgument(_))
    ));
}

/// `std::fs::canonicalize` returns the `\\\\?\\C:\\` form on Windows.
#[cfg(windows)]
#[test]
fn canonicalized_root_opens() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    assert!(root.to_string_lossy().starts_with(r"\\?\"));
    open_registry(&Layout::new(&root).unwrap()).unwrap();
    assert!(Layout::new(r"\\?\UNC\server\share\geo").is_err());
}
