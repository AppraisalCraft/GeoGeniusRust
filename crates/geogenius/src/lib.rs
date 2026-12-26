//! GeoGenius: a versioned catalog of named geographic areas.

#[cfg(feature = "import")]
pub mod artifact;
pub mod catalog;
pub mod error;
pub mod geom;
mod hex;
pub mod ids;
#[cfg(feature = "import")]
pub mod import;
pub mod keys;
#[cfg(feature = "import")]
pub mod manifest;
#[cfg(feature = "import")]
pub mod provider;
pub mod read;
#[cfg(feature = "import")]
pub mod relate;
pub mod sql;
#[cfg(feature = "import")]
pub mod staging;
pub mod store;
#[cfg(feature = "test-hooks")]
pub mod test_hooks;
#[cfg(not(feature = "test-hooks"))]
mod test_hooks;
#[cfg(feature = "test-support")]
pub mod testing;
pub mod trigram;
pub mod uri;
pub mod verify;
pub mod writer;

pub use error::{Error, GeometryError, Result};

/// SQLite library version of an open connection, for example `3.46.0`.
pub fn sqlite_version(conn: &mut diesel::SqliteConnection) -> diesel::QueryResult<String> {
    use diesel::prelude::*;

    #[derive(diesel::QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Text)]
        v: String,
    }

    diesel::sql_query("SELECT sqlite_version() AS v")
        .load::<Row>(conn)?
        .into_iter()
        .next()
        .map(|row| row.v)
        .ok_or(diesel::result::Error::NotFound)
}
