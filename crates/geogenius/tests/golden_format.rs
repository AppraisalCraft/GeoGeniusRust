mod support;

use std::collections::HashSet;
use support::golden::{self, CaseHead};

const FILES: &[&str] = &[
    "geodesic.json",
    "containment.json",
    "envelope.json",
    "distance.json",
    "overlay.json",
    "classification.json",
    "trigram.json",
];

#[test]
fn every_tier_a_file_parses_with_unique_ids_and_sources() {
    for file in FILES {
        let cases: Vec<CaseHead> = golden::load(file);
        assert!(!cases.is_empty(), "{file} has no cases");
        let mut ids = HashSet::new();
        for case in cases {
            assert!(!case.id.trim().is_empty(), "{file} has an empty id");
            assert!(
                !case.source.trim().is_empty(),
                "{file} case {} has an empty source",
                case.id
            );
            assert!(
                !case.expected.is_null(),
                "{file} case {} has a null expected value",
                case.id
            );
            assert!(ids.insert(case.id.clone()), "{file} repeats id {}", case.id);
        }
    }
}
