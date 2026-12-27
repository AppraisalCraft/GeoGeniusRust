mod importing;
mod support;

use geogenius::Error;
use geogenius::artifact::{Downloader, Observed};
use geogenius::catalog::{CandidateError, Catalog, RunStatus};
use geogenius::import::{
    CancellationToken, ImportError, ImportEvent, ImportOptions, ImportRequest, Importer,
    ManifestSource,
};
use geogenius::provider::Relations;
use geogenius::read::{Filter, TraverseOptions};
use geogenius::relate::RelateOptions;
use geogenius::staging::EmitLimits;
use importing::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use support::registry;

const AREAS: &str = "SELECT area_key AS v FROM area ORDER BY 1";
const EDGES: &str = "SELECT p.area_key || ' ' || r.relation_type || ' ' || c.area_key || ' ' ||
    iif(r.intersection_area_m2 IS NULL, 'asserted', 'measured') AS v
    FROM relation r JOIN area p ON p.id = r.parent_area_id JOIN area c ON c.id = r.child_area_id
    ORDER BY 1";

/// An importer whose cancelled token is never used.
fn go(
    importer: &Importer,
    request: ImportRequest,
) -> Result<geogenius::catalog::RunInfo, ImportError> {
    importer.import_blocking(request, &CancellationToken::new())
}

#[test]
fn geojson_release_imports_end_to_end_and_reads_back() {
    let site = Site::new();
    let feature = |code: &str, name: &str, x: f64| {
        json!({
            "type": "Feature",
            "properties": {"GEOID": code, "NAME": name, "ALSO": format!("{name} Co"), "ST": "48"},
            "geometry": {"type": "Polygon", "coordinates": [
                [[x, 0.0], [x + 1.0, 0.0], [x + 1.0, 1.0], [x, 1.0], [x, 0.0]],
            ]},
        })
    };
    let features = json!({
        "type": "FeatureCollection",
        "features": [feature("48001", "West", 0.0), feature("48002", "East", 1.0)],
    });
    let artifact = site.artifact("counties", "geojson", features.to_string().as_bytes());
    let mut document = document("r1", vec![source("s", "geojson", vec![artifact])]);
    document["provider"] = json!("geojson");
    document["options"] = json!({
        "area_type": "county", "code_property": "GEOID", "name_property": "NAME",
        "alias_properties": ["ALSO"], "attribute_properties": ["ST"],
        "code_properties": [{"type": "fips", "property": "GEOID"}],
        "implied_areas": [{"area_type": "state", "code_property": "ST", "names": {"48": "Texas"}}],
    });
    let dir = site.dir.path().join("manifests/demo");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("r1.json"), document.to_string()).unwrap();

    let importer = site
        .builder()
        .manifest_dirs(vec![site.dir.path().join("manifests")])
        .build()
        .unwrap();
    let named = ImportRequest {
        manifest: ManifestSource::Named {
            collection: "demo".into(),
            release: "r1".into(),
        },
        publish: true,
    };
    let run = go(&importer, named).unwrap();
    assert_eq!(run.status, RunStatus::Completed);
    assert_eq!(run.stage_metrics["normalizing"]["areas"], 4);
    assert_eq!(run.stage_metrics["normalizing"]["boundaries"], 2);
    assert!(site.is_let_go(&run.id));

    let snapshot = site.catalog().snapshot().unwrap();
    let filter = Filter::default();
    let found = snapshot.areas_for_point(1.5, 0.5, &filter).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].area_key, "census:county:48002");
    assert_eq!(found[0].name.as_deref(), Some("East"));
    assert_eq!(found[0].codes["fips"], ["48002"], "{:?}", found[0]);
    assert_eq!(found[0].attributes["ST"], "48");
    let children = snapshot
        .children_of("census:state:48", &TraverseOptions::default(), &filter)
        .unwrap();
    assert_eq!(children.len(), 2);
    let names = "SELECT kind || ' ' || name AS v FROM area_name ORDER BY 1";
    let expected = [
        "alias East Co",
        "alias West Co",
        "official East",
        "official Texas",
        "official West",
    ];
    assert_eq!(site.query(&run.id, names), expected);
}

#[test]
fn phases_run_in_order_with_elixirs_metrics() {
    let site = Site::new();
    let world = small_world();
    let mut rows = world.clone();
    rows.push(json!({"skip": true}));
    let mut missing = site.artifact("extra", "lines", b"never");
    missing["required"] = json!(false);
    missing["sha256"] = json!("0".repeat(64));
    let world = site.artifact("world", "lines", &lines(&rows));
    let bytes = world["bytes"].clone();
    let manifest = site.manifest("r1", vec![source("s", "script", vec![world, missing])]);
    let run = site.import(request(manifest)).unwrap();
    let expected = json!({
        "downloading": {"artifacts": 2, "downloaded": 0, "cached": 1, "bytes": bytes},
        "validating": {"required": 1, "optional_missing": 1},
        "staging": {"staged": 6},
        "normalizing": {
            "areas": 5, "boundaries": 4, "skipped": 1, "repaired": 0, "display_repaired": 0,
            "display_fallback": 0,
        },
        "relating": {"relations": 5, "asserted_relations": 1},
        "indexing": {},
        "verifying": {"area_count": 5, "boundary_count": 4},
    });
    assert_eq!(run.stage_metrics, expected);
    let edges = [
        "census:county:001 contains census:zip:00001 asserted",
        "census:county:001 overlaps census:place:200 measured",
        "census:county:002 overlaps census:place:200 measured",
        "census:state:AA contains census:county:001 measured",
        "census:state:AA contains census:county:002 measured",
        "census:state:AA contains census:place:200 measured",
    ];
    assert_eq!(site.query(&run.id, EDGES), edges);
}

#[test]
fn relations_metric_is_absent_when_nothing_was_rebuilt() {
    let site = Site::with(Script {
        relations: Relations::None,
        ..Script::default()
    });
    let run = site.import(site.rows("r1", &small_world())).unwrap();
    assert_eq!(
        run.stage_metrics["relating"],
        json!({"asserted_relations": 1})
    );
    assert_eq!(site.query(&run.id, EDGES).len(), 1);
}

#[test]
fn asserted_relations_counts_edges_before_duplicates_converge() {
    let site = Site::new();
    let row = |code: &str| {
        let mut row = dot(code);
        row["edges"] = json!([["zip:1", "zip:2", "overlaps"]]);
        row
    };
    let run = site
        .import(site.rows("r1", &[row("1"), row("2"), row("3")]))
        .unwrap();
    assert_eq!(run.stage_metrics["relating"]["asserted_relations"], 3);
    let expected = ["census:zip:1 overlaps census:zip:2 asserted"];
    assert_eq!(site.query(&run.id, EDGES), expected);
}

#[test]
fn events_arrive_in_order_and_losslessly() {
    let site = Site::new();
    let run = site
        .import(published(site.rows("r1", &small_world())))
        .unwrap();
    let expected = [
        "started 1",
        "downloading",
        "validating",
        "staging",
        "normalizing",
        "relating",
        "indexing",
        "verifying",
        "publishing",
        "published",
        "completed",
    ];
    assert_eq!(site.told(), expected);
    let events = site.events.lock().unwrap();
    let mut before = None;
    for event in &*events {
        if let ImportEvent::PhaseAdvanced {
            run_id,
            phase,
            previous_metrics,
        } = event
        {
            assert_eq!(*run_id, run.id);
            let expected = before.map_or(Value::Null, |phase: RunStatus| {
                run.stage_metrics[phase.as_str()].clone()
            });
            assert_eq!(*previous_metrics, expected, "{phase}");
            before = Some(*phase);
        }
    }
    let started = ImportEvent::Started {
        run_id: run.id,
        collection: "demo".into(),
        release: "r1".into(),
        attempt: 1,
    };
    assert_eq!(events[0], started);
    let published = ImportEvent::Published {
        run_id: run.id,
        release_id: run.release_id,
    };
    assert_eq!(events[9], published);
}

#[test]
fn publishing_phase_is_entered_only_when_publishing() {
    let site = Site::new();
    site.import(site.rows("r1", &[dot("1")])).unwrap();
    assert_eq!(site.told()[7..], ["verifying", "completed"]);
}

#[test]
fn import_without_publish_leaves_the_pointer_alone() {
    let site = Site::new();
    site.import(published(site.rows("r1", &[dot("1")])))
        .unwrap();
    let run = site.import(site.rows("r2", &[dot("2")])).unwrap();
    assert_eq!(run.status, RunStatus::Completed);
    let published = site.catalog().published_release("demo").unwrap().unwrap();
    assert_eq!(published.release_key, "r1");
}

/// The release that was just published can be read by the time its events arrive.
#[test]
fn an_observer_can_open_the_release_it_hears_of() {
    let site = Site::new();
    let root = site.root().to_path_buf();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let observer = site.observer({
        let seen = seen.clone();
        move |event| {
            if let ImportEvent::Published { .. } | ImportEvent::Completed { .. } = event {
                let snapshot = Catalog::open(&root).unwrap().snapshot().unwrap();
                seen.lock().unwrap().push(snapshot.releases().len());
            }
        }
    });
    let importer = site.builder().observer(observer).build().unwrap();
    go(&importer, published(site.rows("r1", &[dot("1")]))).unwrap();
    assert_eq!(*seen.lock().unwrap(), [1, 1]);
}

#[test]
fn each_artifact_is_observed_in_registry_and_release_file() {
    let site = Site::new();
    let sources = vec![
        site.script_source("a", &[dot("1")]),
        site.script_source("b", &[dot("2")]),
    ];
    let run = site.import(request(site.manifest("r1", sources))).unwrap();
    let observed = "SELECT logical_name || observed_sha256 || observed_bytes || origin AS v";
    let registry = registry::texts(
        site.root(),
        &format!("{observed} FROM import_run_artifact ORDER BY 1"),
    );
    assert_eq!(registry.len(), 2);
    assert!(
        registry
            .iter()
            .all(|row| row.ends_with("operator_supplied"))
    );
    let file = site.query(&run.id, &format!("{observed} FROM artifact ORDER BY 1"));
    assert_eq!(file, registry);
}

#[test]
fn a_run_failing_on_its_third_artifact_keeps_two_observations() {
    let site = Site::new();
    let mut sources = Vec::new();
    for name in ["a", "b", "c"] {
        sources.push(site.script_source(name, &[dot(name)]));
    }
    sources[2]["artifacts"][0]["sha256"] = json!("0".repeat(64));
    let run = failure(site.import(request(site.manifest("r1", sources))));
    assert!(run.error.unwrap().starts_with("artifact c: "));
    let observed = "SELECT logical_name AS v FROM import_run_artifact
        WHERE observed_sha256 IS NOT NULL ORDER BY 1";
    assert_eq!(registry::texts(site.root(), observed), ["a", "b"]);
    assert_eq!(site.told()[1..2], ["downloading"]);
}

#[test]
fn each_artifact_is_staged_by_its_sources_provider() {
    let site = Site::new();
    let table = site.artifact("table", "csv", b"GEOID\n48001\n48002\n");
    let sources = vec![
        source("t", "csv", vec![table]),
        site.script_source("world", &[square("state", "AA", [0.0, 0.0, 1.0, 1.0])]),
    ];
    let mut document = document("r1", sources);
    document["area_types"][1]["requires_geometry"] = json!(false);
    let manifest = geogenius::manifest::Manifest::from_value(document, &site.providers());
    let run = site.import(request(manifest.unwrap())).unwrap();
    let expected = [
        "census:county:48001",
        "census:county:48002",
        "census:state:AA",
    ];
    assert_eq!(site.query(&run.id, AREAS), expected);
}

#[test]
fn artifacts_is_asked_per_source_with_a_narrowed_manifest() {
    let site = Site::with(Script {
        ignored: Some("c"),
        ..Script::default()
    });
    let two = ["a", "c"].map(|name| site.artifact(name, "lines", &lines(&[dot(name)])));
    let sources = vec![
        source("one", "script", two.to_vec()),
        site.script_source("b", &[dot("b")]),
    ];
    let run = site.import(request(site.manifest("r1", sources))).unwrap();
    let calls = site.script.calls();
    let asked: Vec<_> = calls
        .iter()
        .filter(|c| c.starts_with("artifacts"))
        .collect();
    assert_eq!(asked, ["artifacts a,c", "artifacts b"]);
    assert_eq!(site.query(&run.id, AREAS), ["census:zip:a", "census:zip:b"]);
}

#[test]
fn artifacts_are_staged_in_logical_name_order() {
    let site = Site::new();
    let sources = ["c", "a", "b"].map(|name| site.script_source(name, &[dot(name)]));
    site.import(request(site.manifest("r1", sources.to_vec())))
        .unwrap();
    let calls = site.script.calls();
    let staged: Vec<_> = calls.iter().filter(|c| c.starts_with("stage")).collect();
    assert_eq!(staged, ["stage a", "stage b", "stage c"]);
}

#[test]
fn boundary_source_release_is_the_staging_artifacts() {
    let site = Site::new();
    let sources = vec![
        site.script_source("a", &[square("county", "1", [0.0, 0.0, 1.0, 1.0])]),
        site.script_source("b", &[square("county", "2", [1.0, 0.0, 2.0, 1.0])]),
    ];
    let run = site.import(request(site.manifest("r1", sources))).unwrap();
    let from = "SELECT a.area_key || ' ' || s.source_key || ' ' || r.release_key AS v
        FROM boundary b JOIN area a ON a.id = b.area_id
        JOIN source_release r ON r.id = b.source_release_id
        JOIN source s ON s.id = r.source_id ORDER BY 1";
    let expected = ["census:county:1 a a-1", "census:county:2 b b-1"];
    assert_eq!(site.query(&run.id, from), expected);
}

#[test]
fn row_naming_an_unstaged_artifact_fails_the_run() {
    let site = Site::new();
    let mut row = dot("1");
    row["as"] = json!("elsewhere");
    assert_eq!(
        reason(site.import(site.rows("r1", &[row]))),
        r#"staged row names artifact "elsewhere", which no provider in this run stages"#
    );
}

#[test]
fn every_provider_callback_is_called() {
    let site = Site::new();
    let request = site.rows("r1", &[dot("1")]);
    site.script.log.lock().unwrap().clear();
    site.import(request).unwrap();
    let expected = [
        "required_options",
        "validate_options",
        "validate_manifest",
        "artifacts world",
        "stage world",
        "normalize",
        "relations",
        "asserted_relations",
    ];
    assert_eq!(site.script.calls(), expected);
}

#[test]
fn a_page_is_all_or_nothing_even_when_its_last_boundary_fails() {
    let site = Site::new();
    let mut rows: Vec<_> = (0..1200).map(|n| dot(&format!("{n:04}"))).collect();
    rows[999] = square("county", "bad", [5.0, 5.0, 5.0, 5.0]);
    let run = failure(site.import(site.rows("r1", &rows)));
    let error = run.error.unwrap();
    assert!(
        error.starts_with("record 1000 of artifact world: census:county:bad: "),
        "{error}"
    );
    let areas = site.query(&run.id, AREAS);
    assert_eq!(areas.len(), 500);
    assert_eq!(areas[499], "census:zip:0499");
    for table in ["area_name", "boundary", "area_code"] {
        let later = format!("SELECT area_id || '' AS v FROM {table} WHERE area_id > 500");
        assert!(site.query(&run.id, &later).is_empty(), "{table}");
    }
}

#[test]
fn failing_normalize_names_the_row() {
    let site = Site::new();
    let sources = vec![
        site.script_source("a", &[dot("1"), dot("2")]),
        site.script_source(
            "b",
            &[dot("3"), json!({"fail": "no code"}), json!({"fail": "x"})],
        ),
    ];
    assert_eq!(
        reason(site.import(request(site.manifest("r1", sources)))),
        r#"provider "script" could not normalize record 2 of artifact b: no code"#
    );
}

#[test]
fn skip_rows_are_counted() {
    let site = Site::new();
    let skip = json!({"skip": true});
    let run = site
        .import(site.rows("r1", &[skip.clone(), dot("1"), skip]))
        .unwrap();
    assert_eq!(run.stage_metrics["normalizing"]["skipped"], 2);
    assert_eq!(run.stage_metrics["normalizing"]["areas"], 1);
}

#[test]
fn many_areas_from_one_row_are_all_written() {
    let site = Site::new();
    let row = json!({"areas": [
        {"type": "zip", "code": "1", "at": [1, 1], "codes": [["zip", "1"]]},
        {"type": "state", "code": "AA"},
        {"type": "county", "code": "001", "rect": [0, 0, 1, 1]},
    ]});
    let run = site.import(site.rows("r1", &[row.clone(), row])).unwrap();
    let expected = ["census:county:001", "census:state:AA", "census:zip:1"];
    assert_eq!(site.query(&run.id, AREAS), expected);
    // What providers gave, before the same area twice becomes one.
    assert_eq!(run.stage_metrics["normalizing"]["areas"], 6);
    assert_eq!(run.stage_metrics["normalizing"]["boundaries"], 2);
    assert_eq!(run.stage_metrics["verifying"]["area_count"], 3);
}

#[test]
fn two_shapes_with_the_same_key_fail_the_import() {
    let west = square("county", "AE", [0.0, 0.0, 1.0, 1.0]);
    let east = square("county", "AE", [5.0, 0.0, 6.0, 1.0]);
    // On one page, on two, and in two files.
    let far: Vec<_> = std::iter::once(west.clone())
        .chain((0..600).map(|n| dot(&format!("{n:04}"))))
        .chain([east.clone()])
        .collect();
    let near = vec![west.clone(), west.clone(), east.clone()];
    for (rows, second) in [(near, 3), (far, 602)] {
        let site = Site::new();
        assert_eq!(
            reason(site.import(site.rows("r1", &rows))),
            format!(
                "record 1 of artifact world and record {second} of artifact world have different \
                 boundaries but the same area key census:county:AE, and an area has only one. \
                 Take the code from a field that is different for each of them"
            )
        );
    }
    let site = Site::new();
    let sources = vec![
        site.script_source("a", &[west]),
        site.script_source("b", &[east]),
    ];
    let error = reason(site.import(request(site.manifest("r1", sources))));
    let both = "record 1 of artifact a and record 1 of artifact b have different boundaries";
    assert!(error.starts_with(both), "{error}");
}

/// A manifest for a GeoJSON file whose features are counties with their code in `id`.
fn zones(site: &Site, release: &str, features: Value) -> geogenius::manifest::Manifest {
    let text = json!({"type": "FeatureCollection", "features": features}).to_string();
    let artifact = site.artifact("zones", "geojson", text.as_bytes());
    let mut named = source("s", "geojson", vec![artifact]);
    named["release_key"] = json!(release);
    let mut document = document(release, vec![named]);
    document["provider"] = json!("geojson");
    document["options"] = json!({"area_type": "county", "code_property": "id"});
    let providers = geogenius::provider::ProviderRegistry::with_builtins();
    geogenius::manifest::Manifest::from_value(document, &providers).unwrap()
}

#[test]
fn the_same_shape_written_another_way_is_no_conflict() {
    let site = Site::new();
    let feature = |polygons: Value| {
        json!({
            "type": "Feature", "properties": {"id": "AE"},
            "geometry": {"type": "MultiPolygon", "coordinates": polygons},
        })
    };
    let hole = json!([[1, 1], [1, 2], [2, 2], [2, 1], [1, 1]]);
    let other_hole = json!([[3, 3], [3, 4], [4, 4], [4, 3], [3, 3]]);
    let far = json!([[[8, 0], [9, 0], [9, 1], [8, 1], [8, 0]]]);
    let first = json!([[[0, 0], [5, 0], [5, 5], [0, 5], [0, 0]], hole, other_hole]);
    // Another start, the other direction, and the holes and parts in another order.
    let again = json!([[[5, 5], [5, 0], [0, 0], [0, 5], [5, 5]], other_hole, hole]);
    let import = |release: &str, features: Value| {
        let importer = site.builder().build().unwrap();
        go(&importer, request(zones(&site, release, features)))
    };
    let whole = feature(json!([first, far]));
    let run = import("r1", json!([whole, feature(json!([far, again]))])).unwrap();
    assert_eq!(run.stage_metrics["verifying"]["boundary_count"], 1);
    // One without a hole is another shape.
    let filled = json!([first[0], hole]);
    let error = reason(import("r2", json!([whole, feature(json!([far, filled]))])));
    assert!(error.contains("have different boundaries"), "{error}");
}

#[test]
fn repairs_are_counted_the_same_whatever_the_page_size() {
    let bowtie = json!({
        "type": "Feature", "properties": {"id": "AE"},
        "geometry": {"type": "Polygon", "coordinates": [[[0, 0], [2, 2], [2, 0], [0, 2], [0, 0]]]},
    });
    let metrics: Vec<Value> = [1, 100]
        .into_iter()
        .map(|page_rows| {
            let site = Site::new();
            let manifest = zones(&site, "r1", json!([bowtie, bowtie]));
            let options = ImportOptions {
                page_rows,
                ..ImportOptions::default()
            };
            let importer = site.builder().options(options).build().unwrap();
            go(&importer, request(manifest)).unwrap().stage_metrics["normalizing"].clone()
        })
        .collect();
    assert_eq!(metrics[0], metrics[1]);
    assert_eq!(metrics[0]["boundaries"], 2);
    assert_eq!(metrics[0]["repaired"], 2);
}

#[test]
fn relations_rebuild_when_any_provider_asks() {
    let site = Site::with(Script {
        relations: Relations::None,
        ..Script::default()
    });
    let table = site.artifact("table", "csv", b"GEOID\n");
    let sources = vec![
        site.script_source("world", &small_world()),
        source("t", "csv", vec![table]),
    ];
    let run = site.import(request(site.manifest("r1", sources))).unwrap();
    assert_eq!(run.stage_metrics["relating"]["relations"], 5);
}

#[test]
fn asserted_edges_overwrite_measured_ones() {
    let site = Site::new();
    let mut world = small_world();
    world[0]["edges"] = json!([["county:001", "place:200", "mostly_contains"]]);
    let run = site.import(site.rows("r1", &world)).unwrap();
    let edges = site.query(&run.id, EDGES);
    assert_eq!(edges.len(), 6);
    let expected = "census:county:001 mostly_contains census:place:200 asserted";
    assert_eq!(edges[1], expected);
}

#[test]
fn an_edge_to_an_area_that_is_not_there_fails_the_run() {
    let site = Site::new();
    let mut row = dot("1");
    row["edges"] = json!([["zip:1", "zip:9", "contains"]]);
    let error = reason(site.import(site.rows("r1", &[row])));
    assert_eq!(error, "query returned no rows for area key census:zip:9");
}

#[test]
fn provider_error_fails_the_run_with_its_message() {
    let site = Site::new();
    let run = failure(site.import(site.rows("r1", &[json!({"stage_fail": "line 1 is torn"})])));
    let expected = r#"provider "script" could not stage artifact world: line 1 is torn"#;
    assert_eq!(run.error.as_deref(), Some(expected));
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.progress["phase"], "staging");
    assert_eq!(site.told().last().unwrap(), &format!("failed: {expected}"));
    assert!(site.is_let_go(&run.id));
}

#[test]
fn provider_panic_fails_the_run_and_releases_the_lock() {
    let site = Site::new();
    let run = failure(site.import(site.rows("r1", &[json!({"panic": "at the disco"})])));
    assert_eq!(
        run.error.as_deref(),
        Some("the import panicked: at the disco")
    );
    assert!(site.is_let_go(&run.id));
}

#[test]
fn observer_panic_does_not_fail_the_import() {
    let site = Site::new();
    let observer = site.observer(|_| panic!("observer"));
    let importer = site.builder().observer(observer).build().unwrap();
    let run = go(&importer, published(site.rows("r1", &[dot("1")]))).unwrap();
    assert_eq!(run.status, RunStatus::Completed);
    assert_eq!(site.told().len(), 11);
}

#[test]
fn verification_failure_fails_the_run_with_the_report() {
    let site = Site::new();
    let row = json!({"areas": [{"type": "county", "code": "001"}]});
    let run = failure(site.import(published(site.rows("r1", &[row]))));
    let expected = "verification failed: 1 areas lack a boundary";
    assert_eq!(run.error.as_deref(), Some(expected));
    assert_eq!(site.told()[7], "verifying");
    assert!(site.catalog().published_release("demo").unwrap().is_none());
}

#[test]
fn area_key_owned_by_another_collection_fails_the_run() {
    let site = Site::new();
    site.import(site.rows("r1", &[dot("1")])).unwrap();
    let mut other = document(
        "r1",
        vec![site.script_source("world", &[dot("1"), dot("2")])],
    );
    other["collection"] = json!("other");
    let manifest = geogenius::manifest::Manifest::from_value(other, &site.providers()).unwrap();
    assert_eq!(
        reason(site.import(request(manifest))),
        "1 area keys belong to another collection (first: census:zip:1, owned by demo)"
    );
}

#[test]
fn completed_release_is_refused_as_protected() {
    let site = Site::new();
    site.import(site.rows("r1", &[dot("1")])).unwrap();
    let before = (registry::dump(site.root()), site.told().len());
    let result = site.import(site.rows("r1", &[dot("2")]));
    assert!(matches!(
        result,
        Err(ImportError::Refused(CandidateError::Protected))
    ));
    assert_eq!((registry::dump(site.root()), site.told().len()), before);
}

#[test]
fn retry_blocking_runs_every_phase_again() {
    let site = Site::new();
    let failed = failure(site.import(site.rows("r1", &[json!({"fail": "x"})])));
    assert!(site.layout.data_path(&failed.id).exists());
    let importer = site.builder().build().unwrap();
    let request = published(site.rows("r1", &[dot("1")]));
    let run = importer
        .retry_blocking(&failed.id, request, &CancellationToken::new())
        .unwrap();
    assert_eq!((run.attempt, run.status), (2, RunStatus::Completed));
    assert_eq!(run.release_id, failed.release_id);
    let told = site.told();
    let again = told.iter().position(|event| event == "started 2").unwrap();
    assert_eq!(told[again + 1], "downloading");
    assert!(!site.layout.data_path(&failed.id).exists());
}

#[test]
fn result_is_identical_across_thread_counts_and_limits() {
    let mut rows = small_world();
    for n in 0..40 {
        let x = f64::from(n) * 0.1;
        rows.push(square("place", &format!("p{n}"), [x, 0.2, x + 0.15, 0.4]));
        rows.push(dot(&format!("z{n}")));
    }
    let wide = ImportOptions {
        threads: 8,
        ..ImportOptions::default()
    };
    let narrow = ImportOptions {
        threads: 1,
        page_rows: 1,
        page_bytes: 1,
        emit: EmitLimits {
            rows: 1,
            bytes: 1,
            ..EmitLimits::default()
        },
        relate: RelateOptions {
            wave_bytes: 1,
            chunk_bytes: 1,
        },
        ..ImportOptions::default()
    };
    let digests = [wide, narrow].map(|options| {
        let site = Site::new();
        let run = site.import_with(options, site.rows("r1", &rows)).unwrap();
        site.digest(&run.id)
    });
    assert_eq!(digests[0], digests[1]);
}

#[test]
fn zero_options_are_refused_at_build() {
    type Change = fn(&mut ImportOptions);
    let changes: [(&str, Change); 10] = [
        ("threads", |o| o.threads = 0),
        ("max_concurrent_downloads", |o| {
            o.max_concurrent_downloads = 0
        }),
        ("page_rows", |o| o.page_rows = 0),
        ("page_bytes", |o| o.page_bytes = 0),
        ("max_extract_bytes", |o| o.max_extract_bytes = 0),
        ("relate.wave_bytes", |o| o.relate.wave_bytes = 0),
        ("relate.chunk_bytes", |o| o.relate.chunk_bytes = 0),
        ("emit rows", |o| o.emit.rows = 0),
        ("emit bytes", |o| o.emit.bytes = 0),
        ("max feature bytes", |o| o.emit.max_feature_bytes = 0),
    ];
    let site = Site::new();
    for (name, change) in changes {
        let mut options = ImportOptions::default();
        change(&mut options);
        let Err(Error::InvalidArgument(reason)) = site.builder().options(options).build() else {
            panic!("{name} was accepted")
        };
        assert_eq!(reason, format!("{name} must be positive"));
    }
}

#[test]
fn progress_is_persisted_at_each_phase_change() {
    let site = Site::new();
    let root = site.root().to_path_buf();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let observer = site.observer({
        let seen = seen.clone();
        move |event| {
            if let ImportEvent::PhaseAdvanced { phase, .. } = event {
                let sql = "SELECT status || ' ' || progress AS v FROM import_run";
                let row = registry::texts(&root, sql).remove(0);
                seen.lock().unwrap().push((phase.to_string(), row));
            }
        }
    });
    let importer = site.builder().observer(observer).build().unwrap();
    go(&importer, published(site.rows("r1", &[dot("1")]))).unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 8);
    for (phase, row) in &*seen {
        let (status, progress) = row.split_once(' ').unwrap();
        assert_eq!(status, phase);
        let progress: Value = serde_json::from_str(progress).unwrap();
        assert_eq!(progress["phase"], json!(phase));
    }
}

/// Notes the name and fields of each span.
#[derive(Default)]
struct Spans(Mutex<Vec<String>>);

impl tracing::Subscriber for Spans {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target().starts_with("geogenius")
    }

    fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        let line = format!("{} {}", span.metadata().name(), span.values());
        let mut spans = self.0.lock().unwrap();
        spans.push(line);
        tracing::span::Id::from_u64(spans.len() as u64)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[test]
fn each_phase_is_a_tracing_span() {
    let site = Site::new();
    let spans = Arc::new(Spans::default());
    // While there is only one subscriber, `tracing` asks whichever thread comes first whether a
    // span is wanted, and here that can be another test, which has none.
    let _second = tracing::Dispatch::new(Spans::default());
    let run = tracing::subscriber::with_default(spans.clone(), || {
        site.import(published(site.rows("r1", &[dot("1")])))
            .unwrap()
    });
    let spans = spans.0.lock().unwrap();
    let names: Vec<_> = spans.iter().map(|s| s.split(' ').next().unwrap()).collect();
    assert_eq!(names, site.told()[1..9]);
    assert!(spans.iter().all(|span| span.contains(&run.id.to_string())));
}

#[test]
fn cancel_before_start_registers_then_fails_cancelled() {
    let site = Site::new();
    let importer = site.builder().build().unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let result = importer.import_blocking(site.rows("r1", &[dot("1")]), &cancel);
    assert_eq!(reason(result), "cancelled");
    assert_eq!(site.told(), ["started 1", "failed: cancelled"]);
}

#[test]
fn cancel_after_finish_changes_nothing() {
    let site = Site::new();
    let cancel = CancellationToken::new();
    let observer = site.observer({
        let cancel = cancel.clone();
        move |event| {
            if let ImportEvent::Completed { .. } = event {
                cancel.cancel();
            }
        }
    });
    let importer = site.builder().observer(observer).build().unwrap();
    let request = published(site.rows("r1", &[dot("1")]));
    let run = importer.import_blocking(request, &cancel).unwrap();
    assert_eq!(run.status, RunStatus::Completed);
    let published = site.catalog().published_release("demo").unwrap().unwrap();
    assert_eq!(published.id, run.release_id);
}

#[test]
fn only_the_import_thread_touches_sqlite_and_no_global_pool_is_used() {
    let site = Site::new();
    let rows: Vec<_> = (0..200).map(|n| dot(&n.to_string())).collect();
    site.import(site.rows("r1", &rows)).unwrap();
    let mut staging = BTreeSet::new();
    let mut computing = BTreeSet::new();
    for line in &*site.script.log.lock().unwrap() {
        let (call, thread) = line.split_once(" @").unwrap();
        match call.split(' ').next().unwrap() {
            "stage" | "artifacts" | "relations" => staging.insert(thread.to_string()),
            "normalize" | "asserted_relations" => computing.insert(thread.to_string()),
            _ => false,
        };
    }
    assert_eq!(
        staging.into_iter().collect::<Vec<_>>(),
        ["geogenius-import"]
    );
    let numbered = |name: &String| {
        let number = name.strip_prefix("geogenius-");
        number.is_some_and(|number| number.parse::<usize>().is_ok())
    };
    assert!(computing.iter().all(numbered), "{computing:?}");
}

#[test]
fn import_blocking_refuses_to_run_inside_a_runtime() {
    let site = Site::new();
    let request = site.rows("r1", &[dot("1")]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let result = runtime.block_on(async { site.import(request) });
    assert!(matches!(
        result,
        Err(ImportError::Setup(Error::InvalidArgument(_)))
    ));
    assert!(!site.root().join("registry.db").exists());
}

#[test]
fn a_manifest_that_cannot_be_used_is_a_setup_error() {
    let site = Site::new();
    // Its provider is not one that this importer knows.
    let bare = Importer::builder(site.layout.clone()).build().unwrap();
    let missing = ImportRequest {
        manifest: ManifestSource::Named {
            collection: "demo".into(),
            release: "r1".into(),
        },
        publish: false,
    };
    for request in [site.rows("r1", &[dot("1")]), missing] {
        let result = go(&bare, request);
        assert!(matches!(
            result,
            Err(ImportError::Setup(Error::Manifest { .. }))
        ));
    }
    assert!(!site.root().join("registry.db").exists());
}

struct Serves(Vec<u8>);

impl Downloader for Serves {
    fn download<'a>(
        &'a self,
        _: &'a str,
        destination: &'a Path,
        _: i64,
        _: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = geogenius::Result<Observed>> + Send + 'a>> {
        use sha2::{Digest, Sha256};
        Box::pin(async move {
            tokio::fs::write(destination, &self.0).await?;
            let digest = Sha256::digest(&self.0);
            Ok(Observed {
                bytes: self.0.len() as i64,
                sha256: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
            })
        })
    }
}

#[test]
fn a_missing_artifact_is_downloaded_once_and_then_cached() {
    let site = Site::new();
    let bytes = lines(&[dot("1")]);
    let mut artifact = site.artifact("world", "lines", &bytes);
    let digest = artifact["sha256"].as_str().unwrap().to_string();
    std::fs::remove_file(site.layout.cache_object_path(&digest)).unwrap();
    let artifact = artifact.as_object_mut().unwrap();
    artifact.remove("operator_supplied");
    artifact.insert("url".into(), json!("https://example.invalid/world"));
    let sources = vec![source("s", "script", vec![artifact.clone().into()])];
    let importer = site
        .builder()
        .downloader(Arc::new(Serves(bytes)))
        .build()
        .unwrap();
    for (release, downloaded, cached) in [("r1", 1, 0), ("r2", 0, 1)] {
        let run = go(&importer, request(site.manifest(release, sources.clone()))).unwrap();
        let metrics = &run.stage_metrics["downloading"];
        assert_eq!(metrics["downloaded"], downloaded);
        assert_eq!(metrics["cached"], cached);
    }
}
