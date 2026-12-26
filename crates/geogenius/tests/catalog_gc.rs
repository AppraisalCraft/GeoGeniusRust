mod support;

use geogenius::Error;
use geogenius::catalog::{CandidateError, Catalog, GcPlan, ReleaseSelector, RunGuard, RunStatus};
use geogenius::ids::ReleaseId;
use geogenius::store::lock::try_lock_exclusive;
use geogenius::writer::ArtifactOrigin;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use support::fixture::{build, candidate, catalog, complete, small};
use support::{child, registry};

#[test]
fn child_entry() {
    let Some(job) = child::job() else { return };
    let (kind, root) = job.split_once('|').expect("kind|root");
    let catalog = Catalog::open(root).unwrap();
    let _held: Box<dyn std::any::Any> = match kind {
        "begin" => {
            let guard = catalog
                .begin_run(&candidate("demo", "child", &small()))
                .unwrap();
            leave_files(&catalog, &guard);
            Box::new(guard)
        }
        "pin" => Box::new(catalog.pin_published("demo").unwrap().unwrap()),
        "lock" => {
            let run_id = catalog
                .published_release("demo")
                .unwrap()
                .unwrap()
                .run_id
                .unwrap();
            Box::new(
                try_lock_exclusive(&catalog.layout().lock_path(&run_id))
                    .unwrap()
                    .unwrap(),
            )
        }
        other => panic!("unknown job {other}"),
    };
    child::ready();
    std::thread::sleep(Duration::from_secs(30));
}

fn spawn(kind: &str, dir: &tempfile::TempDir) -> Killed {
    Killed(child::spawn(&format!("{kind}|{}", dir.path().display())))
}

/// A child that dies with the test, even one that fails.
struct Killed(std::process::Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A finalized file and a work directory with something in it.
fn leave_files(catalog: &Catalog, guard: &RunGuard) -> (PathBuf, PathBuf) {
    build(catalog, guard, &small()).unwrap();
    std::fs::create_dir_all(guard.work_dir().join("artifacts")).unwrap();
    std::fs::write(guard.work_dir().join("artifacts/0"), "x").unwrap();
    (guard.release_path(), guard.work_dir())
}

fn begin(catalog: &Catalog, release: &str) -> RunGuard {
    catalog
        .begin_run(&candidate("demo", release, &small()))
        .unwrap()
}

fn free(catalog: &Catalog, guard: RunGuard) {
    let lock = catalog.layout().lock_path(guard.run_id());
    drop(guard);
    support::wait_until_free(&lock);
}

#[test]
fn pin_of_retired_release_is_release_retired() {
    let (_dir, catalog) = catalog();
    let r1 = complete(&catalog, "demo", "r1", &small(), true);
    let r2 = complete(&catalog, "demo", "r2", &small(), true);
    catalog.retire_releases("demo", 1).unwrap();
    assert!(matches!(
        catalog.pin_release(&r1.release_id),
        Err(Error::ReleaseRetired { release_id }) if release_id == r1.release_id
    ));
    let guard = begin(&catalog, "r3");
    assert!(matches!(
        catalog.pin_release(guard.release_id()),
        Err(Error::Constraint(_))
    ));
    assert!(matches!(
        catalog.pin_release(&ReleaseId::new()),
        Err(Error::NotFound(_))
    ));
    let pin = catalog.pin_published("demo").unwrap().unwrap();
    assert_eq!(pin.info().id, r2.release_id);
    assert!(pin.path().is_file());
    assert!(catalog.pin_published("nope").unwrap().is_none());
}

#[test]
fn pin_waits_for_no_registry_transaction() {
    let (dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &small(), true);
    let holder = spawn("lock", &dir);
    std::thread::scope(|scope| {
        let pinning = scope.spawn(|| catalog.pin_published("demo").unwrap().unwrap());
        std::thread::sleep(Duration::from_millis(200));
        assert!(!pinning.is_finished());
        // This catalog's own connection and another process's can both write meanwhile.
        let start = Instant::now();
        begin(&catalog, "r2");
        registry::execute(dir.path(), "UPDATE collection SET description = 'x'");
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(!pinning.is_finished());
        drop(holder);
        assert!(pinning.join().unwrap().path().is_file());
    });
}

#[test]
fn gc_removes_failed_leftovers_and_keeps_lock_files() {
    let (_dir, catalog) = catalog();
    let guard = begin(&catalog, "r1");
    let (file, work) = leave_files(&catalog, &guard);
    catalog.fail_run(&guard, "stopped").unwrap();
    let lock = catalog.layout().lock_path(guard.run_id());
    free(&catalog, guard);
    let done = catalog.gc().unwrap();
    assert_eq!(
        done,
        GcPlan {
            release_files: vec![file.clone()],
            work_dirs: vec![work.clone()],
            ..GcPlan::default()
        }
    );
    assert!(!file.exists() && !work.exists() && lock.exists());
    assert_eq!(catalog.gc().unwrap(), GcPlan::default());
}

#[test]
fn gc_records_an_abandoned_run_failed_then_removes_its_leftovers() {
    let (dir, catalog) = catalog();
    drop(spawn("begin", &dir));
    let run = catalog.runs(None).unwrap().remove(0);
    support::wait_until_free(&catalog.layout().lock_path(&run.id));
    let done = catalog.gc().unwrap();
    assert_eq!(done.abandoned_runs, [run.id]);
    assert_eq!((done.release_files.len(), done.work_dirs.len()), (1, 1));
    let run = catalog.run(&run.id).unwrap().unwrap();
    assert_eq!((run.status, run.abandoned), (RunStatus::Failed, false));
    assert_eq!(
        run.error.as_deref(),
        Some("executor process terminated before recording an outcome")
    );
}

#[test]
fn gc_skips_live_import_and_open_reader() {
    let (dir, catalog) = catalog();
    let importer = spawn("begin", &dir);
    let run = catalog.runs(None).unwrap().remove(0);
    let (file, work) = (
        catalog.layout().data_path(&run.id),
        catalog.layout().work_dir(&run.id),
    );
    let in_use = GcPlan {
        in_use: vec![run.id],
        ..GcPlan::default()
    };
    assert_eq!(catalog.plan_gc().unwrap(), in_use);
    assert_eq!(catalog.gc().unwrap(), in_use);
    assert!(file.exists() && work.exists());
    assert_eq!(
        catalog.run(&run.id).unwrap().unwrap().status,
        RunStatus::Verifying
    );
    drop(importer);
    support::wait_until_free(&catalog.layout().lock_path(&run.id));
    catalog.gc().unwrap();
    assert!(!file.exists() && !work.exists());

    for reader_in_another_process in [false, true] {
        let old = complete(
            &catalog,
            "demo",
            &format!("old{reader_in_another_process}"),
            &small(),
            true,
        );
        let file = catalog.layout().data_path(&old.run_id);
        let reader: Box<dyn std::any::Any> = if reader_in_another_process {
            Box::new(spawn("pin", &dir))
        } else {
            Box::new(catalog.pin_published("demo").unwrap().unwrap())
        };
        complete(
            &catalog,
            "demo",
            &format!("new{reader_in_another_process}"),
            &small(),
            true,
        );
        catalog.retire_releases("demo", 1).unwrap();
        assert_eq!(catalog.gc().unwrap().in_use, [old.run_id]);
        assert!(file.exists());
        drop(reader);
        support::wait_until_free(&catalog.layout().lock_path(&old.run_id));
        assert_eq!(
            catalog.gc().unwrap().release_files,
            std::slice::from_ref(&file)
        );
        assert!(!file.exists());
    }
}

#[test]
fn gc_removes_a_completed_runs_work_dir_and_keeps_its_file() {
    let (_dir, catalog) = catalog();
    let done = complete(&catalog, "demo", "r1", &small(), false);
    let work = catalog.layout().work_dir(&done.run_id);
    std::fs::create_dir_all(&work).unwrap();
    support::wait_until_free(&catalog.layout().lock_path(&done.run_id));
    assert_eq!(
        catalog.gc().unwrap(),
        GcPlan {
            work_dirs: vec![work.clone()],
            ..GcPlan::default()
        }
    );
    assert!(!work.exists());
    assert!(catalog.layout().data_path(&done.run_id).exists());
}

#[test]
fn gc_never_deletes_the_file_of_a_completed_unretired_release() {
    let (dir, catalog) = catalog();
    for (release, publish) in [("r1", true), ("r2", true), ("r3", false)] {
        complete(&catalog, "demo", release, &small(), publish);
    }
    let before = registry::listing(dir.path());
    assert_eq!(catalog.gc().unwrap(), GcPlan::default());
    assert_eq!(registry::listing(dir.path()), before);
}

#[test]
fn retire_deletes_unpinned_files_and_defers_pinned_ones() {
    let (_dir, catalog) = catalog();
    let runs: Vec<_> = ["r1", "r2", "r3"]
        .iter()
        .map(|release| complete(&catalog, "demo", release, &small(), true))
        .collect();
    let file = |i: usize| catalog.layout().data_path(&runs[i].run_id);
    support::wait_until_free(&catalog.layout().lock_path(&runs[0].run_id));
    let pin = catalog.pin_release(&runs[1].release_id).unwrap();
    let outcome = catalog.retire_releases("demo", 1).unwrap();
    assert_eq!(outcome.retired.len(), 2);
    assert_eq!(outcome.files_deleted, [file(0)]);
    assert_eq!(outcome.files_deferred, [file(1)]);
    assert!(!file(0).exists() && file(1).exists() && file(2).exists());
    drop(pin);
    support::wait_until_free(&catalog.layout().lock_path(&runs[1].run_id));
    assert_eq!(catalog.gc().unwrap().release_files, [file(1)]);
}

#[test]
fn unknown_files_in_data_dir_are_left_alone() {
    let (_dir, catalog) = catalog();
    let data = catalog.layout().root.join("data");
    let files = [
        data.join("notes.txt"),
        data.join("backup.ggr"),
        // Named like a run, but no run the registry knows.
        data.join("11111111-1111-4111-8111-111111111111.ggr"),
    ];
    for file in &files {
        std::fs::write(file, "x").unwrap();
    }
    assert_eq!(catalog.gc().unwrap(), GcPlan::default());
    assert!(files.iter().all(|file| file.exists()));
}

#[test]
fn plan_gc_deletes_nothing_and_matches_what_gc_then_does() {
    let (dir, catalog) = catalog();
    let failed = begin(&catalog, "failed");
    leave_files(&catalog, &failed);
    catalog.fail_run(&failed, "stopped").unwrap();
    free(&catalog, failed);
    let abandoned = begin(&catalog, "abandoned");
    leave_files(&catalog, &abandoned);
    free(&catalog, abandoned);
    let live = begin(&catalog, "live");
    leave_files(&catalog, &live);
    complete(&catalog, "demo", "kept", &small(), true);

    let before = (registry::dump(dir.path()), registry::listing(dir.path()));
    let plan = catalog.plan_gc().unwrap();
    assert_eq!(
        (registry::dump(dir.path()), registry::listing(dir.path())),
        before
    );
    assert_eq!((plan.release_files.len(), plan.work_dirs.len()), (2, 2));
    assert_eq!((plan.abandoned_runs.len(), plan.in_use.len()), (1, 1));
    assert_eq!(catalog.gc().unwrap(), plan);
}

#[test]
fn failed_run_under_cleanup_is_never_reported_live() {
    let (_dir, catalog) = catalog();
    let guard = begin(&catalog, "r1");
    let run_id = *guard.run_id();
    catalog.fail_run(&guard, "stopped").unwrap();
    free(&catalog, guard);
    let _cleaning = try_lock_exclusive(&catalog.layout().lock_path(&run_id))
        .unwrap()
        .unwrap();
    assert_eq!(
        catalog.run(&run_id).unwrap().unwrap().status,
        RunStatus::Failed
    );
    assert!(matches!(
        catalog.begin_run(&candidate("demo", "r1", &small())),
        Err(Error::Candidate(CandidateError::Failed { .. }))
    ));
}

#[test]
fn release_artifacts_lists_every_field() {
    let (_dir, catalog) = catalog();
    let mut spec = small();
    let mut first = spec.sources[0].artifacts[0].clone();
    first.logical_name = "a".into();
    first.url = Some("https://example.test/a".into());
    first.operator_supplied = false;
    first.required = false;
    first.cache_key = Some("k".into());
    first.sha256 = "bb".into();
    first.bytes = 7;
    spec.sources[0].artifacts.push(first);
    let done = complete(&catalog, "demo", "r1", &spec, false);
    let by_id = ReleaseSelector::Release(done.release_id);
    let published = ReleaseSelector::Published("demo".into());
    assert!(matches!(
        catalog.release_artifacts(&published),
        Err(Error::NotFound(_))
    ));

    let object = catalog.layout().cache_object_path("aa");
    std::fs::write(&object, "x").unwrap();
    let artifacts = catalog.release_artifacts(&by_id).unwrap();
    let names: Vec<_> = artifacts.iter().map(|a| a.logical_name.as_str()).collect();
    assert_eq!(names, ["a", "shapes"]);
    let a = &artifacts[0];
    assert_eq!(
        (a.source_key.as_str(), a.source_release_key.as_str()),
        ("src", "1")
    );
    assert_eq!(a.url.as_deref(), Some("https://example.test/a"));
    assert_eq!((a.operator_supplied, a.required), (false, false));
    assert_eq!(
        (a.format.as_str(), a.cache_key.as_deref()),
        ("geojson", Some("k"))
    );
    assert_eq!((a.expected_sha256.as_str(), a.expected_bytes), ("bb", 7));
    assert_eq!(
        (a.observed_sha256.as_deref(), a.observed_bytes),
        (Some("bb"), Some(7))
    );
    assert!(a.validated_at.is_some());
    assert_eq!(a.origin, Some(ArtifactOrigin::OperatorSupplied));
    assert_eq!(
        (&a.path, a.present),
        (&catalog.layout().cache_object_path("bb"), false)
    );
    let shapes = &artifacts[1];
    assert_eq!((shapes.operator_supplied, shapes.required), (true, true));
    assert_eq!((&shapes.path, shapes.present), (&object, true));

    catalog.publish(&done.release_id).unwrap();
    assert_eq!(catalog.release_artifacts(&published).unwrap(), artifacts);

    // A release still being imported lists what it selected.
    let guard = begin(&catalog, "r2");
    let pending = catalog
        .release_artifacts(&ReleaseSelector::Release(*guard.release_id()))
        .unwrap();
    assert_eq!((pending.len(), pending[0].origin), (1, None));
}

#[test]
fn artifact_path_errors_when_the_cache_object_is_gone() {
    let (_dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &small(), true);
    let demo = ReleaseSelector::Published("demo".into());
    let object = catalog.layout().cache_object_path("aa");
    assert_eq!(
        catalog
            .artifact_path(&demo, "shapes")
            .unwrap_err()
            .to_string(),
        format!(
            "artifact shapes with sha256 aa is not in the cache at {}",
            object.display()
        )
    );
    std::fs::write(&object, "x").unwrap();
    assert_eq!(catalog.artifact_path(&demo, "shapes").unwrap(), object);
    assert!(matches!(
        catalog.artifact_path(&demo, "nope"),
        Err(Error::NotFound(_))
    ));
}
