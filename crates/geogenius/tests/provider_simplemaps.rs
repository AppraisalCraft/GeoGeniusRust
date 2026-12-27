mod providers;

use geogenius::manifest::Manifest;
use geogenius::provider::{Area, ProviderRegistry, Relations, StagedRow};
use geogenius::writer::NameKind;
use providers::*;
use serde_json::{Value, json};
use std::io::Cursor;

const CITIES: &str = include_str!("fixtures/simplemaps/uscities.csv");
const ZIPS: &str = include_str!("fixtures/simplemaps/uszips.csv");
const RANKS: [(&str, i64); 5] = [
    ("state", 10),
    ("postal_region", 15),
    ("county", 20),
    ("city", 30),
    ("zip", 40),
];

fn declared(area_types: Value, options: Value) -> Result<Manifest, String> {
    let artifact = |name: &str| {
        json!({
            "logical_name": name, "format": "csv", "sha256": "a".repeat(64), "bytes": 1,
            "url": "https://example.invalid/file",
        })
    };
    let document = json!({
        "collection": "demo", "release": "r1", "provider": "simplemaps", "options": options,
        "authorities": [
            {"key": "simplemaps", "name": "SimpleMaps"},
            {"key": "census", "name": "Census"},
            {"key": "usps", "name": "USPS"},
        ],
        "area_types": area_types,
        "sources": [{
            "source_key": "s", "license": "CC0-1.0", "release_key": "sr",
            "artifacts": [artifact("uscities"), artifact("uszips"), artifact("cities")],
        }],
    });
    Manifest::from_value(document, &ProviderRegistry::with_builtins())
        .map_err(|error| error.to_string())
}

fn ranked() -> Value {
    RANKS
        .iter()
        .map(|(key, rank)| json!({"key": key, "rank": rank}))
        .collect()
}

fn plain() -> Manifest {
    declared(ranked(), json!({})).unwrap()
}

fn postal() -> Manifest {
    let options = json!({"non_census_state_area_type": "postal_region"});
    declared(ranked(), options).unwrap()
}

fn stage_file(artifact: &str, text: &str) -> Vec<StagedRow> {
    let manifest = plain();
    let (_, artifact) = manifest.artifact(artifact).unwrap();
    let mut rows = Rows::default();
    provider(&manifest)
        .stage(
            &manifest,
            artifact,
            &mut Cursor::new(text),
            &mut rows,
            &context(1 << 20),
        )
        .unwrap();
    rows.0
}

/// The fixture row with this value, after some of its columns are changed.
fn changed(artifact: &str, column: &str, value: &str, changes: &[(&str, &str)]) -> StagedRow {
    let text = if artifact == "uscities" { CITIES } else { ZIPS };
    let mut row = stage_file(artifact, text)
        .into_iter()
        .find(|row| row.payload[column] == value)
        .unwrap();
    for (column, value) in changes {
        assert!(row.payload.contains_key(*column), "{column}");
        row.payload.insert((*column).into(), json!(value));
    }
    row
}

fn city(name: &str, changes: &[(&str, &str)]) -> StagedRow {
    changed("uscities", "city", name, changes)
}

fn zip(code: &str, changes: &[(&str, &str)]) -> StagedRow {
    changed("uszips", "zip", code, changes)
}

fn described(row: &StagedRow) -> Vec<Area> {
    areas(&plain(), row).unwrap()
}

fn refused(row: &StagedRow) -> String {
    areas(&plain(), row).unwrap_err()
}

fn keys(areas: &[Area]) -> Vec<String> {
    areas.iter().map(Area::key).collect()
}

fn find<'a>(areas: &'a [Area], key: &str) -> &'a Area {
    areas.iter().find(|area| area.key() == key).unwrap()
}

fn edges(row: &StagedRow) -> Vec<(String, String, &'static str)> {
    asserted(&plain(), row)
}

fn edge(parent: &str, child: &str, relation: &'static str) -> (String, String, &'static str) {
    (parent.into(), child.into(), relation)
}

#[test]
fn rows_keep_every_column_and_have_no_geometry() {
    let rows = stage_file("uszips", ZIPS);
    assert_eq!(rows.len(), 5);
    assert!(rows.iter().all(|row| row.artifact == "uszips"));
    assert!(rows.iter().all(|row| row.geometry.is_none()));
    assert_eq!(rows[0].payload["timezone"], "America/Chicago");
    assert_eq!(
        rows[1].payload["county_weights"],
        r#"{"40401": 93.26, "40402": 6.74}"#
    );
}

#[test]
fn unknown_logical_name_loads_but_fails_at_normalize() {
    let row = StagedRow {
        artifact: "cities".into(),
        ..city("Fernbridge", &[])
    };
    assert_eq!(refused(&row), "unknown artifact cities");
    assert!(edges(&row).is_empty());
}

#[test]
fn city_row_yields_city_counties_and_state() {
    let row = city("Millhaven", &[]);
    let areas = described(&row);
    let expected = [
        ("simplemaps:city:9900000002", "Millhaven"),
        ("census:county:29201", "Journey County"),
        ("census:county:29202", "Clearwater County"),
        ("census:county:29203", "Palisade County"),
        ("census:county:29204", "Ashgrove County"),
        ("census:state:MO", "Missouri"),
    ];
    assert_eq!(keys(&areas), expected.map(|(key, _)| key));
    for (area, (_, name)) in areas.iter().zip(expected) {
        assert_eq!(names(area), [(name, NameKind::Official)]);
    }
    assert_eq!(areas[0].centroid, Some((-94.5, 39.1)));
    assert_eq!(areas[0].attributes, row.payload);
    assert!(areas[0].codes.is_empty());
    assert_eq!(codes(&areas[1]), [("county_fips", "29201")]);
}

#[test]
fn zip_row_yields_zip_counties_state_and_mailing_name() {
    let row = zip("99002", &[]);
    let areas = described(&row);
    let expected = [
        "usps:zip:99002",
        "census:county:40401",
        "census:county:40402",
        "census:state:OK",
    ];
    assert_eq!(keys(&areas), expected);
    assert_eq!(names(&areas[0]), [("Whistlecreek", NameKind::Mailing)]);
    assert_eq!(codes(&areas[0]), [("usps_zip", "99002")]);
    assert_eq!(areas[0].centroid, Some((-95.2, 43.1)));
    assert_eq!(areas[0].attributes, row.payload);
    assert_eq!(names(&areas[2]), [("Northgate County", NameKind::Official)]);
}

#[test]
fn both_files_describe_a_county_and_a_state_in_the_same_way() {
    let from_city = described(&city("Fernbridge", &[]));
    let from_zip = described(&zip("99001", &[]));
    assert_eq!(from_city[1..], from_zip[1..]);
    assert_eq!(from_city.len(), 3);
}

#[test]
fn implied_counties_and_states_have_no_centroid_or_attributes() {
    for row in [city("Millhaven", &[]), zip("99041", &[])] {
        for area in &described(&row)[1..] {
            assert_eq!(area.centroid, None);
            assert!(area.attributes.is_empty());
        }
    }
}

#[test]
fn county_names_pair_by_position() {
    // In Virginia the order of names and the order of codes differ.
    let changes = [
        ("county_fips", "51510"),
        ("county_fips_all", "51510|51013"),
        ("county_name_all", "Alexandria|Arlington"),
    ];
    let areas = described(&city("Millhaven", &changes));
    let official = |name| [(name, NameKind::Official)];
    assert_eq!(
        names(find(&areas, "census:county:51510")),
        official("Alexandria")
    );
    assert_eq!(
        names(find(&areas, "census:county:51013")),
        official("Arlington")
    );
}

#[test]
fn a_repeated_county_is_one_area_and_one_relation() {
    let changes = [
        ("county_fips_all", "29201|29201"),
        ("county_name_all", "First County|Second County"),
    ];
    let row = city("Millhaven", &changes);
    let areas = described(&row);
    assert_eq!(areas.len(), 3);
    assert_eq!(names(&areas[1]), [("First County", NameKind::Official)]);
    let expected = [
        edge("census:state:MO", "census:county:29201", "contains"),
        edge(
            "census:county:29201",
            "simplemaps:city:9900000002",
            "contains",
        ),
    ];
    assert_eq!(edges(&row), expected);
}

#[test]
fn other_spellings_of_a_city_are_aliases() {
    let areas = described(&city("Cañón Vista", &[]));
    let expected = [
        ("Cañón Vista", NameKind::Official),
        ("Canon Vista", NameKind::Alias),
        ("Canyon City", NameKind::Alias),
    ];
    assert_eq!(names(&areas[0]), expected);
    let same = described(&city("Cañón Vista", &[("city_alt", "Canon Vista")]));
    assert_eq!(names(&same[0]), expected[..2]);
}

#[test]
fn coordinates_that_are_blank_or_not_numbers_give_no_centroid() {
    for change in [
        ("lng", ""),
        ("lat", " "),
        ("lat", "34.1abc"),
        ("lng", "NaN"),
    ] {
        let areas = described(&city("Fernbridge", &[change]));
        assert_eq!(areas[0].centroid, None, "{change:?}");
    }
}

#[test]
fn countys_state_comes_from_fips_prefix_not_state_id() {
    let row = zip("99041", &[]);
    let areas = described(&row);
    let expected = [
        "usps:zip:99041",
        "census:county:51107",
        "census:state:DC",
        "census:state:VA",
    ];
    assert_eq!(keys(&areas), expected);
    assert_eq!(
        names(&areas[2]),
        [("District of Columbia", NameKind::Official)]
    );
    assert_eq!(names(&areas[3]), []);
    assert_eq!(codes(&areas[3]), [("ansi_state", "VA")]);
    let expected = [
        edge("census:state:VA", "census:county:51107", "contains"),
        edge("census:county:51107", "usps:zip:99041", "contains"),
    ];
    assert_eq!(edges(&row), expected);
}

#[test]
fn a_zip_over_a_state_line_has_each_county_in_its_own_state() {
    let changes = [
        ("county_fips_all", "51107|24031|51059"),
        ("county_names_all", "A County|B County|C County"),
        (
            "county_weights",
            r#"{"51107": 70, "24031": 20, "51059": 10}"#,
        ),
    ];
    let row = zip("99041", &changes);
    let expected = ["census:state:DC", "census:state:VA", "census:state:MD"];
    assert_eq!(keys(&described(&row))[4..], expected);
    let edges = edges(&row);
    for (state, county) in [("VA", "51107"), ("MD", "24031"), ("VA", "51059")] {
        let state = format!("census:state:{state}");
        let county = format!("census:county:{county}");
        assert!(edges.contains(&edge(&state, &county, "contains")));
    }
    assert_eq!(edges.len(), 6);
}

#[test]
fn a_county_whose_code_names_no_state_has_no_parent() {
    let changes = [
        ("county_fips", "99107"),
        ("county_fips_all", "99107"),
        ("county_weights", r#"{"99107": 100}"#),
    ];
    let row = zip("99041", &changes);
    let expected = [edge("census:county:99107", "usps:zip:99041", "contains")];
    assert_eq!(edges(&row), expected);
}

#[test]
fn a_military_zip_with_a_county_leaves_the_county_in_its_own_state() {
    let changes = [
        ("county_fips", "50101"),
        ("county_fips_all", "50101"),
        ("county_names_all", "Fernbridge County"),
        ("county_weights", r#"{"50101": 100}"#),
    ];
    let expected = [
        edge("census:state:VT", "census:county:50101", "contains"),
        edge("census:county:50101", "usps:zip:99009", "contains"),
    ];
    assert_eq!(edges(&zip("99009", &changes)), expected);
}

#[test]
fn one_county_is_contains_several_is_overlaps() {
    let one = edges(&city("Fernbridge", &[]));
    let expected = [
        edge("census:state:VT", "census:county:50101", "contains"),
        edge(
            "census:county:50101",
            "simplemaps:city:9900000001",
            "contains",
        ),
    ];
    assert_eq!(one, expected);
    for (row, own, counties) in [
        (city("Millhaven", &[]), "simplemaps:city:9900000002", 4),
        (zip("99002", &[]), "usps:zip:99002", 2),
    ] {
        let edges = edges(&row);
        assert_eq!(edges.len(), counties * 2);
        for (_, child, relation) in edges {
            assert_eq!(relation, if child == own { "overlaps" } else { "contains" });
        }
    }
}

#[test]
fn relations_name_the_parent_first_and_only_areas_of_the_row() {
    let rank = |key: &str| {
        let area_type = key.split(':').nth(1).unwrap();
        RANKS.iter().find(|(key, _)| *key == area_type).unwrap().1
    };
    let rows = [stage_file("uscities", CITIES), stage_file("uszips", ZIPS)].concat();
    for manifest in [plain(), postal()] {
        for row in &rows {
            let known = keys(&areas(&manifest, row).unwrap());
            let edges = asserted(&manifest, row);
            assert!(!edges.is_empty());
            for (parent, child, _) in edges {
                assert!(rank(&parent) < rank(&child), "{parent} {child}");
                assert!(known.contains(&parent) && known.contains(&child));
            }
        }
    }
}

#[test]
fn no_edge_between_city_and_zip() {
    for row in stage_file("uszips", ZIPS) {
        assert!(
            !keys(&described(&row))
                .iter()
                .any(|key| key.contains(":city:"))
        );
        for (parent, child, _) in edges(&row) {
            assert!(!parent.contains(":city:") && !child.contains(":city:"));
        }
    }
}

#[test]
fn row_without_county_hangs_zip_off_its_state() {
    let row = zip("99009", &[]);
    let areas = described(&row);
    assert_eq!(keys(&areas), ["usps:zip:99009", "usps:state:AE"]);
    assert_eq!(areas[0].centroid, None);
    assert_eq!(names(&areas[1]), []);
    let expected = [edge("usps:state:AE", "usps:zip:99009", "contains")];
    assert_eq!(edges(&row), expected);
}

#[test]
fn uscities_row_without_county_fails() {
    let changes = [
        ("county_fips", ""),
        ("county_fips_all", ""),
        ("county_name_all", ""),
    ];
    assert_eq!(
        refused(&city("Fernbridge", &changes)),
        "county_fips_all names no county (city=Fernbridge, state_id=VT)"
    );
}

#[test]
fn county_fips_absent_from_county_fips_all_fails_naming_the_row() {
    assert_eq!(
        refused(&zip("99002", &[("county_fips", "50199")])),
        "county_fips 50199 is not among county_fips_all [40401, 40402] \
         (zip=99002, city=Whistlecreek, state_id=OK)"
    );
    assert_eq!(described(&zip("99002", &[("county_fips", "")])).len(), 4);
}

#[test]
fn county_lists_of_different_lengths_fail() {
    assert_eq!(
        refused(&city("Millhaven", &[("county_name_all", "Journey County")])),
        "county_fips_all lists 4 county FIPS but county_name_all lists 1 county name \
         (city=Millhaven, state_id=MO)"
    );
    let error = refused(&zip("99001", &[("county_names_all", "A|B")]));
    assert!(error.contains("1 county FIPS but county_names_all lists 2 county names"));
}

#[test]
fn county_weights_must_be_an_object_of_the_same_counties() {
    for (weights, reason) in [
        (
            "",
            "county_weights is blank but county_fips_all names [50101]",
        ),
        (r#"{"50101": "#, "county_weights could not be parsed: "),
        (
            "[1, 2]",
            "county_weights did not decode to an object, got: [1,2]",
        ),
        (
            r#"{"50199": 100}"#,
            "county_weights keys [50199] do not match county_fips_all [50101]",
        ),
    ] {
        let error = refused(&zip("99001", &[("county_weights", weights)]));
        assert!(error.starts_with(reason), "{error}");
        assert!(error.ends_with("(zip=99001, city=Fernbridge, state_id=VT)"));
    }
    let error = refused(&zip("99009", &[("county_weights", r#"{"50101": 100}"#)]));
    assert!(error.starts_with("county_weights keys [50101] do not match county_fips_all []"));
}

#[test]
fn a_blank_code_or_state_is_an_error_that_names_the_row() {
    for (row, expected) in [
        (
            city("Fernbridge", &[("id", " ")]),
            r#"row carries no value in the "id" column (city=Fernbridge, state_id=VT)"#,
        ),
        (
            zip("99001", &[("zip", "")]),
            r#"row carries no value in the "zip" column (city=Fernbridge, state_id=VT)"#,
        ),
        (
            zip("99001", &[("state_id", "")]),
            r#"row carries no value in the "state_id" column (zip=99001, city=Fernbridge)"#,
        ),
        (
            city("Fernbridge", &[("id", ""), ("city", ""), ("state_id", "")]),
            r#"row carries no value in the "id" column (no other column identifies it)"#,
        ),
    ] {
        assert_eq!(refused(&row), expected);
    }
}

#[test]
fn errors_have_only_the_start_of_a_long_value() {
    let long = "é".repeat(500);
    let error = refused(&city("Fernbridge", &[("id", ""), ("city", &long)]));
    assert!(error.contains(&format!("city={}..., state_id=VT", "é".repeat(64))));
    let error = refused(&city("Fernbridge", &[("county_fips", &long)]));
    assert!(error.len() < 400, "{error}");
}

#[test]
fn six_usps_only_codes_key_under_usps() {
    for code in ["AA", "AE", "AP", "FM", "PW", "MH"] {
        let areas = described(&zip("99009", &[("state_id", code)]));
        assert_eq!(areas[1].key(), format!("usps:state:{code}"));
        assert_eq!(codes(&areas[1]), [("usps_state", code)]);
    }
    let named = described(&zip("99070", &[]));
    assert_eq!(names(&named[1]), [("Coral Compact", NameKind::Official)]);
}

#[test]
fn ordinary_states_carry_ansi_state_code() {
    for code in ["VT", "DC", "PR", "GU"] {
        let areas = described(&city("Fernbridge", &[("state_id", code)]));
        let state = find(&areas, &format!("census:state:{code}"));
        assert_eq!(codes(state), [("ansi_state", code)]);
    }
}

#[test]
fn non_census_state_area_type_moves_only_the_six() {
    let postal = postal();
    for code in ["AA", "AE", "AP", "FM", "PW", "MH"] {
        let row = zip("99009", &[("state_id", code)]);
        let key = format!("usps:postal_region:{code}");
        assert_eq!(keys(&areas(&postal, &row).unwrap())[1], key);
        assert_eq!(
            asserted(&postal, &row),
            [edge(&key, "usps:zip:99009", "contains")]
        );
    }
    for row in [city("Millhaven", &[]), zip("99041", &[])] {
        assert_eq!(areas(&postal, &row).unwrap(), described(&row));
        assert_eq!(asserted(&postal, &row), edges(&row));
    }
}

#[test]
fn validate_manifest_checks_only_the_non_census_state_type() {
    let kinds = |key: &str, requires: Option<bool>| {
        let mut kind = object(json!({"key": key, "rank": 10}));
        if let Some(requires) = requires {
            kind.insert("requires_geometry".into(), json!(requires));
        }
        json!([kind])
    };
    let chosen = json!({"non_census_state_area_type": "postal_region"});
    for (key, options) in [("state", json!({})), ("postal_region", chosen)] {
        for allowed in [None, Some(false)] {
            assert!(declared(kinds(key, allowed), options.clone()).is_ok());
        }
        let error = declared(kinds(key, Some(true)), options.clone()).unwrap_err();
        let expected =
            format!("non_census_state_area_type {key:?} must have requires_geometry false");
        assert!(error.contains(&expected), "{error}");
        let error = declared(kinds("other", None), options).unwrap_err();
        let expected =
            format!("non_census_state_area_type {key:?} must name an entry in area_types");
        assert!(error.contains(&expected), "{error}");
    }
}

#[test]
fn a_malformed_non_census_state_type_does_not_load() {
    for value in [
        json!(""),
        json!("  "),
        json!(7),
        json!(null),
        json!(["state"]),
    ] {
        let options = json!({"non_census_state_area_type": value});
        let error = declared(ranked(), options).unwrap_err();
        let expected = "non_census_state_area_type must be a non-blank string, got: ";
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn relations_is_none() {
    let manifest = plain();
    assert_eq!(provider(&manifest).relations(&manifest), Relations::None);
}

#[test]
fn fixtures_are_synthetic() {
    for (artifact, text, code) in [("uscities", CITIES, "id"), ("uszips", ZIPS, "zip")] {
        for row in stage_file(artifact, text) {
            assert!(row.payload[code].as_str().unwrap().starts_with("99"));
            assert_eq!(row.payload["population"], "0");
        }
    }
}

/// A row of the free edition of the file, which has no columns for several counties.
fn free_city(name: &str, changes: &[(&str, &str)]) -> StagedRow {
    let mut row = city(name, changes);
    for column in ["county_fips_all", "county_name_all"] {
        row.payload.remove(column).unwrap();
    }
    row
}

#[test]
fn a_city_of_the_free_file_is_mostly_in_its_main_county() {
    let row = free_city("Millhaven", &[]);
    let areas = described(&row);
    assert_eq!(
        keys(&areas),
        [
            "simplemaps:city:9900000002",
            "census:county:29201",
            "census:state:MO"
        ]
    );
    assert_eq!(areas[1].names[0].name, "Journey County");
    // Others may be missing, so nothing says that the county contains all of the city.
    let expected = [
        edge("census:state:MO", "census:county:29201", "contains"),
        edge(
            "census:county:29201",
            "simplemaps:city:9900000002",
            "mostly_contains",
        ),
    ];
    assert_eq!(edges(&row), expected);
}

#[test]
fn a_city_of_the_free_file_needs_a_county_and_its_name() {
    assert_eq!(
        refused(&free_city("Millhaven", &[("county_name", "")])),
        "county_fips lists 1 county FIPS but county_name lists 0 county names \
         (city=Millhaven, state_id=MO)"
    );
    let none = [("county_fips", ""), ("county_name", "")];
    assert_eq!(
        refused(&free_city("Millhaven", &none)),
        "county_fips names no county (city=Millhaven, state_id=MO)"
    );
    // With only one of the two columns gone, the file is damaged.
    let mut row = city("Millhaven", &[]);
    row.payload.remove("county_fips_all").unwrap();
    assert!(refused(&row).starts_with("county_fips 29201 is not among county_fips_all []"));
}
