//! GeoGenius: a versioned catalog of named geographic areas, in SQLite files.
//!
//! An import turns reviewed source files into a release, a release is published in one step, and
//! reads find areas by point, distance, shape, code, name or hierarchy.
//!
//! ```
//! # #[cfg(not(feature = "import"))]
//! # fn main() {}
//! # #[cfg(feature = "import")]
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # use geogenius::artifact::{Cache, DirCache};
//! # let dir = tempfile::tempdir()?;
//! # let (root, manifests) = (dir.path().join("geo"), dir.path().join("manifests"));
//! # let file = dir.path().join("zones.geojson");
//! # std::fs::write(&file, r#"{"type":"FeatureCollection","features":[{"type":"Feature",
//! #     "properties":{"id":"1","name":"Zone 1"},"geometry":{"type":"Polygon",
//! #     "coordinates":[[[-98,30],[-97,30],[-97,31],[-98,31],[-98,30]]]}}]}"#)?;
//! # let kept = DirCache::new(root.join("cache")).add(&file, &|| false)?;
//! # std::fs::create_dir_all(manifests.join("demo"))?;
//! # std::fs::write(manifests.join("demo").join("r1.json"), serde_json::json!({
//! #     "collection": "demo", "release": "r1", "provider": "geojson",
//! #     "authorities": [{ "key": "demo", "name": "Demo" }],
//! #     "area_types": [{ "key": "zone", "rank": 1 }],
//! #     "sources": [{ "source_key": "demo", "license": "CC0-1.0", "release_key": "1",
//! #         "artifacts": [{ "logical_name": "zones", "operator_supplied": true,
//! #             "format": "geojson", "sha256": kept.sha256, "bytes": kept.bytes }] }],
//! #     "options": { "area_type": "zone", "code_property": "id" }
//! # }).to_string())?;
//! use geogenius::catalog::Catalog;
//! use geogenius::import::{CancellationToken, ImportRequest, Importer, ManifestSource};
//! use geogenius::read::Filter;
//! use geogenius::store::layout::Layout;
//!
//! // Import what manifests/demo/r1.json describes, and publish it.
//! let importer = Importer::builder(Layout::new(&root)?)
//!     .manifest_dirs(vec![manifests])
//!     .build()?;
//! let request = ImportRequest {
//!     manifest: ManifestSource::Named {
//!         collection: "demo".into(),
//!         release: "r1".into(),
//!     },
//!     publish: true,
//! };
//! importer.import_blocking(request, &CancellationToken::new())?;
//!
//! // Which areas is this point in?
//! let snapshot = Catalog::open(&root)?.snapshot()?;
//! for area in snapshot.areas_for_point(-97.5, 30.5, &Filter::default())? {
//!     println!("{} {}", area.area_key, area.name.unwrap_or_default());
//! }
//! # let snapshot = Catalog::open(&root)?.snapshot()?;
//! # let found = snapshot.areas_for_point(-97.5, 30.5, &Filter::default())?;
//! # assert_eq!(found[0].area_key, "demo:zone:1");
//! # Ok(())
//! # }
//! ```
//!
//! Start at `import::Importer`, [`catalog::Catalog`] and [`read::Snapshot`]. Releases can be
//! joined with an application's own tables through [`sql::with_attached`]. The guides are in the
//! [repository](https://github.com/AppraisalCraft/GeoGeniusRust/tree/main/docs/guide).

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

// The examples in the guides are tests too. They are not part of the package.
#[cfg(all(doctest, feature = "test-support"))]
mod guides {
    #[doc = include_str!("../../../docs/guide/getting-started.md")]
    mod getting_started {}
    #[doc = include_str!("../../../docs/guide/importing.md")]
    mod importing {}
    #[doc = include_str!("../../../docs/guide/querying.md")]
    mod querying {}
    #[doc = include_str!("../../../docs/guide/diesel-joins.md")]
    mod diesel_joins {}
}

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
