//! What an import does, from registering the run to recording how it ended.

use super::{
    ImportError, ImportEvent, ImportRequest, ManifestSource, Progress, Shared, Unrecorded,
};
use crate::artifact::{CancellationToken, ResolveMetrics, ResolveRequest, Resolved, resolve_all};
use crate::catalog::{Catalog, RunGuard, RunInfo, RunStatus};
use crate::error::{Error, Result};
use crate::ids::RunId;
use crate::manifest::Manifest;
use crate::provider::{
    Area, Emit, Normalized, Provider, ProviderError, Relations, StageContext, StagedRow,
};
use crate::relate::rebuild_measured;
use crate::staging::{Staging, StagingSink};
use crate::test_hooks::{crash_point, point};
use crate::writer::{
    AreaInput, BoundaryInput, BoundaryStats, CodeInput, NameInput, PreparedBoundary, ReleaseWriter,
    SourceRef, prepare_boundary,
};
use rayon::prelude::*;
use serde_json::{Map, Value, json};
use std::cell::Cell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How often progress is written to the registry within a phase.
const SAVE_INTERVAL: Duration = Duration::from_secs(1);

pub(super) struct EngineContext<'a> {
    pub shared: &'a Shared,
    pub request: ImportRequest,
    /// The failed run to try again.
    pub retry: Option<RunId>,
}

/// The whole import, on the thread that calls it. `started` is called once the run is
/// registered; an import that is refused returns without calling it.
pub(super) fn run(
    ctx: EngineContext<'_>,
    cancel: &CancellationToken,
    started: impl FnOnce(&RunInfo, &Arc<Mutex<Progress>>),
) -> std::result::Result<RunInfo, ImportError> {
    let (manifest, catalog, guard) = match caught(|| register(&ctx)) {
        Ok(registered) => registered,
        Err(Error::Candidate(refusal)) => return Err(ImportError::Refused(refusal)),
        Err(error) => return Err(ImportError::Setup(error)),
    };
    let run_id = *guard.run_id();
    let engine = Engine {
        shared: ctx.shared,
        publish: ctx.request.publish,
        manifest: &manifest,
        catalog: &catalog,
        cancel,
        run_id,
        progress: Arc::new(Mutex::new(Progress {
            run_id,
            phase: RunStatus::Pending,
            done: 0,
            total: None,
        })),
        saved: Cell::new(Instant::now()),
        begun: Cell::new(false),
    };
    let mut registered = None;
    let result = caught(|| {
        let run = registered.insert(engine.read_run()?);
        ctx.shared.observe(ImportEvent::Started {
            run_id,
            collection: manifest.collection().into(),
            release: manifest.release().into(),
            attempt: guard.attempt(),
        });
        started(run, &engine.progress);
        engine.work(&guard)
    });
    match (result, registered) {
        (Ok(()), Some(run)) => Ok(engine.completed(guard, run)),
        (Ok(()), None) => unreachable!("a run is read before its import begins"),
        (Err(error), _) => engine.failed(guard, &error),
    }
}

fn register(ctx: &EngineContext<'_>) -> Result<(Manifest, Catalog, RunGuard)> {
    let shared = ctx.shared;
    let manifest = match &ctx.request.manifest {
        ManifestSource::Named {
            collection,
            release,
        } => Manifest::load(
            collection,
            release,
            &shared.manifest_dirs,
            &shared.providers,
        )?,
        // It may have been checked against other providers.
        ManifestSource::Inline(manifest) => {
            Manifest::from_json(&manifest.to_json(), &shared.providers)?
        }
    };
    let catalog = Catalog::open_with(shared.layout.clone())?;
    let candidate = manifest.candidate();
    let guard = match &ctx.retry {
        None => catalog.begin_run(&candidate)?,
        Some(failed) => catalog.retry_run(failed, &candidate)?,
    };
    Ok((manifest, catalog, guard))
}

/// `f`, with a panic as an error.
fn caught<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|panic| {
        let message = panic
            .downcast_ref::<&str>()
            .map(|text| text.to_string())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "no message".into());
        Err(Error::Constraint(format!("the import panicked: {message}")))
    })
}

struct Engine<'a> {
    shared: &'a Shared,
    publish: bool,
    manifest: &'a Manifest,
    catalog: &'a Catalog,
    cancel: &'a CancellationToken,
    run_id: RunId,
    /// Locked only to copy it in or out.
    progress: Arc<Mutex<Progress>>,
    /// When progress was last written to the registry.
    saved: Cell<Instant>,
    /// Whether the first phase was entered.
    begun: Cell<bool>,
}

/// How a staged artifact is understood, and where its boundaries come from.
struct Origin {
    provider: Arc<dyn Provider>,
    provider_name: String,
    source: SourceRef,
}

/// The rows of a run, and what is known of them.
struct Staged {
    rows: Staging,
    about: About,
}

struct About {
    count: u64,
    /// Each artifact in the order it was read, with the number of rows staged after it.
    ends: Vec<(String, u64)>,
    /// By the logical names that providers asked for.
    origins: HashMap<String, Origin>,
}

impl About {
    fn origin(&self, row: &StagedRow) -> Result<&Origin> {
        self.origins.get(&row.artifact).ok_or_else(|| {
            Error::Constraint(format!(
                "staged row names artifact {:?}, which no provider in this run stages",
                row.artifact
            ))
        })
    }

    /// Names the row at this position in the order of staging, for an error.
    fn describe(&self, position: u64) -> String {
        let mut start = 0;
        for (artifact, end) in &self.ends {
            if position < *end {
                return format!("record {} of artifact {artifact}", position - start + 1);
            }
            start = *end;
        }
        format!("staged row {}", position + 1)
    }
}

/// Everything that one staged row becomes.
#[derive(Default)]
struct Described {
    areas: Vec<AreaInput>,
    names: Vec<NameInput>,
    codes: Vec<CodeInput>,
    boundaries: Vec<PreparedBoundary>,
    skipped: u64,
}

/// The shape that each area has so far. The writer keeps the last one it gets, so two different
/// ones would lose a part of the map without a word.
#[derive(Default)]
struct Shapes(HashMap<String, FirstShape>);

struct FirstShape {
    digest: u64,
    /// Of the row that gave it.
    position: u64,
}

impl Shapes {
    /// The same shape can come again: a source can have a record for each county that an area
    /// is in.
    fn check(&mut self, about: &About, position: u64, boundary: &PreparedBoundary) -> Result<()> {
        let mut hasher = DefaultHasher::new();
        boundary.geom().hash(&mut hasher);
        let digest = hasher.finish();
        let first = match self.0.entry(boundary.area_key().to_string()) {
            Entry::Vacant(entry) => {
                entry.insert(FirstShape { digest, position });
                return Ok(());
            }
            Entry::Occupied(entry) => entry.into_mut(),
        };
        if first.digest == digest {
            return Ok(());
        }
        Err(Error::Constraint(format!(
            "{} and {} have different boundaries but the same area key {}, and an area has only \
             one. Take the code from a field that is different for each of them",
            about.describe(first.position),
            about.describe(position),
            boundary.area_key()
        )))
    }
}

impl Engine<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    fn check(&self) -> Result<()> {
        if self.cancelled() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    fn read_run(&self) -> Result<RunInfo> {
        self.catalog
            .run(&self.run_id)?
            .ok_or_else(|| Error::NotFound(format!("import run {} does not exist", self.run_id)))
    }

    /// Every phase, up to the commit that completes the run.
    fn work(&self, guard: &RunGuard) -> Result<()> {
        std::fs::create_dir_all(guard.work_dir())?;
        let mut writer = ReleaseWriter::create(&guard.release_path(), &guard.meta())?;
        writer.declare(
            self.manifest.authorities(),
            self.manifest.area_types(),
            self.manifest.requires_geometry(),
        )?;
        writer.put_sources(self.manifest.sources())?;

        let mut metrics = Value::Null;
        let last = &mut metrics;
        let (resolved, counts) = self.phase(guard, RunStatus::Downloading, last, || {
            self.download(guard, &mut writer)
        })?;
        self.phase(guard, RunStatus::Validating, last, || {
            let metrics = json!({
                "required": counts.required, "optional_missing": counts.optional_missing,
            });
            Ok(((), metrics))
        })?;
        let mut staged = self.phase(guard, RunStatus::Staging, last, || {
            let staged = self.stage(guard, &resolved)?;
            let metrics = json!({"staged": staged.about.count});
            Ok((staged, metrics))
        })?;
        self.phase(guard, RunStatus::Normalizing, last, || {
            Ok(((), self.normalize(guard, &mut staged, &mut writer)?))
        })?;
        self.phase(guard, RunStatus::Relating, last, || {
            Ok(((), self.relate(guard, &mut staged, &mut writer)?))
        })?;
        drop(staged);
        let finalized = self.phase(guard, RunStatus::Indexing, last, || {
            Ok((writer.finalize()?, json!({})))
        })?;
        let checked = self.phase(guard, RunStatus::Verifying, last, || {
            let (catalog, pool) = (self.catalog, &self.shared.pool);
            let checked = pool.install(|| catalog.check_finalized(guard, finalized))?;
            let report = checked.report();
            let metrics = json!({
                "area_count": report.area_count, "boundary_count": report.boundary_count,
            });
            Ok((checked, metrics))
        })?;
        self.check()?;
        let finish = |metrics, publish| {
            let cancelled = || self.cancel.is_cancelled();
            self.catalog
                .finish_checked(guard, &checked, metrics, publish, &cancelled)
        };
        if !self.publish {
            finish(metrics, false)?;
            return Ok(());
        }
        self.phase(guard, RunStatus::Publishing, last, || {
            Ok((finish(json!({}), true)?, json!({})))
        })?;
        Ok(())
    }

    /// Enter a phase and do its work. `last` has the metrics of the phase before, and then
    /// those of this one.
    fn phase<T>(
        &self,
        guard: &RunGuard,
        phase: RunStatus,
        last: &mut Value,
        work: impl FnOnce() -> Result<(T, Value)>,
    ) -> Result<T> {
        let (span, begin, end) = named(phase, &self.run_id);
        let _in_span = span.entered();
        self.check()?;
        self.catalog.advance_run(guard, phase, last.clone())?;
        self.begun.set(true);
        self.show(phase, 0, None);
        self.save(guard);
        self.shared.observe(ImportEvent::PhaseAdvanced {
            run_id: self.run_id,
            phase,
            previous_metrics: last.take(),
        });
        crash_point(begin);
        point(begin);
        self.check()?;
        let (result, metrics) = work()?;
        *last = metrics;
        crash_point(end);
        Ok(result)
    }

    fn show(&self, phase: RunStatus, done: u64, total: Option<u64>) {
        let progress = Progress {
            run_id: self.run_id,
            phase,
            done,
            total,
        };
        *self.progress.lock().unwrap_or_else(PoisonError::into_inner) = progress;
    }

    /// Show how far the phase is, and write it down when that was not done for a while.
    fn advance(&self, guard: &RunGuard, phase: RunStatus, done: u64, total: Option<u64>) {
        self.show(phase, done, total);
        if self.saved.get().elapsed() >= SAVE_INTERVAL {
            self.save(guard);
        }
    }

    /// Only for those who watch, so an import goes on without it.
    fn save(&self, guard: &RunGuard) {
        let progress = *self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        let progress = json!({
            "phase": progress.phase.as_str(), "done": progress.done, "total": progress.total,
        });
        if let Err(error) = self.catalog.set_progress(guard, &progress) {
            tracing::warn!(run_id = %self.run_id, %error, "could not record progress");
        }
        self.saved.set(Instant::now());
    }

    fn download(
        &self,
        guard: &RunGuard,
        writer: &mut ReleaseWriter,
    ) -> Result<((Vec<Resolved>, ResolveMetrics), Value)> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(4)
            .build()?;
        let layout = &self.shared.layout;
        let request = ResolveRequest {
            manifest: self.manifest,
            cache: self.shared.cache.as_ref(),
            downloader: self.shared.downloader.clone(),
            destination: &|n| layout.artifact_copy_path(&self.run_id, n),
            max_concurrent: self.shared.options.max_concurrent_downloads,
            cancel: self.cancel,
        };
        let total = self.manifest.artifacts_in_order().len() as u64;
        let mut done = 0;
        let (resolved, counts) = resolve_all(&request, &runtime, &mut |artifact| {
            self.catalog.record_artifact(guard, &artifact.observation)?;
            writer.record_observations(std::slice::from_ref(&artifact.observation))?;
            done += 1;
            self.advance(guard, RunStatus::Downloading, done, Some(total));
            Ok(())
        })?;
        let metrics = json!({
            "artifacts": counts.artifacts, "downloaded": counts.downloaded,
            "cached": counts.cached, "bytes": counts.bytes,
        });
        Ok(((resolved, counts), metrics))
    }

    /// Ask each source's provider which of the source's artifacts it stages.
    fn origins(&self) -> Result<HashMap<String, Origin>> {
        let mut origins = HashMap::new();
        for source in self.manifest.sources() {
            let known = self.shared.providers.known(&source.provider);
            let provider = known.map_err(Error::Constraint)?;
            for name in provider.artifacts(&self.manifest.narrowed_to(source)) {
                if !source.artifacts.iter().any(|own| own.logical_name == name) {
                    return Err(Error::Constraint(format!(
                        "provider {:?} asks for artifact {name:?}, which source {:?} does not \
                         declare",
                        source.provider, source.source_key
                    )));
                }
                let origin = Origin {
                    provider: provider.clone(),
                    provider_name: source.provider.clone(),
                    source: SourceRef {
                        source_key: source.source_key.clone(),
                        release_key: source.release_key.clone(),
                    },
                };
                origins.insert(name, origin);
            }
        }
        Ok(origins)
    }

    fn stage(&self, guard: &RunGuard, resolved: &[Resolved]) -> Result<Staged> {
        let options = &self.shared.options;
        let work_dir = guard.work_dir();
        let cancel = self.cancel;
        let cancelled = || cancel.is_cancelled();
        let origins = self.origins()?;
        let mut staging = Staging::create(&self.shared.layout.staging_path(&self.run_id))?;
        let mut count = 0;
        let mut ends = Vec::new();
        for Resolved {
            logical_name, path, ..
        } in resolved
        {
            let Some(origin) = origins.get(logical_name) else {
                continue;
            };
            let (_, artifact) = self.manifest.artifact(logical_name).ok_or_else(|| {
                Error::NotFound(format!("the manifest has no artifact {logical_name}"))
            })?;
            let ctx = StageContext {
                artifact_path: path,
                work_dir: &work_dir,
                cancelled: &cancelled,
                shapefile_mode: options.shapefile_mode,
                max_feature_bytes: options.emit.max_feature_bytes,
                max_extract_bytes: options.max_extract_bytes,
            };
            let mut counted = Counted {
                sink: staging.sink(options.emit, &cancelled)?,
                engine: self,
                guard,
                count,
            };
            let mut source = File::open(path)?;
            let result =
                origin
                    .provider
                    .stage(self.manifest, artifact, &mut source, &mut counted, &ctx);
            // A provider can only say in its own words that it was stopped.
            self.check()?;
            result.map_err(|reason| {
                Error::Constraint(format!(
                    "provider {:?} could not stage artifact {logical_name}: {reason}",
                    origin.provider_name
                ))
            })?;
            let peak_bytes = counted.sink.peak_buffered_bytes();
            let rows = counted.sink.finish()?;
            tracing::debug!(artifact = %logical_name, rows, peak_bytes, "staged");
            count += rows;
            ends.push((logical_name.clone(), count));
            self.advance(guard, RunStatus::Staging, count, None);
        }
        let about = About {
            count,
            ends,
            origins,
        };
        Ok(Staged {
            rows: staging,
            about,
        })
    }

    /// Everything of a page is computed before anything of it is written, and it is written in
    /// one transaction.
    fn normalize(
        &self,
        guard: &RunGuard,
        staged: &mut Staged,
        writer: &mut ReleaseWriter,
    ) -> Result<Value> {
        let options = &self.shared.options;
        let Staged { rows, about } = staged;
        let manifest = self.manifest;
        let (mut areas, mut boundaries, mut skipped) = (0, 0, 0);
        let mut stats = BoundaryStats::default();
        let mut shapes = Shapes::default();
        let mut done = 0;
        for page in rows.pages(options.page_rows, options.page_bytes)? {
            let page = page?;
            let size = page.len() as u64;
            let described = self.compute(page, |index, row| {
                describe(manifest, about, done + index, &row)
            })?;
            let mut page = Described::default();
            for (position, mut row) in (done..).zip(described) {
                for boundary in &row.boundaries {
                    shapes.check(about, position, boundary)?;
                }
                page.areas.append(&mut row.areas);
                page.names.append(&mut row.names);
                page.codes.append(&mut row.codes);
                page.boundaries.append(&mut row.boundaries);
                page.skipped += row.skipped;
            }
            let written = writer.transaction(|writer| {
                writer.upsert_areas(&page.areas)?;
                crash_point("import.normalizing.mid_page");
                writer.put_names(&page.names)?;
                writer.put_codes(&page.codes)?;
                writer.put_boundaries(&page.boundaries)
            })?;
            areas += page.areas.len();
            boundaries += page.boundaries.len();
            skipped += page.skipped;
            stats.repaired += written.repaired;
            stats.display_repaired += written.display_repaired;
            stats.display_fell_back += written.display_fell_back;
            done += size;
            self.advance(guard, RunStatus::Normalizing, done, Some(about.count));
        }
        Ok(json!({
            "areas": areas, "boundaries": boundaries, "skipped": skipped,
            "repaired": stats.repaired, "display_repaired": stats.display_repaired,
            "display_fallback": stats.display_fell_back,
        }))
    }

    /// Measure relations when any provider asks for it, and then write what the rows assert,
    /// which replaces a measurement of the same two areas.
    fn relate(
        &self,
        guard: &RunGuard,
        staged: &mut Staged,
        writer: &mut ReleaseWriter,
    ) -> Result<Value> {
        let options = &self.shared.options;
        let Staged { rows, about } = staged;
        let manifest = self.manifest;
        let show = |done, parents: u64| {
            let total = Some(parents + about.count);
            self.advance(guard, RunStatus::Relating, done, total);
        };
        let mut metrics = Map::new();
        let mut done = 0;
        let measured = about
            .origins
            .values()
            .any(|origin| origin.provider.relations(manifest) == Relations::Rebuild);
        if measured {
            let cancel = self.cancel;
            let stats = rebuild_measured(
                writer,
                &self.shared.pool,
                &options.relate,
                &|| cancel.is_cancelled(),
                &mut |progress| show(progress.parents_done, progress.parents_total),
            )?;
            tracing::debug!(?stats, "measured relations");
            done = stats.parents;
            let relations = stats.contains + stats.mostly_contains + stats.overlaps;
            metrics.insert("relations".into(), json!(relations));
        }
        let parents = done;
        let mut asserted = 0;
        for page in rows.pages(options.page_rows, options.page_bytes)? {
            let page = page?;
            let size = page.len() as u64;
            let edges = self.compute(page, |_, row| {
                let origin = about.origin(&row)?;
                Ok(origin.provider.asserted_relations(manifest, &row))
            })?;
            let edges = edges.concat();
            writer.put_asserted_relations(&edges)?;
            asserted += edges.len();
            done += size;
            show(done, parents);
        }
        metrics.insert("asserted_relations".into(), json!(asserted));
        Ok(metrics.into())
    }

    /// `work` on every row of a page, in the pool. Results are in the order of the rows, and so
    /// is the error, when there are several.
    fn compute<T: Send>(
        &self,
        page: Vec<StagedRow>,
        work: impl Fn(u64, StagedRow) -> Result<T> + Sync,
    ) -> Result<Vec<T>> {
        self.check()?;
        let cancel = self.cancel;
        let results: Vec<Result<T>> = self.shared.pool.install(|| {
            page.into_par_iter()
                .enumerate()
                .map(|(index, row)| {
                    if cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    work(index as u64, row)
                })
                .collect()
        });
        self.check()?;
        results.into_iter().collect()
    }

    /// The run is committed as completed, and nothing after that can change it.
    fn completed(&self, guard: RunGuard, registered: RunInfo) -> RunInfo {
        let run = self.read_run().unwrap_or(RunInfo {
            status: RunStatus::Completed,
            ..registered
        });
        self.show(RunStatus::Completed, 0, None);
        self.release(guard);
        if self.publish {
            self.shared.observe(ImportEvent::Published {
                run_id: self.run_id,
                release_id: run.release_id,
            });
        }
        self.shared.observe(ImportEvent::Completed {
            run_id: self.run_id,
        });
        run
    }

    fn failed(&self, guard: RunGuard, error: &Error) -> std::result::Result<RunInfo, ImportError> {
        // Without the prefix that is for those who do not have the original error.
        let cause = match error {
            Error::OutcomeUnknown { cause, .. } => cause.clone(),
            error => error.to_string(),
        };
        point("import.fail.before_record");
        if let Err(error) = caught(|| self.catalog.fail_run(&guard, &cause)) {
            tracing::warn!(run_id = %self.run_id, %error, "could not record a failed import");
        }
        // Reading it back settles what an error alone does not: also a failed commit may have
        // been one.
        let result = match self.read_run() {
            Ok(run) if run.status == RunStatus::Completed => {
                return Ok(self.completed(guard, run));
            }
            Ok(run) if run.status == RunStatus::Failed => ImportError::Failed(Box::new(run)),
            _ => ImportError::Unrecorded {
                run_id: Some(self.run_id),
                state: if self.begun.get() {
                    Unrecorded::OutcomeUnknown
                } else {
                    Unrecorded::NotStarted
                },
                cause: cause.clone(),
            },
        };
        self.show(RunStatus::Failed, 0, None);
        self.release(guard);
        self.shared.observe(ImportEvent::Failed {
            run_id: self.run_id,
            error: cause,
        });
        Err(result)
    }

    /// Remove the run's scratch files, then let go of its lock. Whoever hears of the outcome
    /// after this can open the release, which waits for the lock. What cannot be removed is
    /// left for `gc`.
    fn release(&self, guard: RunGuard) {
        let _ = std::fs::remove_dir_all(guard.work_dir());
        drop(guard);
    }
}

/// What a row is, with its boundaries ready to be written.
fn describe(
    manifest: &Manifest,
    about: &About,
    position: u64,
    row: &StagedRow,
) -> Result<Described> {
    let origin = about.origin(row)?;
    let areas = match origin.provider.normalize(manifest, row) {
        Ok(Normalized::Skip) => {
            return Ok(Described {
                skipped: 1,
                ..Described::default()
            });
        }
        Ok(Normalized::One(area)) => vec![*area],
        Ok(Normalized::Many(areas)) => areas,
        Err(reason) => {
            return Err(Error::Constraint(format!(
                "provider {:?} could not normalize {}: {reason}",
                origin.provider_name,
                about.describe(position)
            )));
        }
    };
    let mut described = Described::default();
    for area in areas {
        let area_key = area.key();
        let Area {
            authority_key,
            area_type_key,
            code,
            centroid,
            geometry,
            names,
            codes,
            attributes,
        } = area;
        if let Some(geometry) = geometry {
            let prepared = prepare_boundary(&BoundaryInput {
                area_key: area_key.clone(),
                geometry,
                source: origin.source.clone(),
                valid_from: None,
                valid_to: None,
                source_properties: Map::new(),
            });
            described.boundaries.push(prepared.map_err(|error| {
                Error::Constraint(format!("{}: {error}", about.describe(position)))
            })?);
        }
        described
            .names
            .extend(names.into_iter().map(|name| NameInput {
                area_key: area_key.clone(),
                name: name.name,
                kind: name.kind,
                locale: name.locale,
            }));
        described
            .codes
            .extend(codes.into_iter().map(|code| CodeInput {
                area_key: area_key.clone(),
                code_type: code.code_type,
                code_value: code.code_value,
            }));
        described.areas.push(AreaInput {
            authority_key,
            area_type_key,
            code,
            centroid,
            attributes,
        });
    }
    Ok(described)
}

/// A phase's span and the names of its test points.
fn named(phase: RunStatus, run_id: &RunId) -> (tracing::Span, &'static str, &'static str) {
    macro_rules! phases {
        ($($status:ident $name:literal),*) => {
            match phase {
                $(RunStatus::$status => (
                    tracing::info_span!($name, %run_id),
                    concat!("import.", $name, ".begin"),
                    concat!("import.", $name, ".end"),
                ),)*
                RunStatus::Pending | RunStatus::Completed | RunStatus::Failed => {
                    unreachable!("{phase} is not a phase")
                }
            }
        };
    }
    phases!(
        Downloading "downloading",
        Validating "validating",
        Staging "staging",
        Normalizing "normalizing",
        Relating "relating",
        Indexing "indexing",
        Verifying "verifying",
        Publishing "publishing"
    )
}

/// Passes rows on to the staging database and shows how many there are.
struct Counted<'a, 'e> {
    sink: StagingSink<'a>,
    engine: &'a Engine<'e>,
    guard: &'a RunGuard,
    count: u64,
}

impl Emit for Counted<'_, '_> {
    fn emit(&mut self, rows: Vec<StagedRow>) -> std::result::Result<(), ProviderError> {
        self.count += rows.len() as u64;
        self.sink.emit(rows)?;
        self.engine
            .advance(self.guard, RunStatus::Staging, self.count, None);
        Ok(())
    }
}
