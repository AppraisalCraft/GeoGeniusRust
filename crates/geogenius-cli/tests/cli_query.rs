mod support;

use geogenius::catalog::Catalog;
use serde_json::{Value, json};
use support::Site;
use support::library::fixture::{candidate, complete, demo, small};

fn serving() -> Site {
    let site = Site::new();
    site.serve(&demo(), &["r1"]);
    site
}

fn found(site: &Site, args: &str) -> Value {
    site.run(&format!("query {args}")).exits(0).json()
}

/// The area keys of an answer, without the authority.
fn keys(site: &Site, args: &str) -> Vec<String> {
    let found = found(site, args);
    let areas = found.as_array().unwrap().iter();
    areas
        .map(|area| area["area_key"].as_str().unwrap().replace("census:", ""))
        .collect()
}

#[test]
fn point_returns_area_matches_as_json() {
    let site = serving();
    let areas = found(&site, "point --lon 0.7 --lat 0.7");
    let areas = areas.as_array().unwrap();
    assert_eq!(areas.len(), 3);
    assert_eq!(areas[0]["area_key"], "census:county:001");
    assert_eq!(areas[0]["release_key"], "r1");
    assert_eq!(areas[0]["match_method"], "containment");
    assert_eq!(areas[0]["codes"], json!({"fips": ["01001"]}));
    assert_eq!(areas[1]["area_key"], "census:place:100");
    assert_eq!(areas[1]["codes"], json!({}));
    assert_eq!(areas[1]["name"], "Springfield");
}

#[test]
fn near_with_and_without_limit() {
    let site = serving();
    let near = "near --lon 0.7 --lat 0.7 --radius-m 1000000";
    let all = keys(&site, near);
    assert_eq!(all.len(), 10);
    assert_eq!(keys(&site, &format!("{near} --no-limit")), all);
    assert_eq!(keys(&site, &format!("{near} --limit 2")), all[..2]);
    site.run(&format!("query {near} --limit 2 --no-limit"))
        .exits(2);
}

#[test]
fn code_uses_code_type_and_type_filters_area_types() {
    let site = serving();
    let code = "code --code-type fips --value 01001";
    assert_eq!(keys(&site, code), ["county:001"]);
    assert_eq!(
        keys(&site, &format!("{code} --type county")),
        ["county:001"]
    );
    assert!(keys(&site, &format!("{code} --type fips")).is_empty());
    site.run("query code --type fips --value 01001").exits(2);
}

#[test]
fn code_with_parent_scope_and_depth() {
    let site = serving();
    let below =
        |parent: &str| format!("code --code-type zip --value 00001 --parent census:{parent}");
    assert_eq!(keys(&site, &below("county:001")), ["zip:00001"]);
    assert!(keys(&site, &below("county:002")).is_empty());
    assert!(keys(&site, &below("state:AA")).is_empty());
    let deep = format!("{} --parent-depth 2", below("state:AA"));
    assert_eq!(keys(&site, &deep), ["zip:00001"]);
}

#[test]
fn search_text_with_spaces_and_quotes() {
    let site = serving();
    for (text, first) in [
        ("old springfield", "place:100"),
        ("\"West\" 'County'", "county:001"),
    ] {
        let mut command = site.command("query search");
        let ran = support::Ran::of(command.arg(text).output().unwrap()).exits(0);
        assert_eq!(ran.json()[0]["area_key"], format!("census:{first}"));
    }
}

#[test]
fn children_and_ancestors_honour_depth_and_classification() {
    let site = serving();
    let one = keys(&site, "children census:county:001");
    assert_eq!(one, ["place:100", "place:200", "zip:00001", "zip:00002"]);
    let args = "children census:county:001 --classification contains";
    assert_eq!(keys(&site, args), ["place:100", "zip:00001", "zip:00002"]);
    let args =
        "children census:county:001 --classification mostly_contains --classification overlaps";
    assert_eq!(keys(&site, args), ["place:200"]);
    assert_eq!(keys(&site, "ancestors census:zip:00001"), ["county:001"]);
    assert_eq!(
        keys(&site, "ancestors census:zip:00001 --depth 2"),
        ["county:001", "state:AA"]
    );
    site.run("query children census:county:001 --classification near")
        .exits(2)
        .complains("expected contains, mostly_contains or overlaps");
}

#[test]
fn related_rejects_depth() {
    let site = serving();
    let related = keys(&site, "related census:place:100 --type county");
    assert_eq!(related, ["county:001"]);
    site.run("query related census:place:100 --depth 2")
        .exits(2);
}

#[test]
fn resolve_takes_the_elixir_shaped_json() {
    let site = serving();
    let resolve = |input: &str| {
        let mut command = site.command("query resolve --type place --input");
        support::Ran::of(command.arg(input).output().unwrap())
    };
    let found = resolve(r#"{"lon":0.7,"lat":0.7,"strategies":["code","containment"]}"#);
    let found = found.exits(0).json();
    assert_eq!(found.as_array().unwrap().len(), 1);
    assert_eq!(found[0]["area_key"], "census:place:100");
    resolve(r#"{"lon":0.7,"latitude":0.7}"#)
        .exits(2)
        .complains("latitude");
    resolve(r#"{"strategies":["guess"]}"#)
        .exits(2)
        .complains("guess");
    resolve(r#"{"lon":0.7}"#)
        .exits(2)
        .complains("lon and lat must be supplied together");
}

#[test]
fn library_argument_errors_exit_2_with_the_library_message() {
    let site = serving();
    for (args, reason) in [
        ("point --lon 200 --lat 0", "out of range"),
        (
            "near --lon 0 --lat 0 --radius-m 0",
            "radius must be positive",
        ),
        (
            "near --lon 0 --lat 0 --radius-m -5",
            "radius must be positive",
        ),
        (
            "children census:county:001 --depth 0",
            "max depth must be at least 1",
        ),
    ] {
        site.run(&format!("query {args}"))
            .exits(2)
            .complains(reason);
    }
    let mut command = site.command("query search");
    support::Ran::of(command.arg("").output().unwrap())
        .exits(2)
        .complains("query is required");
}

#[test]
fn release_id_filter_reads_an_unpublished_release() {
    let site = serving();
    let catalog = Catalog::open(site.root()).unwrap();
    let release = complete(&catalog, "demo", "r2", &small(), false).release_id;
    assert_eq!(
        keys(&site, &format!("search One --release-id {release}")),
        ["zip:1"]
    );
    assert!(keys(&site, "search One").is_empty());
}

#[test]
fn collection_and_retired_filters_reach_the_library() {
    let site = Site::new();
    let mut spec = demo();
    spec.retire("place:100");
    site.serve(&spec, &["r1"]);
    let point = "point --lon 0.7 --lat 0.7 --type place";
    assert!(keys(&site, point).is_empty());
    assert_eq!(
        keys(&site, &format!("{point} --include-retired")),
        ["place:100"]
    );
    let other = format!("{point} --include-retired --collection other");
    assert!(keys(&site, &other).is_empty());
}

#[test]
fn empty_result_is_an_empty_array_and_exit_0() {
    assert_eq!(found(&serving(), "point --lon 50 --lat 50"), json!([]));
}

#[test]
fn negative_longitude_parses_as_a_value_not_a_flag() {
    assert_eq!(
        found(&serving(), "point --lon -122.4 --lat -37.5"),
        json!([])
    );
}

#[test]
fn query_on_a_root_being_imported_into_reads_the_published_release() {
    let site = serving();
    let catalog = Catalog::open(site.root()).unwrap();
    let _importing = catalog
        .begin_run(&candidate("demo", "r2", &small()))
        .unwrap();
    let areas = found(&site, "code --code-type fips --value 01001");
    assert_eq!(areas[0]["release_key"], "r1");
}

#[test]
fn no_limit_returns_more_than_the_default() {
    let site = Site::new();
    let mut spec = small();
    for i in 0..60 {
        spec.area("zip", &format!("900{i:02}"), "Sameville");
    }
    site.serve(&spec, &["r1"]);
    assert_eq!(keys(&site, "search Sameville").len(), 50);
    assert_eq!(keys(&site, "search Sameville --no-limit").len(), 60);
}
