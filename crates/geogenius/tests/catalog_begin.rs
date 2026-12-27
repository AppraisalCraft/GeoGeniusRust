mod support;

use geogenius::Error;
use geogenius::catalog::{Candidate, CandidateError, Catalog, RunStatus};
use geogenius::store::lock::is_live;
use geogenius::writer::SourceInput;
use serde_json::json;
use std::path::Path;
use std::time::Duration;
use support::fixture::{Spec, candidate, catalog, complete, small, with_note};
use support::{child, registry};

#[test]
fn child_entry() {
    let Some(job) = child::job() else { return };
    let (root, release) = job
        .strip_prefix("begin|")
        .and_then(|rest| rest.split_once('|'))
        .expect("begin|root|release");
    let catalog = Catalog::open(root).unwrap();
    let _guard = catalog
        .begin_run(&candidate("demo", release, &Spec::empty()))
        .unwrap();
    child::ready();
    std::thread::sleep(Duration::from_secs(30));
}

/// Begin a run that must be refused, and check that nothing at all was written.
fn refused(root: &Path, catalog: &Catalog, candidate: &Candidate) -> CandidateError {
    let before = (registry::dump(root), registry::listing(root));
    let error = match catalog.begin_run(candidate) {
        Err(Error::Candidate(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert_eq!((registry::dump(root), registry::listing(root)), before);
    error
}

#[test]
fn first_candidate_creates_collection_release_attempt_one_and_selection() {
    let (dir, catalog) = catalog();
    let mut wanted = candidate("demo", "2025-09", &small());
    wanted.collection_name = Some("Demo areas".into());
    let guard = catalog.begin_run(&wanted).unwrap();
    assert_eq!(
        (guard.collection_key(), guard.release_key()),
        ("demo", "2025-09")
    );
    assert_eq!(guard.attempt(), 1);
    assert!(is_live(&catalog.layout().lock_path(guard.run_id())).unwrap());

    let run = catalog.run(guard.run_id()).unwrap().unwrap();
    assert_eq!(run.status, RunStatus::Pending);
    assert_eq!((run.attempt, run.abandoned), (1, false));
    assert_eq!(run.release_id, *guard.release_id());
    assert_eq!((run.stage_metrics, run.progress), (json!({}), json!({})));
    assert_eq!(catalog.runs(Some("demo")).unwrap().len(), 1);
    assert_eq!(catalog.runs(Some("other")).unwrap().len(), 0);
    assert_eq!(catalog.runs(None).unwrap().len(), 1);

    let root = dir.path();
    let one = |sql: &str| registry::texts(root, sql).join("\n");
    assert_eq!(
        one("SELECT key || '=' || name AS v FROM collection"),
        "demo=Demo areas"
    );
    assert_eq!(one("SELECT status AS v FROM release"), "pending");
    assert_eq!(
        one("SELECT provider || '/' || license AS v FROM source_def"),
        "geojson/public"
    );
    assert_eq!(one("SELECT release_key AS v FROM source_release_def"), "1");
    assert_eq!(
        one("SELECT definition AS v FROM artifact_def"),
        r#"{"bytes":1,"cache_key":null,"format":"geojson","members":[],"operator_supplied":true,"required":true,"sha256":"aa","url":null}"#
    );
    assert_eq!(
        one(
            "SELECT logical_name || ' ' || expected_sha256 || ' ' || expected_bytes || ' ' ||
                ifnull(observed_sha256, 'unseen') AS v FROM import_run_artifact"
        ),
        "shapes aa 1 unseen"
    );
}

#[test]
fn collection_key_must_satisfy_both_name_rules() {
    let (dir, catalog) = catalog();
    let before = registry::dump(dir.path());
    // The first is a file name but no identifier; the second is the reverse.
    for key in ["2025", "_demo", "Demo", ""] {
        let error = catalog
            .begin_run(&candidate(key, "r1", &small()))
            .unwrap_err();
        assert!(matches!(error, Error::InvalidArgument(_)), "{key}: {error}");
    }
    assert_eq!(registry::dump(dir.path()), before);
}

#[test]
fn malformed_candidates_are_invalid_arguments() {
    let (_dir, catalog) = catalog();
    let good = candidate("demo", "r1", &small());
    let bad = |change: fn(&mut Candidate)| {
        let mut candidate = good.clone();
        change(&mut candidate);
        candidate
    };
    for candidate in [
        bad(|c| c.release_key = "../r1".into()),
        bad(|c| c.manifest_json = "[]".into()),
        bad(|c| c.manifest_json = "{".into()),
        bad(|c| c.manifest_sha256 = " ".into()),
        bad(|c| c.sources[0].license = String::new()),
        bad(|c| c.sources[0].artifacts[0].bytes = 0),
        bad(|c| c.sources[0].artifacts[0].logical_name = "a/b".into()),
        bad(|c| {
            let again = c.sources[0].artifacts[0].clone();
            c.sources[0].artifacts.push(again);
        }),
    ] {
        let error = catalog.begin_run(&candidate).unwrap_err();
        assert!(matches!(error, Error::InvalidArgument(_)), "{error:?}");
    }
}

#[test]
fn completed_identical_candidate_is_protected_and_writes_nothing() {
    let (dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &small(), false);
    let again = candidate("demo", "r1", &small());
    assert_eq!(
        refused(dir.path(), &catalog, &again),
        CandidateError::Protected
    );
}

#[test]
fn completed_changed_candidate_is_protected() {
    let (dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &small(), false);
    let changed = with_note(candidate("demo", "r1", &small()), "changed");
    assert_eq!(
        refused(dir.path(), &catalog, &changed),
        CandidateError::Protected
    );
}

#[test]
fn retired_published_previous_and_event_named_releases_are_protected() {
    // Each on a release that is not completed, so that only the named reason protects it.
    for protect in [
        "UPDATE release SET retired_at = 'then'",
        "INSERT INTO publication SELECT 'demo', id, NULL, 'then' FROM release WHERE release_key = 'r1'",
        "INSERT INTO publication SELECT 'demo', (SELECT id FROM release WHERE release_key = 'other'), id, 'then'
            FROM release WHERE release_key = 'r1'",
        "INSERT INTO publication_event (collection_key, release_id, kind, occurred_at)
            SELECT 'demo', id, 'published', 'then' FROM release WHERE release_key = 'r1'",
    ] {
        let (dir, catalog) = catalog();
        let wanted = candidate("demo", "r1", &small());
        for release in ["r1", "other"] {
            let guard = catalog.begin_run(&candidate("demo", release, &small())).unwrap();
            catalog.fail_run(&guard, "stopped").unwrap();
        }
        assert!(matches!(
            refused(dir.path(), &catalog, &wanted),
            CandidateError::Failed { .. }
        ));
        registry::execute(dir.path(), protect);
        assert_eq!(
            refused(dir.path(), &catalog, &wanted),
            CandidateError::Protected,
            "{protect}"
        );
    }
}

#[test]
fn release_without_a_run_is_orphan_candidate() {
    let (dir, catalog) = catalog();
    registry::execute(
        dir.path(),
        "INSERT INTO collection VALUES ('demo', 'Demo', NULL, 'then');
         INSERT INTO release (id, collection_key, release_key, status, manifest, manifest_sha256, created_at)
            VALUES ('11111111-1111-4111-8111-111111111111', 'demo', 'r1', 'pending', '{}', 'x', 'then');",
    );
    assert_eq!(
        refused(dir.path(), &catalog, &candidate("demo", "r1", &small())),
        CandidateError::OrphanCandidate
    );
}

#[test]
fn live_import_is_refused_while_lock_held() {
    let (dir, catalog) = catalog();
    let wanted = candidate("demo", "r1", &small());
    let guard = catalog.begin_run(&wanted).unwrap();
    let live = CandidateError::LiveImport {
        run_id: *guard.run_id(),
    };
    assert_eq!(refused(dir.path(), &catalog, &wanted), live);
    // The manifest makes no difference while someone is working.
    assert_eq!(refused(dir.path(), &catalog, &with_note(wanted, "x")), live);

    let mut child = child::spawn(&format!("begin|{}|r2", dir.path().display()));
    let error = refused(
        dir.path(),
        &catalog,
        &candidate("demo", "r2", &Spec::empty()),
    );
    let _ = child.kill();
    let _ = child.wait();
    let theirs = catalog
        .runs(None)
        .unwrap()
        .into_iter()
        .find(|run| run.release_key == "r2")
        .unwrap();
    assert_eq!(error, CandidateError::LiveImport { run_id: theirs.id });
}

#[test]
fn dead_importer_is_reported_abandoned() {
    let (dir, catalog) = catalog();
    let mut child = child::spawn(&format!("begin|{}|r1", dir.path().display()));
    child.kill().unwrap();
    child.wait().unwrap();
    let run = catalog.runs(None).unwrap().remove(0);
    support::wait_until_free(&catalog.layout().lock_path(&run.id));
    let run = catalog.run(&run.id).unwrap().unwrap();
    assert!(run.abandoned);
    assert_eq!(run.status, RunStatus::Pending);
    assert_eq!(
        refused(
            dir.path(),
            &catalog,
            &candidate("demo", "r1", &Spec::empty())
        ),
        CandidateError::Abandoned { run_id: run.id }
    );
}

#[test]
fn failed_identical_and_failed_changed_are_distinguished() {
    let (dir, catalog) = catalog();
    let wanted = candidate("demo", "r1", &small());
    let guard = catalog.begin_run(&wanted).unwrap();
    let run_id = *guard.run_id();
    catalog.fail_run(&guard, "stopped").unwrap();
    drop(guard);
    assert_eq!(
        refused(dir.path(), &catalog, &wanted),
        CandidateError::Failed { run_id }
    );
    assert_eq!(
        refused(dir.path(), &catalog, &with_note(wanted, "x")),
        CandidateError::ManifestChanged { run_id }
    );
}

#[test]
fn changed_source_definition_is_refused() {
    let (dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &small(), false);
    type Change = fn(&mut SourceInput);
    let changes: [(&str, Change); 12] = [
        ("provider of source src", |s| s.provider = "csv".into()),
        ("license of source src", |s| s.license = "other".into()),
        ("source_date of source src release 1", |s| {
            s.source_date = Some("2025-01-01".into())
        }),
        ("sha256", |s| s.artifacts[0].sha256 = "bb".into()),
        ("bytes", |s| s.artifacts[0].bytes = 2),
        ("url", |s| {
            s.artifacts[0].url = Some("https://example.test/a".into())
        }),
        ("format", |s| s.artifacts[0].format = "csv".into()),
        ("required", |s| s.artifacts[0].required = false),
        ("members", |s| s.artifacts[0].members = vec!["a.shp".into()]),
        ("cache_key", |s| s.artifacts[0].cache_key = Some("k".into())),
        ("operator_supplied", |s| {
            s.artifacts[0].operator_supplied = false
        }),
        // The definitions registered before the one that differs are rolled back with it.
        ("bytes", |s| {
            let mut new = s.artifacts[0].clone();
            new.logical_name = "added".into();
            s.artifacts[0].bytes = 3;
            s.artifacts.insert(0, new);
        }),
    ];
    for (field, change) in changes {
        let mut spec = small();
        change(&mut spec.sources[0]);
        let expected = if field.contains(' ') {
            field.to_string()
        } else {
            format!("{field} of artifact shapes in source src release 1")
        };
        assert_eq!(
            refused(dir.path(), &catalog, &candidate("demo", "r2", &spec)),
            CandidateError::SourceDefinitionChanged { what: expected }
        );
    }
}

#[test]
fn definition_registered_by_a_failed_attempt_is_immutable_too() {
    let (dir, catalog) = catalog();
    let guard = catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    catalog.fail_run(&guard, "stopped").unwrap();
    let mut spec = small();
    spec.sources[0].artifacts[0].sha256 = "bb".into();
    assert!(matches!(
        refused(dir.path(), &catalog, &candidate("demo", "r2", &spec)),
        CandidateError::SourceDefinitionChanged { .. }
    ));
    spec.sources[0].release_key = "2".into();
    catalog.begin_run(&candidate("demo", "r2", &spec)).unwrap();
}

#[test]
fn new_artifact_under_existing_source_release_is_accepted() {
    let (dir, catalog) = catalog();
    catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    let mut spec = small();
    let mut added = spec.sources[0].artifacts[0].clone();
    added.logical_name = "more".into();
    spec.sources[0].artifacts.push(added);
    catalog.begin_run(&candidate("demo", "r2", &spec)).unwrap();
    assert_eq!(
        registry::int(dir.path(), "SELECT count(*) AS v FROM artifact_def"),
        2
    );
}

#[test]
fn same_source_key_in_another_collection_is_independent() {
    let (dir, catalog) = catalog();
    catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    let mut spec = small();
    spec.sources[0].license = "other".into();
    catalog
        .begin_run(&candidate("second", "r1", &spec))
        .unwrap();
    assert_eq!(
        registry::texts(
            dir.path(),
            "SELECT collection_key || ' ' || source_key || ' ' || license AS v FROM source_def ORDER BY 1"
        ),
        ["demo src public", "second src other"]
    );
}

#[test]
fn run_and_release_keep_the_exact_manifest() {
    let (dir, catalog) = catalog();
    let mut wanted = candidate("demo", "r1", &small());
    // Spacing and key order are the caller's.
    wanted.manifest_json = "{ \"release\": \"r1\",  \"collection\": \"demo\" }".into();
    let _guard = catalog.begin_run(&wanted).unwrap();
    for table in ["import_run", "release"] {
        assert_eq!(
            registry::texts(
                dir.path(),
                &format!("SELECT manifest || ' ' || manifest_sha256 AS v FROM {table}")
            ),
            [format!(
                "{} {}",
                wanted.manifest_json, wanted.manifest_sha256
            )],
            "{table}"
        );
    }
}

#[test]
fn an_expected_digest_in_upper_case_is_stored_in_lower_case() {
    let (dir, catalog) = catalog();
    let mut spec = small();
    spec.sources[0].artifacts[0].sha256 = "AA".into();
    catalog.begin_run(&candidate("demo", "r1", &spec)).unwrap();
    // The same definition, so the same digest in lower case is no change.
    catalog
        .begin_run(&candidate("demo", "r2", &small()))
        .unwrap();
    assert_eq!(
        registry::texts(
            dir.path(),
            "SELECT expected_sha256 AS v FROM import_run_artifact
             UNION ALL SELECT definition ->> 'sha256' FROM artifact_def"
        ),
        ["aa", "aa", "aa"]
    );
}

#[test]
fn concurrent_begin_for_one_candidate_has_one_winner() {
    let (dir, _) = catalog();
    let barrier = std::sync::Barrier::new(2);
    // Each thread has its own connection, as two processes would.
    let results: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    let catalog = Catalog::open(dir.path()).unwrap();
                    barrier.wait();
                    catalog.begin_run(&candidate("demo", "r1", &small()))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let winner = results
        .iter()
        .find_map(|r| r.as_ref().ok())
        .expect("a winner");
    let loser = results
        .iter()
        .find_map(|r| r.as_ref().err())
        .expect("a loser");
    assert!(
        matches!(loser, Error::Candidate(CandidateError::LiveImport { run_id }) if run_id == winner.run_id()),
        "{loser:?}"
    );
}

#[test]
fn different_releases_begin_concurrently() {
    let (_dir, catalog) = catalog();
    let guards: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let catalog = &catalog;
                scope.spawn(move || {
                    catalog
                        .begin_run(&candidate("demo", &format!("r{i}"), &small()))
                        .unwrap()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(guards.len(), 8);
    assert!(catalog.runs(None).unwrap().iter().all(|run| !run.abandoned));
}
