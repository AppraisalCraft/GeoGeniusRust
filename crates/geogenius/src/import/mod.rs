//! Importing a release: from a manifest to a finished file in the catalog.
//!
//! An import runs on a thread of its own, which is the only one that touches SQLite. It hands
//! the computing to the importer's thread pool and downloads with a runtime of its own, so it
//! never uses the caller's.

mod engine;
mod front;

pub use crate::artifact::CancellationToken;
pub use front::ImportHandle;

use crate::artifact::{Cache, DirCache, Downloader};
use crate::catalog::{CandidateError, RunInfo, RunStatus};
use crate::error::{Error, Result};
use crate::ids::{ReleaseId, RunId};
use crate::manifest::Manifest;
use crate::provider::{ProviderRegistry, ShapefileMode};
use crate::relate::RelateOptions;
use crate::staging::EmitLimits;
use crate::store::layout::Layout;
use crate::test_hooks::fail_point;
use engine::EngineContext;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Which manifest to import.
#[derive(Clone, Debug)]
// There is one for each import, so its size does not matter.
#[allow(clippy::large_enum_variant)]
pub enum ManifestSource {
    /// `<collection>/<release>.json` in one of the importer's manifest directories.
    Named { collection: String, release: String },
    /// Checked again with the importer's own providers.
    Inline(Manifest),
}

#[derive(Clone, Debug)]
pub struct ImportRequest {
    pub manifest: ManifestSource,
    /// Publish the release in the same step that completes it.
    pub publish: bool,
}

/// How much an import may do or hold at once.
#[derive(Clone, Debug)]
pub struct ImportOptions {
    /// Threads that compute. The import's own thread is not one of them.
    pub threads: usize,
    pub max_concurrent_downloads: usize,
    /// Staged rows that are normalized, and written, together.
    pub page_rows: usize,
    pub page_bytes: usize,
    pub emit: EmitLimits,
    /// For each archive.
    pub max_extract_bytes: u64,
    pub relate: RelateOptions,
    pub shapefile_mode: ShapefileMode,
}

impl Default for ImportOptions {
    fn default() -> Self {
        ImportOptions {
            threads: std::thread::available_parallelism().map_or(1, usize::from),
            max_concurrent_downloads: 2,
            page_rows: 500,
            page_bytes: 64 << 20,
            emit: EmitLimits::default(),
            max_extract_bytes: 16 << 30,
            relate: RelateOptions::default(),
            shapefile_mode: ShapefileMode::Native,
        }
    }
}

impl ImportOptions {
    pub fn validate(&self) -> Result<()> {
        self.emit.validate()?;
        for (name, zero) in [
            ("threads", self.threads == 0),
            (
                "max_concurrent_downloads",
                self.max_concurrent_downloads == 0,
            ),
            ("page_rows", self.page_rows == 0),
            ("page_bytes", self.page_bytes == 0),
            ("max_extract_bytes", self.max_extract_bytes == 0),
            ("relate.wave_bytes", self.relate.wave_bytes == 0),
            ("relate.chunk_bytes", self.relate.chunk_bytes == 0),
        ] {
            if zero {
                return Err(Error::InvalidArgument(format!("{name} must be positive")));
            }
        }
        Ok(())
    }
}

/// What happens to an import, in the order it happens.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ImportEvent {
    Started {
        run_id: RunId,
        collection: String,
        release: String,
        attempt: i32,
    },
    /// The run entered `phase`. `previous_metrics` belong to the phase before it, and are null
    /// for the first.
    PhaseAdvanced {
        run_id: RunId,
        phase: RunStatus,
        previous_metrics: serde_json::Value,
    },
    Published {
        run_id: RunId,
        release_id: ReleaseId,
    },
    Completed {
        run_id: RunId,
    },
    Failed {
        run_id: RunId,
        error: String,
    },
}

/// How far a run is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Progress {
    pub run_id: RunId,
    pub phase: RunStatus,
    /// Artifacts, rows or parents, depending on the phase.
    pub done: u64,
    pub total: Option<u64>,
}

/// What is known of a run whose failure could not be recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unrecorded {
    /// It was registered, and stopped before its first phase.
    NotStarted,
    /// The catalog may say anything of it once it can be read again.
    OutcomeUnknown,
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    /// Nothing was written.
    #[error(transparent)]
    Refused(#[from] CandidateError),
    /// The run is recorded as failed.
    #[error("import run {} failed: {}", .0.id, .0.error.as_deref().unwrap_or("no reason"))]
    Failed(Box<RunInfo>),
    /// The run ended because of `cause`, and the catalog could not be told.
    #[error("an import ended without a recorded outcome: {cause}")]
    Unrecorded {
        run_id: Option<RunId>,
        state: Unrecorded,
        cause: String,
    },
    /// No run was registered.
    #[error(transparent)]
    Setup(Error),
}

/// Called on the import's own thread, so the import waits for it. When the last event of a run
/// arrives its outcome is recorded and its release can be read.
pub type Observer = Arc<dyn Fn(&ImportEvent) + Send + Sync>;

/// Imports releases into one catalog. Clones share their settings and thread pool.
#[derive(Clone)]
pub struct Importer {
    shared: Arc<Shared>,
}

struct Shared {
    layout: Layout,
    manifest_dirs: Vec<PathBuf>,
    providers: ProviderRegistry,
    options: ImportOptions,
    cache: Arc<dyn Cache>,
    downloader: Option<Arc<dyn Downloader>>,
    observer: Option<Observer>,
    pool: rayon::ThreadPool,
}

pub struct ImporterBuilder {
    layout: Layout,
    manifest_dirs: Vec<PathBuf>,
    providers: ProviderRegistry,
    options: ImportOptions,
    cache: Option<Arc<dyn Cache>>,
    downloader: Option<Arc<dyn Downloader>>,
    observer: Option<Observer>,
}

impl ImporterBuilder {
    /// Where to look for named manifests, in this order.
    pub fn manifest_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.manifest_dirs = dirs;
        self
    }

    /// Instead of the providers that come with this library.
    pub fn providers(mut self, providers: ProviderRegistry) -> Self {
        self.providers = providers;
        self
    }

    pub fn options(mut self, options: ImportOptions) -> Self {
        self.options = options;
        self
    }

    /// Instead of the cache directory of the layout.
    pub fn cache(mut self, cache: Arc<dyn Cache>) -> Self {
        self.cache = Some(cache);
        self
    }

    /// Instead of the one that the feature `download` or `download-native-tls` brings.
    pub fn downloader(mut self, downloader: Arc<dyn Downloader>) -> Self {
        self.downloader = Some(downloader);
        self
    }

    pub fn observer(mut self, observer: Observer) -> Self {
        self.observer = Some(observer);
        self
    }

    pub fn build(self) -> Result<Importer> {
        self.options.validate()?;
        let downloader = match self.downloader {
            Some(downloader) => Some(downloader),
            None => default_downloader()?,
        };
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(self.options.threads)
            .thread_name(|index| format!("geogenius-{index}"))
            .build()
            .map_err(|error| Error::Io(std::io::Error::other(error)))?;
        let cache = self
            .cache
            .unwrap_or_else(|| Arc::new(DirCache::new(self.layout.cache.clone())));
        Ok(Importer {
            shared: Arc::new(Shared {
                layout: self.layout,
                manifest_dirs: self.manifest_dirs,
                providers: self.providers,
                options: self.options,
                cache,
                downloader,
                observer: self.observer,
                pool,
            }),
        })
    }
}

#[cfg(any(feature = "download", feature = "download-native-tls"))]
fn default_downloader() -> Result<Option<Arc<dyn Downloader>>> {
    use crate::artifact::http::{DownloadPolicy, HttpDownloader};
    let downloader = HttpDownloader::new(DownloadPolicy::default())?;
    Ok(Some(Arc::new(downloader)))
}

#[cfg(not(any(feature = "download", feature = "download-native-tls")))]
fn default_downloader() -> Result<Option<Arc<dyn Downloader>>> {
    Ok(None)
}

impl Importer {
    /// Import into the catalog of this layout, which is created when it does not exist.
    pub fn builder(layout: Layout) -> ImporterBuilder {
        ImporterBuilder {
            layout,
            manifest_dirs: Vec::new(),
            providers: ProviderRegistry::with_builtins(),
            options: ImportOptions::default(),
            cache: None,
            downloader: None,
            observer: None,
        }
    }

    /// Import a release and wait for the end. For callers without a Tokio runtime; it refuses
    /// to run within one.
    pub fn import_blocking(
        &self,
        request: ImportRequest,
        cancel: &CancellationToken,
    ) -> std::result::Result<RunInfo, ImportError> {
        self.block(request, None, cancel)
    }

    /// Try again a release whose latest run, this one, failed or was abandoned. Every phase
    /// runs again.
    pub fn retry_blocking(
        &self,
        failed_run_id: &RunId,
        request: ImportRequest,
        cancel: &CancellationToken,
    ) -> std::result::Result<RunInfo, ImportError> {
        self.block(request, Some(*failed_run_id), cancel)
    }

    fn block(
        &self,
        request: ImportRequest,
        retry: Option<RunId>,
        cancel: &CancellationToken,
    ) -> std::result::Result<RunInfo, ImportError> {
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(ImportError::Setup(Error::InvalidArgument(
                "a blocking import cannot run inside a Tokio runtime; use `start` or `retry`"
                    .into(),
            )));
        }
        let cancel = cancel.clone();
        let thread = self.spawn(request, retry, cancel, |_, _| {}, |outcome| outcome)?;
        thread.join().unwrap_or_else(|_| Err(lost()))
    }

    /// Start the import's thread. `started` is called once the run is registered, which it
    /// never is when the import is refused. `ended` is the last thing the thread does.
    fn spawn<T: Send + 'static>(
        &self,
        request: ImportRequest,
        retry: Option<RunId>,
        cancel: CancellationToken,
        started: impl FnOnce(&RunInfo, &Arc<Mutex<Progress>>) + Send + 'static,
        ended: impl FnOnce(std::result::Result<RunInfo, ImportError>) -> T + Send + 'static,
    ) -> std::result::Result<JoinHandle<T>, ImportError> {
        let shared = self.shared.clone();
        // A subscriber can be set for one thread only, and this work belongs to the caller's.
        let subscriber = tracing::dispatcher::get_default(Clone::clone);
        let work = move || {
            tracing::dispatcher::with_default(&subscriber, || {
                let ctx = EngineContext {
                    shared: &shared,
                    request,
                    retry,
                };
                ended(engine::run(ctx, &cancel, started))
            })
        };
        fail_point("import.thread.spawn")
            .and_then(|()| {
                std::thread::Builder::new()
                    .name("geogenius-import".into())
                    .spawn(work)
            })
            .map_err(|error| ImportError::Setup(error.into()))
    }
}

/// For a thread that ended without saying how.
fn lost() -> ImportError {
    ImportError::Unrecorded {
        run_id: None,
        state: Unrecorded::OutcomeUnknown,
        cause: "the import thread stopped".into(),
    }
}

impl Shared {
    /// Observers are told and never asked: one that panics does not stop the import.
    fn observe(&self, event: ImportEvent) {
        let Some(observer) = &self.observer else {
            return;
        };
        if catch_unwind(AssertUnwindSafe(|| observer(&event))).is_err() {
            tracing::warn!(?event, "an import observer panicked");
        }
    }
}
