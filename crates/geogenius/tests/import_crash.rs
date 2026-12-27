//! Imports that are killed, and processes that use one catalog at the same time.

mod importing;
mod support;

use geogenius::artifact::{Downloader, Observed};
use geogenius::catalog::{CandidateError, Catalog, GcPlan, RunInfo, RunStatus};
use geogenius::ids::RunId;
use geogenius::import::{CancellationToken, ImportError, ImportEvent, ImportRequest, Observer};
use geogenius::read::Filter;
use geogenius::test_hooks::set_crash_point;
use importing::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::pin::Pin;
use std::process::Child;
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::{child, registry};

/// `import|root|release|crash point|publish`, `race|root|release|name|publish`, `read|root`,
/// `gc|root` or `download|root`
#[test]
fn child_entry() {
    let Some(job) = child::job() else { return };
    if job == "ready" {
        return child::ready();
    }
    let parts: Vec<_> = job.split('|').collect();
    let site = Site::at(parts[1]);
    match parts[0] {
        "import" => {
            let point = parts[3].to_string();
            let observer = site.observer(move |event| {
                if let ImportEvent::Started { .. } = event {
                    set_crash_point(&point);
                    child::ready();
                }
            });
            go(&site, observer, wanted(&site, parts[2], parts[4] == "true")).unwrap();
        }
        "race" => race(&site, parts[2], parts[3], parts[4] == "true"),
        "read" => read_until_told(&site),
        "gc" => {
            site.catalog().gc().unwrap();
            child::ready();
        }
        "download" => {
            let importer = site.builder().downloader(Arc::new(Stuck)).build().unwrap();
            let _ = importer.import_blocking(remote(&site), &CancellationToken::new());
        }
        other => panic!("bad job {other}"),
    }
}

fn go(site: &Site, observer: Observer, request: ImportRequest) -> Result<RunInfo, ImportError> {
    let importer = site.builder().observer(observer).build().unwrap();
    importer.import_blocking(request, &CancellationToken::new())
}

/// The release that the tests here import, always the same but for its key.
fn wanted(site: &Site, release: &str, publish: bool) -> ImportRequest {
    let mut rows = small_world();
    rows.extend((0..600).map(|n| dot(&format!("1{n:04}"))));
    let request = site.rows(release, &rows);
    ImportRequest { publish, ..request }
}

fn retry(site: &Site, run_id: &RunId, request: ImportRequest) -> RunId {
    let importer = site.builder().build().unwrap();
    let run = importer.retry_blocking(run_id, request, &CancellationToken::new());
    run.unwrap().id
}

/// A site that serves "v1".
fn serving() -> Site {
    let site = Site::new();
    site.import(published(site.rows("v1", &small_world())))
        .unwrap();
    site
}

fn served(catalog: &Catalog) -> String {
    let published = catalog.published_release("demo").unwrap();
    published.unwrap().release_key
}

/// The only run of this release.
fn run_of(site: &Site, release: &str) -> RunInfo {
    let mut runs = site.catalog().runs(None).unwrap();
    runs.retain(|run| run.release_key == release);
    assert_eq!(runs.len(), 1);
    runs.remove(0)
}

fn import_job(site: &Site, point: &str, publish: bool) -> String {
    format!("import|{}|v2|{point}|{publish}", site.root().display())
}

fn undisturbed_digest() -> String {
    let site = Site::new();
    let run = site.import(wanted(&site, "v2", false)).unwrap();
    site.digest(&run.id)
}

fn succeeds(mut child: Child) {
    let status = child.wait().unwrap();
    assert!(status.success(), "a child ended with {status}");
}

fn wait_for(path: &Path) {
    let start = Instant::now();
    while !path.exists() {
        assert!(start.elapsed() < Duration::from_secs(20), "{path:?}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn kill_in_every_phase_then_retry() {
    let mut points = vec!["import.normalizing.mid_page".to_string()];
    for phase in [
        "downloading",
        "validating",
        "staging",
        "normalizing",
        "relating",
        "indexing",
        "verifying",
    ] {
        points.push(format!("import.{phase}.begin"));
        points.push(format!("import.{phase}.end"));
    }
    points.push("import.publishing.begin".into());
    let digest = &undisturbed_digest();
    for some in points.chunks(4) {
        std::thread::scope(|scope| {
            for point in some {
                scope.spawn(move || check_kill(point, digest));
            }
        });
    }
}

fn check_kill(point: &str, digest: &str) {
    let site = serving();
    child::run_until_crash(&import_job(&site, point, true));

    let catalog = site.catalog();
    let snapshot = catalog.snapshot().unwrap();
    let found = snapshot
        .areas_for_point(0.5, 0.5, &Filter::default())
        .unwrap();
    assert_eq!(found.len(), 2, "{point}");
    assert!(found.iter().all(|area| area.release_key == "v1"), "{point}");
    drop(snapshot);

    let killed = run_of(&site, "v2");
    assert!(killed.abandoned, "{point}");
    let request = wanted(&site, "v2", true);
    let refused = site.import(request.clone());
    let Err(ImportError::Refused(CandidateError::Abandoned { run_id })) = refused else {
        panic!("{point}: {refused:?}")
    };
    assert_eq!(run_id, killed.id, "{point}");
    let run_id = retry(&site, &run_id, request);
    assert_eq!(site.digest(&run_id), digest, "{point}");
    assert_eq!(served(&catalog), "v2", "{point}");

    assert_eq!(catalog.gc().unwrap(), GcPlan::default(), "{point}");
    let runs = catalog.runs(None).unwrap();
    assert_eq!(runs.len(), 3, "{point}");
    for run in runs {
        assert!(site.layout.lock_path(&run.id).exists(), "{point}");
        assert_eq!(site.layout.data_path(&run.id).exists(), run.id != killed.id);
    }
}

#[test]
fn kill_after_the_finish_commit_is_a_completed_release() {
    for point in ["finish.after_commit", "import.publishing.end"] {
        let site = serving();
        child::run_until_crash(&import_job(&site, point, true));
        let run = run_of(&site, "v2");
        assert_eq!((run.status, run.abandoned), (RunStatus::Completed, false));
        assert_eq!(served(&site.catalog()), "v2");
        let refused = site.import(wanted(&site, "v2", true));
        assert!(matches!(
            refused,
            Err(ImportError::Refused(CandidateError::Protected))
        ));
        // Its scratch files are all that is left to do.
        assert_eq!(site.catalog().gc().unwrap().work_dirs.len(), 1);
        site.wait_until_let_go(&run.id);
    }
}

#[test]
fn a_child_that_ends_as_soon_as_it_is_ready_counts_as_ready() {
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| (0..50).for_each(|_| succeeds(child::spawn("ready"))));
        }
    });
}

/// Kills spread over the time that an import takes, a little beyond it too.
#[test]
fn hard_kill_at_many_times() {
    const ROUNDS: u32 = 20;
    let digest = &undisturbed_digest();
    let site = Site::new();
    let child = child::spawn(&import_job(&site, "none", true));
    let start = Instant::now();
    succeeds(child);
    let whole = start.elapsed();
    let rounds: Vec<_> = (0..ROUNDS).collect();
    for some in rounds.chunks(4) {
        std::thread::scope(|scope| {
            for round in some {
                scope.spawn(move || check_hard_kill(whole * *round / (ROUNDS - 2), digest));
            }
        });
    }
}

fn check_hard_kill(delay: Duration, digest: &str) {
    let site = serving();
    let mut child = child::spawn(&import_job(&site, "none", true));
    std::thread::sleep(delay);
    // It may have ended by itself.
    let _ = child.kill();
    child.wait().unwrap();
    let run = run_of(&site, "v2");
    let run_id = if run.status == RunStatus::Completed {
        run.id
    } else {
        assert!(run.abandoned, "{delay:?}: {run:?}");
        assert_eq!(served(&site.catalog()), "v1", "{delay:?}");
        retry(&site, &run.id, wanted(&site, "v2", true))
    };
    assert_eq!(site.digest(&run_id), digest, "{delay:?}");
    assert_eq!(served(&site.catalog()), "v2", "{delay:?}");
}

/// Reads "v1" from one snapshot until the file `stop` is there.
fn read_until_told(site: &Site) {
    let snapshot = site.catalog().snapshot().unwrap();
    let stop = site.root().join("stop");
    let read = || {
        let found = snapshot
            .areas_for_point(0.5, 0.5, &Filter::default())
            .unwrap();
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|area| area.release_key == "v1"));
    };
    read();
    child::ready();
    while !stop.exists() {
        read();
    }
    read();
}

#[test]
fn reader_in_another_process_is_unaffected_by_import_and_retire() {
    let site = serving();
    let v1 = run_of(&site, "v1");
    let file = site.layout.data_path(&v1.id);
    let reader = child::spawn(&format!("read|{}", site.root().display()));
    site.import(wanted(&site, "v2", true)).unwrap();
    let catalog = site.catalog();
    catalog.retire_releases("demo", 1).unwrap();
    assert_eq!(catalog.gc().unwrap().in_use, [v1.id]);
    assert!(file.exists());
    std::fs::write(site.root().join("stop"), "").unwrap();
    succeeds(reader);
    catalog.gc().unwrap();
    assert!(!file.exists());
}

/// Import when the file `go` is there, and write how it ended to the file `name`. The one that
/// gets as far as staging waits there for the other to get as far or to end.
fn race(site: &Site, release: &str, name: &str, publish: bool) {
    let request = wanted(site, release, publish);
    let root = site.root().to_path_buf();
    let other = if name == "a" { "b" } else { "a" };
    let observer = site.observer({
        let (root, name) = (root.clone(), name.to_string());
        move |event| {
            if matches!(event, ImportEvent::PhaseAdvanced { phase, .. } if *phase == RunStatus::Staging)
            {
                std::fs::write(root.join(format!("{name}.staging")), "").unwrap();
                let start = Instant::now();
                let seen = |end: &str| root.join(format!("{other}{end}")).exists();
                while !seen(".staging") && !seen(".ended") {
                    assert!(start.elapsed() < Duration::from_secs(20));
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
    });
    child::ready();
    wait_for(&root.join("go"));
    let ended = match go(site, observer, request) {
        Ok(_) => "completed".to_string(),
        Err(ImportError::Refused(CandidateError::LiveImport { .. })) => "live".into(),
        Err(error) => error.to_string(),
    };
    std::fs::write(root.join(format!("{name}.tmp")), ended).unwrap();
    let (from, to) = (format!("{name}.tmp"), format!("{name}.ended"));
    std::fs::rename(root.join(from), root.join(to)).unwrap();
}

/// How the two ended, sorted.
fn race_between(site: &Site, releases: [&str; 2], publish: bool) -> Vec<String> {
    let root = site.root();
    let children = [("a", releases[0]), ("b", releases[1])].map(|(name, release)| {
        let job = format!("race|{}|{release}|{name}|{publish}", root.display());
        child::spawn(&job)
    });
    std::fs::write(root.join("go"), "").unwrap();
    children.into_iter().for_each(succeeds);
    let read = |name| std::fs::read_to_string(root.join(name)).unwrap();
    let mut ended = vec![read("a.ended"), read("b.ended")];
    ended.sort();
    ended
}

#[test]
fn two_processes_importing_the_same_release() {
    let site = Site::new();
    drop(site.catalog());
    assert_eq!(
        race_between(&site, ["v2", "v2"], false),
        ["completed", "live"]
    );
    assert_eq!(run_of(&site, "v2").status, RunStatus::Completed);
}

#[test]
fn two_processes_importing_different_releases_of_one_collection() {
    let site = Site::new();
    drop(site.catalog());
    let ended = race_between(&site, ["v2", "v3"], true);
    assert_eq!(ended, ["completed", "completed"]);
    let moves = "SELECT ifnull(f.release_key, '-') || ' ' || t.release_key AS v
        FROM publication_event e JOIN release t ON t.id = e.release_id
        LEFT JOIN release f ON f.id = e.previous_release_id ORDER BY e.sequence";
    let moves = registry::texts(site.root(), moves);
    let last = served(&site.catalog());
    let first = if last == "v2" { "v3" } else { "v2" };
    assert_eq!(moves, [format!("- {first}"), format!("{first} {last}")]);
}

#[test]
fn gc_in_another_process_during_an_import_deletes_nothing_of_it() {
    let site = Site::new();
    let layout = site.layout.clone();
    let observer = site.observer(move |event| {
        if let ImportEvent::PhaseAdvanced { phase, run_id, .. } = event
            && *phase == RunStatus::Normalizing
        {
            let before = registry::listing(&layout.work_dir(run_id));
            assert!(!before.is_empty());
            succeeds(child::spawn(&format!("gc|{}", layout.root.display())));
            assert_eq!(registry::listing(&layout.work_dir(run_id)), before);
        }
    });
    let run = go(&site, observer, wanted(&site, "v2", false)).unwrap();
    assert_eq!(site.digest(&run.id), undisturbed_digest());
}

/// Writes half a file and then nothing more.
struct Stuck;

impl Downloader for Stuck {
    fn download<'a>(
        &'a self,
        _: &'a str,
        destination: &'a Path,
        _: i64,
        _: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = geogenius::Result<Observed>> + Send + 'a>> {
        Box::pin(async move {
            std::fs::write(destination, b"half")?;
            child::ready();
            std::future::pending().await
        })
    }
}

/// A release of one file that must be downloaded and one that is in the cache.
fn remote(site: &Site) -> ImportRequest {
    let digest: String = Sha256::digest(b"half a file")
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let artifact: Value = json!({
        "logical_name": "far", "format": "lines", "url": "https://example.invalid/far",
        "sha256": digest, "bytes": 11,
    });
    let sources = vec![
        source("far", "script", vec![artifact]),
        site.script_source("near", &[dot("1")]),
    ];
    request(site.manifest("v2", sources))
}

#[test]
fn kill_during_download_leaves_no_partial_object_in_the_cache() {
    let site = Site::new();
    let mut child = child::spawn(&format!("download|{}", site.root().display()));
    child.kill().unwrap();
    child.wait().unwrap();
    let objects = registry::listing(&site.layout.cache.join("sha256"));
    let files: Vec<_> = objects.iter().filter(|path| path.is_file()).collect();
    assert!(!files.is_empty());
    for path in files {
        let digest = Sha256::digest(std::fs::read(path).unwrap());
        let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(path.file_name().unwrap().to_str(), Some(digest.as_str()));
    }
    let run = run_of(&site, "v2");
    assert!(run.abandoned);
}
