//! An import of the public archive of Zillow's neighborhoods: 42 files, 20.8 MB. It needs the
//! network, so it runs only when asked for:
//!
//! `cargo test --release -p geogenius-us-providers --test network_neighborhoods -- --ignored --nocapture`

mod support;

use geo::Validation;
use geogenius::catalog::{Catalog, RunStatus};
use geogenius::import::{CancellationToken, ImportRequest, Importer, ManifestSource};
use geogenius::manifest::Manifest;
use geogenius::read::{CodeOptions, Filter};
use geogenius::store::layout::Layout;
use std::time::Instant;
use support::registry;

const MANIFEST: &str = include_str!("fixtures/us_neighborhoods/2018.json");

#[test]
fn network_manifest_is_accepted() {
    let manifest = Manifest::from_json(MANIFEST, &registry()).unwrap();
    let artifacts = manifest.artifacts_in_order();
    assert_eq!(artifacts.len(), 42);
    let bytes: i64 = artifacts.iter().map(|(_, artifact)| artifact.bytes).sum();
    assert_eq!(bytes, 20_782_724);
}

#[test]
#[ignore = "downloads 20.8 MB"]
fn network_neighborhoods_import() {
    let dir = tempfile::TempDir::new().unwrap();
    let layout = Layout::new(dir.path()).unwrap();
    let importer = Importer::builder(layout.clone())
        .providers(registry())
        .build()
        .unwrap();
    let request = ImportRequest {
        manifest: ManifestSource::Inline(Manifest::from_json(MANIFEST, &registry()).unwrap()),
        publish: true,
    };
    let start = Instant::now();
    let run = importer
        .import_blocking(request, &CancellationToken::new())
        .unwrap();
    println!("imported in {:.1?}", start.elapsed());
    println!("{:#}", run.stage_metrics);
    assert_eq!(run.status, RunStatus::Completed);
    assert_eq!(run.stage_metrics["normalizing"]["skipped"], 0);

    let catalog = Catalog::inspect(&layout.root).unwrap();
    let release = catalog
        .published_release("us_neighborhoods")
        .unwrap()
        .unwrap();
    println!("{} areas", release.area_count.unwrap());
    // 84 neighborhoods that cross a county line have a record, with the same shape, for each
    // county: 87 records more than there are neighborhoods.
    assert_eq!(run.stage_metrics["staging"]["staged"], 16_458);
    assert_eq!(release.area_count, Some(16_371));
    assert_eq!(release.boundary_count, Some(16_371));

    let snapshot = catalog.snapshot().unwrap();
    let filter = Filter::default();
    let green_river = snapshot
        .areas_by_code("region_id", "258802", &CodeOptions::default(), &filter)
        .unwrap();
    assert_eq!(green_river.len(), 1);
    let counties = ["Orange", "Riverside", "San Bernardino"];
    assert_eq!(green_river[0].codes["county"], counties);

    // The first of these is the shape that failed the first import by the Elixir version.
    for region in ["275963", "250149"] {
        let found = snapshot
            .areas_by_code("region_id", region, &CodeOptions::default(), &filter)
            .unwrap();
        let [area] = found.as_slice() else {
            panic!("region {region} matched {} areas", found.len());
        };
        println!("region {region}: {:?} {:?}", area.name, area.codes);
        let boundary = snapshot.boundary(&area.area_key, &filter).unwrap().unwrap();
        println!("  repaired: {}", boundary.repaired);
        assert!(!boundary.display.0.is_empty());
        assert!(boundary.display.is_valid(), "region {region}");
        let (lon, lat) = area.centroid.unwrap();
        let here = snapshot.areas_for_point(lon, lat, &filter).unwrap();
        println!("  areas at its centroid: {}", here.len());
        assert!(here.iter().any(|found| found.area_key == area.area_key));
    }
}
