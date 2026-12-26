mod support;

use geogenius::Error;
use geogenius::catalog::Catalog;
use geogenius::geom::overlay::RelationType::{self, Contains, MostlyContains, Overlaps};
use geogenius::read::{Filter, MatchMethod, Snapshot, TraverseOptions};
use support::fixture::{Spec, keys, seeds, serving};
use support::fixtures::rect;

/// The graph of test_hierarchy.sql: three nested squares, a cycle of two (D, E), a cycle of
/// three (F, G, H) and a diamond (W to Z by way of X and Y).
fn graph() -> Spec {
    let mut spec = Spec::empty();
    spec.measure_relations = true;
    spec.shape("state", "A", "Alpha", rect(0.0, 0.0, 1.0, 1.0));
    spec.shape("county", "B", "Bravo", rect(0.0, 0.0, 0.5, 0.5));
    spec.shape("place", "C", "Charlie", rect(0.0, 0.0, 0.2, 0.2));
    for (i, code) in ["D", "E", "F", "G", "H", "W", "X", "Y", "Z"]
        .iter()
        .enumerate()
    {
        spec.area("zip", code, code).centroid = Some((5.0 + i as f64, 5.0));
    }
    for (parent, child) in [
        ("D", "E"),
        ("E", "D"),
        ("F", "G"),
        ("G", "H"),
        ("H", "F"),
        ("W", "X"),
        ("W", "Y"),
        ("X", "Z"),
        ("Y", "Z"),
    ] {
        spec.relate(&format!("zip:{parent}"), &format!("zip:{child}"), Overlaps);
    }
    spec
}

/// S contains C1 and C2; C1 contains P1; C2 overlaps P1 and mostly contains P2.
fn tree() -> Spec {
    let mut spec = Spec::empty();
    for kind in &mut spec.types {
        kind.requires_geometry = Some(false);
    }
    for (kind, code) in [
        ("state", "S"),
        ("county", "C1"),
        ("county", "C2"),
        ("place", "P1"),
        ("place", "P2"),
    ] {
        spec.area(kind, code, code).centroid = Some((1.0, 1.0));
    }
    spec.relate("state:S", "county:C1", Contains);
    spec.relate("state:S", "county:C2", Contains);
    spec.relate("county:C1", "place:P1", Contains);
    spec.relate("county:C2", "place:P1", Overlaps);
    spec.relate("county:C2", "place:P2", MostlyContains);
    spec
}

fn open(spec: &Spec) -> (tempfile::TempDir, Catalog, Snapshot) {
    let (dir, catalog) = serving(spec);
    let snapshot = catalog.snapshot().unwrap();
    (dir, catalog, snapshot)
}

fn depth(max_depth: u32) -> TraverseOptions {
    TraverseOptions {
        max_depth,
        ..TraverseOptions::default()
    }
}

fn types(types: &[&str]) -> Filter {
    Filter {
        types: types.iter().map(|t| t.to_string()).collect(),
        ..Filter::default()
    }
}

fn children(snapshot: &Snapshot, key: &str, options: &TraverseOptions, filter: &Filter) -> String {
    let rows = snapshot
        .children_of(&format!("census:{key}"), options, filter)
        .unwrap();
    assert!(
        rows.iter()
            .all(|row| row.match_method == MatchMethod::Relation)
    );
    keys(&rows).join(" ")
}

fn ancestors(snapshot: &Snapshot, key: &str, options: &TraverseOptions) -> String {
    let rows = snapshot
        .ancestors_of(&format!("census:{key}"), options, &Filter::default())
        .unwrap();
    keys(&rows).join(" ")
}

#[test]
fn depth_decides_how_far_children_go() {
    let (_dir, _catalog, snapshot) = open(&tree());
    let all = Filter::default();
    let direct = "county:C1 county:C2";
    assert_eq!(
        children(&snapshot, "state:S", &TraverseOptions::default(), &all),
        direct
    );
    // P1 is reached twice and returned once.
    let both = "county:C1 county:C2 place:P1 place:P2";
    assert_eq!(children(&snapshot, "state:S", &depth(2), &all), both);
    assert_eq!(children(&snapshot, "state:S", &depth(u32::MAX), &all), both);
}

#[test]
fn ancestors_mirror_children() {
    let (_dir, _catalog, snapshot) = open(&tree());
    assert_eq!(
        ancestors(&snapshot, "place:P1", &depth(1)),
        "county:C1 county:C2"
    );
    assert_eq!(ancestors(&snapshot, "place:P2", &depth(1)), "county:C2");
    assert_eq!(
        ancestors(&snapshot, "place:P2", &depth(2)),
        "county:C2 state:S"
    );
    assert_eq!(ancestors(&snapshot, "state:S", &depth(5)), "");
}

#[test]
fn bad_arguments_are_refused() {
    let (_dir, _catalog, snapshot) = open(&tree());
    let filter = Filter::default();
    for error in [
        snapshot.children_of("census:state:S", &depth(0), &filter),
        snapshot.ancestors_of("census:state:S", &depth(0), &filter),
    ] {
        let error = error.unwrap_err();
        assert!(matches!(error, Error::InvalidArgument(_)));
        assert_eq!(error.to_string(), "max depth must be at least 1");
    }
    for error in [
        snapshot.children_of("", &depth(1), &filter),
        snapshot.ancestors_of(" ", &depth(1), &filter),
        snapshot.related_areas("", &[], &filter),
    ] {
        assert_eq!(error.unwrap_err().to_string(), "area key is required");
    }
}

#[test]
fn classification_filter_applies_at_every_step() {
    let (_dir, _catalog, snapshot) = open(&tree());
    let walk = |classes: &[RelationType]| {
        let options = TraverseOptions {
            classifications: classes.to_vec(),
            max_depth: 5,
        };
        children(&snapshot, "state:S", &options, &Filter::default())
    };
    assert_eq!(walk(&[Contains]), "county:C1 county:C2 place:P1");
    assert_eq!(
        walk(&[Contains, MostlyContains]),
        "county:C1 county:C2 place:P1 place:P2"
    );
    // Nothing leaves S by such a relation, so the ones further down are not reached.
    assert_eq!(walk(&[Overlaps]), "");
}

#[test]
fn type_filter_and_retirement_apply_to_results_not_to_the_path() {
    let mut spec = tree();
    spec.retire("county:C2");
    let (_dir, _catalog, snapshot) = open(&spec);
    assert_eq!(
        children(&snapshot, "state:S", &depth(2), &types(&["place"])),
        "place:P1 place:P2"
    );
    assert_eq!(
        children(&snapshot, "state:S", &depth(2), &Filter::default()),
        "county:C1 place:P1 place:P2"
    );
    let all = Filter {
        include_retired: true,
        ..Filter::default()
    };
    assert_eq!(
        children(&snapshot, "state:S", &depth(1), &all),
        "county:C1 county:C2"
    );
}

#[test]
fn related_is_one_level_both_directions() {
    let (_dir, _catalog, snapshot) = open(&tree());
    let related = |key: &str, classes: &[RelationType], filter: &Filter| {
        let rows = snapshot
            .related_areas(&format!("census:{key}"), classes, filter)
            .unwrap();
        keys(&rows).join(" ")
    };
    let all = Filter::default();
    assert_eq!(related("county:C2", &[], &all), "place:P1 place:P2 state:S");
    assert_eq!(related("county:C2", &[Contains], &all), "state:S");
    assert_eq!(
        related("county:C2", &[], &types(&["place"])),
        "place:P1 place:P2"
    );
    assert_eq!(related("place:nope", &[], &all), "");
}

#[test]
fn unknown_area_returns_empty() {
    let (_dir, _catalog, snapshot) = open(&tree());
    assert_eq!(
        children(&snapshot, "state:nope", &depth(3), &Filter::default()),
        ""
    );
    assert_eq!(ancestors(&snapshot, "state:nope", &depth(3)), "");
}

#[test]
fn many_keeps_seed_order_and_attribution() {
    let (_dir, _catalog, snapshot) = open(&tree());
    let filter = Filter::default();
    let list =
        |keys: &[&str]| -> Vec<String> { keys.iter().map(|key| format!("census:{key}")).collect() };
    let both = list(&["county:C2", "county:nope", "county:C1"]);
    let rows = snapshot
        .children_of_many(&both, &depth(1), &filter)
        .unwrap();
    // P1 is a child of both and appears under each.
    assert_eq!(
        seeds(&rows),
        [
            "county:C2>place:P1",
            "county:C2>place:P2",
            "county:C1>place:P1"
        ]
    );
    let rows = snapshot
        .ancestors_of_many(&list(&["place:P2", "county:C1"]), &depth(1), &filter)
        .unwrap();
    assert_eq!(seeds(&rows), ["place:P2>county:C2", "county:C1>state:S"]);
    let rows = snapshot
        .related_areas_many(&list(&["place:P2", "county:C1"]), &[], &filter)
        .unwrap();
    assert_eq!(
        seeds(&rows),
        [
            "place:P2>county:C2",
            "county:C1>place:P1",
            "county:C1>state:S"
        ]
    );
    assert!(
        snapshot
            .children_of_many(&[], &depth(1), &filter)
            .unwrap()
            .is_empty()
    );
    // Each seed's rows are exactly those of the single read.
    let single = snapshot
        .children_of("census:county:C1", &depth(1), &filter)
        .unwrap();
    let many = snapshot
        .children_of_many(&list(&["county:C1"]), &depth(1), &filter)
        .unwrap();
    assert_eq!(
        many.into_iter().map(|row| row.area).collect::<Vec<_>>(),
        single
    );
}

#[test]
fn every_transcribed_hierarchy_case_passes() {
    let (_dir, _catalog, snapshot) = open(&graph());
    let all = Filter::default();
    assert_eq!(
        children(&snapshot, "state:A", &depth(1), &all),
        "county:B place:C"
    );
    assert_eq!(
        children(&snapshot, "state:A", &depth(1), &types(&["county"])),
        "county:B"
    );
    assert_eq!(
        ancestors(&snapshot, "place:C", &depth(5)),
        "county:B state:A"
    );
    let related = snapshot
        .related_areas("census:state:A", &[Contains], &all)
        .unwrap();
    assert_eq!(related.len(), 2);
    // Cycles end, and an area is never its own descendant.
    assert_eq!(
        children(&snapshot, "zip:D", &depth(u32::MAX), &all),
        "zip:E"
    );
    assert_eq!(
        children(&snapshot, "zip:F", &depth(u32::MAX), &all),
        "zip:G zip:H"
    );
    assert_eq!(
        children(&snapshot, "zip:W", &depth(5), &all),
        "zip:X zip:Y zip:Z"
    );
}
