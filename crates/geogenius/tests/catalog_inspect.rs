mod support;

use geogenius::Error;
use geogenius::catalog::{Catalog, CheckReport, ReleaseSelector, RunStatus};
use geogenius::ids::RunId;
use geogenius::writer::{ArtifactObservation, ArtifactOrigin};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use support::fixture::{build, candidate, catalog, complete, small};
use support::registry;

type Entry = (PathBuf, SystemTime, Option<Vec<u8>>);

fn everything(root: &Path) -> Vec<Entry> {
    registry::listing(root)
        .into_iter()
        .map(|path| {
            let modified = path.metadata().unwrap().modified().unwrap();
            let bytes = path.is_file().then(|| std::fs::read(&path).unwrap());
            (path, modified, bytes)
        })
        .collect()
}

#[test]
fn inspect_creates_and_changes_nothing() {
    let (dir, catalog) = catalog();
    let r1 = complete(&catalog, "demo", "r1", &small(), true);
    complete(&catalog, "demo", "r2", &small(), true);
    let r3 = complete(&catalog, "demo", "r3", &small(), false);
    let guard = catalog
        .begin_run(&candidate("demo", "r4", &small()))
        .unwrap();
    build(&catalog, &guard, &small()).unwrap();
    drop(guard);
    drop(catalog);
    // Even a lock file that is missing is not put back.
    let layout = geogenius::store::layout::Layout::new(dir.path()).unwrap();
    std::fs::remove_file(layout.lock_path(&r3.run_id)).unwrap();

    let before = everything(dir.path());
    let catalog = Catalog::inspect(dir.path()).unwrap();
    assert_eq!(catalog.runs(None).unwrap().len(), 4);
    assert_eq!(catalog.plan_gc().unwrap().abandoned_runs.len(), 1);
    assert_eq!(catalog.plan_retire("demo", 1).unwrap().len(), 2);
    assert_eq!(
        catalog
            .plan_publish(&r3.release_id)
            .unwrap()
            .release
            .release_key,
        "r3"
    );
    assert_eq!(catalog.plan_rollback("demo").unwrap().now.id, r1.release_id);
    let demo = ReleaseSelector::Published("demo".into());
    assert_eq!(catalog.release_artifacts(&demo).unwrap().len(), 1);
    assert!(catalog.pin_published("demo").unwrap().is_some());
    assert_eq!(catalog.releases("demo").unwrap().len(), 4);
    drop(catalog);
    assert!(
        everything(dir.path()) == before,
        "inspecting changed something"
    );
}

#[test]
fn inspect_of_a_missing_root_is_not_found_and_creates_no_directory() {
    let dir = tempfile::TempDir::new().unwrap();
    let missing = dir.path().join("none");
    assert!(matches!(
        Catalog::inspect(&missing),
        Err(Error::NotFound(_))
    ));
    assert!(!missing.exists());
    assert!(matches!(
        Catalog::inspect(dir.path()),
        Err(Error::NotFound(_))
    ));
    assert_eq!(registry::listing(dir.path()), Vec::<PathBuf>::new());
}

#[test]
fn inspect_reports_abandoned_without_creating_lock_files() {
    let (dir, catalog) = catalog();
    let guard = catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    let run_id = *guard.run_id();
    let lock = catalog.layout().lock_path(&run_id);
    drop(guard);
    support::wait_until_free(&lock);
    std::fs::remove_file(&lock).unwrap();
    let run = Catalog::inspect(dir.path())
        .unwrap()
        .run(&run_id)
        .unwrap()
        .unwrap();
    assert!(run.abandoned);
    assert!(!lock.exists());
}

#[test]
fn mutations_in_inspect_mode_are_read_only_errors() {
    let (dir, writable) = catalog();
    let done = complete(&writable, "demo", "r1", &small(), true);
    let guard = writable
        .begin_run(&candidate("demo", "r2", &small()))
        .unwrap();
    let finalized = build(&writable, &guard, &small()).unwrap();
    let catalog = Catalog::inspect(dir.path()).unwrap();
    let seen = ArtifactObservation {
        logical_name: "shapes".into(),
        sha256: "aa".into(),
        bytes: 1,
        origin: ArtifactOrigin::Cached,
    };
    let wanted = candidate("demo", "r3", &small());
    let errors = [
        catalog.begin_run(&wanted).err(),
        catalog.retry_run(&RunId::new(), &wanted).err(),
        catalog
            .advance_run(&guard, RunStatus::Publishing, json!({}))
            .err(),
        catalog.record_artifact(&guard, &seen).err(),
        catalog.set_progress(&guard, &json!({})).err(),
        catalog
            .finish_run(&guard, finalized, json!({}), false)
            .err(),
        catalog.fail_run(&guard, "no").err(),
        catalog.publish(&done.release_id).err(),
        catalog.rollback("demo").err(),
        catalog.retire_releases("demo", 1).err(),
        catalog.gc().err(),
    ];
    for (i, error) in errors.into_iter().enumerate() {
        assert!(
            matches!(error, Some(Error::ReadOnly)),
            "method {i}: {error:?}"
        );
    }
}

#[test]
fn open_never_deletes() {
    let (dir, catalog) = catalog();
    for release in ["failed", "abandoned"] {
        let guard = catalog
            .begin_run(&candidate("demo", release, &small()))
            .unwrap();
        build(&catalog, &guard, &small()).unwrap();
        std::fs::create_dir_all(guard.work_dir()).unwrap();
        if release == "failed" {
            catalog.fail_run(&guard, "stopped").unwrap();
        }
    }
    drop(catalog);
    let before = registry::listing(dir.path());
    let catalog = Catalog::open(dir.path()).unwrap();
    assert_eq!(registry::listing(dir.path()), before);
    assert_eq!(catalog.plan_gc().unwrap().release_files.len(), 2);
}

#[test]
fn check_finds_a_release_file_that_is_another_ones() {
    let (_dir, catalog) = catalog();
    let r1 = complete(&catalog, "demo", "r1", &small(), true);
    let r2 = complete(&catalog, "demo", "r2", &small(), true);
    let report = catalog.check().unwrap();
    let ok = |report: &CheckReport| -> Vec<_> {
        let releases = report.releases_ok.iter();
        releases.map(|r| r.release_key.clone()).collect()
    };
    assert_eq!(ok(&report), ["r2", "r1"]);
    assert!(report.problems.is_empty());

    let path = |run_id| catalog.layout().data_path(run_id);
    std::fs::copy(path(&r1.run_id), path(&r2.run_id)).unwrap();
    let report = catalog.check().unwrap();
    assert_eq!(ok(&report), ["r1"]);
    let expected = format!(
        "release demo/r2: the release file names run {}, expected {}",
        r1.run_id, r2.run_id
    );
    assert_eq!(report.problems, [expected]);
}

#[test]
fn check_needs_a_catalog_that_can_be_changed() {
    let (dir, _catalog) = catalog();
    let looked_at = Catalog::inspect(dir.path()).unwrap();
    assert!(matches!(looked_at.check(), Err(Error::ReadOnly)));
}

#[test]
fn check_and_publish_say_what_is_wrong_with_a_files_identity() {
    let (_dir, catalog) = catalog();
    let done = complete(&catalog, "demo", "r1", &small(), false);
    let file = catalog.layout().data_path(&done.run_id);
    for (key, value, wrong) in [
        (
            "manifest_sha256",
            "other",
            "the release file names manifest sha256 other, expected ",
        ),
        (
            "run_id",
            "broken",
            "the release file's run_id \"broken\" is not an id",
        ),
    ] {
        registry::execute_file(
            &file,
            &format!("UPDATE meta SET value = '{value}' WHERE key = '{key}'"),
        );
        let problems = catalog.check().unwrap().problems;
        assert_eq!(problems.len(), 1);
        assert!(
            problems[0].starts_with(&format!("release demo/r1: {wrong}")),
            "{problems:?}"
        );
        let error = catalog.publish(&done.release_id).unwrap_err();
        assert!(matches!(error, Error::Constraint(_)), "{error:?}");
    }
}
