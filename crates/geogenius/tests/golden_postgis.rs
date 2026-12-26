//! Tier B comparisons. Bodies are completed by Tasks 4–7.

use std::path::PathBuf;

fn postgis_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/golden/postgis")
}

fn require_recorded(name: &str) {
    let path = postgis_dir().join(name);
    if !path.exists() {
        panic!("tier B not recorded: run conformance/record.sql");
    }
}

#[test]
fn distance_matches_postgis() {
    require_recorded("distance.json");
}

#[test]
fn area_matches_postgis() {
    require_recorded("area.json");
}

#[test]
fn intersection_matches_postgis() {
    require_recorded("intersection.json");
}

#[test]
fn covers_matches_postgis() {
    require_recorded("covers.json");
}

#[test]
fn similarity_matches_postgis() {
    require_recorded("similarity.json");
}

#[test]
fn display_matches_postgis() {
    require_recorded("display.json");
}
