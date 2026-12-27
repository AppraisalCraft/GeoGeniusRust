//! The manifests that people start from.

mod support;

use geogenius::manifest::Manifest;
use std::path::Path;
use support::registry;

#[test]
fn every_manifest_is_accepted_and_is_where_its_keys_say() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../manifests");
    let mut count = 0;
    for collection in dir.read_dir().unwrap() {
        let collection = collection.unwrap().path();
        if !collection.is_dir() {
            continue;
        }
        for file in collection.read_dir().unwrap() {
            let file = file.unwrap().path();
            let text = std::fs::read_to_string(&file).unwrap();
            let manifest = Manifest::from_json(&text, &registry())
                .unwrap_or_else(|error| panic!("{}: {error}", file.display()));
            let keys = [manifest.collection(), manifest.release()];
            let path = [collection.file_name().unwrap(), file.file_stem().unwrap()];
            assert_eq!(path, keys);
            count += 1;
        }
    }
    assert_eq!(count, 3);
}

#[test]
fn readme_shows_the_school_district_manifest_as_it_is() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |file: &str| {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        text.replace("\r\n", "\n")
    };
    let manifest = read("manifests/tx_school_districts/2025.json");
    assert!(read("README.md").contains(&manifest));
}
