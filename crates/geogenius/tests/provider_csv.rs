mod providers;

use geo_types::{Geometry, point};
use geogenius::manifest::Manifest;
use geogenius::provider::{Relations, StagedRow};
use geogenius::writer::NameKind;
use providers::*;
use serde_json::{Value, json};

fn with(more: Value) -> Manifest {
    let mut options = object(json!({
        "code_column": "id", "area_type": "place", "name_column": "title",
    }));
    options.extend(object(more));
    manifest("csv", "csv", options.into())
}

fn plain() -> Manifest {
    with(json!({}))
}

fn payloads(rows: &[StagedRow]) -> Vec<Value> {
    rows.iter().map(|row| row.payload.clone().into()).collect()
}

fn staged(text: &str) -> Vec<Value> {
    payloads(&stage(&plain(), text).unwrap())
}

#[test]
fn header_names_become_payload_keys_and_values_stay_text() {
    let rows = stage(&plain(), "id,title\n007, West \r\n8,\n").unwrap();
    assert_eq!(rows[0].artifact, "file");
    assert!(rows.iter().all(|row| row.geometry.is_none()));
    let expected = [
        json!({"id": "007", "title": " West "}),
        json!({"id": "8", "title": ""}),
    ];
    assert_eq!(payloads(&rows), expected);
}

#[test]
fn header_only_or_empty_file_stages_nothing_and_succeeds() {
    for text in ["id,title\n", "id,title", "", "\n"] {
        assert!(staged(text).is_empty(), "{text:?}");
    }
}

#[test]
fn quoted_fields_with_delimiters_and_newlines() {
    let rows = staged("id,title\n1,\"West, \"\"Old\"\"\nTown\"\n2,\"\"\n");
    let expected = [
        json!({"id": "1", "title": "West, \"Old\"\nTown"}),
        json!({"id": "2", "title": ""}),
    ];
    assert_eq!(rows, expected);
}

#[test]
fn a_quote_that_is_not_closed_is_an_error() {
    for text in ["id,title\n1,\"West\n", "\"id,title\n1,West\n"] {
        let error = stage(&plain(), text).unwrap_err();
        assert_eq!(error, "artifact file line 3: a quote (\") is not closed");
    }
}

#[test]
fn a_misplaced_quote_is_an_error_and_never_merges_rows() {
    let follows = "text follows a closing quote (\")";
    let within = "a quote (\") stands within a value that is not quoted";
    for (text, line, reason) in [
        ("id,title\n1,\"West\n2,\"East\n3,South\n", 3, follows),
        ("id,title\n1,\"West\n2,East\n3,\"South\"\n", 4, follows),
        ("id,title\r\n1,\"West\" x\r\n", 2, follows),
        ("id,title\n1,West\n2,6\" pipe\n", 3, within),
    ] {
        let error = stage(&plain(), text).unwrap_err();
        assert_eq!(error, format!("artifact file line {line}: {reason}"));
    }
}

/// Gives the first bytes in small pieces.
struct Pieces(std::io::Cursor<Vec<u8>>, usize);

impl std::io::Read for Pieces {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let most = buffer.len().min(self.1);
        self.0.read(&mut buffer[..most])
    }
}

impl std::io::Seek for Pieces {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.0.seek(to)
    }
}

#[test]
fn reads_of_any_size_give_the_same_rows() {
    let text = "\u{feff}id,title\r\n1,\"a\r\n\"\"b\"\r\n\r\n2,Ü\r3,c";
    let manifest = plain();
    let artifact = &manifest.sources()[0].artifacts[0];
    for size in [1, 2, 3, 4, 7, 100] {
        let mut rows = Rows::default();
        let mut source = Pieces(std::io::Cursor::new(text.into()), size);
        provider(&manifest)
            .stage(&manifest, artifact, &mut source, &mut rows, &context(100))
            .unwrap();
        let expected = [
            json!({"id": "1", "title": "a\r\n\"b"}),
            json!({"id": "2", "title": "Ü"}),
            json!({"id": "3", "title": "c"}),
        ];
        assert_eq!(payloads(&rows.0), expected, "{size}");
    }
}

#[test]
fn record_limit_is_exact_and_counts_columns_beyond_the_header() {
    let long = format!("id\n12\n1,{}\n", "x".repeat(98));
    assert_eq!(stage_within(&plain(), &long, 100).unwrap().len(), 2);
    let error = stage_within(&plain(), &long, 99).unwrap_err();
    assert_eq!(
        error,
        "artifact file line 3: the record is over the 99 byte limit"
    );
    assert!(stage_within(&plain(), "x".repeat(100), 99).is_err());
}

#[test]
fn cancelling_stops_a_file_that_has_no_rows() {
    let manifest = plain();
    let artifact = &manifest.sources()[0].artifacts[0];
    let mut context = context(100);
    context.cancelled = &|| true;
    let mut source = std::io::Cursor::new("\n".repeat(1000));
    let error = provider(&manifest)
        .stage(
            &manifest,
            artifact,
            &mut source,
            &mut Rows::default(),
            &context,
        )
        .unwrap_err();
    assert_eq!(error.0, "artifact file: the import was cancelled");
}

#[test]
fn utf8_bom_is_stripped_from_the_first_header() {
    assert_eq!(
        staged("\u{feff}id,title\n1,Ü\n"),
        [json!({"id": "1", "title": "Ü"})]
    );
}

#[test]
fn text_that_is_not_utf8_names_its_line() {
    for text in [
        &b"id,title\n1,a\n2,\xe9\n"[..],
        b"id,title\r\n1,a\r\n2,\xe9\r\n",
    ] {
        let error = stage(&plain(), text).unwrap_err();
        assert_eq!(error, "artifact file line 3: it is not UTF-8 text");
    }
}

#[test]
fn delimiter_is_checked_when_staging_begins() {
    for delimiter in [",", "\t", ";", "|"] {
        let text = format!("id{delimiter}title\n1{delimiter}a b\n");
        let rows = stage(&with(json!({"delimiter": delimiter})), text).unwrap();
        assert_eq!(payloads(&rows), [json!({"id": "1", "title": "a b"})]);
    }
    for wrong in [json!(":"), json!(",,"), json!(""), json!(1), Value::Null] {
        let error = stage(&with(json!({"delimiter": wrong})), "id\n").unwrap_err();
        assert!(
            error.starts_with(&format!("unsupported delimiter {wrong};")),
            "{error}"
        );
    }
}

#[test]
fn lon_and_lat_columns_must_come_together_checked_at_staging() {
    for one in ["lon_column", "lat_column"] {
        let error = stage(&with(json!({one: "x"})), "id\n").unwrap_err();
        assert_eq!(
            error,
            "options must set both \"lon_column\" and \"lat_column\", or neither"
        );
    }
}

#[test]
fn point_columns_set_the_centroid_not_a_boundary() {
    let manifest = with(json!({"lon_column": "lon", "lat_column": "lat"}));
    let text = "id,lon,lat\n1,-84.4, 33.8 \n2,,\n3,5, \n4,5\n";
    let rows = stage(&manifest, text).unwrap();
    let expected: Geometry<f64> = point!(x: -84.4, y: 33.8).into();
    assert_eq!(rows[0].geometry, Some(expected));
    let first = &areas(&manifest, &rows[0]).unwrap()[0];
    assert_eq!(first.centroid, Some((-84.4, 33.8)));
    assert!(first.geometry.is_none());
    for row in &rows[1..] {
        assert!(row.geometry.is_none());
        assert!(areas(&manifest, row).unwrap()[0].centroid.is_none());
    }
}

#[test]
fn unparseable_coordinate_names_line_and_column() {
    let manifest = with(json!({"lon_column": "lon", "lat_column": "lat"}));
    for wrong in ["abc", "1.5x", "nan", "inf", "1e999"] {
        let text = format!("id,lon,lat\n1,1,2\n2,1,{wrong}\n");
        let error = stage(&manifest, text).unwrap_err();
        let expected = format!(
            "artifact file line 3: expected a numeric coordinate in column \"lat\", got {wrong:?}"
        );
        assert_eq!(error, expected);
    }
}

#[test]
fn short_row_lacks_its_last_columns_and_long_row_drops_extras() {
    let rows = staged("id,title,x\n1\n2,a,b,c,d\n");
    assert_eq!(
        rows,
        [
            json!({"id": "1"}),
            json!({"id": "2", "title": "a", "x": "b"})
        ]
    );
}

#[test]
fn record_over_the_feature_limit_is_refused() {
    let large = "x".repeat(4 << 20);
    let error = stage(&plain(), format!("id,title\n1,a\n2,\"{large}\"\n")).unwrap_err();
    assert_eq!(
        error,
        "artifact file line 3: the record is over the 1048576 byte limit"
    );
    // The limit is for each record, not for all of them.
    let nearly = "x".repeat((1 << 20) - 10);
    let rows = stage(
        &plain(),
        format!("id,title\n1,{nearly}\n2,{nearly}\n3,{nearly}\n"),
    );
    assert_eq!(rows.unwrap().len(), 3);
}

#[test]
fn options_are_checked_at_load_with_the_names_of_this_provider() {
    let error = |options: Value| {
        let result = try_manifest("csv", "csv", options, &["census"]);
        result.unwrap_err().to_string()
    };
    let entry = json!({"area_type": "cluster", "code_property": "C"});
    let wrong = json!({"code_column": "id", "area_type": "t", "implied_areas": [entry]});
    assert_eq!(
        error(wrong),
        "manifest: implied_areas entry requires \"code_column\""
    );
    assert!(error(json!({"area_type": "t"})).contains("\"code_column\" for provider \"csv\""));
    let codes = json!([{"type": "fips", "property": "x"}]);
    let error = error(json!({"code_column": "id", "area_type": "t", "code_columns": codes}));
    assert!(
        error.contains("code_columns must be a list of objects"),
        "{error}"
    );
}

#[test]
fn normalize_uses_code_name_alias_attribute_and_code_columns() {
    let manifest = with(json!({
        "alias_columns": ["short", "blank"], "attribute_columns": ["pop", "none"],
        "code_columns": [{"type": "fips", "column": "f"}, {"type": "x", "column": "blank"}],
    }));
    let row = row(json!({
        "id": " 007 ", "title": " West ", "short": "W", "blank": " ", "pop": "12", "f": " 9 ",
    }));
    let area = &areas(&manifest, &row).unwrap()[0];
    // Without the space around it, which would become part of the permanent key.
    assert_eq!(area.key(), "census:place:007");
    assert_eq!(
        names(area),
        [("West", NameKind::Official), ("W", NameKind::Alias)]
    );
    assert_eq!(codes(area), [("fips", "9")]);
    assert_eq!(area.attributes, object(json!({"pop": "12"})));
    for skipped in [json!({"id": "  "}), json!({"title": "West"})] {
        assert!(areas(&manifest, &self::row(skipped)).unwrap().is_empty());
    }
    assert_eq!(provider(&manifest).relations(&manifest), Relations::Rebuild);
}

#[test]
fn implied_areas_and_their_asserted_edges() {
    let manifest = with(json!({"implied_areas": [{
        "area_type": "cluster", "code_column": "c", "names": {"1": "First"},
        "relation": "overlaps",
    }]}));
    let row = row(json!({"id": "7", "c": "1"}));
    let keys: Vec<_> = areas(&manifest, &row)
        .unwrap()
        .iter()
        .map(|a| a.key())
        .collect();
    assert_eq!(keys, ["census:place:7", "census:cluster:1"]);
    assert_eq!(
        asserted(&manifest, &row),
        [(keys[1].clone(), keys[0].clone(), "overlaps")]
    );
}
