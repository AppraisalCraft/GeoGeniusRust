mod providers;

use geo_types::{Geometry, point, polygon};
use geogenius::manifest::Manifest;
use geogenius::provider::implied;
use geogenius::provider::{Emit, ProviderError, Relations, StagedRow};
use geogenius::writer::NameKind;
use providers::*;
use serde_json::{Value, json};
use std::io::{Read, Seek, SeekFrom};

fn options() -> Value {
    json!({"code_property": "GEOID", "area_type": "county", "name_property": "NAME"})
}

fn collections() -> Manifest {
    manifest("geojson", "geojson", options())
}

fn sequences() -> Manifest {
    manifest("geojson", "geojsonseq", options())
}

fn with(more: Value) -> Manifest {
    let mut all = object(options());
    all.extend(object(more));
    manifest("geojson", "geojson", all.into())
}

fn feature(properties: Value, geometry: Value) -> Value {
    json!({"type": "Feature", "properties": properties, "geometry": geometry})
}

fn collection(features: Value) -> String {
    json!({"type": "FeatureCollection", "features": features}).to_string()
}

fn fails(manifest: &Manifest, text: &str) -> String {
    let error = stage(manifest, text).unwrap_err();
    assert!(error.starts_with("artifact file"), "{error}");
    error
}

#[test]
fn stages_every_feature_with_properties_and_geometry() {
    let ring = json!([[0, 0], [4, 0, 17.5], [4, 4], [0, 0]]);
    let document = collection(json!([
        feature(
            json!({"GEOID": "1", "n": 1.1}),
            json!({"type": "Polygon", "coordinates": [ring]})
        ),
        feature(
            json!({"GEOID": "2"}),
            json!({"type": "Point", "coordinates": [-97.7431, 30.2672]})
        ),
    ]));
    let rows = stage(&collections(), document).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].artifact, "file");
    assert_eq!(rows[0].payload["GEOID"], "1");
    assert_eq!(rows[0].payload["n"].to_string(), "1.1");
    // The height is dropped.
    let shape = polygon![(x: 0.0, y: 0.0), (x: 4.0, y: 0.0), (x: 4.0, y: 4.0)];
    assert_eq!(rows[0].geometry, Some(shape.into()));
    let point: Geometry<f64> = point!(x: -97.7431, y: 30.2672).into();
    assert_eq!(rows[1].geometry, Some(point));
}

#[test]
fn members_around_the_features_do_not_matter() {
    let text = r#" {"bbox": [0, 0, 1, 1], "crs": {"a": ["]"]}, "features": [
        {"id": 7, "properties": {"GEOID": "1"}, "geometry": null, "type": "Feature"} ],
        "after": [1, {"features": 3}], "type": "FeatureCollection"}
        "#;
    assert_eq!(stage(&collections(), text).unwrap().len(), 1);
}

#[test]
fn not_a_feature_collection_is_an_error_naming_the_type() {
    let manifest = collections();
    let one = feature(json!({}), Value::Null).to_string();
    let error = fails(&manifest, &one);
    assert!(
        error.contains("expected a GeoJSON FeatureCollection, got type Feature"),
        "{error}"
    );
    for text in ["[]", "{}", r#"{"features": []}"#, "3"] {
        let error = fails(&manifest, text);
        assert!(
            error.contains("a GeoJSON FeatureCollection document"),
            "{error}"
        );
    }
    let whole = collection(json!([]));
    assert!(stage(&manifest, &whole).unwrap().is_empty());
    for broken in [
        "",
        "not json",
        &whole[..whole.len() - 1],
        &format!("{whole} x"),
    ] {
        fails(&manifest, broken);
    }
}

#[test]
fn features_must_be_a_list_of_objects() {
    let manifest = collections();
    let error = fails(&manifest, &collection(json!({"a": 1})));
    assert!(
        error.contains("expected \"features\" to be a list"),
        "{error}"
    );
    let features = json!([feature(json!({}), Value::Null), "text"]);
    let error = fails(&manifest, &collection(features));
    assert!(error.contains("feature 2: "), "{error}");
    assert!(
        error.contains("expected every feature to be a JSON object"),
        "{error}"
    );
}

#[test]
fn null_geometry_is_allowed_non_object_geometry_is_not() {
    let manifest = collections();
    let staged = |geometry| stage(&manifest, collection(json!([feature(json!({}), geometry)])));
    assert_eq!(staged(Value::Null).unwrap()[0].geometry, None);
    let missing = collection(json!([{"type": "Feature", "properties": {}}]));
    assert_eq!(stage(&manifest, missing).unwrap()[0].geometry, None);
    for wrong in [json!("x"), json!([1, 2]), json!(3), json!(true)] {
        let error = staged(wrong).unwrap_err();
        assert!(
            error.contains("expected \"geometry\" to be a JSON object or null"),
            "{error}"
        );
    }
    // Positions that are too short are found at any depth.
    for (kind, coordinates) in [
        ("Point", json!([1])),
        ("Point", json!([])),
        ("LineString", json!([[1, 2], [1]])),
        ("Polygon", json!([[[1, 2], [1]]])),
        ("MultiPolygon", json!([[[[1, 2], []]]])),
        ("Polygon", json!("x")),
        ("Polygon", json!([[["1", "2"]]])),
        ("Circle", json!([1, 2])),
        ("Point", json!([[1, 2]])),
        ("Polygon", json!([[1, 2]])),
        ("MultiPolygon", json!([[[1, 2], 3]])),
        ("Point", json!({"a": 1})),
        ("Point", json!(1)),
        ("Point", Value::Null),
    ] {
        let geometry = json!({"type": kind, "coordinates": coordinates});
        let error = staged(geometry.clone()).unwrap_err();
        assert!(error.contains("feature 1: invalid geometry: "), "{error}");
        let nested = json!({"type": "GeometryCollection", "geometries": [geometry]});
        staged(nested).unwrap_err();
    }
}

#[test]
fn missing_properties_is_an_empty_payload() {
    let features = json!([{"type": "Feature"}, feature(Value::Null, Value::Null)]);
    let rows = stage(&collections(), collection(features)).unwrap();
    assert!(rows.len() == 2 && rows.iter().all(|row| row.payload.is_empty()));
}

#[test]
fn every_geometry_type_is_read() {
    use geo_types::{line_string, wkt};
    let line = json!([[1.5, 2], [-3.25, 1e-7]]);
    let square = json!([
        [[0, 0], [4, 0], [4, 4], [0, 0]],
        [[1, 1], [2, 1], [2, 2], [1, 1]]
    ]);
    let shape = wkt!(POLYGON((0. 0.,4. 0.,4. 4.,0. 0.),(1. 1.,2. 1.,2. 2.,1. 1.)));
    let expected_line = line_string![(x: 1.5, y: 2.0), (x: -3.25, y: 1e-7)];
    let point = json!({"type": "Point", "coordinates": [1, 2]});
    let cases: Vec<(Value, Geometry<f64>)> = vec![
        (
            json!({"type": "MultiPoint", "coordinates": line}),
            wkt!(MULTIPOINT(1.5 2.,-3.25 0.0000001)).into(),
        ),
        (
            json!({"coordinates": line, "type": "LineString"}),
            expected_line.clone().into(),
        ),
        (
            json!({"type": "MultiLineString", "coordinates": [line]}),
            geo_types::MultiLineString(vec![expected_line]).into(),
        ),
        (
            json!({"type": "Polygon", "coordinates": square, "bbox": [0]}),
            shape.clone().into(),
        ),
        (
            json!({"type": "MultiPolygon", "coordinates": [square, square]}),
            geo_types::MultiPolygon(vec![shape.clone(), shape]).into(),
        ),
        (
            json!({"type": "GeometryCollection", "geometries": [point]}),
            Geometry::GeometryCollection(geo_types::GeometryCollection(vec![
                point!(x: 1.0, y: 2.0).into(),
            ])),
        ),
        (
            json!({"type": "MultiPolygon", "coordinates": []}),
            geo_types::MultiPolygon::<f64>(Vec::new()).into(),
        ),
    ];
    for (geometry, expected) in cases {
        let document = collection(json!([feature(json!({}), geometry)]));
        let rows = stage(&collections(), document).unwrap();
        assert_eq!(rows[0].geometry, Some(expected));
    }
}

/// Repeats a text between a head and a tail, and counts what is read.
struct Repeated {
    head: Vec<u8>,
    text: Vec<u8>,
    times: usize,
    tail: Vec<u8>,
    at: usize,
}

impl Read for Repeated {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let middle = self.text.len() * self.times;
        let rest = if self.at < self.head.len() {
            &self.head[self.at..]
        } else if self.at < self.head.len() + middle {
            &self.text[(self.at - self.head.len()) % self.text.len()..]
        } else {
            &self.tail[(self.at - self.head.len() - middle).min(self.tail.len())..]
        };
        let read = rest.len().min(buffer.len());
        buffer[..read].copy_from_slice(&rest[..read]);
        self.at += read;
        Ok(read)
    }
}

impl Seek for Repeated {
    fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
        unimplemented!()
    }
}

struct Counted {
    rows: usize,
    largest: usize,
}

impl Emit for Counted {
    fn emit(&mut self, rows: Vec<StagedRow>) -> Result<(), ProviderError> {
        self.rows += rows.len();
        self.largest = self.largest.max(rows.len());
        Ok(())
    }
}

fn stage_repeated(manifest: &Manifest, source: &mut Repeated) -> (Result<(), String>, Counted) {
    let mut counted = Counted {
        rows: 0,
        largest: 0,
    };
    let artifact = &manifest.sources()[0].artifacts[0];
    let result = provider(manifest)
        .stage(manifest, artifact, source, &mut counted, &context(1 << 20))
        .map_err(|error| error.to_string());
    (result, counted)
}

#[test]
fn large_document_is_streamed() {
    let ring: Vec<_> = (0..20).map(|n| json!([n, f64::from(n) / 7.0])).collect();
    let geometry = json!({"type": "Polygon", "coordinates": [ring]});
    let one = feature(json!({"GEOID": "1"}), geometry).to_string();
    let mut source = Repeated {
        head: format!(r#"{{"type":"FeatureCollection","features":[{one}"#).into(),
        text: format!(",{one}").into(),
        times: 50_000,
        tail: b"]}".to_vec(),
        at: 0,
    };
    let (result, counted) = stage_repeated(&collections(), &mut source);
    result.unwrap();
    assert_eq!((counted.rows, counted.largest), (50_001, 1));

    // The first is handed on before the rest is read.
    struct Stop;
    impl Emit for Stop {
        fn emit(&mut self, _: Vec<StagedRow>) -> Result<(), ProviderError> {
            Err("stop".into())
        }
    }
    source.at = 0;
    let manifest = collections();
    let artifact = &manifest.sources()[0].artifacts[0];
    provider(&manifest)
        .stage(
            &manifest,
            artifact,
            &mut source,
            &mut Stop,
            &context(1 << 20),
        )
        .unwrap_err();
    assert!(source.at < 1 << 20, "{}", source.at);
}

#[test]
fn a_number_is_not_a_feature() {
    for number in ["1", "1.5", "1e400"] {
        let document = format!(r#"{{"type":"FeatureCollection","features":[{number}]}}"#);
        assert!(stage(&collections(), document).is_err(), "{number}");
        assert!(stage(&sequences(), number).is_err(), "{number}");
    }
}

#[test]
fn what_stands_around_the_features_is_limited_too() {
    let long = "x".repeat(2000);
    for document in [
        format!(r#"{{"type":"{long}","features":[]}}"#),
        format!(r#"{{"{long}":1,"type":"FeatureCollection","features":[]}}"#),
    ] {
        let error = stage_within(&collections(), document, 1000).unwrap_err();
        assert!(error.contains("over the size limit"), "{error}");
    }
}

#[test]
fn codes_too_large_to_be_exact_are_refused_as_numbers() {
    let manifest = sequences();
    for wrong in ["18446744073709551616", "18446744073709551617", "1e300"] {
        let text =
            format!(r#"{{"type":"Feature","geometry":null,"properties":{{"GEOID":{wrong}}}}}"#);
        let rows = stage(&manifest, text).unwrap();
        let error = areas(&manifest, &rows[0]).unwrap_err();
        assert!(error.contains("too large to be exact"), "{error}");
    }
    let largest = row(json!({"GEOID": u64::MAX}));
    assert_eq!(
        areas(&manifest, &largest).unwrap()[0].code,
        u64::MAX.to_string()
    );
}

#[test]
fn feature_over_the_size_limit_is_refused_before_it_is_buffered() {
    let small = feature(json!({"GEOID": "1"}), Value::Null).to_string();
    let large = r#"{"type":"Feature","geometry":null,"properties":{"GEOID":""#;
    let source = |head: String, tail: &str| Repeated {
        head: head.into(),
        text: vec![b'x'; 1000],
        times: 40_000,
        tail: tail.into(),
        at: 0,
    };
    let head = format!("{small}\n{small}\n{large}");
    let mut lines = source(head, "\"}}\n");
    let (result, counted) = stage_repeated(&sequences(), &mut lines);
    let error = result.unwrap_err();
    assert_eq!(
        error,
        "artifact file line 3: the feature is over the 1048576 byte limit"
    );
    assert_eq!(counted.rows, 2);
    assert!(lines.at < 2 << 20);

    let head = format!(r#"{{"type":"FeatureCollection","features":[{small},{large}"#);
    let mut document = source(head, "\"}}]}");
    let (result, counted) = stage_repeated(&collections(), &mut document);
    let error = result.unwrap_err();
    assert!(
        error.starts_with("artifact file feature 2: it is over the size limit"),
        "{error}"
    );
    assert_eq!(counted.rows, 1);
    assert!(document.at < 2 << 20);

    // The limit is for each feature, not for all of them, nor for what comes after.
    let limit = small.len();
    let rows = format!("{small}\n{small}");
    assert_eq!(stage_within(&sequences(), rows, limit).unwrap().len(), 2);
    let after = "y".repeat(2 * limit);
    let document =
        format!(r#"{{"type":"FeatureCollection","features":[{small},{small}],"after":"{after}"}}"#);
    assert_eq!(
        stage_within(&collections(), &document, limit)
            .unwrap()
            .len(),
        2
    );
    assert!(stage_within(&collections(), &document, limit - 1).is_err());
    let spaced = format!("{{\"type\":\"FeatureCollection\",\"features\":[ {small} ,\n {small} ]}}");
    assert_eq!(
        stage_within(&collections(), &spaced, limit).unwrap().len(),
        2
    );
}

#[test]
fn an_error_from_emit_is_passed_on_as_it_is() {
    struct Full;
    impl Emit for Full {
        fn emit(&mut self, _: Vec<StagedRow>) -> Result<(), ProviderError> {
            Err("full".into())
        }
    }
    let one = feature(json!({}), Value::Null);
    for (manifest, text) in [
        (sequences(), one.to_string()),
        (collections(), collection(json!([one]))),
    ] {
        let artifact = &manifest.sources()[0].artifacts[0];
        let mut source = std::io::Cursor::new(text);
        let error = provider(&manifest)
            .stage(&manifest, artifact, &mut source, &mut Full, &context(1000))
            .unwrap_err();
        assert_eq!(error.0, "full");
    }
}

#[test]
fn sequence_accepts_newline_and_record_separator() {
    let one = feature(json!({"GEOID": "1"}), Value::Null).to_string();
    for text in [
        format!("{one}\n{one}"),
        format!("{one}\r\n{one}\r\n"),
        format!("\u{1e}{one}\n\u{1e}{one}\n"),
        format!("\u{1e}{one}\u{1e}{one}"),
        format!("\n\n{one}\n   \n\u{1e}\n{one}\n\n"),
    ] {
        assert_eq!(stage(&sequences(), &text).unwrap().len(), 2, "{text:?}");
    }
    assert!(stage(&sequences(), "").unwrap().is_empty());
}

#[test]
fn sequence_skips_blank_records_and_names_the_line_of_a_bad_one() {
    let one = feature(json!({"GEOID": "1"}), Value::Null).to_string();
    let error = |line: &str| fails(&sequences(), &format!("{one}\n\n\u{1e}{line}\n{one}\n"));
    assert_eq!(
        error("{\"a\" 1}"),
        "artifact file line 3: expected `:` at column 6"
    );
    let geometry = json!({"type": "Point", "coordinates": [1]}).to_string();
    let error_at_3 = "artifact file line 3: ";
    for (line, expected) in [
        (
            collection(json!([])),
            "expected a GeoJSON Feature, got type FeatureCollection",
        ),
        ("{}".into(), "expected a GeoJSON Feature object"),
        (
            "[1]".into(),
            "invalid type: sequence, expected every feature to be a JSON object",
        ),
        (geometry, "expected a GeoJSON Feature, got type Point"),
        (format!("{one} {one}"), "trailing characters"),
    ] {
        let error = error(&line);
        assert!(
            error.starts_with(&format!("{error_at_3}{expected}")),
            "{error}"
        );
    }
}

#[test]
fn another_format_is_refused_when_staging_begins() {
    let error = fails(&manifest("geojson", "csv", options()), "");
    assert!(
        error.contains("\"csv\"") && error.contains("\"geojsonseq\""),
        "{error}"
    );
}

#[test]
fn normalize_builds_area_from_options() {
    let manifest = with(json!({
        "alias_properties": ["NAMELSAD", "MISSING"], "attribute_properties": ["ALAND", "MISSING"],
        "code_properties": [
            {"type": "fips", "property": "GEOID"}, {"type": "gnis", "property": "BLANK"},
        ],
    }));
    let mut row = row(json!({
        "GEOID": " 48201 ", "NAME": " Harris ", "NAMELSAD": "Harris County",
        "ALAND": 4411000000u64, "BLANK": " ", "OTHER": 1,
    }));
    row.geometry = Some(point!(x: 1.0, y: 2.0).into());
    let [area] = &areas(&manifest, &row).unwrap()[..] else {
        panic!("one area");
    };
    assert_eq!(area.key(), "census:county:48201");
    let expected = [
        ("Harris", NameKind::Official),
        ("Harris County", NameKind::Alias),
    ];
    assert_eq!(names(area), expected);
    assert_eq!(codes(area), [("fips", "48201")]);
    assert_eq!(area.attributes, object(json!({"ALAND": 4411000000u64})));
    assert_eq!((area.centroid, &area.geometry), (None, &row.geometry));
}

#[test]
fn optional_options_have_defaults() {
    let manifest = manifest(
        "geojson",
        "geojson",
        json!({"code_property": "c", "area_type": "t"}),
    );
    let areas = areas(
        &manifest,
        &row(json!({"c": 48201, "name": "Harris", "x": 1})),
    )
    .unwrap();
    assert_eq!(areas[0].key(), "census:t:48201");
    assert_eq!(names(&areas[0]), [("Harris", NameKind::Official)]);
    assert!(areas[0].codes.is_empty() && areas[0].attributes.is_empty());
    let unnamed = row(json!({"c": "1", "name": "  "}));
    let unnamed = self::areas(&manifest, &unnamed).unwrap();
    assert!(unnamed[0].names.is_empty());
}

#[test]
fn missing_code_skips_the_row() {
    let manifest = with(implying(json!({"names": {"1": "First"}})));
    for code in [
        json!(""),
        json!("  "),
        Value::Null,
        json!(true),
        json!(["1"]),
    ] {
        let row = row(json!({"GEOID": code, "CLUSTER": "1"}));
        assert!(areas(&manifest, &row).unwrap().is_empty());
        assert!(asserted(&manifest, &row).is_empty());
    }
    assert!(
        areas(&manifest, &row(json!({"NAME": "x"})))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn authority_defaults_to_the_single_declared_one_and_errors_when_ambiguous() {
    let row = row(json!({"GEOID": "1"}));
    let several = |options| try_manifest("geojson", "geojson", options, &["a", "b"]).unwrap();
    let error = areas(&several(options()), &row).unwrap_err();
    assert!(error.contains("several authorities (a, b)"), "{error}");
    let mut chosen = options();
    chosen["authority"] = json!("b");
    assert_eq!(
        areas(&several(chosen), &row).unwrap()[0].key(),
        "b:county:1"
    );
}

#[test]
fn options_are_validated_at_manifest_load() {
    let error = |options: Value| {
        let result = try_manifest("geojson", "geojson", options, &["census"]);
        result.unwrap_err().to_string()
    };
    for missing in ["code_property", "area_type"] {
        let mut options = options();
        options.as_object_mut().unwrap().remove(missing);
        assert!(error(options).contains(&format!("missing required key {missing:?}")));
    }
    for (key, wrong) in [
        ("code_property", json!(1)),
        ("name_property", json!(["a"])),
        ("alias_properties", json!("a")),
        ("attribute_properties", json!([1])),
        ("code_properties", json!([{"type": "fips", "column": "c"}])),
        ("authority", json!(1)),
        ("implied_areas", json!("x")),
    ] {
        let mut options = options();
        options[key] = wrong;
        let error = error(options);
        assert!(
            error.starts_with(&format!("manifest: {key} must be")),
            "{error}"
        );
    }
}

#[test]
fn relations_is_rebuild() {
    let manifest = collections();
    assert_eq!(provider(&manifest).relations(&manifest), Relations::Rebuild);
}

/// One entry of `implied_areas`, with these members added or replaced.
fn implying(more: Value) -> Value {
    let mut entry = object(json!({"area_type": "cluster", "code_property": "CLUSTER"}));
    entry.extend(object(more));
    json!({"implied_areas": [entry]})
}

#[test]
fn implied_area_is_emitted_with_name_and_no_geometry() {
    let manifest = with(json!({"implied_areas": [
        {"area_type": "outer", "code_property": "O", "names": {"1": "Outer"}},
        {"area_type": "inner", "code_property": "I", "names": {"2": "Inner"}, "authority": "x"},
    ]}));
    let mut row = row(json!({"GEOID": "7", "O": 1, "I": " 2 "}));
    row.geometry = Some(point!(x: 1.0, y: 2.0).into());
    let found = areas(&manifest, &row).unwrap();
    let keys: Vec<_> = found.iter().map(|area| area.key()).collect();
    assert_eq!(keys, ["census:county:7", "census:outer:1", "x:inner:2"]);
    assert_eq!(names(&found[1]), [("Outer", NameKind::Official)]);
    assert!(found[1].geometry.is_none() && found[1].centroid.is_none());
    let edges = asserted(&manifest, &row);
    let child = "census:county:7".to_string();
    assert_eq!(
        edges,
        [
            (keys[1].clone(), child.clone(), "contains"),
            (keys[2].clone(), child, "contains"),
        ]
    );
}

#[test]
fn implied_blank_code_implies_nothing() {
    let manifest = with(implying(json!({"names": {"1": "First"}})));
    for payload in [
        json!({"GEOID": "7", "CLUSTER": " "}),
        json!({"GEOID": "7", "CLUSTER": null}),
        json!({"GEOID": "7"}),
    ] {
        assert_eq!(areas(&manifest, &row(payload.clone())).unwrap().len(), 1);
        assert!(asserted(&manifest, &row(payload)).is_empty());
    }
}

#[test]
fn implied_code_missing_from_names_fails_the_release() {
    let row = row(json!({"GEOID": "7", "CLUSTER": "4"}));
    for names in [json!({"names": {"1": "First"}}), json!({})] {
        let error = areas(&with(implying(names)), &row).unwrap_err();
        let expected = "implied_areas cluster code \"4\" from \"CLUSTER\" has no entry in names";
        assert_eq!(error, expected);
    }
}

#[test]
fn implied_relation_defaults_to_contains_and_accepts_the_three_types() {
    let row = row(json!({"GEOID": "7", "CLUSTER": "1"}));
    let relation = |more| asserted(&with(implying(more)), &row)[0].2;
    assert_eq!(relation(json!({})), "contains");
    for kind in ["contains", "mostly_contains", "overlaps"] {
        assert_eq!(relation(json!({"relation": kind})), kind);
    }
}

#[test]
fn implied_options_are_checked_entry_by_entry() {
    let error = |entries: Value, code_key: &str| {
        let options = object(json!({"implied_areas": entries}));
        implied::parse(&options, code_key).map(|_| ()).unwrap_err()
    };
    let entry = |more: Value| implying(more)["implied_areas"].clone();
    for (entries, expected) in [
        (json!("no"), "implied_areas must be a list, got: \"no\""),
        (
            json!(["no"]),
            "implied_areas entry must be an object, got: \"no\"",
        ),
        (
            entry(json!({"area_type": ""})),
            "implied_areas entry requires \"area_type\"",
        ),
        (
            entry(json!({"code_property": 1})),
            "implied_areas entry requires \"code_property\"",
        ),
        (
            entry(json!({"names": []})),
            "implied_areas names must be an object, got: []",
        ),
        (
            entry(json!({"names": {"1": 42}})),
            "implied_areas names entry \"1\" must be a string, got: 42",
        ),
        (
            entry(json!({"relation": "near"})),
            "implied_areas relation must be one of contains, mostly_contains, overlaps, \
             got: \"near\"",
        ),
        (
            entry(json!({"authority": 1})),
            "implied_areas entry authority must be a string, got: 1",
        ),
        // The first wrong one.
        (
            json!([{"code_property": "D"}, "no"]),
            "implied_areas entry requires \"area_type\"",
        ),
    ] {
        assert_eq!(error(entries, "code_property"), expected);
    }
    // The key of the other provider.
    let error = error(entry(json!({})), "code_column");
    assert_eq!(error, "implied_areas entry requires \"code_column\"");
}
