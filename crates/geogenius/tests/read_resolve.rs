mod support;

use geogenius::Error;
use geogenius::catalog::Catalog;
use geogenius::geom::overlay::RelationType::Contains;
use geogenius::ids::ReleaseId;
use geogenius::read::Strategy::{self, Code, Containment, Name, Proximity};
use geogenius::read::{Filter, MatchMethod, ResolveInput, Snapshot};
use geogenius::trigram::similarity;
use support::fixture::{Spec, catalog, complete, keys, serving};
use support::fixtures::rect;

/// The collections of test_cascade.sql: one with shapes, one that is only names, codes and
/// relations, and a later release of the second that is not published.
fn cascade() -> (tempfile::TempDir, Catalog, Snapshot, ReleaseId) {
    let (dir, catalog) = catalog();
    let mut shapes = Spec::empty();
    shapes.shape("state", "A", "Alpha", rect(0.0, 0.0, 1.0, 1.0));
    shapes.shape("county", "B", "Bravo", rect(0.0, 0.0, 0.5, 0.5));
    shapes.code("state", "A", "postal", "30309");
    complete(&catalog, "demo", "r1", &shapes, true);

    let mut names = Spec::empty();
    names.types[1].requires_geometry = Some(false);
    for (kind, code, name) in [
        ("county", "GA", "Georgia"),
        ("county", "FL", "Florida"),
        ("zip", "springfield_ga", "Springfield"),
        ("zip", "springfield_fl", "Springfield"),
    ] {
        names.area(kind, code, name);
    }
    names.code("zip", "springfield_ga", "postal", "30301");
    names.relate("county:GA", "zip:springfield_ga", Contains);
    names.relate("county:FL", "zip:springfield_fl", Contains);
    complete(&catalog, "refdir", "r1", &names, true);
    let mut next = names.clone();
    next.area("zip", "macon", "Macon");
    let next = complete(&catalog, "refdir", "r2", &next, false).release_id;
    let snapshot = catalog.snapshot().unwrap();
    (dir, catalog, snapshot, next)
}

fn text(value: &str) -> Option<String> {
    Some(value.into())
}

fn at(lon: f64, lat: f64) -> ResolveInput {
    ResolveInput {
        lon: Some(lon),
        lat: Some(lat),
        ..ResolveInput::default()
    }
}

fn postal(value: &str) -> ResolveInput {
    ResolveInput {
        code_type: text("postal"),
        code_value: text(value),
        ..ResolveInput::default()
    }
}

fn called(name: &str, parent: Option<&str>) -> ResolveInput {
    ResolveInput {
        name: text(name),
        parent_area_key: parent.map(|parent| format!("census:{parent}")),
        ..ResolveInput::default()
    }
}

fn trying(input: ResolveInput, strategies: &[Strategy]) -> ResolveInput {
    ResolveInput {
        strategies: Some(strategies.to_vec()),
        ..input
    }
}

fn resolve(snapshot: &Snapshot, input: &ResolveInput) -> (Option<MatchMethod>, String) {
    let rows = snapshot.resolve(input, &Filter::default()).unwrap();
    (
        rows.first().map(|row| row.match_method),
        keys(&rows).join(" "),
    )
}

#[test]
fn default_order_is_containment_code_name_proximity() {
    let (_dir, _catalog, snapshot, _) = cascade();
    let mut input = ResolveInput {
        name: text("Florida"),
        ..postal("30301")
    };
    (input.lon, input.lat) = (Some(0.75), Some(0.75));
    let method = |input: &ResolveInput| resolve(&snapshot, input).0.unwrap();
    assert_eq!(method(&input), MatchMethod::Containment);
    // Just outside: nothing contains it, so each later strategy gets its turn.
    input.lon = Some(1.1);
    assert_eq!(method(&input), MatchMethod::Code);
    input.code_value = text("00000");
    assert_eq!(method(&input), MatchMethod::Name);
    input.name = text("Nowhere at all");
    assert_eq!(method(&input), MatchMethod::Proximity);
}

#[test]
fn strategy_without_its_inputs_is_skipped() {
    let (_dir, _catalog, snapshot, _) = cascade();
    let blank = ResolveInput {
        code_type: text(" "),
        code_value: text("30309"),
        name: text(""),
        ..ResolveInput::default()
    };
    assert_eq!(resolve(&snapshot, &blank), (None, String::new()));
    let half = ResolveInput {
        code_value: None,
        name: text("Alpha"),
        ..postal("")
    };
    assert_eq!(
        resolve(&snapshot, &half),
        (Some(MatchMethod::Name), "state:A".into())
    );
    assert_eq!(resolve(&snapshot, &ResolveInput::default()).0, None);
}

#[test]
fn caller_can_reorder_and_restrict_strategies() {
    let (_dir, _catalog, snapshot, _) = cascade();
    let input = ResolveInput {
        lon: Some(0.75),
        lat: Some(0.75),
        ..postal("30309")
    };
    let reordered = trying(input.clone(), &[Code, Containment]);
    assert_eq!(resolve(&snapshot, &reordered).0, Some(MatchMethod::Code));
    assert_eq!(resolve(&snapshot, &trying(input, &[])).0, None);
    assert_eq!(
        resolve(&snapshot, &trying(at(1.1, 0.5), &[Containment])).0,
        None
    );
    assert_eq!(
        resolve(&snapshot, &trying(at(1.1, 0.5), &[Containment, Proximity])).0,
        Some(MatchMethod::Proximity)
    );
}

#[test]
fn lon_without_lat_is_invalid_argument() {
    let (_dir, _catalog, snapshot, _) = cascade();
    for (lon, lat) in [(Some(0.5), None), (None, Some(0.5))] {
        // Refused even when no strategy that would use it is tried.
        let input = trying(
            ResolveInput {
                lon,
                lat,
                ..postal("30309")
            },
            &[Code],
        );
        let error = snapshot.resolve(&input, &Filter::default()).unwrap_err();
        assert!(matches!(error, Error::InvalidArgument(_)));
        assert_eq!(error.to_string(), "lon and lat must be supplied together");
    }
}

#[test]
fn every_transcribed_cascade_case_passes() {
    let (_dir, _catalog, snapshot, unpublished) = cascade();
    assert_eq!(resolve(&snapshot, &postal("30301")).1, "zip:springfield_ga");
    let only_states = Filter {
        types: vec!["state".into()],
        ..Filter::default()
    };
    assert!(
        snapshot
            .resolve(&postal("30301"), &only_states)
            .unwrap()
            .is_empty()
    );
    assert_eq!(resolve(&snapshot, &called("Georgia", None)).1, "county:GA");
    // Without a parent the name is ambiguous; with one it is not.
    assert_eq!(
        resolve(&snapshot, &called("Springfield", None)).1,
        "zip:springfield_fl zip:springfield_ga"
    );
    assert_eq!(
        resolve(&snapshot, &called("Springfield", Some("county:FL"))).1,
        "zip:springfield_fl"
    );
    assert_eq!(
        resolve(&snapshot, &called("Springfield", Some("state:A"))).1,
        ""
    );
    let mut code = postal("30301");
    code.parent_area_key = text("census:county:FL");
    assert_eq!(resolve(&snapshot, &code).1, "");
    code.parent_area_key = text("census:county:GA");
    assert_eq!(resolve(&snapshot, &code).1, "zip:springfield_ga");
    // Only a release named outright can answer before it is published.
    let pinned = Filter {
        release: Some(unpublished),
        ..Filter::default()
    };
    assert_eq!(resolve(&snapshot, &called("Macon", None)).1, "");
    let rows = snapshot.resolve(&called("Macon", None), &pinned).unwrap();
    assert_eq!(keys(&rows), ["zip:macon"]);
}

/// `count` areas named alike, `zip:000` onwards. Of these, `children` are below `county:P`.
fn alike(count: usize, children: &[usize]) -> Spec {
    let mut spec = Spec::empty();
    spec.types[1].requires_geometry = Some(false);
    spec.area("county", "P", "Parent").centroid = Some((50.0, 50.0));
    for i in 0..count {
        let code = format!("{i:03}");
        spec.area("zip", &code, "Springfield").centroid = Some((1.0, 1.0 + i as f64 * 1e-4));
        if children.contains(&i) {
            spec.relate("county:P", &format!("zip:{code}"), Contains);
        }
    }
    spec
}

#[test]
fn name_and_proximity_are_limited_to_25() {
    let (_dir, catalog) = serving(&alike(40, &[]));
    let snapshot = catalog.snapshot().unwrap();
    let count = |input| snapshot.resolve(&input, &Filter::default()).unwrap().len();
    assert_eq!(count(called("Springfield", None)), 25);
    assert_eq!(count(at(1.0, 1.0)), 25);
}

#[test]
fn proximity_defaults_to_25_km() {
    let mut spec = Spec::empty();
    // A degree of longitude at the equator is 111,320 m.
    spec.area("zip", "near", "Near").centroid = Some((0.224, 0.0));
    spec.area("zip", "far", "Far").centroid = Some((0.226, 0.0));
    let (_dir, catalog) = serving(&spec);
    let snapshot = catalog.snapshot().unwrap();
    assert_eq!(resolve(&snapshot, &at(0.0, 0.0)).1, "zip:near");
    let wider = ResolveInput {
        radius_m: Some(30_000.0),
        ..at(0.0, 0.0)
    };
    assert_eq!(resolve(&snapshot, &wider).1, "zip:near zip:far");
}

#[test]
fn parent_scoped_name_resorts_by_score_then_area_key() {
    let (first, second) = ("Alpha Bravo", "Bravo Alpha");
    assert_eq!(
        similarity(first, "Alpha Bravo"),
        similarity(second, "Alpha Bravo")
    );
    let mut spec = Spec::empty();
    spec.types[1].requires_geometry = Some(false);
    spec.area("county", "P", "Parent");
    spec.area("zip", "z", first);
    spec.area("zip", "a", second);
    spec.relate("county:P", "zip:z", Contains);
    spec.relate("county:P", "zip:a", Contains);
    let (_dir, catalog) = serving(&spec);
    let snapshot = catalog.snapshot().unwrap();
    assert_eq!(resolve(&snapshot, &called(first, None)).1, "zip:z zip:a");
    assert_eq!(
        resolve(&snapshot, &called(first, Some("county:P"))).1,
        "zip:a zip:z"
    );
}

#[test]
fn parent_scoped_name_takes_the_top_500_then_25() {
    // Counted from zero, so these are the 26th, the 500th and the 501st.
    let (_dir, catalog) = serving(&alike(520, &[25, 499, 500]));
    let snapshot = catalog.snapshot().unwrap();
    let input = called("Springfield", Some("county:P"));
    assert_eq!(resolve(&snapshot, &input).1, "zip:025 zip:499");
    let (_dir, catalog) = serving(&alike(60, &(20..50).collect::<Vec<_>>()));
    let rows = catalog
        .snapshot()
        .unwrap()
        .resolve(&trying(input, &[Name]), &Filter::default())
        .unwrap();
    let expected: Vec<String> = (20..45).map(|i| format!("zip:{i:03}")).collect();
    assert_eq!(keys(&rows), expected);
}
