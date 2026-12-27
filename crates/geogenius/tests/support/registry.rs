//! Looking at a catalog directory from outside the library.

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use std::path::{Path, PathBuf};

#[derive(QueryableByName)]
struct TextRow {
    #[diesel(sql_type = Text)]
    v: String,
}

#[derive(QueryableByName)]
struct IntRow {
    #[diesel(sql_type = BigInt)]
    v: i64,
}

pub fn connect(root: &Path) -> SqliteConnection {
    let mut conn = SqliteConnection::establish(root.join("registry.db").to_str().unwrap()).unwrap();
    conn.batch_execute("PRAGMA busy_timeout = 15000").unwrap();
    conn
}

pub fn execute(root: &Path, sql: &str) {
    connect(root).batch_execute(sql).unwrap();
}

/// The same for any database file.
pub fn execute_file(path: &Path, sql: &str) {
    let mut conn = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
    conn.batch_execute(sql).unwrap();
}

pub fn texts(root: &Path, sql: &str) -> Vec<String> {
    texts_of(&mut connect(root), sql)
}

/// The same for one release file.
pub fn release_texts(path: &Path, sql: &str) -> Vec<String> {
    texts_of(
        &mut geogenius::store::conn::open_release_read(path).unwrap(),
        sql,
    )
}

fn texts_of(conn: &mut SqliteConnection, sql: &str) -> Vec<String> {
    diesel::sql_query(sql)
        .load::<TextRow>(conn)
        .unwrap()
        .into_iter()
        .map(|row| row.v)
        .collect()
}

pub fn int(root: &Path, sql: &str) -> i64 {
    diesel::sql_query(sql)
        .get_result::<IntRow>(&mut connect(root))
        .unwrap()
        .v
}

/// Every row of every registry table.
pub fn dump(root: &Path) -> Vec<String> {
    let mut rows = Vec::new();
    for table in texts(
        root,
        "SELECT name AS v FROM sqlite_master WHERE type = 'table' ORDER BY name",
    ) {
        let columns = texts(
            root,
            &format!("SELECT 'quote(\"' || name || '\")' AS v FROM pragma_table_info('{table}')"),
        )
        .join(" || ',' || ");
        rows.extend(texts(
            root,
            &format!("SELECT '{table}: ' || {columns} AS v FROM \"{table}\" ORDER BY 1"),
        ));
    }
    rows
}

/// Every path under the root, sorted.
pub fn listing(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path.clone());
            }
            found.push(path);
        }
    }
    found.sort();
    found
}
