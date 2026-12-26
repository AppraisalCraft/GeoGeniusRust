//! Opening catalog SQLite files.

use super::layout::Layout;
use super::schema_registry;
use crate::error::{Error, Result};
use crate::uri::file_uri;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use std::path::Path;

pub const REGISTRY_APPLICATION_ID: i32 = 0x4747_5247;
pub const RELEASE_APPLICATION_ID: i32 = 0x4747_5246;
pub const FORMAT_VERSION: i32 = 1;

pub fn open_registry(layout: &Layout) -> Result<SqliteConnection> {
    layout.ensure_dirs()?;
    let path = layout.registry_path();
    let mut conn = establish(&path)?;
    // First, so that every later statement waits for other connections.
    configure_reader(&mut conn)?;
    if pragma_i64(&mut conn, "application_id")? == 0 {
        conn.immediate_transaction(initialise_registry)?;
    }
    check_identity(&mut conn, &path, REGISTRY_APPLICATION_ID)?;
    conn.batch_execute(
        "PRAGMA journal_mode = DELETE;
         PRAGMA synchronous = EXTRA;",
    )?;
    assert_features(&mut conn)?;
    Ok(conn)
}

pub fn open_registry_read_only(layout: &Layout) -> Result<Option<SqliteConnection>> {
    let path = layout.registry_path();
    if !path.exists() {
        return Ok(None);
    }
    let uri = file_uri(&path, "mode=ro")?;
    let mut conn = SqliteConnection::establish(&uri)?;
    configure_reader(&mut conn)?;
    check_identity(&mut conn, &path, REGISTRY_APPLICATION_ID)?;
    Ok(Some(conn))
}

pub fn create_release_file(path: &Path) -> Result<SqliteConnection> {
    let mut conn = create_unsynced(path)?;
    set_pragma(
        &mut conn,
        &format!("application_id = {RELEASE_APPLICATION_ID}"),
    )?;
    set_pragma(&mut conn, &format!("user_version = {FORMAT_VERSION}"))?;
    Ok(conn)
}

/// Create a file that only this process writes and that is worthless until it is finished.
pub(crate) fn create_unsynced(path: &Path) -> Result<SqliteConnection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // SQLite would open a file that another process created in the meantime.
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(Error::InvalidArgument(format!(
                "{} already exists",
                path.display()
            )));
        }
        Err(error) => return Err(error.into()),
    }
    let mut conn = establish(path)?;
    conn.batch_execute(
        "PRAGMA journal_mode = MEMORY;
         PRAGMA synchronous = OFF;
         PRAGMA foreign_keys = ON;",
    )?;
    if pragma_text(&mut conn, "journal_mode")? != "memory" {
        return Err(Error::Constraint("journal_mode was not MEMORY".into()));
    }
    if pragma_i64(&mut conn, "synchronous")? != 0 {
        return Err(Error::Constraint("synchronous was not OFF".into()));
    }
    if pragma_i64(&mut conn, "foreign_keys")? != 1 {
        return Err(Error::Constraint("foreign_keys was not ON".into()));
    }
    Ok(conn)
}

pub fn open_release_read(path: &Path) -> Result<SqliteConnection> {
    let uri = file_uri(path, "mode=ro&immutable=1")?;
    let mut conn = SqliteConnection::establish(&uri)?;
    configure_reader(&mut conn)?;
    check_identity(&mut conn, path, RELEASE_APPLICATION_ID)?;
    Ok(conn)
}

pub fn assert_features(conn: &mut SqliteConnection) -> Result<()> {
    let version = crate::sqlite_version(conn)?;
    let mut parts = version.split('.');
    let major: u32 = parts.next().unwrap_or("0").parse().unwrap_or(0);
    let minor: u32 = parts.next().unwrap_or("0").parse().unwrap_or(0);
    if (major, minor) < (3, 38) {
        return Err(Error::MissingSqliteFeature("SQLite 3.38"));
    }
    conn.batch_execute(
        "CREATE VIRTUAL TABLE IF NOT EXISTS temp.gg_rtree_probe USING rtree(id, min_x, max_x, min_y, max_y);
         DROP TABLE temp.gg_rtree_probe;",
    )
    .map_err(|_| Error::MissingSqliteFeature("R*Tree"))?;
    for function in ["json_valid", "json_type", "json_extract"] {
        let sql = match function {
            "json_valid" => "SELECT json_valid('{}') AS v",
            "json_type" => "SELECT json_type('{}') AS v",
            _ => "SELECT json_extract('{\"a\":1}', '$.a') AS v",
        };
        if diesel::sql_query(sql).execute(conn).is_err() {
            return Err(Error::MissingSqliteFeature("JSON"));
        }
    }
    Ok(())
}

fn establish(path: &Path) -> Result<SqliteConnection> {
    let uri = file_uri(path, "")?;
    Ok(SqliteConnection::establish(&uri)?)
}

/// Turn an empty database into a registry. One that already holds anything is left alone:
/// either another connection has just initialised it, or it is not ours.
fn initialise_registry(conn: &mut SqliteConnection) -> Result<()> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }
    let objects = diesel::sql_query("SELECT count(*) AS v FROM sqlite_master")
        .load::<Row>(conn)?
        .remove(0)
        .v;
    if objects > 0 {
        return Ok(());
    }
    conn.batch_execute(schema_registry::DDL)?;
    set_pragma(conn, &format!("application_id = {REGISTRY_APPLICATION_ID}"))?;
    set_pragma(conn, &format!("user_version = {FORMAT_VERSION}"))
}

fn configure_reader(conn: &mut SqliteConnection) -> Result<()> {
    conn.batch_execute(
        "PRAGMA busy_timeout = 15000;
         PRAGMA foreign_keys = ON;",
    )?;
    Ok(())
}

fn check_identity(conn: &mut SqliteConnection, path: &Path, expected_app: i32) -> Result<()> {
    let app = pragma_i64(conn, "application_id")? as i32;
    if app != expected_app {
        return Err(Error::NotAGeoGeniusFile {
            path: path.to_path_buf(),
        });
    }
    let version = pragma_i64(conn, "user_version")? as i32;
    if version > FORMAT_VERSION {
        return Err(Error::UnsupportedFormat {
            found: version,
            supported: FORMAT_VERSION,
        });
    }
    if version != FORMAT_VERSION {
        return Err(Error::UnsupportedFormat {
            found: version,
            supported: FORMAT_VERSION,
        });
    }
    Ok(())
}

fn set_pragma(conn: &mut SqliteConnection, assignment: &str) -> Result<()> {
    conn.batch_execute(&format!("PRAGMA {assignment}"))?;
    Ok(())
}

fn pragma_i64(conn: &mut SqliteConnection, name: &str) -> Result<i64> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }
    // PRAGMA application_id returns a column named application_id, not v.
    let sql = format!("SELECT {name} AS v FROM pragma_{name}");
    Ok(diesel::sql_query(sql).load::<Row>(conn)?.remove(0).v)
}

pub(crate) fn pragma_text(conn: &mut SqliteConnection, name: &str) -> Result<String> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        v: String,
    }
    let sql = format!("SELECT {name} AS v FROM pragma_{name}");
    Ok(diesel::sql_query(sql).load::<Row>(conn)?.remove(0).v)
}
