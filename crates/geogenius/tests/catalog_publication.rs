mod support;

use geogenius::Error;
use geogenius::catalog::{Catalog, Finished, ReleaseInfo, RunStatus};
use geogenius::ids::ReleaseId;
use geogenius::writer::ReleaseWriter;
use support::fixture::{candidate, catalog, complete, small};
use support::registry;

fn done(catalog: &Catalog, release: &str) -> Finished {
    complete(catalog, "demo", release, &small(), false)
}

fn published(catalog: &Catalog) -> Option<String> {
    catalog
        .published_release("demo")
        .unwrap()
        .map(|r| r.release_key)
}

fn keys(releases: &[ReleaseInfo]) -> Vec<&str> {
    releases.iter().map(|r| r.release_key.as_str()).collect()
}

#[test]
fn publish_requires_completed_and_not_retired() {
    let (dir, catalog) = catalog();
    let guard = catalog
        .begin_run(&candidate("demo", "r1", &small()))
        .unwrap();
    let error = catalog.publish(guard.release_id()).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("release {} is pending, not completed", guard.release_id())
    );
    let refused = catalog.release("demo", "r1").unwrap().unwrap();
    assert_eq!(refused.status, RunStatus::Pending);
    let retired = done(&catalog, "r2").release_id;
    registry::execute(
        dir.path(),
        "UPDATE release SET retired_at = 'then' WHERE release_key = 'r2'",
    );
    assert!(matches!(
        catalog.publish(&retired),
        Err(Error::ReleaseRetired { release_id }) if release_id == retired
    ));
    assert!(matches!(
        catalog.publish(&ReleaseId::new()),
        Err(Error::NotFound(_))
    ));
    assert_eq!(published(&catalog), None);
}

#[test]
fn publish_reinspects_the_file_and_rechecks_observations() {
    let (dir, catalog) = catalog();
    let unseen = done(&catalog, "unseen");
    registry::execute(
        dir.path(),
        "UPDATE import_run_artifact SET observed_sha256 = NULL, observed_bytes = NULL, validated_at = NULL",
    );
    for error in [
        catalog.publish(&unseen.release_id).unwrap_err(),
        catalog.plan_publish(&unseen.release_id).unwrap_err(),
    ] {
        assert_eq!(
            error.to_string(),
            format!(
                "import run {} has 1 required selected artifact without validated observations",
                unseen.run_id
            )
        );
    }

    // Swapped for an empty release with the same identity, then for a sound but different one.
    let swapped = done(&catalog, "swapped");
    let path = catalog.layout().data_path(&swapped.run_id);
    let meta = geogenius::verify::inspect_release(&path).unwrap().meta;
    std::fs::remove_file(&path).unwrap();
    let mut writer = ReleaseWriter::create(&path, &meta).unwrap();
    writer.declare(&[], &[], false).unwrap();
    writer.finalize().unwrap();
    match catalog.publish(&swapped.release_id).unwrap_err() {
        Error::Verification(failures) => {
            assert!(
                failures.contains(&"release contains no areas".to_string()),
                "{failures:?}"
            )
        }
        other => panic!("{other:?}"),
    }
    std::fs::remove_file(&path).unwrap();
    let mut writer = ReleaseWriter::create(&path, &meta).unwrap();
    let mut spec = small();
    spec.area("zip", "2", "Two").centroid = Some((2.0, 2.0));
    writer
        .declare(&spec.authorities, &spec.types, false)
        .unwrap();
    writer.put_sources(&spec.sources).unwrap();
    writer.upsert_areas(&spec.areas).unwrap();
    writer.finalize().unwrap();
    let error = catalog.publish(&swapped.release_id).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("has changed since it was completed"),
        "{error}"
    );
    assert_eq!(published(&catalog), None);
}

#[test]
fn republishing_the_published_release_is_a_no_op_without_event() {
    let (dir, catalog) = catalog();
    done(&catalog, "r0");
    let first = complete(&catalog, "demo", "r1", &small(), true);
    let second = complete(&catalog, "demo", "r2", &small(), true);
    let before = registry::dump(dir.path());
    let outcome = catalog.publish(&second.release_id).unwrap();
    assert!(outcome.already_published);
    assert_eq!(outcome.previous, None);
    assert_eq!(registry::dump(dir.path()), before);
    // So the way back is still there.
    assert_eq!(catalog.rollback("demo").unwrap().now.id, first.release_id);
}

#[test]
fn publish_reports_previous_and_event_sequence_increases() {
    let (dir, catalog) = catalog();
    let (r1, r2) = (done(&catalog, "r1"), done(&catalog, "r2"));
    let first = catalog.publish(&r1.release_id).unwrap();
    assert_eq!((first.previous, first.already_published), (None, false));
    let second = catalog.publish(&r2.release_id).unwrap();
    assert_eq!(second.release.release_key, "r2");
    assert_eq!(second.previous.unwrap().release_key, "r1");
    assert_eq!(published(&catalog).as_deref(), Some("r2"));
    assert_eq!(
        registry::texts(
            dir.path(),
            "SELECT event.sequence || ' ' || kind || ' ' || release_key AS v
             FROM publication_event AS event JOIN release ON release.id = release_id ORDER BY sequence"
        ),
        ["1 published r1", "2 published r2"]
    );
}

#[test]
fn plan_publish_reports_the_same_outcome_and_writes_nothing() {
    let (dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &small(), true);
    let r2 = done(&catalog, "r2").release_id;
    let before = registry::dump(dir.path());
    let plan = catalog.plan_publish(&r2).unwrap();
    assert_eq!(registry::dump(dir.path()), before);
    assert_eq!(catalog.publish(&r2).unwrap(), plan);
    assert!(catalog.plan_publish(&r2).unwrap().already_published);
}

#[test]
fn rollback_swaps_pointer_and_previous_and_appends_rolled_back() {
    let (dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &small(), true);
    complete(&catalog, "demo", "r2", &small(), true);
    let outcome = catalog.rollback("demo").unwrap();
    assert_eq!(keys(&[outcome.now, outcome.was]), ["r1", "r2"]);
    assert_eq!(published(&catalog).as_deref(), Some("r1"));
    let outcome = catalog.rollback("demo").unwrap();
    assert_eq!(keys(&[outcome.now, outcome.was]), ["r2", "r1"]);
    assert_eq!(
        registry::texts(
            dir.path(),
            "SELECT kind AS v FROM publication_event ORDER BY sequence"
        ),
        ["published", "published", "rolled_back", "rolled_back"]
    );
}

#[test]
fn rollback_of_unknown_collection_is_an_error() {
    let (_dir, catalog) = catalog();
    for error in [catalog.rollback("nope"), catalog.plan_rollback("nope")] {
        let error = error.unwrap_err();
        assert!(matches!(error, Error::NotFound(_)));
        assert_eq!(error.to_string(), "collection nope does not exist");
    }
    assert!(catalog.published_release("nope").unwrap().is_none());
}

#[test]
fn rollback_without_previous_is_an_error() {
    let (dir, catalog) = catalog();
    let expected = "collection demo has no previous release to roll back to";
    let r1 = done(&catalog, "r1");
    assert_eq!(catalog.rollback("demo").unwrap_err().to_string(), expected);
    catalog.publish(&r1.release_id).unwrap();
    let before = registry::dump(dir.path());
    assert_eq!(catalog.rollback("demo").unwrap_err().to_string(), expected);
    assert_eq!(
        catalog.plan_rollback("demo").unwrap_err().to_string(),
        expected
    );
    assert_eq!(registry::dump(dir.path()), before);
}

#[test]
fn plan_rollback_writes_nothing_and_gives_the_same_answer() {
    let (dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &small(), true);
    complete(&catalog, "demo", "r2", &small(), true);
    let before = registry::dump(dir.path());
    let plan = catalog.plan_rollback("demo").unwrap();
    assert_eq!(registry::dump(dir.path()), before);
    assert_eq!(catalog.rollback("demo").unwrap(), plan);
}

/// Completed releases with completion times in name order, however fast they were built.
fn five(dir: &tempfile::TempDir, catalog: &Catalog) {
    for i in 1..=5 {
        done(catalog, &format!("r{i}"));
        registry::execute(
            dir.path(),
            &format!(
                "UPDATE release SET completed_at = '2025-01-0{i}T00:00:00.000000Z' WHERE release_key = 'r{i}'"
            ),
        );
    }
}

#[test]
fn retire_keeps_published_plus_newest() {
    let (dir, catalog) = catalog();
    five(&dir, &catalog);
    catalog
        .publish(&catalog.release("demo", "r2").unwrap().unwrap().id)
        .unwrap();
    let outcome = catalog.retire_releases("demo", 2).unwrap();
    assert_eq!(keys(&outcome.retired), ["r4", "r3", "r1"]);
    let mut left: Vec<_> = catalog
        .releases("demo")
        .unwrap()
        .into_iter()
        .filter(|r| r.retired_at.is_none())
        .map(|r| r.release_key)
        .collect();
    left.sort();
    assert_eq!(left, ["r2", "r5"]);
    assert_eq!(catalog.retire_releases("demo", 2).unwrap().retired, []);
}

#[test]
fn retire_leaves_unfinished_releases_alone() {
    let (_dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &small(), true);
    let guard = catalog
        .begin_run(&candidate("demo", "r2", &small()))
        .unwrap();
    assert_eq!(catalog.retire_releases("demo", 1).unwrap().retired, []);
    assert_eq!(
        catalog.release("demo", "r2").unwrap().unwrap().retired_at,
        None
    );
    drop(guard);
}

#[test]
fn retire_orders_by_completed_at_then_id() {
    let (dir, catalog) = catalog();
    let mut ids = [
        done(&catalog, "r1").release_id,
        done(&catalog, "r2").release_id,
    ];
    registry::execute(dir.path(), "UPDATE release SET completed_at = 'same'");
    ids.sort();
    let retired = catalog.retire_releases("demo", 1).unwrap().retired;
    assert_eq!(retired.iter().map(|r| r.id).collect::<Vec<_>>(), [ids[0]]);
}

#[test]
fn retire_of_unknown_collection_is_an_error() {
    let (_dir, catalog) = catalog();
    for error in [
        catalog.retire_releases("nope", 1).unwrap_err(),
        catalog.plan_retire("nope", 1).unwrap_err(),
    ] {
        assert_eq!(error.to_string(), "collection nope does not exist");
    }
}

#[test]
fn retire_keep_zero_is_refused() {
    let (_dir, catalog) = catalog();
    done(&catalog, "r1");
    let error = catalog.retire_releases("demo", 0).unwrap_err();
    assert!(matches!(error, Error::InvalidArgument(_)));
    assert_eq!(error.to_string(), "keep must be at least 1");
}

#[test]
fn retire_clears_previous_when_it_was_retired() {
    let (_dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &small(), true);
    complete(&catalog, "demo", "r2", &small(), true);
    catalog.retire_releases("demo", 1).unwrap();
    assert_eq!(
        catalog.rollback("demo").unwrap_err().to_string(),
        "collection demo has no previous release to roll back to"
    );
    assert_eq!(published(&catalog).as_deref(), Some("r2"));
}

#[test]
fn retire_keeps_release_rows_and_marks_retired_at() {
    let (_dir, catalog) = catalog();
    let r1 = complete(&catalog, "demo", "r1", &small(), true);
    complete(&catalog, "demo", "r2", &small(), true);
    let retired = catalog
        .retire_releases("demo", 1)
        .unwrap()
        .retired
        .remove(0);
    let stored = catalog.release("demo", "r1").unwrap().unwrap();
    assert_eq!(stored, retired);
    assert!(stored.retired_at.is_some());
    // Not a second time.
    assert!(
        catalog
            .retire_releases("demo", 1)
            .unwrap()
            .retired
            .is_empty()
    );
    assert_eq!(catalog.release("demo", "r1").unwrap().unwrap(), stored);
    assert_eq!(
        (stored.status, stored.run_id),
        (RunStatus::Completed, Some(r1.run_id))
    );
}

#[test]
fn plan_retire_changes_nothing_and_lists_what_retire_then_retires() {
    let (dir, catalog) = catalog();
    five(&dir, &catalog);
    let before = (registry::dump(dir.path()), registry::listing(dir.path()));
    let plan = catalog.plan_retire("demo", 2).unwrap();
    assert_eq!(
        (registry::dump(dir.path()), registry::listing(dir.path())),
        before
    );
    assert_eq!(keys(&plan), ["r3", "r2", "r1"]);
    let retired = catalog.retire_releases("demo", 2).unwrap().retired;
    assert_eq!(keys(&retired), keys(&plan));
}

#[test]
fn release_at_follows_events_including_rollback() {
    let (dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &small(), true);
    complete(&catalog, "demo", "r2", &small(), true);
    catalog.rollback("demo").unwrap();
    // The last two events at one instant: the later one counts.
    registry::execute(
        dir.path(),
        "UPDATE publication_event SET occurred_at = '2025-01-01T00:00:00.000000Z' WHERE sequence = 1;
         UPDATE publication_event SET occurred_at = '2025-02-01T00:00:00.000000Z' WHERE sequence = 2;
         INSERT INTO publication_event (collection_key, release_id, kind, occurred_at)
            SELECT collection_key, release_id, 'published', '2025-02-01T00:00:00.000000Z'
            FROM publication_event WHERE sequence = 1;
         UPDATE publication_event SET occurred_at = '2025-03-01T00:00:00.500000Z' WHERE sequence = 3;",
    );
    let at = |as_of: &str| {
        catalog
            .release_at("demo", as_of)
            .unwrap()
            .map(|r| r.release_key)
    };
    assert_eq!(at("2024-12-31T23:59:59Z"), None);
    // The event's own instant, spelled without its fraction and in another zone.
    assert_eq!(at("2025-01-01T00:00:00Z").as_deref(), Some("r1"));
    assert_eq!(at("2025-01-01T01:00:00+01:00").as_deref(), Some("r1"));
    assert_eq!(at("2025-01-01T00:00:00+01:00"), None);
    assert_eq!(at("2025-02-01T00:00:00Z").as_deref(), Some("r1"));
    assert_eq!(at("2025-03-01T00:00:01Z").as_deref(), Some("r1"));
    registry::execute(
        dir.path(),
        "DELETE FROM publication_event WHERE sequence = 4",
    );
    assert_eq!(at("2025-02-15T00:00:00Z").as_deref(), Some("r2"));
    assert_eq!(at("2025-03-01T00:00:00.4Z").as_deref(), Some("r2"));
    assert_eq!(at("2025-03-01T00:00:00.5Z").as_deref(), Some("r1"));
    assert_eq!(
        catalog.release_at("nope", "2025-01-01T00:00:00Z").unwrap(),
        None
    );
    assert!(matches!(
        catalog.release_at("demo", "yesterday"),
        Err(Error::InvalidArgument(_))
    ));
}

#[test]
fn retire_keeps_as_many_when_nothing_is_published() {
    let (dir, catalog) = catalog();
    five(&dir, &catalog);
    assert_eq!(catalog.published_release("demo").unwrap(), None);
    assert_eq!(
        keys(&catalog.plan_retire("demo", 2).unwrap()),
        ["r3", "r2", "r1"]
    );
    let retired = catalog.retire_releases("demo", 1).unwrap().retired;
    assert_eq!(keys(&retired), ["r4", "r3", "r2", "r1"]);
    assert_eq!(catalog.retire_releases("demo", 1).unwrap().retired, []);
}

#[test]
fn rollback_to_a_file_that_cannot_be_used_changes_nothing() {
    let (dir, catalog) = catalog();
    let r1 = complete(&catalog, "demo", "r1", &small(), true);
    complete(&catalog, "demo", "r2", &small(), true);
    let file = catalog.layout().data_path(&r1.run_id);
    let before = registry::dump(dir.path());
    let refused = || {
        for error in [
            catalog.plan_rollback("demo").unwrap_err(),
            catalog.rollback("demo").unwrap_err(),
        ] {
            assert!(
                !error.to_string().contains("no previous release"),
                "{error}"
            );
        }
        assert_eq!(registry::dump(dir.path()), before);
    };
    registry::execute_file(&file, "UPDATE area_name SET name = 'changed'");
    refused();
    std::fs::remove_file(&file).unwrap();
    refused();
    assert!(catalog.snapshot().is_ok());
}
