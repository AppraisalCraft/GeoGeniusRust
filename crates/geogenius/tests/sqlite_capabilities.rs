//! SQLite and Diesel capabilities the design depends on. Self-contained.

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::serialize::{IsNull, Output, ToSql};
use diesel::sql_types::{BigInt, Binary, Bool, Double, Nullable};
use diesel::sqlite::Sqlite;
use geogenius::uri::file_uri;
use std::path::Path;

fn memory() -> SqliteConnection {
    SqliteConnection::establish(":memory:").expect("open :memory:")
}

fn scalar_i64(conn: &mut SqliteConnection, sql: &str) -> i64 {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }
    diesel::sql_query(sql)
        .load::<Row>(conn)
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .into_iter()
        .next()
        .expect("one row")
        .v
}

fn sqlite_version_text(conn: &mut SqliteConnection) -> String {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Text)]
        v: String,
    }
    diesel::sql_query("SELECT sqlite_version() AS v")
        .load::<Row>(conn)
        .expect("sqlite_version")
        .into_iter()
        .next()
        .expect("one row")
        .v
}

fn parse_version(text: &str) -> (u32, u32) {
    let mut parts = text.split('.');
    let major = parts.next().unwrap().parse().unwrap();
    let minor = parts.next().unwrap().parse().unwrap();
    (major, minor)
}

#[test]
fn sqlite_is_at_least_3_38() {
    let mut conn = memory();
    let text = geogenius::sqlite_version(&mut conn).expect("sqlite_version");
    assert!(
        parse_version(&text) >= (3, 38),
        "SQLite {text} is older than 3.38"
    );
    assert_eq!(text, sqlite_version_text(&mut conn));
}

#[test]
fn rtree_is_available() {
    let mut conn = memory();
    conn.batch_execute(
        "CREATE VIRTUAL TABLE t USING rtree(id, min_x, max_x, min_y, max_y);
         INSERT INTO t VALUES (1, 0.0, 1.0, 0.0, 1.0);",
    )
    .unwrap();
    let n = scalar_i64(
        &mut conn,
        "SELECT count(*) AS v FROM t WHERE min_x <= 0.5 AND max_x >= 0.5 AND min_y <= 0.5 AND max_y >= 0.5",
    );
    assert_eq!(n, 1);
}

#[test]
fn rtree_rounds_boxes_outward() {
    let mut conn = memory();
    conn.batch_execute(
        "CREATE VIRTUAL TABLE t USING rtree(id, min_x, max_x, min_y, max_y);
         INSERT INTO t VALUES (1, 0.1, 0.2, 0.1, 0.2);",
    )
    .unwrap();
    #[derive(QueryableByName)]
    struct BoxRow {
        #[diesel(sql_type = Double)]
        min_x: f64,
        #[diesel(sql_type = Double)]
        max_x: f64,
    }
    let row = diesel::sql_query("SELECT min_x, max_x FROM t WHERE id = 1")
        .load::<BoxRow>(&mut conn)
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    assert!(row.min_x <= 0.1, "stored min_x {} grew past 0.1", row.min_x);
    assert!(
        row.max_x >= 0.2,
        "stored max_x {} shrank past 0.2",
        row.max_x
    );
}

#[test]
fn json_functions_available() {
    let mut conn = memory();
    assert_eq!(
        scalar_i64(&mut conn, "SELECT json_extract('{\"a\":1}', '$.a') AS v"),
        1
    );
}

fn weird_release_path(dir: &Path) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        dir.join("r é l").join("50%#.ggr")
    }
    #[cfg(not(windows))]
    {
        dir.join("r é l").join("50%?#.ggr")
    }
}

fn write_area_db(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut conn = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
    conn.batch_execute(
        "CREATE TABLE area (id INTEGER PRIMARY KEY, area_key TEXT NOT NULL);
         INSERT INTO area (id, area_key) VALUES (1, 'census:county:06075');",
    )
    .unwrap();
}

#[test]
fn diesel_attach_database_read_only_uri() {
    let tmp = tempfile::tempdir().unwrap();
    let path = weird_release_path(tmp.path());
    write_area_db(&path);

    let mut conn = memory();
    let uri = file_uri(&path, "mode=ro&immutable=1").unwrap();
    conn.attach_database(&uri, "geo").unwrap();
    assert_eq!(
        scalar_i64(&mut conn, "SELECT count(*) AS v FROM geo.area"),
        1
    );
    let insert = conn.batch_execute("INSERT INTO geo.area (id, area_key) VALUES (2, 'x')");
    assert!(insert.is_err(), "read-only attach must refuse INSERT");
    conn.detach_database("geo").unwrap();
}

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    v: i64,
}

#[test]
fn immutable_uri_is_honoured() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("locked.db");
    {
        let mut conn = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
        conn.batch_execute(
            "PRAGMA journal_mode=DELETE;
             CREATE TABLE area (id INTEGER PRIMARY KEY, area_key TEXT NOT NULL);
             INSERT INTO area (id, area_key) VALUES (1, 'a');",
        )
        .unwrap();
    }

    let mut writer = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
    writer.batch_execute("BEGIN EXCLUSIVE").unwrap();

    let ro = file_uri(&path, "mode=ro").unwrap();
    let control_err = match SqliteConnection::establish(&ro) {
        Ok(mut c) => diesel::sql_query("SELECT count(*) AS v FROM area")
            .load::<CountRow>(&mut c)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "read succeeded".to_string()),
        Err(e) => e.to_string(),
    };
    let control_lower = control_err.to_lowercase();
    assert!(
        control_lower.contains("locked") || control_lower.contains("busy"),
        "control ?mode=ro must see the exclusive lock, got {control_err}"
    );

    let immutable = file_uri(&path, "mode=ro&immutable=1").unwrap();
    let mut subject = SqliteConnection::establish(&immutable).expect("immutable open");
    let n = diesel::sql_query("SELECT count(*) AS v FROM area")
        .load::<CountRow>(&mut subject)
        .expect("immutable read")
        .into_iter()
        .next()
        .unwrap()
        .v;
    assert_eq!(n, 1);

    writer.batch_execute("COMMIT").unwrap();
}

#[test]
fn detach_fails_inside_a_transaction_that_read_the_database() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("rel.ggr");
    write_area_db(&path);

    let mut conn = memory();
    let uri = file_uri(&path, "mode=ro&immutable=1").unwrap();
    conn.attach_database(&uri, "geo").unwrap();
    conn.batch_execute("BEGIN").unwrap();
    assert_eq!(
        scalar_i64(&mut conn, "SELECT count(*) AS v FROM geo.area"),
        1
    );
    let detach = conn.detach_database("geo");
    assert!(
        detach.is_err(),
        "DETACH must fail while a transaction that read the attached db is open"
    );
    conn.batch_execute("COMMIT").unwrap();
    conn.detach_database("geo").unwrap();
}

diesel::table! {
    geo.area (id) {
        id -> BigInt,
        area_key -> Text,
    }
}

#[test]
fn schema_qualified_table_macro_reads_attached_db() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("rel.ggr");
    write_area_db(&path);

    let mut conn = memory();
    let uri = file_uri(&path, "mode=ro&immutable=1").unwrap();
    conn.attach_database(&uri, "geo").unwrap();
    let rows: Vec<(i64, String)> = area::table
        .select((area::id, area::area_key))
        .load(&mut conn)
        .expect("schema-qualified table!");
    assert_eq!(rows, vec![(1, "census:county:06075".to_string())]);
    conn.detach_database("geo").unwrap();
}

/// SQL result whose `ToSql` can fail the statement. A plain `Result` return does not compile.
#[derive(Debug)]
struct SqlFlag(Result<Option<bool>, String>);

impl ToSql<Nullable<Bool>, Sqlite> for SqlFlag {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> diesel::serialize::Result {
        match &self.0 {
            Ok(None) => Ok(IsNull::Yes),
            Ok(Some(v)) => <bool as ToSql<Bool, Sqlite>>::to_sql(v, out),
            Err(message) => Err(message.clone().into()),
        }
    }
}

fn gg_test_impl((blob, _lon, _lat): (Option<Vec<u8>>, f64, f64)) -> SqlFlag {
    match blob {
        None => SqlFlag(Ok(None)),
        Some(bytes) if bytes == b"junk" => SqlFlag(Err("gg_test: blob is not a geometry".into())),
        Some(_) => SqlFlag(Ok(Some(true))),
    }
}

#[test]
fn fallible_nullable_custom_function_in_rtree_join() {
    let mut conn = memory();
    conn.batch_execute(
        "CREATE VIRTUAL TABLE box USING rtree(id, min_x, max_x, min_y, max_y);
         INSERT INTO box VALUES (1, 0.0, 1.0, 0.0, 1.0);
         INSERT INTO box VALUES (2, 0.0, 1.0, 0.0, 1.0);
         CREATE TABLE item (id INTEGER PRIMARY KEY, geom BLOB);
         INSERT INTO item VALUES (1, NULL);
         INSERT INTO item VALUES (2, x'6a756e6b');",
    )
    .unwrap();

    conn.register_sql_function::<(Nullable<Binary>, Double, Double), Nullable<Bool>, _, _, _>(
        "gg_test",
        diesel::sqlite::SqliteFunctionBehavior::DETERMINISTIC,
        gg_test_impl,
    )
    .expect("register gg_test");

    let nulls = scalar_i64(
        &mut conn,
        "SELECT count(*) AS v FROM item i JOIN box r ON r.id = i.id AND r.min_x <= 0.5 AND r.max_x >= 0.5 AND gg_test(i.geom, 0.5, 0.5) IS NULL WHERE i.id = 1",
    );
    assert_eq!(nulls, 1);

    #[derive(QueryableByName)]
    struct FlagRow {
        #[diesel(sql_type = Nullable<Bool>)]
        #[allow(dead_code)]
        v: Option<bool>,
    }
    let junk = diesel::sql_query(
        "SELECT gg_test(i.geom, 0.5, 0.5) AS v FROM item i JOIN box r ON r.id = i.id AND r.min_x <= 0.5 AND r.max_x >= 0.5 WHERE i.id = 2",
    )
    .load::<FlagRow>(&mut conn);
    assert!(junk.is_err(), "junk blob must fail the statement");
}
