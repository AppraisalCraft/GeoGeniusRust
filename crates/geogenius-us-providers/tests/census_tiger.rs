mod support;

use geogenius::provider::{Area, StagedRow};
use geogenius::writer::NameKind;
use serde_json::{Value, json};
use support::*;

const TIGER: Tested = Tested("census_tiger");

fn state(changes: Value) -> StagedRow {
    let payload = json!({
        "STATEFP": "48", "GEOID": "48", "STATENS": "01779801", "STUSPS": "TX", "NAME": "Texas",
        "LSAD": "00",
    });
    row("state", payload, changes)
}

fn county(changes: Value) -> StagedRow {
    let payload = json!({
        "STATEFP": "48", "COUNTYFP": "201", "GEOID": "48201", "COUNTYNS": "01383886",
        "NAME": "Harris", "NAMELSAD": "Harris County",
    });
    row("county", payload, changes)
}

fn place(changes: Value) -> StagedRow {
    let payload = json!({
        "STATEFP": "48", "PLACEFP": "35000", "GEOID": "4835000", "PLACENS": "02410796",
        "NAME": "Houston", "NAMELSAD": "Houston city", "CLASSFP": "C1", "MTFCC": "G4110",
    });
    row("place_48", payload, changes)
}

fn zcta(changes: Value) -> StagedRow {
    row(
        "zcta",
        json!({"ZCTA5CE20": "77002", "GEOID20": "77002"}),
        changes,
    )
}

fn area(row: &StagedRow) -> Area {
    let area = TIGER.area(row).unwrap();
    assert_eq!(area.attributes, row.payload);
    assert_eq!(area.geometry, row.geometry);
    assert_eq!(area.centroid, None);
    assert_eq!(area.names[0].locale.as_deref(), Some("en-US"));
    area
}

fn refused(row: StagedRow) -> String {
    TIGER.area(&row).unwrap_err()
}

#[test]
fn state_row_maps_fields_and_codes() {
    let area = area(&state(json!({})));
    assert_eq!(area.key(), "census:state:TX");
    assert_eq!(names(&area), [("Texas", NameKind::Official)]);
    let expected = [
        ("state_fips", "48"),
        ("geoid", "48"),
        ("ansi_state", "01779801"),
        ("usps_state", "TX"),
    ];
    assert_eq!(codes(&area), expected);
}

#[test]
fn state_without_statens_has_no_ansi_code() {
    for absent in [json!(null), json!(" ")] {
        let area = area(&state(json!({"STATENS": absent})));
        let expected = [("state_fips", "48"), ("geoid", "48"), ("usps_state", "TX")];
        assert_eq!(codes(&area), expected);
    }
}

#[test]
fn state_geoid_must_equal_statefp() {
    assert_eq!(
        refused(state(json!({"GEOID": "49"}))),
        r#"state GEOID "49" does not equal STATEFP "48""#
    );
}

#[test]
fn county_row_maps_fields_and_codes() {
    let full = area(&county(json!({})));
    assert_eq!(full.key(), "census:county:48201");
    assert_eq!(names(&full), [("Harris County", NameKind::Official)]);
    let expected = [("county_fips", "48201"), ("county_ns", "01383886")];
    assert_eq!(codes(&full), expected);
    let without = area(&county(json!({"COUNTYNS": ""})));
    assert_eq!(codes(&without), expected[..1]);
}

#[test]
fn county_geoid_must_equal_statefp_plus_countyfp() {
    assert_eq!(
        refused(county(json!({"GEOID": "48202"}))),
        r#"county GEOID "48202" does not equal STATEFP+COUNTYFP "48201""#
    );
}

#[test]
fn place_row_maps_fields_and_codes() {
    let full = area(&place(json!({})));
    assert_eq!(full.key(), "census:place:4835000");
    assert_eq!(names(&full), [("Houston", NameKind::Official)]);
    let expected = [("place_fips", "4835000"), ("place_ns", "02410796")];
    assert_eq!(codes(&full), expected);
    let without = area(&place(json!({"PLACENS": null})));
    assert_eq!(codes(&without), expected[..1]);
    assert_eq!(
        refused(place(json!({"GEOID": "4835001"}))),
        r#"place GEOID "4835001" does not equal STATEFP+PLACEFP "4835000""#
    );
}

#[test]
fn place_artifact_state_must_match_row() {
    assert_eq!(
        refused(place(json!({"STATEFP": "06", "GEOID": "0635000"}))),
        r#"place artifact state "48" does not equal STATEFP "06""#
    );
}

#[test]
fn place_class_and_mtfcc_select_place_or_cdp() {
    let classed = |class: &str, feature: &str| place(json!({"CLASSFP": class, "MTFCC": feature}));
    for class in ["C1", "C2", "C5", "C6", "C7", "C8", "C9"] {
        let area = area(&classed(class, "G4110"));
        assert_eq!(area.area_type_key, "place", "{class}");
    }
    for class in ["M2", "U1", "U2", "U5"] {
        let area = area(&classed(class, "G4210"));
        assert_eq!(area.area_type_key, "cdp", "{class}");
    }
    for (class, feature) in [
        ("U1", "G4110"),
        ("C1", "G4210"),
        ("C3", "G4110"),
        ("C1", "G4040"),
    ] {
        let expected = format!(
            "place CLASSFP {class:?} and MTFCC {feature:?} do not identify a supported \
             incorporated place or CDP"
        );
        assert_eq!(refused(classed(class, feature)), expected);
    }
}

#[test]
fn zcta_row_maps_fields_and_codes() {
    let area = area(&zcta(json!({})));
    assert_eq!(area.key(), "census:zcta:77002");
    assert_eq!(names(&area), [("77002", NameKind::Official)]);
    assert_eq!(codes(&area), [("zcta5", "77002"), ("geoid", "77002")]);
}

#[test]
fn zcta_geoid_must_equal_code() {
    assert_eq!(
        refused(zcta(json!({"GEOID20": "77003"}))),
        r#"zcta GEOID20 "77003" does not equal ZCTA5CE20 "77002""#
    );
}

#[test]
fn field_errors_use_the_exact_wording() {
    let required = [
        (
            state as fn(Value) -> StagedRow,
            "state",
            "STUSPS STATEFP GEOID NAME",
        ),
        (county, "county", "STATEFP COUNTYFP GEOID NAMELSAD"),
        (place, "place", "STATEFP PLACEFP GEOID CLASSFP MTFCC NAME"),
        (zcta, "zcta", "ZCTA5CE20 GEOID20"),
    ];
    for (row, kind, fields) in required {
        for field in fields.split(' ') {
            for absent in [json!(null), json!("  ")] {
                let error = refused(row(json!({field: absent})));
                assert_eq!(error, format!("{kind} row is missing {field}"));
            }
        }
    }
    let digits = [
        (state as fn(Value) -> StagedRow, "state", "STATEFP", 2),
        (state, "state", "GEOID", 2),
        (county, "county", "STATEFP", 2),
        (county, "county", "COUNTYFP", 3),
        (county, "county", "GEOID", 5),
        (place, "place", "STATEFP", 2),
        (place, "place", "PLACEFP", 5),
        (place, "place", "GEOID", 7),
        (zcta, "zcta", "ZCTA5CE20", 5),
        (zcta, "zcta", "GEOID20", 5),
    ];
    for (row, kind, field, width) in digits {
        for wrong in [
            "1".repeat(width + 1),
            "1".repeat(width - 1),
            "x".repeat(width),
        ] {
            let error = refused(row(json!({field: wrong})));
            assert_eq!(
                error,
                format!("{kind} {field} must be exactly {width} digits")
            );
        }
    }
    for wrong in ["T", "TXX", "tx", "T1", "É"] {
        assert_eq!(
            refused(state(json!({"STUSPS": wrong}))),
            "state STUSPS must be exactly 2 uppercase ASCII letters"
        );
    }
}

#[test]
fn values_are_trimmed() {
    let row = county(json!({"GEOID": " 48201 ", "NAMELSAD": " Harris County "}));
    let area = area(&row);
    assert_eq!(area.key(), "census:county:48201");
    assert_eq!(names(&area), [("Harris County", NameKind::Official)]);
}

#[test]
fn unknown_artifact_is_named() {
    for name in ["tracts", "place_", "place_4", "place_048", "State"] {
        let row = StagedRow {
            artifact: name.into(),
            ..state(json!({}))
        };
        let expected = format!("unknown Census TIGER artifact: {name:?}");
        assert_eq!(refused(row), expected);
    }
}

#[test]
fn unsupported_format_is_named() {
    assert_eq!(
        TIGER.stage("csv", Vec::new()).unwrap_err(),
        r#"unsupported Census TIGER artifact format: "csv""#
    );
}

#[test]
fn stages_shapefile_and_geojsonseq() {
    TIGER.stages_both_formats("GEOID", "48");
}

#[test]
fn relations_rebuild_and_no_assertions_and_no_required_options() {
    TIGER.has_no_options_and_measured_relations(&state(json!({})));
}
