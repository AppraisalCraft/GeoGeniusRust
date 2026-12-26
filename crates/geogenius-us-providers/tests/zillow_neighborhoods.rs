mod support;

use geo_types::{Geometry, MultiPolygon, Point};
use geogenius::provider::StagedRow;
use geogenius::writer::NameKind;
use serde_json::{Value, json};
use support::*;

const ZILLOW: Tested = Tested("zillow_neighborhoods");

fn neighborhood(changes: Value) -> StagedRow {
    let payload = json!({
        "RegionID": "99001", "Name": "Old Town", "State": "TX", "County": "Harris",
        "City": "Houston",
    });
    row("aa", payload, changes)
}

fn refused(changes: Value) -> String {
    ZILLOW.area(&neighborhood(changes)).unwrap_err()
}

#[test]
fn row_maps_fields_and_codes() {
    let row = neighborhood(json!({}));
    let area = ZILLOW.area(&row).unwrap();
    assert_eq!(area.key(), "zillow:neighborhood:99001");
    assert_eq!(names(&area), [("Old Town", NameKind::Official)]);
    assert_eq!(area.names[0].locale.as_deref(), Some("en-US"));
    let expected = [
        ("region_id", "99001"),
        ("usps_state", "TX"),
        ("county", "Harris"),
        ("city", "Houston"),
    ];
    assert_eq!(codes(&area), expected);
    assert_eq!(area.attributes, row.payload);
    assert_eq!(area.geometry, row.geometry);
}

#[test]
fn county_is_optional() {
    for absent in [json!(null), json!("")] {
        let area = ZILLOW.area(&neighborhood(json!({"County": absent})));
        let area = area.unwrap();
        let expected = [
            ("region_id", "99001"),
            ("usps_state", "TX"),
            ("city", "Houston"),
        ];
        assert_eq!(codes(&area), expected);
    }
}

#[test]
fn region_id_must_be_digits() {
    for wrong in [
        json!("99-1"),
        json!("x"),
        json!(1.5),
        json!(-7),
        json!(1e30),
    ] {
        let error = refused(json!({"RegionID": wrong}));
        assert_eq!(error, "neighborhood RegionID must be digits");
    }
    for right in [json!("7"), json!(7), json!(" 7 ")] {
        let area = ZILLOW.area(&neighborhood(json!({"RegionID": right})));
        assert_eq!(area.unwrap().code, "7");
    }
}

#[test]
fn state_must_be_two_upper_letters() {
    assert_eq!(
        refused(json!({"State": "Texas"})),
        "neighborhood State must be exactly 2 uppercase ASCII letters"
    );
}

#[test]
fn city_and_name_are_required() {
    for field in ["RegionID", "Name", "State", "City"] {
        for absent in [json!(null), json!(" ")] {
            let error = refused(json!({field: absent}));
            assert_eq!(error, format!("neighborhood row is missing {field}"));
        }
    }
}

#[test]
fn missing_geometry_is_an_error() {
    let mut row = neighborhood(json!({}));
    row.geometry = None;
    let error = ZILLOW.area(&row).unwrap_err();
    assert_eq!(error, "neighborhood row is missing geometry");
}

#[test]
fn non_polygon_geometry_is_an_error() {
    let mut row = neighborhood(json!({}));
    row.geometry = Some(Point::new(0., 0.).into());
    let error = ZILLOW.area(&row).unwrap_err();
    let expected = "neighborhood geometry must be a polygon or multipolygon";
    assert_eq!(error, expected);
    let Geometry::Polygon(polygon) = square() else {
        unreachable!()
    };
    row.geometry = Some(MultiPolygon(vec![polygon]).into());
    assert!(ZILLOW.area(&row).is_ok());
}

#[test]
fn unsupported_format_is_named() {
    assert_eq!(
        ZILLOW.stage("csv", Vec::new()).unwrap_err(),
        r#"unsupported Zillow neighborhood artifact format: "csv""#
    );
}

#[test]
fn stages_shapefile_and_geojsonseq() {
    ZILLOW.stages_both_formats("RegionID", "99001");
}

#[test]
fn has_no_options_and_measured_relations() {
    ZILLOW.has_no_options_and_measured_relations(&neighborhood(json!({})));
}
