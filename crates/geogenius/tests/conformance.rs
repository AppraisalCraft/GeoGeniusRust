//! The behaviour that the Elixir version's pgTAP suites assert, as data. The format is
//! described in `conformance/README.md`.

mod support;

use geo_types::{Geometry, LineString, Polygon};
use geogenius::Error;
use geogenius::catalog::{CandidateError, Catalog, ReleaseInfo, RunGuard, RunInfo};
use geogenius::geom::overlay::RelationType;
use geogenius::ids::ReleaseId;
use geogenius::read::{
    AreaMatch, CodeOptions, Filter, Limit, ResolveInput, SeededMatch, Snapshot, Strategy,
    TraverseOptions,
};
use geogenius::verify::inspect_release;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use support::fixture::{Spec, candidate, catalog, try_finish, with_note};
use support::{registry, vector_fixtures, wait_until_free};

// The file format. A name that is not here is an error, so a typo cannot pass silently.

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VectorFile {
    source: String,
    #[serde(default, deserialize_with = "steps")]
    setup: Vec<Step>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    line: u32,
    name: String,
    #[serde(default, deserialize_with = "steps")]
    steps: Vec<Step>,
    #[serde(default, deserialize_with = "call")]
    call: Option<Call>,
    expect: Expect,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    /// Do all of a run's work: the one in progress if there is one, else a new one.
    Complete {
        collection: String,
        release: String,
        fixture: String,
        #[serde(default)]
        note: String,
        #[serde(default)]
        publish: bool,
    },
    Begin {
        collection: String,
        release: String,
        fixture: String,
        #[serde(default)]
        note: String,
    },
    Fail {
        collection: String,
        release: String,
        error: String,
    },
    Retry {
        collection: String,
        release: String,
        /// The latest when absent.
        attempt: Option<i32>,
        fixture: String,
        #[serde(default)]
        note: String,
        /// The collection the manifest names, when it is not the run's.
        manifest_collection: Option<String>,
        manifest_release: Option<String>,
    },
    Publish {
        collection: String,
        release: String,
    },
    Rollback {
        collection: String,
    },
    Retire {
        collection: String,
        keep: u32,
    },
    Gc {},
}

enum Call {
    Read(Box<Read>),
    Lifecycle(Lifecycle),
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Read {
    AreasForPoint {
        lon: f64,
        lat: f64,
        #[serde(default)]
        filter: Where,
    },
    AreasForGeometry {
        ring: Vec<(f64, f64)>,
        #[serde(default)]
        filter: Where,
    },
    AreasNear {
        lon: f64,
        lat: f64,
        radius_m: f64,
        #[serde(default, deserialize_with = "limit")]
        limit: Limit,
        #[serde(default)]
        filter: Where,
    },
    SearchAreas {
        query: String,
        #[serde(default, deserialize_with = "limit")]
        limit: Limit,
        #[serde(default)]
        filter: Where,
    },
    AreasByCode {
        code_type: String,
        code_value: String,
        parent_area_key: Option<String>,
        parent_max_depth: Option<u32>,
        #[serde(default)]
        filter: Where,
    },
    AreasByCodeMany {
        code_type: String,
        seeds: Vec<String>,
        parent_area_key: Option<String>,
        parent_max_depth: Option<u32>,
        #[serde(default)]
        filter: Where,
    },
    ChildrenOf(Traversal),
    AncestorsOf(Traversal),
    RelatedAreas(Relatives),
    ChildrenOfMany(TraversalOfMany),
    AncestorsOfMany(TraversalOfMany),
    RelatedAreasMany(RelativesOfMany),
    Resolve {
        lon: Option<f64>,
        lat: Option<f64>,
        code_type: Option<String>,
        code_value: Option<String>,
        name: Option<String>,
        parent_area_key: Option<String>,
        radius_m: Option<f64>,
        strategies: Option<Vec<Strategy>>,
        #[serde(default)]
        filter: Where,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Traversal {
    area_key: String,
    #[serde(default)]
    classifications: Vec<String>,
    max_depth: Option<u32>,
    #[serde(default)]
    filter: Where,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TraversalOfMany {
    seeds: Vec<String>,
    #[serde(default)]
    classifications: Vec<String>,
    max_depth: Option<u32>,
    #[serde(default)]
    filter: Where,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Relatives {
    area_key: String,
    #[serde(default)]
    classifications: Vec<String>,
    #[serde(default)]
    filter: Where,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RelativesOfMany {
    seeds: Vec<String>,
    #[serde(default)]
    classifications: Vec<String>,
    #[serde(default)]
    filter: Where,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Where {
    collections: Vec<String>,
    types: Vec<String>,
    release: Option<Release>,
    include_retired: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    collection: String,
    release: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Lifecycle {
    PublishedRelease { collection: String },
    ReleaseAt { collection: String, as_of: String },
    Releases { collection: String },
    Runs { collection: String },
    InspectRelease { collection: String, release: String },
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Expect {
    count: Option<usize>,
    keys: Option<Vec<String>>,
    keys_unordered: Option<Vec<String>>,
    rows: Option<Vec<Map<String, Value>>>,
    numbers: Vec<Number>,
    error_contains: Option<String>,
    candidate_error: Option<String>,
    /// Null is an expectation too: no release at all.
    #[serde(deserialize_with = "present")]
    release: Option<Value>,
    #[serde(deserialize_with = "present")]
    previous: Option<Value>,
    retired: Option<Value>,
    events: Option<Value>,
    status: Option<Value>,
    failures: Option<Value>,
}

/// One number of the first row.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Number {
    field: String,
    gt: Option<f64>,
    gte: Option<f64>,
    approx: Option<f64>,
    class: Option<Class>,
    /// The area a coverage is a share of, for its absolute tolerance.
    denominator_m2: Option<f64>,
}

/// How far a number may be from PostGIS's: spec 8.5.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Class {
    Distance,
    Area,
    IntersectionArea,
    Coverage,
    Score,
}

/// `{"op": "publish", ...}` as serde's own `{"publish": {...}}`. Its internally tagged form
/// cannot read numbers when `serde_json` keeps their text.
fn tagged<T: DeserializeOwned>(value: Value, tag: &str) -> Result<T, serde_json::Error> {
    let Value::Object(mut fields) = value else {
        return Err(serde_json::Error::custom(format!("{value} is no object")));
    };
    let Some(Value::String(name)) = fields.remove(tag) else {
        return Err(serde_json::Error::custom(format!(
            "{fields:?} has no {tag}"
        )));
    };
    serde_json::from_value(json!({ name: fields }))
}

fn steps<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Step>, D::Error> {
    Vec::<Value>::deserialize(from)?
        .into_iter()
        .map(|step| tagged(step, "op").map_err(D::Error::custom))
        .collect()
}

fn call<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Call>, D::Error> {
    let value = Value::deserialize(from)?;
    if value.get("lifecycle").is_some() {
        tagged(value, "lifecycle").map(Call::Lifecycle)
    } else {
        tagged(value, "read").map(|read| Call::Read(Box::new(read)))
    }
    .map(Some)
    .map_err(D::Error::custom)
}

/// Absent is the default limit; null is none.
fn limit<'de, D: Deserializer<'de>>(from: D) -> Result<Limit, D::Error> {
    Ok(Option::<u32>::deserialize(from)?.map_or(Limit::None, Limit::At))
}

fn present<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(from).map(Some)
}

// The runner.

/// What a step or a call came to: rows, or named facts, or both.
#[derive(Default)]
struct Outcome {
    rows: Vec<Value>,
    facts: Map<String, Value>,
}

impl Outcome {
    fn facts(facts: Value) -> Outcome {
        let Value::Object(facts) = facts else {
            panic!("{facts} is no object")
        };
        Outcome {
            facts,
            ..Outcome::default()
        }
    }
}

/// `Err` is the library's refusal. A vector that makes no sense panics instead.
type Attempt = geogenius::Result<Outcome>;

struct World {
    dir: tempfile::TempDir,
    catalog: Catalog,
    /// The runs in progress, by collection and release.
    guards: BTreeMap<(String, String), RunGuard>,
}

impl World {
    fn new() -> World {
        let (dir, catalog) = catalog();
        World {
            dir,
            catalog,
            guards: BTreeMap::new(),
        }
    }

    fn state(&self) -> (Vec<String>, Vec<PathBuf>) {
        (
            registry::dump(self.dir.path()),
            registry::listing(self.dir.path()),
        )
    }

    /// Run a step. A refused candidate must leave the registry and every file as they were,
    /// and must name the latest run of the release if it names one.
    fn step(&mut self, step: &Step) -> Result<Attempt, String> {
        let before = self.state();
        let result = self.apply(step);
        if let (
            Err(Error::Candidate(error)),
            Step::Begin {
                collection,
                release,
                ..
            }
            | Step::Retry {
                collection,
                release,
                ..
            },
        ) = (&result, step)
        {
            if self.state() != before {
                return Err(format!("refused with {error}, but wrote something"));
            }
            if let CandidateError::LiveImport { run_id }
            | CandidateError::Abandoned { run_id }
            | CandidateError::Failed { run_id }
            | CandidateError::ManifestChanged { run_id } = error
                && *run_id != self.attempt(collection, release, None).id
            {
                return Err(format!("not the latest run: {error}"));
            }
        }
        Ok(result)
    }

    fn apply(&mut self, step: &Step) -> Attempt {
        match step {
            Step::Complete {
                collection,
                release,
                fixture,
                note,
                publish,
            } => {
                let spec = fixture_named(fixture);
                let key = (collection.clone(), release.clone());
                let guard = match self.guards.remove(&key) {
                    Some(guard) => guard,
                    None => self
                        .catalog
                        .begin_run(&with_note(candidate(collection, release, &spec), note))?,
                };
                match try_finish(&self.catalog, &guard, &spec, *publish) {
                    Ok(done) => Ok(Outcome::facts(json!({
                        "release": release,
                        "previous": self.key_of(done.previous_release_id)?,
                        "status": self.catalog.run(guard.run_id())?.unwrap().status.as_str(),
                    }))),
                    Err(error) => {
                        self.catalog.fail_run(&guard, &error.to_string())?;
                        Err(error)
                    }
                }
            }
            Step::Begin {
                collection,
                release,
                fixture,
                note,
            } => {
                let wanted = candidate(collection, release, &fixture_named(fixture));
                let guard = self.catalog.begin_run(&with_note(wanted, note))?;
                self.started(guard)
            }
            Step::Fail {
                collection,
                release,
                error,
            } => {
                let key = (collection.clone(), release.clone());
                let guard = self.guards.remove(&key).expect("no such run in progress");
                self.catalog.fail_run(&guard, error)?;
                let run_id = *guard.run_id();
                drop(guard);
                wait_until_free(&self.catalog.layout().lock_path(&run_id));
                let run = self.catalog.run(&run_id)?.unwrap();
                Ok(Outcome::facts(json!({
                    "release": release,
                    "status": run.status.as_str(),
                })))
            }
            Step::Retry {
                collection,
                release,
                attempt,
                fixture,
                note,
                manifest_collection,
                manifest_release,
            } => {
                let wanted = candidate(
                    manifest_collection.as_ref().unwrap_or(collection),
                    manifest_release.as_ref().unwrap_or(release),
                    &fixture_named(fixture),
                );
                let run = self.attempt(collection, release, *attempt).id;
                let guard = self.catalog.retry_run(&run, &with_note(wanted, note))?;
                self.started(guard)
            }
            Step::Publish {
                collection,
                release,
            } => {
                let id = self.release_id(collection, release);
                let outcome = self.catalog.publish(&id)?;
                Ok(Outcome::facts(json!({
                    "release": outcome.release.release_key,
                    "previous": outcome.previous.map(|r| r.release_key),
                })))
            }
            Step::Rollback { collection } => {
                let outcome = self.catalog.rollback(collection)?;
                Ok(Outcome::facts(json!({
                    "release": outcome.now.release_key,
                    "previous": outcome.was.release_key,
                })))
            }
            Step::Retire { collection, keep } => {
                let retired = self.catalog.retire_releases(collection, *keep)?.retired;
                let keys: Vec<_> = retired.into_iter().map(|r| r.release_key).collect();
                Ok(Outcome::facts(json!({ "retired": keys })))
            }
            Step::Gc {} => self.catalog.gc().map(|_| Outcome::default()),
        }
    }

    fn started(&mut self, guard: RunGuard) -> Attempt {
        let run = self.catalog.run(guard.run_id())?.unwrap();
        self.guards
            .insert((run.collection_key, run.release_key.clone()), guard);
        Ok(Outcome::facts(json!({
            "release": run.release_key,
            "status": run.status.as_str(),
        })))
    }

    /// One attempt at a release, or its latest.
    fn attempt(&self, collection: &str, release: &str, attempt: Option<i32>) -> RunInfo {
        self.catalog
            .runs(Some(collection))
            .unwrap()
            .into_iter()
            .filter(|run| run.release_key == release)
            .filter(|run| attempt.is_none_or(|wanted| run.attempt == wanted))
            .max_by_key(|run| run.attempt)
            .unwrap_or_else(|| panic!("no attempt {attempt:?} at {collection} {release}"))
    }

    fn release_id(&self, collection: &str, release: &str) -> ReleaseId {
        self.catalog
            .release(collection, release)
            .unwrap()
            .unwrap_or_else(|| panic!("no release {collection} {release}"))
            .id
    }

    fn key_of(&self, id: Option<ReleaseId>) -> geogenius::Result<Option<String>> {
        let Some(id) = id else { return Ok(None) };
        let text = registry::texts(
            self.dir.path(),
            &format!("SELECT release_key AS v FROM release WHERE id = '{id}'"),
        );
        Ok(text.into_iter().next())
    }

    fn call(&self, call: &Call) -> Attempt {
        match call {
            Call::Lifecycle(query) => self.lifecycle(query),
            Call::Read(read) => {
                let rows = self.read(&self.catalog.snapshot()?, read)?;
                Ok(Outcome {
                    rows,
                    ..Outcome::default()
                })
            }
        }
    }

    fn lifecycle(&self, query: &Lifecycle) -> Attempt {
        let release = |found: Option<ReleaseInfo>| {
            json!({
                "release": found.as_ref().map(|r| &r.release_key),
                "status": found.as_ref().map(|r| r.status.as_str()),
            })
        };
        Ok(match query {
            Lifecycle::PublishedRelease { collection } => {
                let mut facts = release(self.catalog.published_release(collection)?);
                // The library has no query for these two.
                let one = |sql: &str| {
                    registry::texts(self.dir.path(), &sql.replace("$collection", collection))
                };
                facts["previous"] = json!(
                    one("SELECT release_key AS v FROM publication
                         JOIN release ON release.id = previous_release_id
                         WHERE publication.collection_key = '$collection'")
                    .first()
                );
                facts["events"] = json!(one(
                    "SELECT kind || ' ' || release_key AS v FROM publication_event AS event
                     JOIN release ON release.id = release_id
                     WHERE event.collection_key = '$collection' ORDER BY sequence"
                ));
                Outcome::facts(facts)
            }
            Lifecycle::ReleaseAt { collection, as_of } => {
                Outcome::facts(release(self.catalog.release_at(collection, as_of)?))
            }
            Lifecycle::Releases { collection } => Outcome {
                rows: self
                    .catalog
                    .releases(collection)?
                    .into_iter()
                    .map(|r| {
                        json!({
                            "key": r.release_key,
                            "status": r.status.as_str(),
                            "retired": r.retired_at.is_some(),
                            "area_count": r.area_count,
                            "boundary_count": r.boundary_count,
                        })
                    })
                    .collect(),
                ..Outcome::default()
            },
            Lifecycle::Runs { collection } => Outcome {
                rows: self
                    .catalog
                    .runs(Some(collection))?
                    .into_iter()
                    .map(|run| {
                        json!({
                            "key": format!("{} {}", run.release_key, run.attempt),
                            "release": run.release_key,
                            "attempt": run.attempt,
                            "status": run.status.as_str(),
                            "abandoned": run.abandoned,
                            "error": run.error,
                        })
                    })
                    .collect(),
                ..Outcome::default()
            },
            Lifecycle::InspectRelease {
                collection,
                release,
            } => {
                let run = self.attempt(collection, release, None);
                let path = self.catalog.layout().data_path(&run.id);
                let report = inspect_release(&path)?.report;
                Outcome::facts(json!({
                    "release": release,
                    "status": run.status.as_str(),
                    "failures": report.failures,
                }))
            }
        })
    }

    fn filter(&self, filter: &Where) -> Filter {
        Filter {
            collections: filter.collections.clone(),
            types: filter.types.clone(),
            release: filter
                .release
                .as_ref()
                .map(|r| self.release_id(&r.collection, &r.release)),
            include_retired: filter.include_retired,
        }
    }

    fn read(&self, snapshot: &Snapshot, read: &Read) -> geogenius::Result<Vec<Value>> {
        let plain = |rows: Vec<AreaMatch>| rows.iter().map(area_row).collect();
        let seeded = |rows: Vec<SeededMatch>| {
            rows.iter()
                .map(|row| {
                    let mut value = area_row(&row.area);
                    value["seed_key"] = json!(row.seed_key);
                    value
                })
                .collect()
        };
        Ok(match read {
            Read::AreasForPoint { lon, lat, filter } => {
                plain(snapshot.areas_for_point(*lon, *lat, &self.filter(filter))?)
            }
            Read::AreasForGeometry { ring, filter } => {
                let ring = LineString::from(ring.clone());
                let shape = Geometry::Polygon(Polygon::new(ring, Vec::new()));
                plain(snapshot.areas_for_geometry(&shape, &self.filter(filter))?)
            }
            Read::AreasNear {
                lon,
                lat,
                radius_m,
                limit,
                filter,
            } => plain(snapshot.areas_near(*lon, *lat, *radius_m, *limit, &self.filter(filter))?),
            Read::SearchAreas {
                query,
                limit,
                filter,
            } => plain(snapshot.search_areas(query, *limit, &self.filter(filter))?),
            Read::AreasByCode {
                code_type,
                code_value,
                parent_area_key,
                parent_max_depth,
                filter,
            } => plain(snapshot.areas_by_code(
                code_type,
                code_value,
                &code_options(parent_area_key, *parent_max_depth),
                &self.filter(filter),
            )?),
            Read::AreasByCodeMany {
                code_type,
                seeds,
                parent_area_key,
                parent_max_depth,
                filter,
            } => seeded(snapshot.areas_by_code_many(
                code_type,
                seeds,
                &code_options(parent_area_key, *parent_max_depth),
                &self.filter(filter),
            )?),
            Read::ChildrenOf(t) => plain(snapshot.children_of(
                &t.area_key,
                &traverse(&t.classifications, t.max_depth),
                &self.filter(&t.filter),
            )?),
            Read::AncestorsOf(t) => plain(snapshot.ancestors_of(
                &t.area_key,
                &traverse(&t.classifications, t.max_depth),
                &self.filter(&t.filter),
            )?),
            Read::RelatedAreas(r) => plain(snapshot.related_areas(
                &r.area_key,
                &classes(&r.classifications),
                &self.filter(&r.filter),
            )?),
            Read::ChildrenOfMany(t) => seeded(snapshot.children_of_many(
                &t.seeds,
                &traverse(&t.classifications, t.max_depth),
                &self.filter(&t.filter),
            )?),
            Read::AncestorsOfMany(t) => seeded(snapshot.ancestors_of_many(
                &t.seeds,
                &traverse(&t.classifications, t.max_depth),
                &self.filter(&t.filter),
            )?),
            Read::RelatedAreasMany(r) => seeded(snapshot.related_areas_many(
                &r.seeds,
                &classes(&r.classifications),
                &self.filter(&r.filter),
            )?),
            Read::Resolve {
                lon,
                lat,
                code_type,
                code_value,
                name,
                parent_area_key,
                radius_m,
                strategies,
                filter,
            } => {
                let input = ResolveInput {
                    lon: *lon,
                    lat: *lat,
                    code_type: code_type.clone(),
                    code_value: code_value.clone(),
                    name: name.clone(),
                    parent_area_key: parent_area_key.clone(),
                    radius_m: *radius_m,
                    strategies: strategies.clone(),
                };
                plain(snapshot.resolve(&input, &self.filter(filter))?)
            }
        })
    }
}

fn fixture_named(name: &str) -> Spec {
    vector_fixtures::named(name).unwrap_or_else(|| panic!("no fixture {name}"))
}

fn code_options(parent: &Option<String>, depth: Option<u32>) -> CodeOptions {
    let mut options = CodeOptions {
        parent_area_key: parent.clone(),
        ..CodeOptions::default()
    };
    if let Some(depth) = depth {
        options.parent_max_depth = depth;
    }
    options
}

fn traverse(classifications: &[String], depth: Option<u32>) -> TraverseOptions {
    let mut options = TraverseOptions {
        classifications: classes(classifications),
        ..TraverseOptions::default()
    };
    if let Some(depth) = depth {
        options.max_depth = depth;
    }
    options
}

fn classes(names: &[String]) -> Vec<RelationType> {
    names
        .iter()
        .map(|name| name.parse().unwrap_or_else(|error| panic!("{error}")))
        .collect()
}

/// As a program gets it in JSON, and with the name that the vectors use for the area's key.
fn area_row(row: &AreaMatch) -> Value {
    let mut value = serde_json::to_value(row).unwrap();
    value["key"] = json!(row.area_key);
    value
}

fn candidate_error(error: &CandidateError) -> &'static str {
    match error {
        CandidateError::Protected => "protected",
        CandidateError::OrphanCandidate => "orphan_candidate",
        CandidateError::LiveImport { .. } => "live_import",
        CandidateError::Abandoned { .. } => "abandoned",
        CandidateError::Failed { .. } => "failed",
        CandidateError::ManifestChanged { .. } => "manifest_changed",
        CandidateError::SourceDefinitionChanged { .. } => "source_definition_changed",
        CandidateError::CandidateMismatch => "candidate_mismatch",
        CandidateError::NotFound => "not_found",
        CandidateError::NotLatestAttempt => "not_latest_attempt",
        CandidateError::NotFailed => "not_failed",
        other => panic!("{other:?}"),
    }
}

impl Number {
    fn check(&self, row: Option<&Value>) -> Result<(), String> {
        let found = row
            .and_then(|row| row.get(&self.field))
            .and_then(Value::as_f64)
            .ok_or_else(|| format!("no number {}", self.field))?;
        let ok = match (self.gt, self.gte, self.approx, self.class) {
            (Some(bound), None, None, None) => found > bound,
            (None, Some(bound), None, None) => found >= bound,
            (None, None, Some(wanted), Some(class)) => {
                (found - wanted).abs() <= self.tolerance(class, wanted.abs())?
            }
            _ => return Err(format!("{}: gt, gte or approx with class", self.field)),
        };
        if ok {
            Ok(())
        } else {
            Err(format!("{} is {found}", self.field))
        }
    }

    fn tolerance(&self, class: Class, wanted: f64) -> Result<f64, String> {
        Ok(match class {
            Class::Distance => (wanted * 1e-5).max(1.0),
            Class::Area => wanted * 1e-6,
            Class::IntersectionArea => (wanted * 1e-6).max(1.0),
            // Coverages are percentages.
            Class::Coverage => {
                let denominator = self
                    .denominator_m2
                    .ok_or_else(|| format!("{}: a coverage needs denominator_m2", self.field))?;
                (wanted * 1e-6).max(100.0 / denominator)
            }
            Class::Score => 1e-6,
        })
    }
}

impl Expect {
    fn wants_an_error(&self) -> bool {
        self.error_contains.is_some() || self.candidate_error.is_some()
    }

    fn check(&self, outcome: &Attempt) -> Result<(), String> {
        if self.wants_an_error()
            && (self.keys.is_some() || self.rows.is_some() || self.count.is_some())
        {
            return Err("an error and rows cannot both be expected".into());
        }
        let outcome = match outcome {
            Err(error) if !self.wants_an_error() => return Err(format!("failed: {error}")),
            Err(error) => {
                if let Some(text) = &self.error_contains
                    && !error.to_string().contains(text)
                {
                    return Err(format!("expected an error with {text:?}, got: {error}"));
                }
                let found = match error {
                    Error::Candidate(error) => Some(candidate_error(error)),
                    _ => None,
                };
                if self.candidate_error.is_some() && self.candidate_error.as_deref() != found {
                    return Err(format!(
                        "expected candidate error {:?}, got: {error}",
                        self.candidate_error
                    ));
                }
                return Ok(());
            }
            Ok(_) if self.wants_an_error() => return Err("expected an error, got none".into()),
            Ok(outcome) => outcome,
        };
        let mut checked = !self.numbers.is_empty();
        let keys: Vec<&str> = outcome
            .rows
            .iter()
            .map(|row| row["key"].as_str().unwrap())
            .collect();
        if let Some(count) = self.count {
            checked = true;
            if count != keys.len() {
                return Err(format!("expected {count} rows, got {keys:?}"));
            }
        }
        if let Some(wanted) = &self.keys {
            checked = true;
            if *wanted != keys {
                return Err(format!("expected {wanted:?} in order, got {keys:?}"));
            }
        }
        if let Some(wanted) = &self.keys_unordered {
            checked = true;
            let mut sorted = [wanted.iter().map(String::as_str).collect(), keys.clone()];
            sorted.iter_mut().for_each(|keys: &mut Vec<_>| keys.sort());
            if sorted[0] != sorted[1] {
                return Err(format!("expected {wanted:?} in any order, got {keys:?}"));
            }
        }
        if let Some(wanted) = &self.rows {
            checked = true;
            if wanted.len() != keys.len() {
                return Err(format!("expected {} rows, got {keys:?}", wanted.len()));
            }
            for (i, (wanted, found)) in wanted.iter().zip(&outcome.rows).enumerate() {
                same_fields(wanted, found.as_object().unwrap())
                    .map_err(|error| format!("row {i}: {error}"))?;
            }
        }
        for number in &self.numbers {
            number.check(outcome.rows.first())?;
        }
        let facts: Map<String, Value> = [
            ("release", &self.release),
            ("previous", &self.previous),
            ("retired", &self.retired),
            ("events", &self.events),
            ("status", &self.status),
            ("failures", &self.failures),
        ]
        .into_iter()
        .filter_map(|(name, value)| Some((name.to_string(), value.clone()?)))
        .collect();
        if !checked && facts.is_empty() {
            return Err("expects nothing".into());
        }
        same_fields(&facts, &outcome.facts)
    }
}

/// Every wanted field is there with its value.
fn same_fields(wanted: &Map<String, Value>, found: &Map<String, Value>) -> Result<(), String> {
    for (name, wanted) in wanted {
        match found.get(name) {
            None => return Err(format!("there is no field {name}")),
            Some(found) if found != wanted => {
                return Err(format!("{name}: expected {wanted}, got {found}"));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// Every failure, each with the source line it came from.
fn run(file: &VectorFile) -> Vec<String> {
    let mut world = World::new();
    for (i, step) in file.setup.iter().enumerate() {
        let error = match world.step(step) {
            Ok(Ok(_)) => continue,
            Ok(Err(error)) => error.to_string(),
            Err(error) => error,
        };
        return vec![format!("{}: setup step {i}: {error}", file.source)];
    }
    let mut failures = Vec::new();
    for case in &file.cases {
        if let Err(error) = check(&mut world, case) {
            failures.push(format!(
                "{}:{} {}: {error}",
                file.source, case.line, case.name
            ));
        }
    }
    failures
}

/// Run a case's steps, then judge its call, or its last step when it has no call.
fn check(world: &mut World, case: &Case) -> Result<(), String> {
    let mut last = None;
    for (i, step) in case.steps.iter().enumerate() {
        let outcome = world.step(step)?;
        let judged = case.call.is_none() && i + 1 == case.steps.len();
        if let (Err(error), false) = (&outcome, judged) {
            return Err(format!("step {i}: {error}"));
        }
        last = Some(outcome);
    }
    let outcome = match &case.call {
        Some(call) => world.call(call),
        None => last.ok_or("has neither a call nor a step")?,
    };
    case.expect.check(&outcome)
}

fn parse(text: &str) -> Result<VectorFile, String> {
    serde_json::from_str(text).map_err(|error| error.to_string())
}

fn conformance_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance")
}

/// Every vector file with its name, in name order.
fn vector_files() -> Vec<(String, VectorFile)> {
    let mut paths: Vec<_> = std::fs::read_dir(conformance_dir().join("vectors"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            let text = std::fs::read_to_string(&path).unwrap();
            let file = parse(&text).unwrap_or_else(|error| panic!("{name}: {error}"));
            (name, file)
        })
        .collect()
}

#[test]
fn conformance_vectors_pass() {
    let mut failures = Vec::new();
    for (name, file) in vector_files() {
        println!("{name}: {} cases", file.cases.len());
        failures.extend(run(&file));
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// A file with one release, `demo r1`, and these cases.
fn over_nested(cases: Value) -> VectorFile {
    let file = json!({
        "source": "test/pgtap/resolution/test_spatial.sql",
        "setup": [{
            "op": "complete", "collection": "demo", "release": "r1",
            "fixture": "two_families", "publish": true
        }],
        "cases": cases,
    });
    parse(&file.to_string()).unwrap()
}

#[test]
fn failing_vector_reports_its_origin() {
    let failures = run(&over_nested(json!([{
        "line": 7, "name": "an interior point matches both nested areas",
        "call": {"read": "areas_for_point", "lon": 0.25, "lat": 0.25},
        "expect": {"count": 99}
    }])));
    assert_eq!(failures.len(), 1);
    for part in [
        "test/pgtap/resolution/test_spatial.sql:7",
        "an interior point matches both nested areas",
        "expected 99 rows",
    ] {
        assert!(failures[0].contains(part), "{}", failures[0]);
    }
}

#[test]
fn steps_persist_across_cases_and_files_are_isolated() {
    let published = |line, release: Value| {
        json!({
            "line": line, "name": "published",
            "call": {"lifecycle": "published_release", "collection": "demo"},
            "expect": {"release": release}
        })
    };
    let mut second = published(1, json!("r2"));
    second["steps"] = json!([{
        "op": "complete", "collection": "demo", "release": "r2",
        "fixture": "nested", "publish": true
    }]);
    let file = over_nested(json!([second, published(2, json!("r2"))]));
    assert_eq!(run(&file), Vec::<String>::new());
    // The same file again starts from nothing, or r2 would be protected.
    assert_eq!(run(&file), Vec::<String>::new());
    let mut other = over_nested(json!([published(3, Value::Null)]));
    other.setup.clear();
    assert_eq!(run(&other), Vec::<String>::new());
}

#[test]
fn rows_expectation_checks_order_grouped_codes_and_seed_keys() {
    let (a, p) = ("demo_auth:outer:A", "demo_auth:outer:P");
    let (b, q) = ("demo_auth:inner:B", "demo_auth:inner:Q");
    let outcome = |expect: Value| {
        run(&over_nested(json!([{
            "line": 1, "name": "rows",
            "call": {"read": "children_of_many", "seeds": [a, p]},
            "expect": expect
        }])))
    };
    let both = json!([
        {"seed_key": a, "area_key": b, "name": "Bravo",
         "codes": {"fips": ["01001"], "postal": ["30309"]}},
        {"seed_key": p, "area_key": q, "codes": {}}
    ]);
    assert_eq!(outcome(json!({"rows": both, "keys": [b, q]})), [""; 0]);
    assert_eq!(outcome(json!({"keys_unordered": [q, b]})), [""; 0]);
    for (wrong, why) in [
        (json!({"rows": [both[1], both[0]]}), "row 0"),
        (json!({"rows": [both[0]]}), "expected 1 rows"),
        (json!({"keys": [q, b]}), "in order"),
        (json!({"keys_unordered": [b, b]}), "in any order"),
        (
            json!({"rows": [{"codes": {"fips": ["01001"]}}, {}]}),
            "codes",
        ),
        (json!({"rows": [{"seed_key": p}, {}]}), "seed_key"),
        (json!({"rows": [{"nmae": "Bravo"}, {}]}), "no field nmae"),
        (json!({"release": "r1"}), "no field release"),
        (json!({}), "expects nothing"),
        (json!({"error_contains": "x"}), "expected an error"),
    ] {
        let failures = outcome(wrong);
        assert!(failures[0].contains(why), "{failures:?}");
    }
}

#[test]
fn numbers_are_compared_within_their_class() {
    let near = |field: &str, value: f64, class: &str| -> Number {
        serde_json::from_value(json!({
            "field": field, "approx": value, "class": class, "denominator_m2": 1e9
        }))
        .unwrap()
    };
    let row = json!({"v": 1_000_000.0});
    for (class, inside, outside) in [
        ("distance", 1_000_009.0, 1_000_011.0),
        ("area", 1_000_000.9, 1_000_001.1),
        ("intersection_area", 1_000_000.9, 1_000_001.1),
        ("coverage", 1_000_000.9, 1_000_001.1),
        ("score", 1_000_000.000_000_9, 1_000_000.000_002),
    ] {
        assert_eq!(near("v", inside, class).check(Some(&row)), Ok(()));
        assert!(near("v", outside, class).check(Some(&row)).is_err());
    }
    assert!(near("w", 1.0, "score").check(Some(&row)).is_err());
}

#[test]
fn unknown_operation_or_field_in_a_vector_is_an_error() {
    let good = json!({
        "source": "x",
        "setup": [{"op": "retire", "collection": "demo", "keep": 1}],
        "cases": [{
            "line": 1, "name": "x",
            "call": {"read": "search_areas", "query": "x", "limit": 5, "filter": {"types": ["y"]}},
            "expect": {"count": 1, "numbers": [{"field": "score", "gt": 0.5}]}
        }]
    });
    assert!(parse(&good.to_string()).is_ok());
    let broken = |change: &dyn Fn(&mut Value)| {
        let mut file = good.clone();
        change(&mut file);
        parse(&file.to_string()).is_err()
    };
    let changes: [&dyn Fn(&mut Value); 12] = [
        &|f| f["sourec"] = json!("x"),
        &|f| f["setup"][0]["kep"] = json!(1),
        &|f| f["cases"][0]["lien"] = json!(1),
        &|f| f["cases"][0]["call"]["lmit"] = json!(1),
        &|f| f["cases"][0]["call"]["read"] = json!("search_area"),
        &|f| f["cases"][0]["call"] = json!({"lifecycle": "published", "collection": "demo"}),
        &|f| f["cases"][0]["call"]["filter"]["type"] = json!([]),
        &|f| f["cases"][0]["expect"]["cuont"] = json!(1),
        &|f| f["cases"][0]["expect"]["numbers"][0]["lt"] = json!(1),
        &|f| f["cases"][0]["expect"]["numbers"][0]["class"] = json!("length"),
        &|f| f["setup"][0] = json!({"collection": "demo", "keep": 1}),
        // Nothing edits a completed release.
        &|f| f["setup"][0] = json!({"op": "update", "collection": "demo", "release": "r1"}),
    ];
    for (i, change) in changes.iter().enumerate() {
        assert!(broken(change), "change {i} was accepted");
    }
}

/// `plan(N)` of every pgTAP file at commit 1ef4a47.
const PLANS: [(&str, usize); 34] = [
    ("catalog/test_identity.sql", 15),
    ("catalog/test_metadata_only.sql", 22),
    ("catalog/test_official_name.sql", 9),
    ("catalog/test_partition_index_propagation.sql", 5),
    ("catalog/test_release_schema.sql", 14),
    ("catalog/test_spatial_tables.sql", 11),
    ("import/test_attempt_execution.sql", 23),
    ("import/test_attempt_fencing.sql", 58),
    ("import/test_exact_attempt_artifacts.sql", 5),
    ("import/test_exact_registration.sql", 43),
    ("import/test_exact_retry.sql", 59),
    ("import/test_executor_identity_fencing.sql", 15),
    ("import/test_ingestion_writes.sql", 62),
    ("import/test_lifecycle_transitions.sql", 43),
    ("import/test_staging.sql", 37),
    ("import/test_state_machine.sql", 21),
    ("invariants/test_error_contracts.sql", 19),
    ("invariants/test_lifecycle_invariants.sql", 27),
    ("invariants/test_required_arguments.sql", 97),
    ("publication/test_lifecycle.sql", 10),
    ("read/test_hierarchy.sql", 10),
    ("read/test_published_views.sql", 23),
    ("read/test_release_views.sql", 27),
    ("read/test_result_limit.sql", 6),
    ("read/test_seeded_reads.sql", 14),
    ("resolution/test_cascade.sql", 16),
    ("resolution/test_lookup.sql", 10),
    ("resolution/test_parent_scoping.sql", 5),
    ("resolution/test_spatial.sql", 18),
    ("schema/test_install.sql", 40),
    ("write/test_boundary_display_geometry.sql", 11),
    ("write/test_set_boundary_writes.sql", 12),
    ("write/test_set_writes.sql", 21),
    ("write/test_upsert.sql", 10),
];

/// The names of every `#[test]` function in the workspace's Rust sources.
fn rust_tests() -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut pending = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("..")];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                let mut marked = false;
                for line in text.lines().map(str::trim) {
                    if line.starts_with("#[test]") || line.starts_with("#[tokio::test") {
                        marked = true;
                    } else if let Some((_, rest)) = line.split_once("fn ")
                        && marked
                    {
                        let end = rest.find('(').unwrap_or(rest.len());
                        names.insert(rest[..end].to_string());
                        marked = false;
                    }
                }
            }
        }
    }
    names
}

/// The numbers of the spec's sections.
fn spec_sections() -> BTreeSet<String> {
    let specs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/superpowers/specs");
    let path = specs.join("2026-12-26-geogenius-rust-design.md");
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|line| line.starts_with('#'))
        .filter_map(|line| line.trim_start_matches('#').split_whitespace().next())
        .map(|number| number.trim_end_matches('.').to_string())
        .collect()
}

#[test]
fn inventory_accounts_for_every_assertion() {
    assert_eq!(PLANS.iter().map(|(_, count)| count).sum::<usize>(), 818);
    let mut cases = BTreeSet::new();
    for (name, file) in vector_files() {
        for case in &file.cases {
            assert!(
                cases.insert((file.source.clone(), case.line.to_string())),
                "{name}: line {} twice",
                case.line
            );
        }
    }
    let (tests, sections) = (rust_tests(), spec_sections());
    let mut lines: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut totals: BTreeMap<&str, usize> = BTreeMap::new();
    let mut vectors = BTreeSet::new();
    let mut wrong = Vec::new();
    let text = std::fs::read_to_string(conformance_dir().join("inventory.tsv")).unwrap();
    for row in text.lines() {
        let [source, line, disposition] = row.split('\t').collect::<Vec<_>>()[..] else {
            panic!("not three columns: {row}")
        };
        if line != "*" && line.parse::<u32>().is_err() {
            wrong.push(format!("no line number: {row}"));
        }
        if !lines.entry(source.into()).or_default().insert(line.into()) {
            wrong.push(format!("line twice: {row}"));
        }
        let (kind, detail) = disposition.split_once(' ').unwrap_or((disposition, ""));
        let known = match kind {
            "vector" => {
                vectors.insert((source.to_string(), line.to_string()));
                detail.is_empty()
            }
            "rust-test" => tests.contains(detail),
            "differs" => sections.contains(detail),
            "not-ported" => !detail.trim().is_empty(),
            _ => false,
        };
        if !known {
            wrong.push(format!("bad disposition: {row}"));
        }
        *totals.entry(kind).or_default() += 1;
    }
    println!("{totals:?}");
    for (file, count) in PLANS {
        let found = lines
            .remove(&format!("test/pgtap/{file}"))
            .unwrap_or_default();
        if found.len() != count && !(found.len() == 1 && found.contains("*")) {
            wrong.push(format!(
                "{file}: {} rows for {count} assertions",
                found.len()
            ));
        }
        if found.len() > 1 && found.contains("*") {
            wrong.push(format!("{file}: * beside line numbers"));
        }
    }
    wrong.extend(
        lines
            .keys()
            .map(|file| format!("no such pgTAP file: {file}")),
    );
    for missing in vectors.difference(&cases) {
        wrong.push(format!("no case for the vector row {missing:?}"));
    }
    for extra in cases.difference(&vectors) {
        wrong.push(format!("no vector row for the case {extra:?}"));
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}
