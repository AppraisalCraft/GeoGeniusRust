//! What the tests of the command share: a catalog directory with manifests, and the command.
#![allow(dead_code, unused_imports)]

/// The library's own test helpers, which build releases without an import.
#[path = "../../../geogenius/tests/support/mod.rs"]
pub mod library;

#[path = "../../../geogenius/tests/support/cached.rs"]
mod cached;

pub use library::registry::execute_file as execute;

use geogenius::catalog::Catalog;
use geogenius::ids::RunId;
use geogenius::store::layout::Layout;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant, SystemTime};
use tempfile::TempDir;

pub struct Site {
    pub dir: TempDir,
}

/// What a command printed and exited with.
pub struct Ran {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Ran {
    pub fn of(output: Output) -> Ran {
        let text = |bytes| String::from_utf8(bytes).unwrap();
        Ran {
            code: output.status.code().unwrap(),
            out: text(output.stdout),
            err: text(output.stderr),
        }
    }

    #[track_caller]
    pub fn exits(self, code: i32) -> Ran {
        assert_eq!(
            self.code, code,
            "stdout: {}\nstderr: {}",
            self.out, self.err
        );
        self
    }

    #[track_caller]
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.out).unwrap_or_else(|error| panic!("{error}: {}", self.out))
    }

    #[track_caller]
    pub fn says(self, part: &str) -> Ran {
        assert!(self.out.contains(part), "no {part:?} in: {}", self.out);
        self
    }

    #[track_caller]
    pub fn complains(self, part: &str) -> Ran {
        assert!(self.err.contains(part), "no {part:?} in: {}", self.err);
        self
    }
}

/// The command without any of the settings of whoever runs the tests.
pub fn bare() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_geogenius"));
    for name in ["GEOGENIUS_ROOT", "GEOGENIUS_MANIFESTS", "GEOGENIUS_CACHE"] {
        command.env_remove(name);
    }
    command
}

impl Site {
    pub fn new() -> Site {
        let site = Site {
            dir: TempDir::new().unwrap(),
        };
        std::fs::create_dir(site.manifests()).unwrap();
        site
    }

    pub fn root(&self) -> PathBuf {
        self.dir.path().join("root")
    }

    pub fn manifests(&self) -> PathBuf {
        self.dir.path().join("manifests")
    }

    /// The command on this catalog.
    pub fn command(&self, args: &str) -> Command {
        let mut command = bare();
        command
            .arg("--root")
            .arg(self.root())
            .arg("--manifests")
            .arg(self.manifests())
            .args(args.split_whitespace());
        command
    }

    pub fn run(&self, args: &str) -> Ran {
        Ran::of(self.command(args).output().unwrap())
    }

    pub fn catalog(&self) -> Catalog {
        Catalog::inspect(self.root()).unwrap()
    }

    /// Put a file in the cache and describe it as an artifact.
    pub fn artifact(&self, name: &str, format: &str, bytes: &[u8]) -> Value {
        cached::cached_artifact(&self.layout(), name, format, bytes)
    }

    pub fn write_manifest(&self, release: &str, artifact: Value) {
        self.write_document("demo", release, |document| {
            document["sources"][0]["artifacts"] = json!([artifact]);
        });
    }

    /// A manifest of one source, after `change`.
    pub fn write_document(&self, collection: &str, release: &str, change: impl FnOnce(&mut Value)) {
        let mut document = json!({
            "collection": collection, "release": release, "provider": "geojson",
            "authorities": [{"key": "census", "name": "Census"}],
            "area_types": [
                {"key": "state", "rank": 10}, {"key": "county", "rank": 20},
                {"key": "place", "rank": 30},
            ],
            "options": {
                "area_type": "county", "code_property": "id", "name_property": "name",
                "authority": "census",
            },
            "sources": [{
                "source_key": format!("{collection}:areas"), "provider": "geojson",
                "license": "CC0-1.0", "release_key": release,
            }],
        });
        change(&mut document);
        let dir = self.manifests().join(collection);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{release}.json")), document.to_string()).unwrap();
    }

    /// A manifest for one county that is a square, with its file in the cache.
    pub fn good(&self, release: &str) {
        let artifact = self.artifact("areas", "geojson", &square(release));
        self.write_manifest(release, artifact);
    }

    /// Import and publish the release.
    pub fn publish(&self, release: &str) {
        self.good(release);
        let args = format!("import --collection demo --release {release} --publish");
        self.run(&args).exits(0);
    }

    /// Import and publish releases without the command, which is quicker.
    pub fn serve(&self, spec: &library::fixture::Spec, releases: &[&str]) {
        let catalog = Catalog::open(self.root()).unwrap();
        for release in releases {
            library::fixture::complete(&catalog, "demo", release, spec, true);
        }
    }

    pub fn release(&self, release: &str) -> geogenius::catalog::ReleaseInfo {
        self.catalog().release("demo", release).unwrap().unwrap()
    }

    /// The latest run.
    pub fn run_id(&self) -> RunId {
        self.catalog().runs(None).unwrap()[0].id
    }

    pub fn layout(&self) -> Layout {
        Layout::new(self.root()).unwrap()
    }

    pub fn is_let_go(&self, run_id: &RunId) -> bool {
        library::is_let_go(&self.layout(), run_id)
    }

    /// For what a killed or dropped importer held: another test that is starting a process, and
    /// Windows, can keep a lock for a moment longer.
    pub fn wait_until_free(&self, run_id: &RunId) {
        library::wait_until_free(&self.layout().lock_path(run_id));
    }

    /// Everything below the catalog's directory: path, time of the last change, and contents.
    pub fn everything(&self) -> Vec<(PathBuf, SystemTime, Vec<u8>)> {
        let mut paths = library::registry::listing(&self.root());
        paths.push(self.root());
        let entry = |path: PathBuf| {
            let changed = path.metadata().unwrap().modified().unwrap();
            let bytes = if path.is_file() {
                std::fs::read(&path).unwrap()
            } else {
                Vec::new()
            };
            (path, changed, bytes)
        };
        paths.into_iter().map(entry).collect()
    }
}

/// One county whose name has the release in it, so that each release has other bytes.
pub fn square(release: &str) -> Vec<u8> {
    let ring = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.0, 0.0]];
    json!({
        "type": "FeatureCollection",
        "features": [{
            "type": "Feature",
            "properties": {"id": "001", "name": format!("County of {release}")},
            "geometry": {"type": "Polygon", "coordinates": [ring]},
        }],
    })
    .to_string()
    .into_bytes()
}

pub fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "waited for {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
