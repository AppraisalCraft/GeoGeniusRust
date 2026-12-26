//! What the tests of imports share: a catalog directory, and a provider that does what the
//! lines of its artifacts say.
#![allow(dead_code)]

use diesel::prelude::*;
use diesel::sql_types::Text;
use geo_types::{Rect, coord};
use geogenius::artifact::{Cache, DirCache};
use geogenius::catalog::{Catalog, RunInfo, RunStatus};
use geogenius::ids::RunId;
use geogenius::import::{
    CancellationToken, ImportError, ImportEvent, ImportOptions, ImportRequest, Importer,
    ImporterBuilder, ManifestSource, Observer,
};
use geogenius::manifest::{Artifact, Manifest};
use geogenius::provider::{
    Area, ArtifactRead, Code, Emit, Name, Normalized, Provider, ProviderError, ProviderRegistry,
    Relations, StageContext, StagedRow,
};
use geogenius::store::layout::Layout;
use geogenius::verify::inspect_release;
use geogenius::writer::{AssertedRelation, NameKind};
use serde_json::{Map, Value, json};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// The provider `script`. An artifact is lines of JSON, and each line is a row:
/// `areas` (`type`, `code`, `rect`, `at`, `authority`, `codes`), `edges` (parent, child, type),
/// `as` (another artifact to name), `skip`, `fail`, `panic`, and `stage_fail`.
pub struct Script {
    pub relations: Relations,
    /// Leaves this artifact out of what it stages.
    pub ignored: Option<&'static str>,
    pub log: Mutex<Vec<String>>,
    /// Makes the next `validate_manifest` wait.
    pub hold: Mutex<Option<Receiver<()>>>,
}

impl Default for Script {
    fn default() -> Script {
        Script {
            relations: Relations::Rebuild,
            ignored: None,
            log: Mutex::default(),
            hold: Mutex::default(),
        }
    }
}

impl Script {
    fn note(&self, what: impl Into<String>) {
        let what = what.into();
        let thread = std::thread::current();
        let line = format!("{what} @{}", thread.name().unwrap_or("?"));
        self.log.lock().unwrap().push(line);
    }

    /// What was called, without the threads.
    pub fn calls(&self) -> Vec<String> {
        let log = self.log.lock().unwrap();
        let call = |line: &String| line.split(" @").next().unwrap().to_string();
        log.iter().map(call).collect()
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().into()
}

fn numbers(value: &Value) -> Option<Vec<f64>> {
    Some(
        value
            .as_array()?
            .iter()
            .map(|n| n.as_f64().unwrap())
            .collect(),
    )
}

fn described(area: &Value) -> Area {
    let code = text(&area["code"]);
    let codes = area["codes"].as_array().into_iter().flatten();
    Area {
        authority_key: area["authority"].as_str().unwrap_or("census").into(),
        area_type_key: text(&area["type"]),
        centroid: numbers(&area["at"]).map(|at| (at[0], at[1])),
        geometry: numbers(&area["rect"]).map(|r| {
            let rect = Rect::new(coord! {x: r[0], y: r[1]}, coord! {x: r[2], y: r[3]});
            rect.to_polygon().into()
        }),
        names: vec![Name {
            name: format!("Name of {code}"),
            kind: NameKind::Official,
            locale: None,
        }],
        codes: codes
            .map(|code| Code {
                code_type: text(&code[0]),
                code_value: text(&code[1]),
            })
            .collect(),
        attributes: Map::new(),
        code,
    }
}

impl Provider for Script {
    fn required_options(&self) -> &'static [&'static str] {
        self.note("required_options");
        &[]
    }

    fn validate_options(&self, _: &Map<String, Value>) -> Result<(), String> {
        self.note("validate_options");
        Ok(())
    }

    fn validate_manifest(&self, _: &Manifest) -> Result<(), String> {
        self.note("validate_manifest");
        let hold = self.hold.lock().unwrap().take();
        if let Some(hold) = hold {
            let _ = hold.recv();
        }
        Ok(())
    }

    fn artifacts(&self, manifest: &Manifest) -> Vec<String> {
        let names: Vec<_> = manifest
            .artifacts_in_order()
            .into_iter()
            .map(|(_, artifact)| artifact.logical_name.clone())
            .collect();
        self.note(format!("artifacts {}", names.join(",")));
        names
            .into_iter()
            .filter(|name| Some(name.as_str()) != self.ignored)
            .collect()
    }

    fn stage(
        &self,
        _: &Manifest,
        artifact: &Artifact,
        source: &mut dyn ArtifactRead,
        emit: &mut dyn Emit,
        _: &StageContext<'_>,
    ) -> Result<(), ProviderError> {
        self.note(format!("stage {}", artifact.logical_name));
        for line in BufReader::new(source).lines() {
            let payload: Map<String, Value> = serde_json::from_str(&line.unwrap()).unwrap();
            if let Some(reason) = payload.get("stage_fail") {
                return Err(text(reason).into());
            }
            let name = payload.get("as").map(text);
            emit.emit(vec![StagedRow {
                artifact: name.unwrap_or_else(|| artifact.logical_name.clone()),
                payload,
                geometry: None,
            }])?;
        }
        Ok(())
    }

    fn normalize(&self, _: &Manifest, row: &StagedRow) -> Result<Normalized, ProviderError> {
        self.note("normalize");
        if let Some(reason) = row.payload.get("fail") {
            return Err(text(reason).into());
        }
        if let Some(reason) = row.payload.get("panic") {
            panic!("{}", text(reason));
        }
        if row.payload.contains_key("skip") {
            return Ok(Normalized::Skip);
        }
        let areas = row.payload["areas"].as_array().unwrap();
        Ok(Normalized::Many(areas.iter().map(described).collect()))
    }

    fn relations(&self, _: &Manifest) -> Relations {
        self.note("relations");
        self.relations
    }

    fn asserted_relations(&self, _: &Manifest, row: &StagedRow) -> Vec<AssertedRelation> {
        self.note("asserted_relations");
        let edges = row.payload.get("edges").and_then(Value::as_array);
        edges
            .into_iter()
            .flatten()
            .map(|edge| AssertedRelation {
                parent_area_key: format!("census:{}", text(&edge[0])),
                child_area_key: format!("census:{}", text(&edge[1])),
                relation_type: text(&edge[2]).parse().unwrap(),
            })
            .collect()
    }
}

pub fn lines(rows: &[Value]) -> Vec<u8> {
    let rows: Vec<_> = rows.iter().map(Value::to_string).collect();
    rows.join("\n").into_bytes()
}

/// A row that is one area with a square boundary at a place of its own.
pub fn square(area_type: &str, code: &str, rect: [f64; 4]) -> Value {
    json!({"areas": [{"type": area_type, "code": code, "rect": rect}]})
}

/// A row that is one area at a point.
pub fn dot(code: &str) -> Value {
    json!({"areas": [{"type": "zip", "code": code, "at": [1.0, 1.0]}]})
}

/// A state, two counties in it, a place over the line between them, and a ZIP in one county.
pub fn small_world() -> Vec<Value> {
    vec![
        square("state", "AA", [0.0, 0.0, 4.0, 2.0]),
        square("county", "001", [0.0, 0.0, 2.0, 2.0]),
        square("county", "002", [2.0, 0.0, 4.0, 2.0]),
        square("place", "200", [1.5, 0.5, 2.5, 1.0]),
        json!({
            "areas": [{"type": "zip", "code": "00001", "at": [0.7, 0.7]}],
            "edges": [["county:001", "zip:00001", "contains"]],
        }),
    ]
}

/// A catalog directory with a cache, and the events of the imports into it.
pub struct Site {
    pub dir: TempDir,
    pub layout: Layout,
    pub script: Arc<Script>,
    pub events: Arc<Mutex<Vec<ImportEvent>>>,
}

impl Site {
    pub fn new() -> Site {
        Site::with(Script::default())
    }

    pub fn with(script: Script) -> Site {
        let dir = TempDir::new().unwrap();
        let layout = Layout::new(dir.path().join("root")).unwrap();
        Site {
            dir,
            layout,
            script: Arc::new(script),
            events: Arc::default(),
        }
    }

    /// Over a catalog directory that someone else made.
    pub fn at(root: impl AsRef<Path>) -> Site {
        Site {
            layout: Layout::new(root.as_ref()).unwrap(),
            ..Site::new()
        }
    }

    pub fn root(&self) -> &Path {
        &self.layout.root
    }

    pub fn catalog(&self) -> Catalog {
        Catalog::open_with(self.layout.clone()).unwrap()
    }

    pub fn providers(&self) -> ProviderRegistry {
        let mut providers = ProviderRegistry::with_builtins();
        providers.register("script", self.script.clone());
        providers
    }

    /// Put a file in the cache and describe it.
    pub fn artifact(&self, name: &str, format: &str, bytes: &[u8]) -> Value {
        let file = self.dir.path().join("incoming");
        std::fs::write(&file, bytes).unwrap();
        let cache = DirCache::new(self.layout.cache.clone());
        let added = cache.add(&file, &|| false).unwrap();
        json!({
            "logical_name": name, "format": format, "operator_supplied": true,
            "sha256": added.sha256, "bytes": added.bytes,
        })
    }

    pub fn script_source(&self, name: &str, rows: &[Value]) -> Value {
        source(
            name,
            "script",
            vec![self.artifact(name, "lines", &lines(rows))],
        )
    }

    pub fn manifest(&self, release: &str, sources: Vec<Value>) -> Manifest {
        Manifest::from_value(document(release, sources), &self.providers()).unwrap()
    }

    /// A release of one source, `world`, with these rows.
    pub fn rows(&self, release: &str, rows: &[Value]) -> ImportRequest {
        let mut source = self.script_source("world", rows);
        // Other rows are another release of the source.
        source["release_key"] = source["artifacts"][0]["sha256"].clone();
        request(self.manifest(release, vec![source]))
    }

    /// Records events. Add options, a downloader or another observer to it.
    pub fn builder(&self) -> ImporterBuilder {
        Importer::builder(self.layout.clone())
            .providers(self.providers())
            .observer(self.observer(|_| {}))
    }

    /// Records each event and then calls `then`, on the import's thread.
    pub fn observer(&self, then: impl Fn(&ImportEvent) + Send + Sync + 'static) -> Observer {
        let events = self.events.clone();
        Arc::new(move |event: &ImportEvent| {
            events.lock().unwrap().push(event.clone());
            then(event);
        })
    }

    /// An observer that stops the import where it enters `phase`, until the `Pause` lets it go.
    pub fn paused_at(&self, phase: RunStatus) -> (Observer, Pause) {
        let (tell_reached, reached) = channel();
        let (go, wait) = channel::<()>();
        let wait = Mutex::new(wait);
        let observer = self.observer(move |event| {
            if matches!(event, ImportEvent::PhaseAdvanced { phase: now, .. } if *now == phase) {
                let _ = tell_reached.send(());
                let _ = wait.lock().unwrap().recv();
            }
        });
        (observer, Pause { reached, go })
    }

    pub fn import(&self, request: ImportRequest) -> Result<RunInfo, ImportError> {
        let importer = self.builder().build().unwrap();
        importer.import_blocking(request, &CancellationToken::new())
    }

    pub fn import_with(
        &self,
        options: ImportOptions,
        request: ImportRequest,
    ) -> Result<RunInfo, ImportError> {
        let importer = self.builder().options(options).build().unwrap();
        importer.import_blocking(request, &CancellationToken::new())
    }

    /// Column `v` of a query on a run's release file.
    pub fn query(&self, run_id: &RunId, sql: &str) -> Vec<String> {
        query(&self.layout.data_path(run_id), sql)
    }

    /// Whether nothing is left of a run's scratch files and its lock can be taken.
    pub fn is_let_go(&self, run_id: &RunId) -> bool {
        !self.layout.work_dir(run_id).exists()
            && geogenius::store::lock::is_free(&self.layout.lock_path(run_id)).unwrap()
    }

    /// For runs that nobody waits for: once this is over, so is the run.
    pub fn wait_until_let_go(&self, run_id: &RunId) {
        let start = Instant::now();
        while !self.is_let_go(run_id) {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "the import goes on"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn run(&self, run_id: &RunId) -> RunInfo {
        self.catalog().run(run_id).unwrap().unwrap()
    }

    pub fn digest(&self, run_id: &RunId) -> String {
        let path = self.layout.data_path(run_id);
        inspect_release(&path).unwrap().structural_digest
    }

    /// The events in short, without the run they belong to.
    pub fn told(&self) -> Vec<String> {
        let events = self.events.lock().unwrap();
        let short = |event: &ImportEvent| match event {
            ImportEvent::Started { attempt, .. } => format!("started {attempt}"),
            ImportEvent::PhaseAdvanced { phase, .. } => phase.to_string(),
            ImportEvent::Published { .. } => "published".into(),
            ImportEvent::Completed { .. } => "completed".into(),
            ImportEvent::Failed { error, .. } => format!("failed: {error}"),
        };
        events.iter().map(short).collect()
    }
}

/// An import that stands still. Dropping this lets it go.
pub struct Pause {
    reached: Receiver<()>,
    go: Sender<()>,
}

impl Pause {
    pub fn wait(&self) {
        self.reached.recv_timeout(Duration::from_secs(20)).unwrap();
    }

    pub fn go(self) {
        self.go.send(()).unwrap();
    }
}

pub fn query(path: &Path, sql: &str) -> Vec<String> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        v: String,
    }
    let mut conn = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
    let rows: Vec<Row> = diesel::sql_query(sql).load(&mut conn).unwrap();
    rows.into_iter().map(|row| row.v).collect()
}

pub fn source(key: &str, provider: &str, artifacts: Vec<Value>) -> Value {
    json!({
        "source_key": key, "provider": provider, "license": "CC0-1.0",
        "release_key": format!("{key}-1"), "artifacts": artifacts,
    })
}

pub fn document(release: &str, sources: Vec<Value>) -> Value {
    json!({
        "collection": "demo", "release": release, "provider": "script",
        "authorities": [{"key": "census", "name": "Census"}],
        "area_types": [
            {"key": "state", "rank": 10},
            {"key": "county", "rank": 20, "requires_geometry": true},
            {"key": "place", "rank": 30},
            {"key": "zip", "rank": 40},
        ],
        "sources": sources,
        "options": {"area_type": "county", "code_property": "GEOID", "code_column": "GEOID"},
    })
}

pub fn request(manifest: Manifest) -> ImportRequest {
    ImportRequest {
        manifest: ManifestSource::Inline(manifest),
        publish: false,
    }
}

pub fn published(request: ImportRequest) -> ImportRequest {
    ImportRequest {
        publish: true,
        ..request
    }
}

pub fn failure(result: Result<RunInfo, ImportError>) -> RunInfo {
    match result {
        Err(ImportError::Failed(run)) => *run,
        other => panic!("expected a failed run, got {other:?}"),
    }
}

/// The reason that a run failed.
pub fn reason(result: Result<RunInfo, ImportError>) -> String {
    failure(result).error.unwrap()
}
