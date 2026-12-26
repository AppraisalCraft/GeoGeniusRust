mod support;

use geogenius::Error;
use geogenius::geom::overlay::RelationType::Contains;
use geogenius::read::{CodeOptions, Filter, MatchMethod, Snapshot};
use serde_json::json;
use std::collections::BTreeMap;
use support::fixture::{Spec, candidate, catalog, complete, demo, keys, seeds, serving, small};

fn by_code(snapshot: &Snapshot, code_type: &str, value: &str, filter: &Filter) -> Vec<String> {
    let rows = snapshot
        .areas_by_code(code_type, value, &CodeOptions::default(), filter)
        .unwrap();
    keys(&rows).into_iter().map(String::from).collect()
}

fn below(parent: &str, depth: u32) -> CodeOptions {
    CodeOptions {
        parent_area_key: Some(parent.into()),
        parent_max_depth: depth,
    }
}

fn message<T: std::fmt::Debug>(result: geogenius::Result<T>) -> String {
    match result {
        Err(error @ Error::InvalidArgument(_)) => error.to_string(),
        other => panic!("expected an invalid argument, got {other:?}"),
    }
}

/// One coded point area.
fn coded(code: &str) -> Spec {
    let mut spec = Spec::empty();
    spec.area("zip", code, code).centroid = Some((1.0, 1.0));
    spec.code("zip", code, "zip", "shared");
    spec
}

#[test]
fn snapshot_reads_published_releases_of_every_collection() {
    let (_dir, catalog) = catalog();
    complete(&catalog, "one", "r1", &coded("1"), true);
    complete(&catalog, "two", "r1", &coded("2"), true);
    complete(&catalog, "three", "r1", &coded("3"), false);
    let snapshot = catalog.snapshot().unwrap();
    let served: Vec<_> = snapshot
        .releases()
        .into_iter()
        .map(|r| r.collection_key)
        .collect();
    assert_eq!(served, ["one", "two"]);
    assert_eq!(
        by_code(&snapshot, "zip", "shared", &Filter::default()),
        ["zip:1", "zip:2"]
    );
}

#[test]
fn snapshot_is_stable_across_a_later_publish_and_retire() {
    let (_dir, catalog) = catalog();
    let old = complete(&catalog, "demo", "r1", &coded("1"), true);
    let snapshot = catalog.snapshot().unwrap();
    complete(&catalog, "demo", "r2", &coded("2"), true);
    let retired = catalog.retire_releases("demo", 1).unwrap();
    let file = catalog.layout().data_path(&old.run_id);
    assert_eq!(retired.files_deferred, std::slice::from_ref(&file));
    let all = Filter::default();
    assert_eq!(by_code(&snapshot, "zip", "shared", &all), ["zip:1"]);
    assert_eq!(snapshot.releases()[0].release_key, "r1");
    // Named outright, a release the snapshot already holds still answers.
    let named = Filter {
        release: Some(old.release_id),
        ..Filter::default()
    };
    assert_eq!(by_code(&snapshot, "zip", "shared", &named), ["zip:1"]);
    let newer = catalog.snapshot().unwrap();
    assert_eq!(by_code(&newer, "zip", "shared", &all), ["zip:2"]);
    assert!(file.exists());
    drop(snapshot);
    support::wait_until_free(&catalog.layout().lock_path(&old.run_id));
    catalog.gc().unwrap();
    assert!(!file.exists());
}

#[test]
fn explicit_release_reads_an_unpublished_release() {
    let (_dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &coded("1"), true);
    let next = complete(&catalog, "demo", "r2", &coded("2"), false);
    let alone = complete(&catalog, "other", "r1", &coded("3"), false);
    let snapshot = catalog.snapshot().unwrap();
    for (release, expected) in [(next.release_id, "zip:2"), (alone.release_id, "zip:3")] {
        let filter = Filter {
            release: Some(release),
            ..Filter::default()
        };
        assert_eq!(by_code(&snapshot, "zip", "shared", &filter), [expected]);
        assert_eq!(by_code(&snapshot, "zip", "shared", &filter), [expected]);
    }
    // Having been read does not make them part of what is published.
    assert_eq!(
        by_code(&snapshot, "zip", "shared", &Filter::default()),
        ["zip:1"]
    );
    assert_eq!(snapshot.releases().len(), 1);
}

#[test]
fn explicit_retired_release_is_release_retired() {
    let (_dir, catalog) = catalog();
    let old = complete(&catalog, "demo", "r1", &small(), true);
    complete(&catalog, "demo", "r2", &small(), true);
    catalog.retire_releases("demo", 1).unwrap();
    let snapshot = catalog.snapshot().unwrap();
    let filter = Filter {
        release: Some(old.release_id),
        ..Filter::default()
    };
    let result = snapshot.areas_by_code("zip", "1", &CodeOptions::default(), &filter);
    assert!(
        matches!(result, Err(Error::ReleaseRetired { release_id }) if release_id == old.release_id)
    );
}

#[test]
fn code_lookup_returns_full_rows() {
    let mut spec = demo();
    spec.code("place", "100", "alt", "b");
    spec.code("place", "100", "alt", "a");
    spec.code("place", "100", "fips", "48201");
    let place = spec.areas.iter_mut().find(|a| a.code == "100").unwrap();
    place.centroid = Some((0.75, 0.6));
    place.attributes = json!({"population": 4200, "lsad": "town"})
        .as_object()
        .unwrap()
        .clone();
    let (_dir, catalog) = catalog();
    let done = complete(&catalog, "demo", "r1", &spec, true);
    let rows = catalog
        .snapshot()
        .unwrap()
        .areas_by_code("fips", "48201", &CodeOptions::default(), &Filter::default())
        .unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(
        (
            row.collection_key.as_str(),
            row.release_key.as_str(),
            row.release_id
        ),
        ("demo", "r1", done.release_id)
    );
    assert_eq!(
        (
            row.area_key.as_str(),
            row.authority.as_str(),
            row.area_type.as_str(),
            row.type_rank
        ),
        ("census:place:100", "census", "place", 30)
    );
    assert_eq!(row.name.as_deref(), Some("Springfield"));
    assert_eq!(row.centroid, Some((0.75, 0.6)));
    assert_eq!(
        serde_json::Value::Object(row.attributes.clone()),
        json!({"population": 4200, "lsad": "town"})
    );
    assert_eq!(row.match_method, MatchMethod::Code);
    assert_eq!(row.match_method.as_str(), "code");
    assert_eq!(
        (
            row.distance_m,
            row.intersection_area_m2,
            row.coverage_of_input,
            row.coverage_of_area
        ),
        (None, None, None, None)
    );
    assert_eq!(row.score, None);
    // Grouped by type, each group sorted.
    assert_eq!(
        row.codes,
        BTreeMap::from([
            ("alt".to_string(), vec!["a".to_string(), "b".to_string()]),
            ("fips".to_string(), vec!["48201".to_string()]),
        ])
    );
}

#[test]
fn area_without_codes_has_an_empty_map() {
    let (_dir, catalog) = serving(&demo());
    let rows = catalog
        .snapshot()
        .unwrap()
        .areas_for_point(
            0.7,
            0.7,
            &Filter {
                types: vec!["place".into()],
                ..Filter::default()
            },
        )
        .unwrap();
    assert_eq!(keys(&rows), ["place:100"]);
    assert!(rows[0].codes.is_empty());
}

#[test]
fn blank_code_type_or_value_is_invalid_argument() {
    let (_dir, catalog) = serving(&demo());
    let snapshot = catalog.snapshot().unwrap();
    let (options, filter) = (CodeOptions::default(), Filter::default());
    let expected = "code type and code value are required";
    for (code_type, value) in [("", "1"), ("  ", "1"), ("zip", ""), ("zip", " ")] {
        assert_eq!(
            message(snapshot.areas_by_code(code_type, value, &options, &filter)),
            expected
        );
    }
    assert_eq!(
        message(snapshot.areas_by_code_many("", &[], &options, &filter)),
        expected
    );
    assert_eq!(
        message(snapshot.areas_by_code_many(
            "zip",
            &["00001".into(), "".into()],
            &options,
            &filter
        )),
        expected
    );
}

#[test]
fn collection_and_type_filters_apply() {
    let (_dir, catalog) = catalog();
    let mut spec = coded("1");
    spec.shape(
        "place",
        "9",
        "Nine",
        support::fixtures::rect(0.0, 0.0, 1.0, 1.0),
    );
    spec.code("place", "9", "zip", "shared");
    complete(&catalog, "one", "r1", &spec, true);
    complete(&catalog, "two", "r1", &coded("2"), true);
    let snapshot = catalog.snapshot().unwrap();
    let find = |collections: &[&str], types: &[&str]| {
        let filter = Filter {
            collections: collections.iter().map(|s| s.to_string()).collect(),
            types: types.iter().map(|s| s.to_string()).collect(),
            ..Filter::default()
        };
        by_code(&snapshot, "zip", "shared", &filter)
    };
    assert_eq!(find(&[], &[]), ["place:9", "zip:1", "zip:2"]);
    assert_eq!(find(&["one"], &[]), ["place:9", "zip:1"]);
    assert_eq!(find(&["one", "two"], &["zip"]), ["zip:1", "zip:2"]);
    assert_eq!(find(&["two"], &["place"]), [""; 0]);
    assert_eq!(find(&["nope"], &[]), [""; 0]);
    assert_eq!(find(&[], &["nope"]), [""; 0]);
    assert_eq!(find(&[], &["nope", "place"]), ["place:9"]);
}

#[test]
fn retired_areas_hidden_unless_included() {
    let mut spec = coded("1");
    spec.area("zip", "2", "Two").centroid = Some((2.0, 2.0));
    spec.code("zip", "2", "zip", "shared");
    spec.retire("zip:2");
    let (_dir, catalog) = serving(&spec);
    let snapshot = catalog.snapshot().unwrap();
    assert_eq!(
        by_code(&snapshot, "zip", "shared", &Filter::default()),
        ["zip:1"]
    );
    let all = Filter {
        include_retired: true,
        ..Filter::default()
    };
    assert_eq!(
        by_code(&snapshot, "zip", "shared", &all),
        ["zip:1", "zip:2"]
    );
}

/// Two states, each with a city of the same slug (test_lookup.sql), and one a level deeper.
fn washingtons() -> Spec {
    let mut spec = Spec::empty();
    for state in ["PA", "OH"] {
        for (kind, code) in [("zip", state.to_string()), ("zip", format!("{state}-WASH"))] {
            spec.area(kind, &code, &code).centroid = Some((1.0, 1.0));
        }
        spec.code("zip", &format!("{state}-WASH"), "slug", "washington");
        spec.relate(
            &format!("zip:{state}"),
            &format!("zip:{state}-WASH"),
            Contains,
        );
    }
    spec.area("zip", "PA-WASH-X", "X").centroid = Some((1.0, 1.0));
    spec.code("zip", "PA-WASH-X", "slug", "washington");
    spec.relate("zip:PA-WASH", "zip:PA-WASH-X", Contains);
    spec
}

#[test]
fn parent_scope_limits_to_descendants_within_depth() {
    let (_dir, catalog) = serving(&washingtons());
    let snapshot = catalog.snapshot().unwrap();
    let find = |options: &CodeOptions| {
        let rows = snapshot
            .areas_by_code("slug", "washington", options, &Filter::default())
            .unwrap();
        keys(&rows).join(" ")
    };
    assert_eq!(
        find(&CodeOptions::default()),
        "zip:OH-WASH zip:PA-WASH zip:PA-WASH-X"
    );
    assert_eq!(find(&below("census:zip:PA", 1)), "zip:PA-WASH");
    assert_eq!(
        find(&below("census:zip:PA", 2)),
        "zip:PA-WASH zip:PA-WASH-X"
    );
    assert_eq!(find(&below("census:zip:OH", 9)), "zip:OH-WASH");
    assert_eq!(find(&below("census:zip:OH-WASH", 1)), "");
    assert_eq!(find(&below("census:zip:nope", 1)), "");
}

#[test]
fn parent_depth_zero_is_invalid_argument_when_a_parent_is_given() {
    let (_dir, catalog) = serving(&washingtons());
    let snapshot = catalog.snapshot().unwrap();
    let find = |options: &CodeOptions| {
        snapshot.areas_by_code("slug", "washington", options, &Filter::default())
    };
    assert_eq!(
        message(find(&below("census:zip:PA", 0))),
        "max depth must be at least 1"
    );
    assert_eq!(message(find(&below(" ", 1))), "area key is required");
    let no_parent = CodeOptions {
        parent_area_key: None,
        parent_max_depth: 0,
    };
    assert_eq!(find(&no_parent).unwrap().len(), 3);
}

#[test]
fn many_returns_seeds_in_input_order_and_skips_misses() {
    let mut spec = Spec::empty();
    for (code, value) in [("1", "a"), ("2", "b"), ("3", "b")] {
        spec.area("zip", code, code).centroid = Some((1.0, 1.0));
        spec.code("zip", code, "zip", value);
    }
    let (_dir, catalog) = serving(&spec);
    let snapshot = catalog.snapshot().unwrap();
    let many = |values: &[&str]| {
        let values: Vec<String> = values.iter().map(|v| v.to_string()).collect();
        let rows = snapshot
            .areas_by_code_many("zip", &values, &CodeOptions::default(), &Filter::default())
            .unwrap();
        seeds(&rows)
    };
    assert_eq!(many(&["b", "zz", "a"]), ["b>zip:2", "b>zip:3", "a>zip:1"]);
    assert_eq!(many(&["a", "a"]), ["a>zip:1", "a>zip:1"]);
    assert_eq!(many(&[]), [""; 0]);
}

#[test]
fn hydration_handles_more_ids_than_one_statement_takes() {
    let mut spec = Spec::empty();
    // Written backwards, so that the order of the ids is not the order of the keys.
    for i in (0..2_000).rev() {
        let code = format!("{i:04}");
        spec.area("zip", &code, &code).centroid = Some((1.0, 1.0));
        spec.code("zip", &code, "zip", "shared");
        spec.code("zip", &code, "own", &code);
    }
    let (_dir, catalog) = serving(&spec);
    let rows = catalog
        .snapshot()
        .unwrap()
        .areas_by_code("zip", "shared", &CodeOptions::default(), &Filter::default())
        .unwrap();
    assert_eq!(rows.len(), 2_000);
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row.area_key, format!("census:zip:{i:04}"));
        assert_eq!(row.codes["own"], [format!("{i:04}")]);
        assert_eq!(row.name, Some(format!("{i:04}")));
    }
}

#[test]
fn a_snapshot_of_an_inspected_or_empty_catalog_works() {
    let (dir, catalog) = catalog();
    assert!(catalog.snapshot().unwrap().releases().is_empty());
    let _running = catalog
        .begin_run(&candidate("demo", "r0", &small()))
        .unwrap();
    complete(&catalog, "demo", "r1", &coded("1"), true);
    let looking = geogenius::catalog::Catalog::inspect(dir.path()).unwrap();
    let snapshot = looking.snapshot().unwrap();
    assert_eq!(
        by_code(&snapshot, "zip", "shared", &Filter::default()),
        ["zip:1"]
    );
}
