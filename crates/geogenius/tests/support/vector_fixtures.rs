//! The releases that the files in `conformance/vectors/` name. Each has the rows its pgTAP
//! file inserts, under the same keys. No licensed data.

use super::fixture::Spec;
use super::fixtures::rect;
use geogenius::geom::overlay::RelationType;
use geogenius::writer::{AreaTypeDecl, AuthorityDecl, NameKind};
use serde_json::json;

/// The fixture with this name, if there is one.
pub fn named(name: &str) -> Option<Spec> {
    Some(match name {
        "nested" => nested(),
        "nested_b_retired" => {
            let mut spec = nested();
            spec.retire("inner:B");
            spec
        }
        "relocated" => {
            let mut spec = demo(&[("outer", 10), ("inner", 20)]);
            spec.shape("outer", "A", "Alpha", rect(10.0, 10.0, 11.0, 11.0));
            spec
        }
        "zone" => {
            let mut spec = declared("demo3_auth", &[("zone", 10)]);
            spec.shape("zone", "Z", "Zone", rect(5.0, 5.0, 6.0, 6.0));
            spec
        }
        "two_washingtons" => two_washingtons(),
        "nested_postal" => {
            let mut spec = nested();
            spec.code("outer", "A", "postal", "30309");
            spec
        }
        "directory" => directory(),
        "directory_macon" => {
            let mut spec = declared("ref_auth", &DIRECTORY_TYPES);
            spec.area("city", "macon", "Macon");
            spec
        }
        "directory_retired" => {
            let mut spec = directory();
            spec.retire("city:springfield_ga");
            spec.retire("state:GA");
            spec
        }
        "springfields" => springfields(),
        "graph" => graph(),
        "two_families" => two_families(),
        "probes" => probes(),
        "nothing" => required(demo(&[("outer", 10)])),
        "square" => {
            let mut spec = required(demo(&[("outer", 10)]));
            spec.shape("outer", "A", "Alpha", rect(0.0, 0.0, 1.0, 1.0));
            spec
        }
        "wide_square" => {
            let mut spec = required(demo(&[("outer", 10)]));
            spec.shape("outer", "A", "Alpha", rect(0.0, 0.0, 2.0, 2.0));
            spec
        }
        "two_postal_codes" => two_postal_codes(),
        "far_square" => {
            let mut spec = demo(&[("outer", 10)]);
            spec.shape("outer", "R", "Romeo", rect(40.0, 40.0, 41.0, 41.0));
            spec
        }
        "foreign_zone" => {
            let mut spec = declared("other_auth", &[("zone", 10)]);
            spec.unnamed("zone", "X");
            spec
        }
        "names_none" => units(10),
        "names_official" => {
            let mut spec = units(10);
            spec.name("unit", "A", "Alpha", NameKind::Official);
            spec
        }
        "names_alias" => {
            let mut spec = units(10);
            spec.name("unit", "A", "Alpha", NameKind::Official);
            spec.name("unit", "A", "Aaaa", NameKind::Alias);
            spec
        }
        "names_localized" => names_localized(),
        "names_candidate" => {
            let mut spec = units(20);
            spec.name("unit", "A", "Candidate Alpha", NameKind::Official);
            spec
        }
        "region" => {
            let mut spec = demo(&[("region", 10)]);
            spec.area("region", "01", "Region One");
            spec.code("region", "01", "postal", "30309");
            spec
        }
        "candidate_only" => fixture_auth("candidate-only"),
        "one_area" => fixture_auth("completed-only"),
        "completed_area" => fixture_auth("retry-completed-only"),
        "protected_area" => fixture_auth("only"),
        "shared_source" => {
            let mut spec = fixture_auth("only");
            spec.sources[0].source_key = "shared_source".into();
            spec
        }
        _ => return None,
    })
}

fn declared(authority: &str, types: &[(&str, i32)]) -> Spec {
    let mut spec = Spec::empty();
    spec.authority = authority.into();
    spec.authorities = vec![AuthorityDecl {
        key: authority.into(),
        name: authority.into(),
    }];
    spec.types = types
        .iter()
        .map(|(key, rank)| AreaTypeDecl {
            key: (*key).into(),
            rank: *rank,
            requires_geometry: Some(false),
        })
        .collect();
    spec
}

fn demo(types: &[(&str, i32)]) -> Spec {
    declared("demo_auth", types)
}

fn required(mut spec: Spec) -> Spec {
    spec.requires_geometry = true;
    spec
}

/// `geo_genius_test.demo_fixture_build` with more area types.
fn nested_with(more: &[(&str, i32)]) -> Spec {
    let mut spec = demo(&[&[("outer", 10), ("inner", 20)], more].concat());
    spec.shape("outer", "A", "Alpha", rect(0.0, 0.0, 1.0, 1.0));
    spec.shape("inner", "B", "Bravo", rect(0.0, 0.0, 0.5, 0.5));
    spec
}

fn nested() -> Spec {
    nested_with(&[])
}

fn two_washingtons() -> Spec {
    let mut spec = nested_with(&[("state", 5), ("city", 15)]);
    spec.code("outer", "A", "postal", "30309");
    spec.name("outer", "A", "Alpha City", NameKind::Alias);
    for state in ["PA", "OH"] {
        let city = format!("{state}-WASH");
        spec.unnamed("state", state);
        spec.unnamed("city", &city);
        spec.code("city", &city, "slug", "washington");
        spec.relate(
            &format!("state:{state}"),
            &format!("city:{city}"),
            RelationType::Contains,
        );
    }
    spec
}

const DIRECTORY_TYPES: [(&str, i32); 2] = [("state", 10), ("city", 20)];

/// States and cities with no geometry at all.
fn directory() -> Spec {
    let mut spec = declared("ref_auth", &DIRECTORY_TYPES);
    for (state, name, city) in [
        ("GA", "Georgia", "springfield_ga"),
        ("FL", "Florida", "springfield_fl"),
    ] {
        spec.area("state", state, name);
        spec.area("city", city, "Springfield");
        spec.relate(
            &format!("state:{state}"),
            &format!("city:{city}"),
            RelationType::Contains,
        );
    }
    spec.code("city", "springfield_ga", "postal", "30301");
    spec
}

fn springfields() -> Spec {
    let mut spec = nested_with(&[("city", 50)]);
    spec.area("city", "CHILD", "Springfield");
    for i in 1..=30 {
        spec.area("city", &format!("NOISE{i}"), "Springfield");
    }
    spec.code("city", "CHILD", "slug", "springfield");
    spec.code("city", "NOISE1", "slug", "springfield");
    spec.relate("outer:A", "city:CHILD", RelationType::Contains);
    spec
}

/// A measured chain, a cycle of two, a cycle of three and a diamond.
fn graph() -> Spec {
    let mut spec = nested_with(&[("innermost", 30), ("unranked", 40)]);
    spec.measure_relations = true;
    spec.shape("innermost", "C", "Charlie", rect(0.0, 0.0, 0.2, 0.2));
    for (code, name, at) in [
        ("D", "Delta", 5.0),
        ("E", "Echo", 6.0),
        ("F", "Foxtrot", 7.0),
        ("G", "Golf", 8.0),
        ("H", "Hotel", 9.0),
        ("W", "Whiskey", 10.0),
        ("X", "Xray", 11.0),
        ("Y", "Yankee", 12.0),
        ("Z", "Zulu", 13.0),
    ] {
        spec.area("unranked", code, name).centroid = Some((at, at));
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
        spec.relate(
            &format!("unranked:{parent}"),
            &format!("unranked:{child}"),
            RelationType::Overlaps,
        );
    }
    spec
}

fn two_families() -> Spec {
    let mut spec = nested();
    spec.measure_relations = true;
    let b = spec.areas.last_mut().unwrap();
    b.centroid = Some((0.25, 0.25));
    b.attributes = json!({"population": 4200, "lsad": "town"})
        .as_object()
        .unwrap()
        .clone();
    spec.shape("outer", "P", "Papa", rect(10.0, 10.0, 11.0, 11.0));
    spec.shape("inner", "Q", "Quebec", rect(10.0, 10.0, 10.5, 10.5));
    spec.shape("outer", "Z", "Zulu", rect(20.0, 20.0, 21.0, 21.0));
    spec.code("outer", "A", "fips", "01");
    spec.code("outer", "P", "fips", "02");
    spec.code("inner", "B", "fips", "01001");
    spec.code("inner", "B", "postal", "30309");
    spec
}

/// Sixty points: more than the default limit of 50.
fn probes() -> Spec {
    let mut spec = nested();
    for i in 1..=60 {
        spec.area(
            "outer",
            &format!("PROBE-{i:02}"),
            &format!("Probeton {i:02}"),
        )
        .centroid = Some((100.0 + f64::from(i) * 0.001, 40.0));
    }
    spec
}

fn two_postal_codes() -> Spec {
    let mut spec = nested_with(&[("reference", 90)]);
    spec.measure_relations = true;
    spec.unnamed("reference", "P");
    spec.unnamed("reference", "Q");
    spec.relate("reference:P", "reference:Q", RelationType::Contains);
    spec.code("outer", "A", "postal", "30309");
    spec.code("outer", "A", "postal", "30310");
    spec
}

/// The source has no codes. These carry one because no read finds an area that has neither a
/// name, a code nor a place.
fn units(rank: i32) -> Spec {
    let mut spec = declared("n_auth", &[("unit", rank)]);
    for code in ["A", "B"] {
        spec.unnamed("unit", code);
        spec.code("unit", code, "unit", code);
    }
    spec
}

fn names_localized() -> Spec {
    let mut spec = units(10);
    for (code, name, kind, locale) in [
        ("A", "Alpha", NameKind::Official, None),
        ("A", "Aaaa", NameKind::Alias, None),
        ("A", "Aaa", NameKind::Official, Some("aa")),
        ("B", "Zulu", NameKind::Official, Some("en")),
        ("B", "Bravo", NameKind::Official, Some("aa")),
        ("B", "Bee", NameKind::Alias, None),
    ] {
        spec.name("unit", code, name, kind);
        spec.names.last_mut().unwrap().locale = locale.map(Into::into);
    }
    spec
}

fn fixture_auth(code: &str) -> Spec {
    let mut spec = declared("fixture_auth", &[("outer", 10), ("inner", 20)]);
    spec.unnamed("outer", code);
    spec
}
