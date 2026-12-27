mod support;

use geogenius::Error;
use geogenius::catalog::{
    AwaitOutcome, Candidate, CandidateError, Catalog, DEFAULT_WAIT, ReleaseSelector, RunGuard,
    RunStatus, Wait,
};
use geogenius::ids::RunId;
use geogenius::writer::{ArtifactObservation, ArtifactOrigin};
use serde_json::json;
use std::path::Path;
use std::time::{Duration, Instant};
use support::fixture::{
    Spec, advance_to, build, candidate, catalog, complete, finish, observe, small, with_note, write,
};
use support::{child, registry};

#[test]
fn child_entry() {
    let Some(job) = child::job() else { return };
    let root = job.strip_prefix("begin|").expect("begin|root");
    let catalog = Catalog::open(root).unwrap();
    let _guard = catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    child::ready();
    std::thread::sleep(Duration::from_secs(30));
}

fn failed(catalog: &Catalog, release: &str) -> RunId {
    let guard = catalog
        .begin_run(&candidate("demo", release, &small()))
        .unwrap();
    catalog.fail_run(&guard, "stopped").unwrap();
    *guard.run_id()
}

/// Retry in a way that must be refused, and check that nothing at all was written.
fn refused(
    root: &Path,
    catalog: &Catalog,
    run_id: &RunId,
    candidate: &Candidate,
) -> CandidateError {
    let before = (registry::dump(root), registry::listing(root));
    let error = match catalog.retry_run(run_id, candidate) {
        Err(Error::Candidate(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert_eq!((registry::dump(root), registry::listing(root)), before);
    error
}

#[test]
fn retry_checks_in_order_and_writes_nothing_on_refusal() {
    let (dir, catalog) = catalog();
    let root = dir.path();
    // Each case also breaks every rule checked after the one it is about.
    let mut redefined = small();
    redefined.sources[0].license = "other".into();
    let wanted = |release| candidate("demo", release, &redefined);

    assert_eq!(
        refused(root, &catalog, &RunId::new(), &wanted("r1")),
        CandidateError::NotFound
    );
    let first = failed(&catalog, "r1");
    let other = candidate("other", "r1", &redefined);
    assert_eq!(
        refused(root, &catalog, &first, &other),
        CandidateError::CandidateMismatch
    );
    assert_eq!(
        refused(root, &catalog, &first, &wanted("r2")),
        CandidateError::CandidateMismatch
    );

    let second = catalog
        .retry_run(&first, &candidate("demo", "r1", &small()))
        .unwrap();
    assert_eq!(
        refused(root, &catalog, &first, &wanted("r1")),
        CandidateError::NotLatestAttempt
    );
    finish(&catalog, &second, &small(), false);
    assert_eq!(
        refused(root, &catalog, &first, &wanted("r1")),
        CandidateError::Protected
    );

    let live = catalog
        .begin_run(&candidate("demo", "live", &small()))
        .unwrap();
    assert_eq!(
        refused(root, &catalog, live.run_id(), &wanted("live")),
        CandidateError::NotFailed
    );

    let last = failed(&catalog, "last");
    assert_eq!(
        refused(root, &catalog, &last, &wanted("last")),
        CandidateError::SourceDefinitionChanged {
            what: "license of source src".into()
        }
    );
}

#[test]
fn retry_of_a_run_live_in_another_process_is_not_failed() {
    let (dir, catalog) = catalog();
    let mut child = child::spawn(&format!("begin|{}", dir.path().display()));
    let run_id = catalog.runs(None).unwrap()[0].id;
    let error = refused(
        dir.path(),
        &catalog,
        &run_id,
        &candidate("demo", "r1", &small()),
    );
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(error, CandidateError::NotFailed);
}

#[test]
fn retry_of_failed_creates_next_attempt_and_updates_the_release() {
    let (dir, catalog) = catalog();
    let guard = catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    advance_to(&catalog, &guard, RunStatus::Downloading).unwrap();
    observe(&catalog, &guard, &small()).unwrap();
    catalog.fail_run(&guard, "stopped").unwrap();
    let first = *guard.run_id();
    let of_first = || {
        registry::dump(dir.path())
            .into_iter()
            .filter(|row| row.starts_with("import_run") && row.contains(&first.to_string()))
            .collect::<Vec<_>>()
    };
    let before = of_first();
    assert_eq!(before.len(), 2);

    let mut corrected = with_note(candidate("demo", "r1", &small()), "corrected");
    corrected.source_date = Some("2025-09-01".into());
    let second = catalog.retry_run(&first, &corrected).unwrap();
    assert_eq!(second.attempt(), 2);
    assert_eq!(second.release_id(), guard.release_id());
    assert_eq!(of_first(), before);
    let release = catalog.release("demo", "r1").unwrap().unwrap();
    assert_eq!(release.status, RunStatus::Pending);
    assert_eq!(release.source_date.as_deref(), Some("2025-09-01"));
    assert_eq!(
        registry::texts(dir.path(), "SELECT manifest_sha256 AS v FROM release"),
        [corrected.manifest_sha256.clone()]
    );
    assert_eq!(
        registry::int(
            dir.path(),
            &format!(
                "SELECT count(*) AS v FROM import_run_artifact
                 WHERE run_id = '{}' AND validated_at IS NULL",
                second.run_id()
            )
        ),
        1
    );
    finish(&catalog, &second, &small(), true);
}

#[test]
fn retry_of_abandoned_records_it_failed_first() {
    let (_dir, catalog) = catalog();
    let guard = catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    let first = *guard.run_id();
    drop(guard);
    support::wait_until_free(&catalog.layout().lock_path(&first));
    let second = catalog
        .retry_run(&first, &candidate("demo", "r1", &small()))
        .unwrap();
    let run = catalog.run(&first).unwrap().unwrap();
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(
        run.error.as_deref(),
        Some("executor process terminated before recording an outcome")
    );
    assert_eq!(second.attempt(), 2);
}

#[test]
fn retry_deletes_the_old_attempts_files_after_commit() {
    let (_dir, catalog) = catalog();
    let guard = catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    build(&catalog, &guard, &small()).unwrap();
    std::fs::create_dir_all(guard.work_dir().join("artifacts")).unwrap();
    std::fs::write(guard.work_dir().join("artifacts/0"), "x").unwrap();
    catalog.fail_run(&guard, "stopped").unwrap();
    let (run_id, file, work) = (*guard.run_id(), guard.release_path(), guard.work_dir());
    let lock = catalog.layout().lock_path(&run_id);
    drop(guard);
    support::wait_until_free(&lock);
    catalog
        .retry_run(&run_id, &candidate("demo", "r1", &small()))
        .unwrap();
    assert!(!file.exists());
    assert!(!work.exists());
    assert!(lock.exists());
}

#[test]
fn retry_with_a_changed_checksum_needs_a_new_source_release_key() {
    let (dir, catalog) = catalog();
    let first = failed(&catalog, "r1");
    let mut corrected = small();
    corrected.sources[0].artifacts[0].sha256 = "bb".into();
    assert_eq!(
        refused(
            dir.path(),
            &catalog,
            &first,
            &candidate("demo", "r1", &corrected)
        ),
        CandidateError::SourceDefinitionChanged {
            what: "sha256 of artifact shapes in source src release 1".into()
        }
    );
    corrected.sources[0].release_key = "2".into();
    catalog
        .retry_run(&first, &candidate("demo", "r1", &corrected))
        .unwrap();
}

#[test]
fn second_retry_of_the_same_run_is_not_latest_attempt() {
    let (dir, catalog) = catalog();
    let first = failed(&catalog, "r1");
    let wanted = candidate("demo", "r1", &small());
    let _second = catalog.retry_run(&first, &wanted).unwrap();
    assert_eq!(
        refused(dir.path(), &catalog, &first, &wanted),
        CandidateError::NotLatestAttempt
    );
}

#[test]
fn a_stale_guard_cannot_finish_after_a_retry() {
    let (dir, catalog) = catalog();
    let guard = catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    let finalized = {
        advance_to(&catalog, &guard, RunStatus::Downloading).unwrap();
        observe(&catalog, &guard, &small()).unwrap();
        advance_to(&catalog, &guard, RunStatus::Verifying).unwrap();
        write(&guard, &small()).unwrap()
    };
    // A second attempt that no lock should have allowed.
    registry::execute(
        dir.path(),
        "INSERT INTO import_run SELECT '22222222-2222-4222-8222-222222222222', release_id, 2,
            candidate_collection_key, candidate_release_key, 'pending', manifest, manifest_sha256,
            pid, started_at, NULL, NULL, NULL, NULL FROM import_run",
    );
    let error = catalog
        .finish_run(&guard, finalized, json!({}), false)
        .unwrap_err();
    assert!(
        matches!(error, Error::Candidate(CandidateError::NotLatestAttempt)),
        "{error:?}"
    );
}

fn begin(catalog: &Catalog, release: &str, spec: &Spec) -> RunGuard {
    catalog
        .begin_run(&candidate("demo", release, spec))
        .unwrap()
}

#[test]
fn await_returns_each_outcome() {
    let (_dir, catalog) = catalog();
    let soon = Wait::For(Duration::from_secs(20));
    let done = complete(&catalog, "demo", "done", &small(), false);
    assert!(matches!(
        catalog.await_run(&done.run_id, Wait::Default).unwrap(),
        AwaitOutcome::Completed(run) if run.id == done.run_id
    ));
    let run_id = failed(&catalog, "failed");
    assert!(matches!(
        catalog.await_run(&run_id, Wait::Forever).unwrap(),
        AwaitOutcome::Failed(run) if run.error.as_deref() == Some("stopped")
    ));
    let guard = begin(&catalog, "abandoned", &small());
    let run_id = *guard.run_id();
    drop(guard);
    assert!(matches!(
        catalog.await_run(&run_id, soon).unwrap(),
        AwaitOutcome::Abandoned(run) if run.abandoned
    ));

    let guard = begin(&catalog, "slow", &small());
    let start = Instant::now();
    let outcome = catalog
        .await_run(guard.run_id(), Wait::For(Duration::from_millis(100)))
        .unwrap();
    assert!(matches!(outcome, AwaitOutcome::TimedOut(run) if !run.abandoned));
    assert!(start.elapsed() >= Duration::from_millis(100));
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| catalog.await_run(guard.run_id(), soon).unwrap());
        std::thread::sleep(Duration::from_millis(50));
        finish(&catalog, &guard, &small(), false);
        assert!(matches!(
            waiting.join().unwrap(),
            AwaitOutcome::Completed(_)
        ));
    });
    assert!(matches!(
        catalog.await_run(&RunId::new(), soon),
        Err(Error::NotFound(_))
    ));
    assert_eq!(DEFAULT_WAIT, Duration::from_secs(1800));
    assert_eq!(Wait::default(), Wait::Default);
}

/// The small release with a second artifact.
fn with_second_artifact() -> Spec {
    let mut spec = small();
    let mut second = spec.sources[0].artifacts[0].clone();
    second.logical_name = "second".into();
    second.sha256 = "bb".into();
    spec.sources[0].artifacts.push(second);
    spec
}

#[test]
fn a_retry_replaces_the_candidate_and_keeps_the_first_attempts_evidence() {
    let (dir, catalog) = catalog();
    let root = dir.path();
    let both = with_second_artifact();
    let wanted = candidate("demo", "r1", &both);
    let guard = catalog.begin_run(&wanted).unwrap();
    advance_to(&catalog, &guard, RunStatus::Downloading).unwrap();
    observe(&catalog, &guard, &both).unwrap();
    catalog
        .advance_run(&guard, RunStatus::Validating, json!({"rows": 2}))
        .unwrap();
    // The first attempt's own file declares what the correction then changes.
    write(&guard, &both).unwrap();
    catalog.fail_run(&guard, "preserve me").unwrap();
    let first = *guard.run_id();
    drop(guard);
    support::wait_until_free(&catalog.layout().lock_path(&first));

    let mut corrected = small();
    corrected.authorities[0].name = "Corrected".into();
    corrected.types[3].rank = 50;
    let changed = with_note(candidate("demo", "r1", &corrected), "corrected");
    let second = catalog.retry_run(&first, &changed).unwrap();

    assert_eq!(
        registry::texts(root, "SELECT manifest AS v FROM release"),
        std::slice::from_ref(&changed.manifest_json)
    );
    assert_eq!(
        registry::texts(
            root,
            "SELECT manifest AS v FROM import_run ORDER BY attempt"
        ),
        [wanted.manifest_json, changed.manifest_json]
    );
    let run = catalog.run(&first).unwrap().unwrap();
    assert_eq!(
        (run.status, run.error.as_deref()),
        (RunStatus::Failed, Some("preserve me"))
    );
    assert_eq!(run.stage_metrics["downloading"], json!({"rows": 2}));
    let selected = |run_id: &RunId| {
        registry::texts(
            root,
            &format!(
                "SELECT logical_name || ' ' || ifnull(observed_sha256, 'unseen') AS v
                 FROM import_run_artifact WHERE run_id = '{run_id}' ORDER BY 1"
            ),
        )
    };
    assert_eq!(selected(&first), ["second bb", "shapes aa"]);
    assert_eq!(selected(second.run_id()), ["shapes unseen"]);

    finish(&catalog, &second, &corrected, false);
    let declared = "SELECT (SELECT name FROM authority) || ' ' || rank AS v
        FROM area_type WHERE key = 'zip'";
    assert_eq!(
        registry::release_texts(&second.release_path(), declared),
        ["Corrected 50"]
    );
    assert_eq!(
        registry::release_texts(
            &second.release_path(),
            "SELECT source_key || ' ' || logical_name AS v FROM artifact
             JOIN source_release ON source_release.id = source_release_id
             JOIN source ON source.id = source_id"
        ),
        ["src shapes"]
    );
}

#[test]
fn a_database_fault_during_a_retry_restores_everything() {
    let (dir, catalog) = catalog();
    let root = dir.path();
    let first = failed(&catalog, "r1");
    registry::execute(
        root,
        "CREATE TRIGGER fault BEFORE INSERT ON import_run_artifact
         BEGIN SELECT RAISE(ABORT, 'forced failure'); END;",
    );
    let before = (registry::dump(root), registry::listing(root));
    let corrected = with_note(candidate("demo", "r1", &small()), "corrected");
    let error = catalog.retry_run(&first, &corrected).unwrap_err();
    assert!(error.to_string().contains("forced failure"), "{error}");
    let after = (registry::dump(root), registry::listing(root));
    assert_eq!(after.0, before.0);
    // Only the lock file of the attempt that did not come to be may be new.
    assert!(
        after
            .1
            .iter()
            .all(|path| before.1.contains(path) || path.extension().is_some_and(|e| e == "lock")),
        "{after:?}"
    );
    assert_eq!(catalog.runs(None).unwrap().len(), 1);
}

#[test]
fn a_superseded_attempts_guard_can_write_nothing() {
    let (dir, catalog) = catalog();
    let guard = catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    let finalized = build(&catalog, &guard, &small()).unwrap();
    catalog.fail_run(&guard, "stopped").unwrap();
    let second = catalog
        .retry_run(guard.run_id(), &candidate("demo", "r1", &small()))
        .unwrap();
    let before = registry::dump(dir.path());
    let seen = ArtifactObservation {
        logical_name: "shapes".into(),
        sha256: "aa".into(),
        bytes: 1,
        origin: ArtifactOrigin::Cached,
    };
    assert!(
        catalog
            .advance_run(&guard, RunStatus::Downloading, json!({}))
            .is_err()
    );
    assert!(catalog.record_artifact(&guard, &seen).is_err());
    assert!(catalog.set_progress(&guard, &json!({})).is_err());
    assert!(
        catalog
            .finish_run(&guard, finalized, json!({}), false)
            .is_err()
    );
    assert_eq!(registry::dump(dir.path()), before);
    finish(&catalog, &second, &small(), true);
}

#[test]
fn release_artifacts_show_only_what_the_completed_attempt_observed() {
    let (_dir, catalog) = catalog();
    let mut spec = with_second_artifact();
    spec.sources[0].artifacts[1].required = false;
    let guard = catalog.begin_run(&candidate("demo", "r1", &spec)).unwrap();
    advance_to(&catalog, &guard, RunStatus::Downloading).unwrap();
    observe(&catalog, &guard, &spec).unwrap();
    catalog.fail_run(&guard, "stopped").unwrap();
    let second = catalog
        .retry_run(guard.run_id(), &candidate("demo", "r1", &spec))
        .unwrap();
    advance_to(&catalog, &second, RunStatus::Downloading).unwrap();
    observe(&catalog, &second, &small()).unwrap();
    advance_to(&catalog, &second, RunStatus::Verifying).unwrap();
    let finalized = write(&second, &spec).unwrap();
    catalog
        .finish_run(&second, finalized, json!({}), false)
        .unwrap();
    let selector = ReleaseSelector::Release(*second.release_id());
    let observed: Vec<_> = catalog
        .release_artifacts(&selector)
        .unwrap()
        .into_iter()
        .map(|artifact| (artifact.logical_name, artifact.observed_sha256))
        .collect();
    assert_eq!(
        observed,
        [
            ("second".to_string(), None),
            ("shapes".to_string(), Some("aa".to_string()))
        ]
    );
}

/// `test_ingestion_writes.sql:322`.
#[test]
fn release_artifacts_do_not_show_what_an_unfinished_run_observed() {
    let (_dir, catalog) = catalog();
    let guard = catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    advance_to(&catalog, &guard, RunStatus::Downloading).unwrap();
    observe(&catalog, &guard, &small()).unwrap();
    let artifacts = catalog
        .release_artifacts(&ReleaseSelector::Release(*guard.release_id()))
        .unwrap();
    assert_eq!(artifacts.len(), 1);
    let artifact = &artifacts[0];
    assert_eq!(
        (&artifact.observed_sha256, artifact.observed_bytes),
        (&None, None)
    );
    assert!(artifact.validated_at.is_none() && artifact.origin.is_none());
}
