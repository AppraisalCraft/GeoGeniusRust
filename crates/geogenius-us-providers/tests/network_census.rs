//! An import of the Census Bureau's TIGER/Line files of 2025: 59 files, 768.7 MB. It needs the
//! network and about 5 GB of disk, so it runs only when asked for:
//!
//! `cargo test --release -p geogenius-us-providers --test network_census -- --ignored --nocapture`

mod support;

use geogenius::manifest::Manifest;
use geogenius::read::{Filter, TraverseOptions};
use support::{network_import, registry};

const MANIFEST: &str = include_str!("../../../manifests/us_census/2025.json");

#[test]
fn network_manifest_is_accepted() {
    let manifest = Manifest::from_json(MANIFEST, &registry()).unwrap();
    let artifacts = manifest.artifacts_in_order();
    assert_eq!(artifacts.len(), 59);
    let bytes: i64 = artifacts.iter().map(|(_, artifact)| artifact.bytes).sum();
    assert_eq!(bytes, 768_727_683);
}

#[test]
#[ignore = "downloads 768.7 MB"]
fn network_census_import() {
    let (_dir, run, catalog) = network_import(MANIFEST);
    // The same numbers as an import by the Elixir version.
    let metrics = &run.stage_metrics;
    assert_eq!(metrics["staging"]["staged"], 69_711);
    assert_eq!(metrics["normalizing"]["skipped"], 0);
    assert_eq!(metrics["relating"]["relations"], 205_803);
    let release = catalog.published_release("us_census").unwrap().unwrap();
    assert_eq!(release.area_count, Some(69_711));
    assert_eq!(release.boundary_count, Some(69_711));

    let snapshot = catalog.snapshot().unwrap();
    let filter = Filter::default();
    let at = |lon, lat| -> Vec<_> {
        let found = snapshot.areas_for_point(lon, lat, &filter).unwrap();
        let mut keys: Vec<_> = found.into_iter().map(|area| area.area_key).collect();
        keys.sort();
        keys
    };
    let austin = [
        "census:county:48453",
        "census:place:4805000",
        "census:state:TX",
        "census:zcta:78701",
    ];
    assert_eq!(at(-97.7431, 30.2672), austin);
    // An island on the far side of the 180th meridian.
    let aleutians = ["census:county:02016", "census:state:AK"];
    assert_eq!(at(179.5, 51.9), aleutians);
    let counties = Filter {
        types: vec!["county".into()],
        ..Filter::default()
    };
    let texas = snapshot
        .children_of("census:state:TX", &TraverseOptions::default(), &counties)
        .unwrap();
    assert_eq!(texas.len(), 254);
}
