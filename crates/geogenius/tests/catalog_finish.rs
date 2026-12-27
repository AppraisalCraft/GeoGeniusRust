mod support;

use diesel::connection::SimpleConnection;
use geogenius::Error;
use geogenius::catalog::{Catalog, RunGuard, RunStatus};
use geogenius::store::lock::is_live;
use geogenius::verify::inspect_release;
use geogenius::writer::{
    ArtifactObservation, ArtifactOrigin, FinalizedRelease, ReleaseMeta, ReleaseWriter,
};
use serde_json::json;
use std::time::{Duration, Instant};
use support::fixture::{
    self, Spec, advance_to, build, candidate, catalog, complete, demo, finish, observe, small,
};
use support::registry;
use tempfile::TempDir;

fn begin(catalog: &Catalog, release: &str, spec: &Spec) -> RunGuard {
    catalog
        .begin_run(&candidate("demo", release, spec))
        .unwrap()
}

fn status(catalog: &Catalog, guard: &RunGuard) -> RunStatus {
    catalog.run(guard.run_id()).unwrap().unwrap().status
}

fn seen(name: &str, sha256: &str, bytes: i64) -> ArtifactObservation {
    ArtifactObservation {
        logical_name: name.into(),
        sha256: sha256.into(),
        bytes,
        origin: ArtifactOrigin::Cached,
    }
}

/// Finish a run that must be refused, check that nothing changed, then fail it.
fn refused(
    dir: &TempDir,
    catalog: &Catalog,
    guard: &RunGuard,
    finalized: FinalizedRelease,
    publish: bool,
) -> Error {
    let before = registry::dump(dir.path());
    let error = catalog
        .finish_run(guard, finalized, json!({"x": 1}), publish)
        .unwrap_err();
    assert_eq!(registry::dump(dir.path()), before, "{error}");
    catalog.fail_run(guard, &error.to_string()).unwrap();
    let run = catalog.run(guard.run_id()).unwrap().unwrap();
    assert_eq!((run.status, run.abandoned), (RunStatus::Failed, false));
    assert_eq!(run.error, Some(error.to_string()));
    error
}

#[test]
fn statuses_round_trip_as_text() {
    for text in [
        "pending",
        "downloading",
        "validating",
        "staging",
        "normalizing",
        "relating",
        "indexing",
        "verifying",
        "publishing",
        "completed",
        "failed",
    ] {
        let status: RunStatus = text.parse().unwrap();
        assert_eq!(status.as_str(), text);
        assert_eq!(status.is_terminal(), matches!(text, "completed" | "failed"));
    }
    assert!("done".parse::<RunStatus>().is_err());
}

#[test]
fn statuses_advance_only_in_order() {
    let (_dir, catalog) = catalog();
    let guard = begin(&catalog, "r1", &small());
    catalog
        .advance_run(&guard, RunStatus::Downloading, json!({}))
        .unwrap();
    let refuse = |to: RunStatus, from: &str| {
        let error = catalog.advance_run(&guard, to, json!({})).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "import run {} cannot advance from {from} to {to}",
                guard.run_id()
            )
        );
    };
    refuse(RunStatus::Staging, "downloading");
    refuse(RunStatus::Downloading, "downloading");
    refuse(RunStatus::Pending, "downloading");
    refuse(RunStatus::Completed, "downloading");
    refuse(RunStatus::Failed, "downloading");
    advance_to(&catalog, &guard, RunStatus::Publishing).unwrap();
    refuse(RunStatus::Completed, "publishing");
    refuse(RunStatus::Failed, "publishing");
    catalog.fail_run(&guard, "stopped").unwrap();
    refuse(RunStatus::Downloading, "failed");
}

#[test]
fn phase_metrics_are_stored_under_the_previous_phase() {
    let (_dir, catalog) = catalog();
    let guard = begin(&catalog, "r1", &small());
    catalog
        .advance_run(&guard, RunStatus::Downloading, json!(null))
        .unwrap();
    catalog
        .advance_run(
            &guard,
            RunStatus::Validating,
            json!({"artifacts": 1, "bytes": 9}),
        )
        .unwrap();
    catalog
        .advance_run(&guard, RunStatus::Staging, json!({"required": 1}))
        .unwrap();
    catalog.set_progress(&guard, &json!({"rows": 1})).unwrap();
    catalog.set_progress(&guard, &json!({"rows": 2})).unwrap();
    let run = catalog.run(guard.run_id()).unwrap().unwrap();
    assert_eq!(
        run.stage_metrics,
        json!({"downloading": {"artifacts": 1, "bytes": 9}, "validating": {"required": 1}})
    );
    assert_eq!(run.progress, json!({"rows": 2}));
}

#[test]
fn observation_rules() {
    let (dir, catalog) = catalog();
    let guard = begin(&catalog, "r1", &small());
    let id = guard.run_id();
    let message = |observation: &ArtifactObservation| {
        catalog
            .record_artifact(&guard, observation)
            .unwrap_err()
            .to_string()
    };
    assert_eq!(
        message(&seen("shapes", "aa", 1)),
        format!("import run {id} is pending")
    );
    advance_to(&catalog, &guard, RunStatus::Downloading).unwrap();
    assert_eq!(
        message(&seen("x", "aa", 1)),
        format!("artifact x is not attached to import run {id}")
    );
    assert_eq!(
        message(&seen("shapes", "BB", 1)),
        "artifact shapes does not match its manifest: expected 1 bytes with sha256 aa, observed 1 with bb"
    );
    assert_eq!(
        message(&seen("shapes", "aa", 2)),
        "artifact shapes does not match its manifest: expected 1 bytes with sha256 aa, observed 2 with aa"
    );
    catalog
        .record_artifact(&guard, &seen("shapes", "AA", 1))
        .unwrap();
    let recorded = registry::dump(dir.path());
    advance_to(&catalog, &guard, RunStatus::Validating).unwrap();
    catalog
        .record_artifact(&guard, &seen("shapes", "aa", 1))
        .unwrap();
    let artifact = |dump: Vec<String>| {
        dump.into_iter()
            .filter(|row| row.starts_with("import_run_artifact:"))
            .collect::<Vec<_>>()
    };
    assert_eq!(artifact(registry::dump(dir.path())), artifact(recorded));
    assert_eq!(
        message(&seen("shapes", "bb", 1)),
        format!("artifact observation for run {id} and artifact shapes is immutable")
    );
    advance_to(&catalog, &guard, RunStatus::Staging).unwrap();
    assert_eq!(
        message(&seen("shapes", "aa", 1)),
        format!("import run {id} is staging")
    );
}

fn two_artifacts() -> Spec {
    let mut spec = small();
    let mut second = spec.sources[0].artifacts[0].clone();
    second.logical_name = "second".into();
    spec.sources[0].artifacts.push(second);
    spec
}

#[test]
fn observations_of_a_failed_run_are_kept() {
    let (dir, catalog) = catalog();
    let guard = begin(&catalog, "r1", &two_artifacts());
    advance_to(&catalog, &guard, RunStatus::Downloading).unwrap();
    catalog
        .record_artifact(&guard, &seen("shapes", "aa", 1))
        .unwrap();
    catalog.fail_run(&guard, "stopped").unwrap();
    assert_eq!(
        registry::texts(
            dir.path(),
            "SELECT logical_name || ' ' || origin AS v FROM import_run_artifact WHERE validated_at IS NOT NULL"
        ),
        ["shapes cached"]
    );
}

#[test]
fn finish_completes_run_and_release_together() {
    let (dir, catalog) = catalog();
    let guard = begin(&catalog, "r1", &demo());
    let finalized = build(&catalog, &guard, &demo()).unwrap();
    let finished = catalog
        .finish_run(&guard, finalized, json!({"area_count": 10}), false)
        .unwrap();
    assert_eq!(
        (finished.run_id, finished.release_id),
        (*guard.run_id(), *guard.release_id())
    );
    assert_eq!(
        (finished.published, finished.previous_release_id),
        (false, None)
    );

    let run = catalog.run(guard.run_id()).unwrap().unwrap();
    assert_eq!((run.status, run.abandoned), (RunStatus::Completed, false));
    assert!(run.finished_at.is_some());
    assert_eq!(run.stage_metrics["verifying"], json!({"area_count": 10}));
    let digest = inspect_release(&guard.release_path())
        .unwrap()
        .structural_digest;
    assert_eq!(
        registry::texts(
            dir.path(),
            "SELECT status || ' ' || run_id || ' ' || structural_digest || ' ' || area_count || ' ' ||
                boundary_count || ' ' || (completed_at IS NOT NULL) AS v FROM release"
        ),
        [format!("completed {} {digest} 10 6 1", guard.run_id())]
    );
    for table in ["publication", "publication_event"] {
        assert_eq!(
            registry::int(dir.path(), &format!("SELECT count(*) AS v FROM {table}")),
            0
        );
    }
    let lock = catalog.layout().lock_path(guard.run_id());
    assert!(is_live(&lock).unwrap());
    drop(guard);
    support::wait_until_free(&lock);
}

#[test]
fn finish_with_publish_requires_publishing_and_moves_pointer() {
    let (dir, catalog) = catalog();
    let guard = begin(&catalog, "r1", &small());
    let finalized = build(&catalog, &guard, &small()).unwrap();
    let error = refused(&dir, &catalog, &guard, finalized, true);
    assert_eq!(
        error.to_string(),
        format!("import run {} is verifying", guard.run_id())
    );

    let first = complete(&catalog, "demo", "r2", &small(), true);
    assert_eq!((first.published, first.previous_release_id), (true, None));
    let second = complete(&catalog, "demo", "r3", &small(), true);
    assert_eq!(second.previous_release_id, Some(first.release_id));
    assert_eq!(
        registry::texts(
            dir.path(),
            "SELECT release_id || ' ' || previous_release_id AS v FROM publication"
        ),
        [format!("{} {}", second.release_id, first.release_id)]
    );
    assert_eq!(
        registry::texts(
            dir.path(),
            "SELECT kind || ' ' || release_id || ' ' || ifnull(previous_release_id, '-') AS v
             FROM publication_event ORDER BY sequence"
        ),
        [
            format!("published {} -", first.release_id),
            format!("published {} {}", second.release_id, first.release_id)
        ]
    );
}

#[test]
fn finish_without_publish_requires_verifying() {
    let (dir, catalog) = catalog();
    for (release, at) in [("r1", RunStatus::Indexing), ("r2", RunStatus::Publishing)] {
        let guard = begin(&catalog, release, &small());
        advance_to(&catalog, &guard, RunStatus::Downloading).unwrap();
        observe(&catalog, &guard, &small()).unwrap();
        advance_to(&catalog, &guard, at).unwrap();
        let finalized = fixture::write(&guard, &small()).unwrap();
        let error = refused(&dir, &catalog, &guard, finalized, false);
        assert_eq!(
            error.to_string(),
            format!("import run {} is {at}", guard.run_id())
        );
    }
}

#[test]
fn finish_requires_every_required_artifact_observed() {
    let (dir, catalog) = catalog();
    for (release, observed, missing) in [
        ("r1", 1, "1 required selected artifact"),
        ("r2", 0, "2 required selected artifacts"),
    ] {
        let spec = two_artifacts();
        let guard = begin(&catalog, release, &spec);
        advance_to(&catalog, &guard, RunStatus::Downloading).unwrap();
        for name in ["shapes", "second"].iter().take(observed) {
            catalog
                .record_artifact(&guard, &seen(name, "aa", 1))
                .unwrap();
        }
        advance_to(&catalog, &guard, RunStatus::Verifying).unwrap();
        let finalized = fixture::write(&guard, &spec).unwrap();
        assert_eq!(
            refused(&dir, &catalog, &guard, finalized, false).to_string(),
            format!(
                "import run {} has {missing} without validated observations",
                guard.run_id()
            )
        );
    }
    // An optional artifact need not be there.
    let mut spec = small();
    spec.sources[0].release_key = "2".into();
    spec.sources[0].artifacts[0].required = false;
    let guard = begin(&catalog, "r3", &spec);
    advance_to(&catalog, &guard, RunStatus::Verifying).unwrap();
    let finalized = fixture::write(&guard, &spec).unwrap();
    catalog
        .finish_run(&guard, finalized, json!({}), false)
        .unwrap();
}

#[test]
fn finish_reads_the_file_at_the_runs_own_path() {
    let (dir, catalog) = catalog();
    // Gone since it was finalized.
    let guard = begin(&catalog, "gone", &small());
    let finalized = build(&catalog, &guard, &small()).unwrap();
    std::fs::remove_file(guard.release_path()).unwrap();
    refused(&dir, &catalog, &guard, finalized, false);
    assert!(!guard.release_path().exists());

    // Finalized under another identity.
    type Change = fn(&mut ReleaseMeta);
    let wrong: [(&str, &str, Change); 3] = [
        ("run", "names run ", |m| m.run_id = Default::default()),
        ("release", "names release ", |m| {
            m.release_id = Default::default()
        }),
        ("manifest", "names manifest sha256 other", |m| {
            m.manifest_sha256 = "other".into()
        }),
    ];
    for (release, expected, change) in wrong {
        let guard = begin(&catalog, release, &small());
        advance_to(&catalog, &guard, RunStatus::Verifying).unwrap();
        let mut meta = guard.meta();
        change(&mut meta);
        let finalized = ReleaseWriter::create(&guard.release_path(), &meta)
            .unwrap()
            .finalize()
            .unwrap();
        let error = refused(&dir, &catalog, &guard, finalized, false);
        assert!(error.to_string().contains(expected), "{error}");
    }

    // Swapped for another file after it was finalized.
    let guard = begin(&catalog, "swapped", &small());
    let finalized = build(&catalog, &guard, &small()).unwrap();
    std::fs::remove_file(guard.release_path()).unwrap();
    let mut meta = guard.meta();
    meta.manifest_sha256 = "other".into();
    ReleaseWriter::create(&guard.release_path(), &meta)
        .unwrap()
        .finalize()
        .unwrap();
    let error = refused(&dir, &catalog, &guard, finalized, false);
    assert!(
        error.to_string().contains("names manifest sha256 other"),
        "{error}"
    );

    // Another run's release.
    let mine = begin(&catalog, "mine", &small());
    build(&catalog, &mine, &small()).unwrap();
    let theirs = begin(&catalog, "theirs", &small());
    let finalized = build(&catalog, &theirs, &small()).unwrap();
    let error = refused(&dir, &catalog, &mine, finalized, false);
    assert!(
        error
            .to_string()
            .contains("is not the release file of import run"),
        "{error}"
    );
}

#[test]
fn finish_refuses_a_release_that_fails_verification() {
    let (dir, catalog) = catalog();
    let mut spec = small();
    spec.area("county", "1", "No shape");
    let guard = begin(&catalog, "r1", &spec);
    let finalized = build(&catalog, &guard, &spec).unwrap();
    assert_eq!(status(&catalog, &guard), RunStatus::Verifying);
    match refused(&dir, &catalog, &guard, finalized, false) {
        Error::Verification(failures) => assert_eq!(failures, ["1 areas lack a boundary"]),
        other => panic!("{other:?}"),
    }
}

#[test]
fn finish_claims_area_keys_for_the_collection() {
    let (dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &small(), false);
    assert_eq!(
        registry::texts(
            dir.path(),
            "SELECT area_key || ' ' || collection_key AS v FROM area_key_owner"
        ),
        ["census:zip:1 demo"]
    );
}

#[test]
fn second_collection_cannot_claim_an_owned_area_key() {
    let (dir, catalog) = catalog();
    let mut spec = small();
    spec.area("zip", "2", "Two").centroid = Some((2.0, 2.0));
    complete(&catalog, "demo", "r1", &spec, false);
    let mut theirs = spec.clone();
    theirs.area("zip", "0", "Zero").centroid = Some((3.0, 3.0));
    let guard = catalog
        .begin_run(&candidate("second", "r1", &theirs))
        .unwrap();
    let finalized = build(&catalog, &guard, &theirs).unwrap();
    match refused(&dir, &catalog, &guard, finalized, false) {
        Error::AreaKeyConflict {
            area_key,
            owner,
            count,
        } => {
            assert_eq!(
                (area_key.as_str(), owner.as_str(), count),
                ("census:zip:1", "demo", 2)
            );
        }
        other => panic!("{other:?}"),
    }
    complete(&catalog, "demo", "r2", &spec, false);
}

#[test]
fn finish_claims_many_keys_in_set_statements() {
    let (dir, catalog) = catalog();
    let mut spec = Spec::empty();
    for i in 0..50_000 {
        spec.area("zip", &format!("{i:05}"), "Z").centroid = Some((1.0, 1.0));
    }
    spec.names.clear();
    let guard = begin(&catalog, "r1", &spec);
    let finalized = build(&catalog, &guard, &spec).unwrap();
    let done = std::sync::atomic::AtomicBool::new(false);
    let longest = std::thread::scope(|scope| {
        // Another writer that keeps asking for the lock waits as long as finishing holds it.
        let waiter = scope.spawn(|| {
            let mut conn = registry::connect(dir.path());
            let mut longest = Duration::ZERO;
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                let start = Instant::now();
                conn.batch_execute("BEGIN IMMEDIATE; ROLLBACK").unwrap();
                longest = longest.max(start.elapsed());
                std::thread::sleep(Duration::from_millis(1));
            }
            longest
        });
        catalog
            .finish_run(&guard, finalized, json!({}), false)
            .unwrap();
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        waiter.join().unwrap()
    });
    assert_eq!(
        registry::int(dir.path(), "SELECT count(*) AS v FROM area_key_owner"),
        50_000
    );
    assert!(longest < Duration::from_secs(5), "locked for {longest:?}");
}

#[test]
fn fail_is_recorded_and_is_a_no_op_on_a_failed_run() {
    let (dir, catalog) = catalog();
    let guard = begin(&catalog, "r1", &small());
    catalog.fail_run(&guard, "first").unwrap();
    let before = registry::dump(dir.path());
    catalog.fail_run(&guard, "second").unwrap();
    assert_eq!(registry::dump(dir.path()), before);
    let run = catalog.run(guard.run_id()).unwrap().unwrap();
    assert_eq!(
        (run.status, run.error.as_deref()),
        (RunStatus::Failed, Some("first"))
    );
    assert!(run.finished_at.is_some());
    assert!(catalog.set_progress(&guard, &json!({})).is_err());
}

#[test]
fn fail_of_a_completed_run_is_an_error() {
    let (dir, catalog) = catalog();
    let guard = begin(&catalog, "r1", &small());
    finish(&catalog, &guard, &small(), false);
    let before = registry::dump(dir.path());
    assert_eq!(
        catalog.fail_run(&guard, "late").unwrap_err().to_string(),
        format!(
            "import run {} has completed and cannot be failed",
            guard.run_id()
        )
    );
    assert_eq!(registry::dump(dir.path()), before);
}

#[test]
fn guard_methods_refuse_another_runs_guard() {
    let (dir, mine) = catalog();
    let (_other_dir, other) = catalog();
    let theirs = begin(&other, "r1", &small());
    let finalized = build(&other, &theirs, &small()).unwrap();
    // The run exists here too, so only the guard's origin gives it away.
    let copy = registry::texts(
        _other_dir.path(),
        "SELECT 'INSERT INTO release (id, collection_key, release_key, status, manifest, manifest_sha256, created_at)
            VALUES (''' || release_id || ''', ''demo'', ''r1'', ''pending'', ''{}'', ''x'', ''then'');
            INSERT INTO import_run (id, release_id, attempt, candidate_collection_key, candidate_release_key,
                status, manifest, manifest_sha256, started_at)
            VALUES (''' || id || ''', ''' || release_id || ''', 1, ''demo'', ''r1'', ''verifying'', ''{}'', ''x'', ''then'');' AS v
         FROM import_run",
    );
    registry::execute(
        dir.path(),
        &format!(
            "INSERT INTO collection VALUES ('demo', 'Demo', NULL, 'then'); {}",
            copy[0]
        ),
    );
    let before = registry::dump(dir.path());
    let errors = [
        mine.advance_run(&theirs, RunStatus::Publishing, json!({}))
            .unwrap_err(),
        mine.record_artifact(&theirs, &seen("shapes", "aa", 1))
            .unwrap_err(),
        mine.set_progress(&theirs, &json!({})).unwrap_err(),
        mine.fail_run(&theirs, "no").unwrap_err(),
        mine.finish_run(&theirs, finalized, json!({}), false)
            .unwrap_err(),
    ];
    for error in errors {
        assert!(
            error.to_string().contains("belongs to another catalog"),
            "{error}"
        );
    }
    assert_eq!(registry::dump(dir.path()), before);
}

#[test]
fn fixture_complete_builds_a_file_that_inspects_ok() {
    let (_dir, catalog) = catalog();
    let finished = complete(&catalog, "demo", "r1", &demo(), true);
    let summary = inspect_release(&catalog.layout().data_path(&finished.run_id)).unwrap();
    assert!(summary.report.ok, "{:?}", summary.report.failures);
    assert_eq!(
        (summary.report.area_count, summary.report.boundary_count),
        (10, 6)
    );
}

#[test]
fn a_completed_run_accepts_no_more_writes() {
    let (dir, catalog) = catalog();
    let guard = begin(&catalog, "r1", &small());
    finish(&catalog, &guard, &small(), false);
    let before = registry::dump(dir.path());
    for to in [
        RunStatus::Pending,
        RunStatus::Downloading,
        RunStatus::Publishing,
    ] {
        assert_eq!(
            catalog
                .advance_run(&guard, to, json!({}))
                .unwrap_err()
                .to_string(),
            format!(
                "import run {} cannot advance from completed to {to}",
                guard.run_id()
            )
        );
    }
    let ended = format!("import run {} is completed", guard.run_id());
    for error in [
        catalog
            .record_artifact(&guard, &seen("shapes", "aa", 1))
            .unwrap_err(),
        catalog.set_progress(&guard, &json!({})).unwrap_err(),
    ] {
        assert_eq!(error.to_string(), ended);
    }
    assert_eq!(registry::dump(dir.path()), before);
}
