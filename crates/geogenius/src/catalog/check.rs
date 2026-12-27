//! Looking a catalog directory over, for an operator who wants to know that it can be used.

use super::runs::check_meta;
use super::{Catalog, ReleaseInfo, ReleasePin};
use crate::error::{Error, Result};
use crate::ids::RunId;
use crate::store::conn::{FORMAT_VERSION, open_release_read};
use crate::store::layout::at;
use crate::verify::read_meta;
use diesel::sqlite::SqliteConnection;
use serde::Serialize;
use std::path::Path;

/// What `Catalog::check` found. The catalog is fine when there are no problems.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct CheckReport {
    pub sqlite_version: String,
    pub root_writable: bool,
    pub cache_writable: bool,
    pub registry_format: i32,
    /// The releases whose file can be opened and is the right one.
    pub releases_ok: Vec<ReleaseInfo>,
    pub problems: Vec<String>,
}

impl Catalog {
    /// Look at what every import and read relies on: directories that can be written to, and the
    /// identity of each release file. A SQLite without the features needed cannot open a catalog
    /// in the first place. The contents of the files are
    /// checked when a release is completed and when it is published, not here.
    pub fn check(&self) -> Result<CheckReport> {
        self.writable()?;
        let mut problems = Vec::new();
        let sqlite_version = crate::sqlite_version(&mut self.registry())?;
        // Those that are not there yet are created when they are needed.
        let mut writable = |dir: &Path, inside: &[&str]| {
            let inside = inside.iter().map(|name| dir.join(name));
            let mut all = true;
            for dir in std::iter::once(dir.to_path_buf()).chain(inside.filter(|dir| dir.exists())) {
                if let Err(error) = probe(&dir) {
                    problems.push(format!("cannot write to {error}"));
                    all = false;
                }
            }
            all
        };
        let root_writable = writable(&self.layout().root, &["data", "work", "locks"]);
        let cache_writable = writable(&self.layout().cache, &["sha256"]);
        let mut releases_ok = Vec::new();
        for release in self.readable_releases()? {
            let name = format!("{}/{}", release.collection_key, release.release_key);
            match self.check_file(&release) {
                Ok(()) => releases_ok.push(release),
                Err(error) => problems.push(format!("release {name}: {error}")),
            }
        }
        Ok(CheckReport {
            sqlite_version,
            root_writable,
            cache_writable,
            // Another one cannot be opened.
            registry_format: FORMAT_VERSION,
            releases_ok,
            problems,
        })
    }

    fn check_file(&self, release: &ReleaseInfo) -> Result<()> {
        let pin = self.pin_release(&release.id)?;
        if !pin.path().exists() {
            return Err(Error::NotFound(format!(
                "{} is missing",
                pin.path().display()
            )));
        }
        self.open_pinned(&pin).map(drop)
    }

    /// Open the file of a release, if it is the file of that release. Files can be mixed up when
    /// a catalog directory is copied or restored by hand.
    pub(crate) fn open_pinned(&self, pin: &ReleasePin) -> Result<SqliteConnection> {
        let mut conn = open_release_read(pin.path())?;
        check_meta(&read_meta(&mut conn)?, &self.expected_meta(pin.info())?)?;
        Ok(conn)
    }
}

/// Permissions alone do not say whether a directory can be written to, so try.
fn probe(dir: &Path) -> std::io::Result<()> {
    let path = dir.join(format!(".check-{}", RunId::new()));
    std::fs::File::create_new(&path)
        .map(drop)
        .and_then(|()| std::fs::remove_file(&path))
        .map_err(|error| at(dir, error))
}
