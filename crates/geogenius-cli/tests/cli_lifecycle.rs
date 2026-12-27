mod support;

use serde_json::{Value, json};
use support::library::fixture::{candidate, complete, demo, small};
use support::{Site, execute};

const DRY: [&str; 4] = [
    "publish --collection demo --release r1",
    "rollback --collection demo",
    "retire --collection demo --keep 1",
    "gc",
];

/// Three releases, each published in turn.
fn three() -> Site {
    let site = Site::new();
    site.serve(&small(), &["r1", "r2", "r3"]);
    site
}

fn published(site: &Site) -> String {
    let published = site.catalog().published_release("demo").unwrap();
    published.unwrap().release_key
}

fn keys(releases: &Value) -> Vec<&str> {
    let releases = releases.as_array().unwrap().iter();
    releases
        .map(|r| r["release_key"].as_str().unwrap())
        .collect()
}

#[test]
fn without_yes_nothing_changes() {
    let site = three();
    // Something for `gc`: a run whose importer is gone, with files.
    {
        let catalog = geogenius::catalog::Catalog::open(site.root()).unwrap();
        let guard = catalog
            .begin_run(&candidate("demo", "r4", &small()))
            .unwrap();
        std::fs::create_dir_all(guard.work_dir()).unwrap();
        std::fs::write(guard.work_dir().join("scratch"), "x").unwrap();
        std::fs::write(guard.release_path(), "x").unwrap();
    }
    site.wait_until_free(&site.run_id());
    // Not even a lock file that is missing is put back.
    let run_id = site.release("r1").run_id.unwrap();
    std::fs::remove_file(site.catalog().layout().lock_path(&run_id)).unwrap();
    let before = site.everything();
    for args in DRY {
        let ran = site.run(args).exits(0).complains("add --yes");
        assert!(ran.out.starts_with("Would "), "{args}: {}", ran.out);
        assert!(!ran.out.contains("nothing"), "{args}: {}", ran.out);
        let ran = site.run(&format!("{args} --json")).exits(0);
        assert_eq!(ran.json()["dry_run"], true, "{args}");
        assert!(site.everything() == before, "{args} changed something");
    }
}

#[test]
fn commands_on_a_missing_root_exit_1_and_create_nothing() {
    let site = Site::new();
    for args in DRY {
        for args in [args.to_string(), format!("{args} --yes")] {
            site.run(&args).exits(1).complains("there is no catalog in");
            assert!(!site.root().exists(), "{args}");
        }
    }
}

#[test]
fn dry_run_reports_the_same_refusal_the_real_run_would() {
    let site = Site::new();
    site.serve(&small(), &["r1"]);
    for (args, reason) in [
        (
            "publish --collection demo --release r9",
            "release demo/r9 does not exist",
        ),
        (
            "rollback --collection demo",
            "has no previous release to roll back to",
        ),
        (
            "rollback --collection nobody",
            "collection nobody does not exist",
        ),
    ] {
        site.run(args).exits(1).complains(reason);
        site.run(&format!("{args} --yes"))
            .exits(1)
            .complains(reason);
    }
}

#[test]
fn publish_yes_moves_the_pointer_and_prints_release_and_previous() {
    let site = three();
    site.run("publish --collection demo --release r1 --yes")
        .exits(0)
        .says("published demo/r1 (")
        .says("instead of demo/r3 (");
    assert_eq!(published(&site), "r1");
    let done = site.run("publish --collection demo --release r2 --yes --json");
    let done = done.exits(0).json();
    assert_eq!(done["dry_run"], false);
    assert_eq!(done["did"]["release"]["release_key"], "r2");
    assert_eq!(done["did"]["previous"]["release_key"], "r1");
}

#[test]
fn publish_of_the_published_release_says_already_published() {
    let site = three();
    let args = "publish --collection demo --release r3";
    site.run(args)
        .exits(0)
        .says("Would change nothing")
        .says("already published");
    site.run(&format!("{args} --yes"))
        .exits(0)
        .says("is already published");
}

#[test]
fn publish_of_unverifiable_release_exits_1_listing_failures() {
    let site = three();
    let run_id = site.release("r1").run_id.unwrap();
    let file = site.catalog().layout().data_path(&run_id);
    execute(
        &file,
        "PRAGMA foreign_keys = OFF; DELETE FROM source_release;",
    );
    for args in [DRY[0].to_string(), format!("{} --yes", DRY[0])] {
        site.run(&args)
            .exits(1)
            .complains("release declares no source releases");
    }
    assert_eq!(published(&site), "r3");
}

#[test]
fn rollback_yes_swaps_and_prints_both_releases() {
    let site = three();
    site.run("rollback --collection demo --yes")
        .exits(0)
        .says("now: demo/r2 (")
        .says("was: demo/r3 (");
    assert_eq!(published(&site), "r2");
}

#[test]
fn retire_dry_run_lists_exactly_what_retire_yes_then_retires() {
    let site = three();
    let args = "retire --collection demo --keep 1 --json";
    let would = site.run(args).exits(0).json()["would"].clone();
    assert_eq!(keys(&would["retired"]), ["r2", "r1"]);
    let did = site.run(&format!("{args} --yes")).exits(0).json()["did"].clone();
    assert_eq!(keys(&did["retired"]), keys(&would["retired"]));
    assert!(did["retired"][0]["retired_at"].is_string());
    site.run("retire --collection demo --keep 1")
        .exits(0)
        .says("Would retire nothing");
}

#[test]
fn retire_prints_release_ids_so_a_host_can_prune_its_projections() {
    let site = three();
    let (gone, kept) = (site.release("r1").id, site.release("r2").id);
    let ran = site.run("retire --collection demo --keep 2 --yes").exits(0);
    let ran = ran.says(&gone.to_string());
    assert!(!ran.out.contains(&kept.to_string()));
}

#[test]
fn retire_reports_files_deleted_and_files_deferred_because_in_use() {
    let site = three();
    let catalog = site.catalog();
    let reading = catalog.pin_release(&site.release("r1").id).unwrap();
    let ran = site.run("retire --collection demo --keep 1 --yes --json");
    let did = ran.exits(0).json()["did"].clone();
    let deferred = did["files_deferred"].as_array().unwrap();
    assert_eq!(*deferred, [json!(reading.path())]);
    assert_eq!(did["files_deleted"].as_array().unwrap().len(), 1);
    assert!(reading.path().exists());

    let path = reading.path().to_path_buf();
    site.run("gc").exits(0).says("in use, so left alone");
    drop(reading);
    site.wait_until_free(&site.release("r1").run_id.unwrap());
    site.run("gc --yes").exits(0).says(path.to_str().unwrap());
    assert!(!path.exists());
}

#[test]
fn retire_keep_zero_is_a_usage_error() {
    let site = three();
    for args in ["", " --yes"] {
        site.run(&format!("retire --collection demo --keep 0{args}"))
            .exits(2)
            .complains("keep must be at least 1");
    }
}

#[test]
fn gc_yes_removes_leftovers_and_reports_them_the_runs_it_marked_failed_and_what_it_skipped() {
    let site = three();
    let catalog = geogenius::catalog::Catalog::open(site.root()).unwrap();
    let begin = |release| {
        catalog
            .begin_run(&candidate("demo", release, &small()))
            .unwrap()
    };
    let live = begin("live");
    let dead = begin("dead");
    let (dead_id, scratch) = (*dead.run_id(), dead.work_dir());
    std::fs::create_dir_all(&scratch).unwrap();
    drop(dead);
    site.wait_until_free(&dead_id);
    let did = site.run("gc --yes --json").exits(0).json()["did"].clone();
    assert_eq!(did["abandoned_runs"], json!([dead_id]));
    assert_eq!(did["in_use"], json!([live.run_id()]));
    assert_eq!(did["work_dirs"], json!([scratch]));
    assert!(!scratch.exists());
    let run = catalog.run(&dead_id).unwrap().unwrap();
    assert_eq!(run.status.as_str(), "failed");

    let dead = begin("dead-too");
    let dead_id = *dead.run_id();
    drop(dead);
    site.wait_until_free(&dead_id);
    site.run("gc --yes")
        .exits(0)
        .says("recorded these abandoned runs as failed")
        .says(&dead_id.to_string())
        .says("in use, so left alone")
        .says(&live.run_id().to_string());
}

#[test]
fn artifacts_lists_every_field_for_published_and_named_release() {
    let site = Site::new();
    site.publish("r1");
    let catalog = geogenius::catalog::Catalog::open(site.root()).unwrap();
    complete(&catalog, "demo", "unpublished", &demo(), false);

    let of_published = site
        .run("artifacts --collection demo --json")
        .exits(0)
        .json();
    assert_eq!(of_published.as_array().unwrap().len(), 1);
    let artifact = of_published[0].as_object().unwrap();
    let mut fields: Vec<_> = artifact.keys().map(String::as_str).collect();
    fields.sort();
    let expected = [
        "cache_key",
        "expected_bytes",
        "expected_sha256",
        "format",
        "logical_name",
        "observed_bytes",
        "observed_sha256",
        "operator_supplied",
        "origin",
        "path",
        "present",
        "required",
        "source_key",
        "source_release_key",
        "url",
        "validated_at",
    ];
    assert_eq!(fields, expected);
    assert_eq!(artifact["origin"], "operator_supplied");
    assert_eq!(artifact["present"], true);
    assert_eq!(artifact["observed_sha256"], artifact["expected_sha256"]);

    let named = site.run("artifacts --collection demo --release unpublished");
    named
        .exits(0)
        .says("shapes")
        .says("supplied by an operator")
        .says("(not there)");
    site.run("artifacts --collection demo --release none")
        .exits(1)
        .complains("release demo/none does not exist");
}

#[test]
fn retire_names_the_files_it_could_not_delete_yet() {
    let site = three();
    let reading = site.catalog().pin_release(&site.release("r1").id).unwrap();
    site.run("retire --collection demo --keep 1 --yes")
        .exits(0)
        .says("could not be deleted yet")
        .says(reading.path().to_str().unwrap());
}
