use super::status::progress_text;
use crate::Context;
use crate::output::{Failure, note, retry_hint};
use clap::{Args, ValueEnum};
use geogenius::catalog::{CandidateError, Catalog, RunInfo};
use geogenius::ids::RunId;
use geogenius::import::{
    ImportError, ImportEvent, ImportOptions, ImportRequest, Importer, ManifestSource,
};
use geogenius::provider::ShapefileMode;
use geogenius::store::layout::Layout;
use indicatif::ProgressBar;
use serde::Serialize;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

#[derive(Args)]
pub struct Import {
    #[arg(long, value_name = "KEY")]
    collection: String,
    #[arg(long, value_name = "KEY")]
    release: String,
    #[command(flatten)]
    pub settings: Settings,
}

#[derive(Args)]
pub struct Retry {
    /// The run that failed or was abandoned. Its release's manifest is read again
    #[arg(long, value_name = "ID")]
    run: RunId,
    #[command(flatten)]
    pub settings: Settings,
}

#[derive(Args)]
pub struct Settings {
    /// Another directory with manifests, looked in after those given before the command
    #[arg(id = "more_manifests", long = "manifests", value_name = "DIR")]
    pub more_manifests: Vec<PathBuf>,
    /// Publish the release when it is complete
    #[arg(long)]
    publish: bool,
    /// Threads that compute
    #[arg(long, value_name = "N")]
    threads: Option<usize>,
    /// Files to download at the same time
    #[arg(long, value_name = "N")]
    downloads: Option<usize>,
    /// How to read shapefiles: with this program, or with GDAL's ogr2ogr
    #[arg(long, value_name = "MODE")]
    shapefile_mode: Option<Mode>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Mode {
    Native,
    Ogr2ogr,
}

impl Settings {
    fn options(&self) -> ImportOptions {
        let mut options = ImportOptions::default();
        if let Some(threads) = self.threads {
            options.threads = threads;
        }
        if let Some(downloads) = self.downloads {
            options.max_concurrent_downloads = downloads;
        }
        match self.shapefile_mode {
            Some(Mode::Native) => options.shapefile_mode = ShapefileMode::Native,
            Some(Mode::Ogr2ogr) => options.shapefile_mode = ShapefileMode::Ogr2ogr,
            None => {}
        }
        options
    }
}

impl Import {
    pub fn run(self, ctx: &Context) -> Result<(), Failure> {
        let manifest = ManifestSource::Named {
            collection: self.collection,
            release: self.release,
        };
        import(ctx, manifest, None, &self.settings)
    }
}

impl Retry {
    pub fn run(self, ctx: &Context) -> Result<(), Failure> {
        // Not `inspect`, which cannot repair what a crash may have left.
        let run = ctx.open_existing()?.run(&self.run)?;
        let run = run.ok_or(CandidateError::NotFound)?;
        let manifest = ManifestSource::Named {
            collection: run.collection_key,
            release: run.release_key,
        };
        import(ctx, manifest, Some(self.run), &self.settings)
    }
}

#[derive(Serialize)]
struct Report {
    #[serde(flatten)]
    run: RunInfo,
    published: bool,
}

fn import(
    ctx: &Context,
    manifest: ManifestSource,
    retry: Option<RunId>,
    settings: &Settings,
) -> Result<(), Failure> {
    if ctx.manifest_dirs.is_empty() {
        return Err(Failure::usage(
            "a directory with manifests is required: --manifests <DIR> or GEOGENIUS_MANIFESTS",
        ));
    }
    // Before anything is registered, so that there is no run which Ctrl-C would leave behind.
    let cancel = crate::cancelled_by_ctrl_c()?;
    #[cfg(debug_assertions)]
    pause_for_test();

    let display = Display::new(&ctx.layout);
    let importer = Importer::builder(ctx.layout.clone())
        .manifest_dirs(ctx.manifest_dirs.clone())
        .providers(ctx.providers())
        .options(settings.options())
        .observer(display.observer())
        .build()?;
    let request = ImportRequest {
        manifest,
        publish: settings.publish,
    };
    let result = match &retry {
        None => importer.import_blocking(request, &cancel),
        Some(run_id) => importer.retry_blocking(run_id, request, &cancel),
    };
    drop(display);

    let (run, outcome) = match result {
        Ok(run) => (Some(run), Ok(())),
        Err(error) => {
            let (run, failure) = failure(error, cancel.is_cancelled());
            (run, Err(failure))
        }
    };
    // A failed run is a result too, and a program that asked for JSON can read it.
    if let Some(run) = run
        && (outcome.is_ok() || ctx.output.json)
    {
        let published = settings.publish && outcome.is_ok();
        ctx.output
            .show(&Report { run, published }, |report| completed(ctx, report))?;
    }
    outcome
}

fn completed(ctx: &Context, Report { run, published }: &Report) -> String {
    let (collection, release) = (&run.collection_key, &run.release_key);
    let state = if *published {
        "published".to_string()
    } else {
        format!(
            "not published\nto see what publishing it would do: geogenius --root {} \
             publish --collection {collection} --release {release}",
            quoted(&ctx.layout.root.display().to_string())
        )
    };
    format!(
        "run {} completed\nrelease {} ({collection}/{release}): {} areas, {state}",
        run.id, run.release_id, run.stage_metrics["verifying"]["area_count"],
    )
}

/// `text` as one argument for a shell.
fn quoted(text: &str) -> String {
    let plain =
        |c: char| c.is_alphanumeric() || "/._-:".contains(c) || (cfg!(windows) && c == '\\');
    if text.chars().all(plain) {
        text.into()
    } else if cfg!(windows) {
        format!("\"{text}\"")
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// What to say, and the run if its failure was recorded. `interrupted` is whether the user
/// asked for the import to stop.
fn failure(error: ImportError, interrupted: bool) -> (Option<RunInfo>, Failure) {
    let shown = error.to_string();
    match error {
        ImportError::Refused(refusal) => (None, refusal.into()),
        ImportError::Setup(error) => (None, error.into()),
        ImportError::Failed(run) => {
            let phase = run.progress["phase"].as_str();
            let during = phase.map_or(String::new(), |phase| format!(" while {phase}"));
            let reason = run.error.as_deref().unwrap_or("no reason was recorded");
            let hint = retry_hint(&run.id);
            let message = format!("import run {} failed{during}: {reason}{hint}", run.id);
            let failure = if interrupted && reason == geogenius::Error::Cancelled.to_string() {
                Failure::cancelled(message)
            } else {
                Failure::failed(message)
            };
            (Some(*run), failure)
        }
        ImportError::Unrecorded { run_id, .. } => {
            let (run, look) = match run_id {
                Some(id) => (format!("import run {id}"), format!(" --run {id}")),
                None => ("the import".into(), String::new()),
            };
            let failure = Failure::failed(format!(
                "{shown}\nthe outcome of {run} is unknown; to see what the catalog says of it: \
                 geogenius status{look}"
            ));
            (None, failure)
        }
    }
}

/// Shows on stderr what the import is doing: on a terminal in one line that changes, and
/// otherwise with a line for each phase.
struct Display {
    bar: Option<ProgressBar>,
    run: Arc<OnceLock<RunId>>,
    /// Ends the thread when dropped.
    watching: Option<(Sender<()>, JoinHandle<()>)>,
}

impl Display {
    fn new(layout: &Layout) -> Display {
        let run = Arc::new(OnceLock::new());
        if !std::io::stderr().is_terminal() {
            return Display {
                bar: None,
                run,
                watching: None,
            };
        }
        let bar = ProgressBar::new_spinner();
        bar.enable_steady_tick(Duration::from_millis(120));
        let (stop, stopped) = channel();
        let watcher = std::thread::spawn({
            let (bar, run, layout) = (bar.clone(), run.clone(), layout.clone());
            move || {
                while stopped.recv_timeout(Duration::from_secs(1)) == Err(RecvTimeoutError::Timeout)
                {
                    // Only for show: what cannot be read now may be a second later.
                    if let Some(id) = run.get()
                        && let Ok(catalog) = Catalog::inspect_with(layout.clone())
                        && let Ok(Some(info)) = catalog.run(id)
                        && !info.status.is_terminal()
                    {
                        bar.set_message(progress_text(&info));
                    }
                }
            }
        });
        Display {
            bar: Some(bar),
            run,
            watching: Some((stop, watcher)),
        }
    }

    fn observer(&self) -> geogenius::import::Observer {
        let (bar, run) = (self.bar.clone(), self.run.clone());
        Arc::new(move |event: &ImportEvent| {
            let text = match event {
                ImportEvent::Started {
                    run_id,
                    collection,
                    release,
                    attempt,
                } => {
                    let _ = run.set(*run_id);
                    let line = format!(
                        "importing {collection}/{release}: run {run_id}, attempt {attempt}"
                    );
                    match &bar {
                        Some(bar) => bar.println(line),
                        None => note(&line),
                    }
                    return;
                }
                ImportEvent::PhaseAdvanced { phase, .. } => phase.to_string(),
                // The command's result says how it ended.
                _ => return,
            };
            match &bar {
                Some(bar) => bar.set_message(text),
                None => note(&text),
            }
        })
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        if let Some((stop, watcher)) = self.watching.take() {
            drop(stop);
            let _ = watcher.join();
        }
        if let Some(bar) = &self.bar {
            bar.finish_and_clear();
        }
    }
}

/// Lets a test interrupt the command before it registers a run: wait until the file exists.
#[cfg(debug_assertions)]
fn pause_for_test() {
    if let Some(file) = std::env::var_os("GG_CLI_TEST_PAUSE_BEFORE_IMPORT") {
        note("paused");
        while !std::path::Path::new(&file).exists() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geogenius::import::Unrecorded;

    #[test]
    fn unrecorded_outcome_exits_1_and_says_the_outcome_is_unknown() {
        let id = RunId::new();
        for (run_id, look) in [
            (Some(id), format!("geogenius status --run {id}")),
            (None, "geogenius status".into()),
        ] {
            let error = ImportError::Unrecorded {
                run_id,
                state: Unrecorded::OutcomeUnknown,
                cause: "the disk is full".into(),
            };
            let (_, failure) = failure(error, true);
            assert_eq!(failure.code, 1);
            for part in ["the disk is full", "is unknown", &look] {
                assert!(failure.message.contains(part), "{}", failure.message);
            }
        }
    }

    #[test]
    fn a_path_is_quoted_when_a_shell_would_split_it() {
        assert_eq!(quoted("/srv/geo-1"), "/srv/geo-1");
        let expected = if cfg!(windows) {
            "\"/my geo\""
        } else {
            "'/my geo'"
        };
        assert_eq!(quoted("/my geo"), expected);
        #[cfg(unix)]
        assert_eq!(quoted("a'b$"), r"'a'\''b$'");
    }

    #[test]
    fn absent_flags_use_library_defaults() {
        let settings = |threads, downloads, shapefile_mode| Settings {
            more_manifests: Vec::new(),
            publish: false,
            threads,
            downloads,
            shapefile_mode,
        };
        let shown = |options: ImportOptions| format!("{options:?}");
        let absent = settings(None, None, None).options();
        assert_eq!(shown(absent), shown(ImportOptions::default()));
        let given = settings(Some(3), Some(5), Some(Mode::Ogr2ogr)).options();
        let expected = ImportOptions {
            threads: 3,
            max_concurrent_downloads: 5,
            shapefile_mode: ShapefileMode::Ogr2ogr,
            ..ImportOptions::default()
        };
        assert_eq!(shown(given), shown(expected));
    }
}
