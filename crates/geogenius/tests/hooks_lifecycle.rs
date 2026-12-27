//! Crashes and interleavings, at the points named in `geogenius::test_hooks`.

mod support;

use geogenius::Error;
use geogenius::catalog::{Catalog, RunInfo, RunStatus};
use geogenius::test_hooks::{on, set_crash_point};
use geogenius::verify::inspect_release;
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use support::fixture::{Spec, advance_to, build, candidate, catalog, complete, small};
use support::{child, registry, wait_until_free};

/// `operation|root|crash point|publish`
#[test]
fn child_entry() {
    let Some(job) = child::job() else { return };
    let parts: Vec<_> = job.split('|').collect();
    let [operation, root, point, publish] = parts[..] else {
        panic!("bad job {job}")
    };
    let publish = publish == "true";
    let catalog = Catalog::open(root).unwrap();
    let wanted = candidate("demo", "r1", &small());
    match operation {
        "begin" => {
            set_crash_point(point);
            catalog.begin_run(&wanted).unwrap();
        }
        "finish" | "finish_large" => {
            let spec = if operation == "finish" {
                small()
            } else {
                large()
            };
            let guard = catalog.begin_run(&candidate("demo", "r1", &spec)).unwrap();
            std::fs::create_dir_all(guard.work_dir()).unwrap();
            let finalized = build(&catalog, &guard, &spec).unwrap();
            if publish {
                advance_to(&catalog, &guard, RunStatus::Publishing).unwrap();
            }
            set_crash_point(point);
            catalog
                .finish_run(&guard, finalized, json!({}), publish)
                .unwrap();
        }
        "fail" => {
            let guard = catalog.begin_run(&wanted).unwrap();
            build(&catalog, &guard, &small()).unwrap();
            set_crash_point(point);
            catalog.fail_run(&guard, "boom").unwrap();
        }
        "retry" => {
            let guard = catalog.begin_run(&wanted).unwrap();
            build(&catalog, &guard, &small()).unwrap();
            catalog.fail_run(&guard, "boom").unwrap();
            let run_id = *guard.run_id();
            drop(guard);
            set_crash_point(point);
            catalog.retry_run(&run_id, &wanted).unwrap();
        }
        "retire" => {
            set_crash_point(point);
            catalog.retire_releases("demo", 1).unwrap();
        }
        "gc" => {
            set_crash_point(point);
            catalog.gc().unwrap();
        }
        other => panic!("unknown operation {other}"),
    }
}

fn crash(operation: &str, root: &Path, point: &str, publish: bool) {
    child::run_until_crash(&format!("{operation}|{}|{point}|{publish}", root.display()));
}

/// Enough keys that claiming them overflows SQLite's page cache into the database file.
fn large() -> Spec {
    let mut spec = Spec::empty();
    let padding = "x".repeat(200);
    for i in 0..12_000 {
        spec.area("zip", &format!("{i:05}{padding}"), "Z").centroid = Some((1.0, 1.0));
    }
    spec.names.clear();
    spec
}

/// The runs at release r1, oldest first, once the dead child's locks are gone.
fn attempts(catalog: &Catalog) -> Vec<RunInfo> {
    let mut runs: Vec<_> = catalog
        .runs(Some("demo"))
        .unwrap()
        .into_iter()
        .filter(|run| run.release_key == "r1")
        .collect();
    runs.sort_by_key(|run| run.attempt);
    runs
}

#[test]
fn crash_matrix() {
    let cases = [
        ("begin", "begin.before_commit", false),
        ("begin", "begin.after_commit", false),
        ("finish", "finish.before_txn", false),
        ("finish", "finish.before_txn", true),
        ("finish", "finish.before_commit", false),
        ("finish", "finish.before_commit", true),
        ("finish", "finish.after_commit", false),
        ("finish", "finish.after_commit", true),
        ("fail", "fail.before_commit", false),
        ("fail", "fail.after_commit", false),
        ("retry", "retry.before_commit", false),
        ("retry", "retry.after_commit", false),
        ("retry", "retry.after_cleanup", false),
    ];
    std::thread::scope(|scope| {
        for (operation, point, publish) in cases {
            scope.spawn(move || check_crash(operation, point, publish));
        }
    });
}

fn check_crash(operation: &str, point: &str, publish: bool) {
    let label = format!("{point}, publish {publish}");
    let (dir, catalog) = catalog();
    let root = dir.path();
    // Something is published already, and must stay so unless the crash came after a publish.
    let before = complete(&catalog, "demo", "r0", &small(), true);
    drop(catalog);
    crash(operation, root, point, publish);

    let catalog = Catalog::open(root).unwrap();
    let runs = attempts(&catalog);
    let release = catalog.release("demo", "r1").unwrap();
    let now_published = catalog.published_release("demo").unwrap().unwrap().id;
    let events = registry::int(root, "SELECT count(*) AS v FROM publication_event");

    // In no case is only one of the run and its release completed.
    let completed = runs.iter().any(|run| run.status == RunStatus::Completed);
    assert_eq!(
        completed,
        release
            .as_ref()
            .is_some_and(|r| r.status == RunStatus::Completed),
        "{label}"
    );
    assert_eq!(completed, point == "finish.after_commit", "{label}");
    if completed && publish {
        assert_eq!(
            (now_published, events),
            (release.as_ref().unwrap().id, 2),
            "{label}"
        );
    } else {
        assert_eq!((now_published, events), (before.release_id, 1), "{label}");
    }

    match point {
        "begin.before_commit" => {
            assert_eq!((runs.len(), release), (0, None), "{label}");
            catalog
                .begin_run(&candidate("demo", "r1", &small()))
                .unwrap();
        }
        "begin.after_commit"
        | "finish.before_txn"
        | "finish.before_commit"
        | "fail.before_commit" => {
            assert_eq!(runs.len(), 1, "{label}");
            assert!(runs[0].abandoned, "{label}: {:?}", runs[0]);
            let plan = catalog.plan_gc().unwrap();
            assert_eq!(plan.abandoned_runs, [runs[0].id], "{label}");
            let built = usize::from(operation != "begin");
            assert_eq!(plan.release_files.len(), built, "{label}");
            assert_eq!(
                plan.work_dirs.len(),
                usize::from(operation == "finish"),
                "{label}"
            );
            let again = catalog
                .retry_run(&runs[0].id, &candidate("demo", "r1", &small()))
                .unwrap();
            assert_eq!(again.attempt(), 2, "{label}");
        }
        "finish.after_commit" => {
            let file = catalog.layout().data_path(&runs[0].id);
            assert!(inspect_release(&file).unwrap().report.ok, "{label}");
            let done = catalog.gc().unwrap();
            assert_eq!(
                done.work_dirs,
                [catalog.layout().work_dir(&runs[0].id)],
                "{label}"
            );
            assert!(done.release_files.is_empty() && file.exists(), "{label}");
        }
        "fail.after_commit" | "retry.before_commit" => {
            assert_eq!(runs.len(), 1, "{label}");
            assert_eq!(
                (runs[0].status, runs[0].error.as_deref()),
                (RunStatus::Failed, Some("boom")),
                "{label}"
            );
            assert!(catalog.layout().data_path(&runs[0].id).exists(), "{label}");
        }
        "retry.after_commit" | "retry.after_cleanup" => {
            assert_eq!(runs.len(), 2, "{label}");
            assert_eq!(runs[0].status, RunStatus::Failed, "{label}");
            assert!(runs[1].abandoned, "{label}");
            assert_eq!(
                catalog.layout().data_path(&runs[0].id).exists(),
                point == "retry.after_commit",
                "{label}"
            );
            let third = catalog
                .retry_run(&runs[1].id, &candidate("demo", "r1", &small()))
                .unwrap();
            assert_eq!(third.attempt(), 3, "{label}");
        }
        other => panic!("{other} is not checked"),
    }
}

#[test]
fn inspect_reports_recovery_required_on_a_hot_journal() {
    let (dir, catalog) = catalog();
    complete(&catalog, "demo", "r0", &small(), true);
    // Opened before the crash, so it meets the journal on a later read.
    let early = Catalog::inspect(dir.path()).unwrap();
    drop(catalog);
    crash("finish_large", dir.path(), "finish.before_commit", false);
    let journal = dir.path().join("registry.db-journal");
    let header = std::fs::read(&journal).expect("the crash must leave a journal");
    assert_ne!(header.first(), Some(&0), "the journal must be hot");

    assert!(matches!(
        Catalog::inspect(dir.path()),
        Err(Error::RecoveryRequired)
    ));
    assert!(matches!(early.runs(None), Err(Error::RecoveryRequired)));
    assert!(journal.exists());

    let catalog = Catalog::open(dir.path()).unwrap();
    let run = attempts(&catalog).remove(0);
    assert!(run.abandoned);
    assert_eq!(run.status, RunStatus::Verifying);
    assert_eq!(
        registry::int(dir.path(), "SELECT count(*) AS v FROM area_key_owner"),
        1
    );
    assert!(Catalog::inspect(dir.path()).is_ok());
    assert_eq!(early.runs(None).unwrap().len(), 2);
}

#[test]
fn a_run_that_ends_while_it_is_looked_up_is_not_abandoned() {
    let (dir, catalog) = catalog();
    let guard = catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    let run_id = *guard.run_id();
    let lock = catalog.layout().lock_path(&run_id);
    let guard = std::sync::Mutex::new(Some(guard));
    let root = dir.path().to_path_buf();
    on(
        "run.after_read",
        Box::new(move || {
            let guard = guard.lock().unwrap().take().unwrap();
            Catalog::open(&root)
                .unwrap()
                .fail_run(&guard, "stopped")
                .unwrap();
            drop(guard);
            wait_until_free(&lock);
        }),
    );
    let run = catalog.run(&run_id).unwrap().unwrap();
    assert_eq!((run.status, run.abandoned), (RunStatus::Failed, false));
}

#[test]
fn runs_and_published_agree_when_an_import_ends_in_between() {
    let (dir, catalog) = catalog();
    let guard = catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    let release_id = *guard.release_id();
    std::fs::create_dir_all(guard.work_dir()).unwrap();
    let finalized = build(&catalog, &guard, &small()).unwrap();
    advance_to(&catalog, &guard, RunStatus::Publishing).unwrap();
    let lock = catalog.layout().lock_path(guard.run_id());
    let ending = std::sync::Mutex::new(Some((guard, finalized)));
    let root = dir.path().to_path_buf();
    on(
        "run.after_read",
        Box::new(move || {
            let (guard, finalized) = ending.lock().unwrap().take().unwrap();
            let other = Catalog::open(&root).unwrap();
            other
                .finish_run(&guard, finalized, json!({}), true)
                .unwrap();
            drop(guard);
            wait_until_free(&lock);
        }),
    );
    let (runs, published) = catalog.runs_and_published(None).unwrap();
    assert_eq!(runs[0].status, RunStatus::Completed);
    let published: Vec<_> = published.iter().map(|release| release.id).collect();
    assert_eq!(published, [release_id]);
}

#[test]
fn pin_published_retries_when_retired_underneath() {
    let (dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &small(), true);
    let r2 = complete(&catalog, "demo", "r2", &small(), false).release_id;
    let root = dir.path().to_path_buf();
    on(
        "pin.after_pointer_read",
        Box::new(move || {
            let other = Catalog::open(&root).unwrap();
            other.publish(&r2).unwrap();
            assert_eq!(other.retire_releases("demo", 1).unwrap().retired.len(), 1);
        }),
    );
    let pin = catalog.pin_published("demo").unwrap().unwrap();
    assert_eq!(pin.info().id, r2);
    assert!(pin.path().is_file());
}

#[test]
fn cleanup_rechecks_the_registry_after_taking_the_lock() {
    for retried in [false, true] {
        let (dir, catalog) = catalog();
        let wanted = candidate("demo", "r1", &small());
        let guard = catalog.begin_run(&wanted).unwrap();
        build(&catalog, &guard, &small()).unwrap();
        catalog.fail_run(&guard, "stopped").unwrap();
        let first = *guard.run_id();
        drop(guard);
        support::wait_until_free(&catalog.layout().lock_path(&first));
        let second = Arc::new(std::sync::Mutex::new(None));
        if retried {
            let (root, second) = (dir.path().to_path_buf(), second.clone());
            on(
                "cleanup.after_lock",
                Box::new(move || {
                    let other = Catalog::open(&root).unwrap();
                    let guard = other.retry_run(&first, &wanted).unwrap();
                    build(&other, &guard, &small()).unwrap();
                    *second.lock().unwrap() = Some(guard);
                }),
            );
        }
        let done = catalog.gc().unwrap();
        assert_eq!(done.release_files, [catalog.layout().data_path(&first)]);
        if retried {
            let second = second.lock().unwrap().take().unwrap();
            assert!(second.release_path().is_file());
            assert_eq!(
                catalog.run(second.run_id()).unwrap().unwrap().status,
                RunStatus::Verifying
            );
        }
    }
}

#[test]
fn crash_after_retire_commits_leaves_files_for_gc() {
    let (dir, catalog) = catalog();
    let r1 = complete(&catalog, "demo", "r1", &small(), true);
    complete(&catalog, "demo", "r2", &small(), true);
    crash("retire", dir.path(), "retire.after_commit", false);
    assert!(
        catalog
            .release("demo", "r1")
            .unwrap()
            .unwrap()
            .retired_at
            .is_some()
    );
    let file = catalog.layout().data_path(&r1.run_id);
    assert!(file.exists());
    assert_eq!(
        catalog.gc().unwrap().release_files,
        std::slice::from_ref(&file)
    );
    assert!(!file.exists());
}

#[test]
fn crash_between_cleanup_steps_is_finished_by_the_next_gc() {
    let (dir, catalog) = catalog();
    let guard = catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    build(&catalog, &guard, &small()).unwrap();
    std::fs::create_dir_all(guard.work_dir()).unwrap();
    catalog.fail_run(&guard, "stopped").unwrap();
    let (file, work, lock) = (
        guard.release_path(),
        guard.work_dir(),
        catalog.layout().lock_path(guard.run_id()),
    );
    drop(guard);
    support::wait_until_free(&lock);
    crash("gc", dir.path(), "cleanup.after_work_dir", false);
    assert!(!work.exists() && file.exists());
    support::wait_until_free(&lock);
    assert_eq!(
        catalog.gc().unwrap().release_files,
        std::slice::from_ref(&file)
    );
    assert!(!file.exists());
}
