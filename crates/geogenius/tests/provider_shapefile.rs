mod providers;

use geo_types::{Geometry, LineString, MultiPolygon, Polygon};
use geogenius::manifest::Manifest;
use geogenius::provider::prj::{Crs, classify};
use geogenius::provider::shapefile::{assemble_rings, stage_shapefile};
use geogenius::provider::testing::{
    TestLayer, TestRecord, members, write_shapefile_zip, write_zip,
};
use geogenius::provider::{Emit, ProviderError, ShapefileMode, StageContext, StagedRow};
use providers::*;
use serde_json::{Value, json};
use std::fs::File;
use std::io::Cursor;
use tempfile::TempDir;

const NAD83_PRJ: &str = r#"GEOGCS["GCS_North_American_1983",DATUM["D_North_American_1983",SPHEROID["GRS_1980",6378137,298.257222101]],PRIMEM["Greenwich",0],UNIT["Degree",0.017453292519943295]]"#;
const WGS84_PRJ: &str = r#"GEOGCS["GCS_WGS_1984",DATUM["D_WGS_1984",SPHEROID["WGS_1984",6378137.0,298.257223563]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]]"#;
const UTM_PRJ: &str = r#"PROJCS["NAD_1983_UTM_Zone_10N",GEOGCS["GCS_North_American_1983",DATUM["D_North_American_1983",SPHEROID["GRS_1980",6378137.0,298.257222101]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]],PROJECTION["Transverse_Mercator"],UNIT["Meter",1.0]]"#;

type Ring = Vec<(f64, f64)>;

/// Clockwise, as an exterior is.
fn square(x: f64, y: f64, size: f64) -> Ring {
    vec![
        (x, y),
        (x, y + size),
        (x + size, y + size),
        (x + size, y),
        (x, y),
    ]
}

fn reversed(mut ring: Ring) -> Ring {
    ring.reverse();
    ring
}

fn record(rings: Vec<Ring>, values: &[&str]) -> TestRecord {
    TestRecord {
        rings,
        values: values.iter().map(|value| value.to_string()).collect(),
        deleted: false,
    }
}

fn layer(fields: &[&str], records: Vec<TestRecord>) -> TestLayer {
    TestLayer {
        dir: "a".into(),
        stem: "roads".into(),
        fields: fields.iter().map(|field| field.to_string()).collect(),
        records,
        prj: Some(NAD83_PRJ.into()),
        ..TestLayer::default()
    }
}

/// Three squares far from each other, numbered 1 to 3.
fn three() -> TestLayer {
    let one = |n: f64| record(vec![square(n * 10.0, 0.0, 1.0)], &[&n.to_string()]);
    layer(&["RegionID:N:9"], vec![one(1.0), one(2.0), one(3.0)])
}

fn zipped(members: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    write_zip(&mut bytes, members);
    bytes.into_inner()
}

fn shapefiles() -> Manifest {
    let options = json!({"area_type": "county", "code_property": "RegionID"});
    manifest("shapefile", "shapefile", options)
}

struct Limits {
    feature: usize,
    extract: u64,
    mode: ShapefileMode,
}

const LIMITS: Limits = Limits {
    feature: 1 << 20,
    extract: 1 << 30,
    mode: ShapefileMode::Native,
};

/// Stage an archive in a directory with something else in it, and see that this is all that is
/// there afterwards.
fn try_stage(bytes: Vec<u8>, limits: Limits) -> (Vec<StagedRow>, Result<(), String>) {
    try_stage_layer(bytes, limits, &[])
}

/// The same for an artifact with these `members`.
fn try_stage_layer(
    bytes: Vec<u8>,
    limits: Limits,
    wanted: &[&str],
) -> (Vec<StagedRow>, Result<(), String>) {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("mine"), b"mine").unwrap();
    let manifest = shapefiles();
    let mut rows = Rows::default();
    let context = StageContext {
        work_dir: dir.path(),
        shapefile_mode: limits.mode,
        max_extract_bytes: limits.extract,
        ..context(limits.feature)
    };
    let mut artifact = manifest.sources()[0].artifacts[0].clone();
    artifact.members = wanted.iter().map(|name| name.to_string()).collect();
    let result = stage_shapefile(&artifact, &mut Cursor::new(bytes), &mut rows, &context);
    let left: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["mine"]);
    assert_eq!(std::fs::read(dir.path().join("mine")).unwrap(), b"mine");
    (rows.0, result.map_err(|error| error.0))
}

fn staged_members(members: &[(String, Vec<u8>)]) -> Vec<StagedRow> {
    let (rows, result) = try_stage(zipped(members), LIMITS);
    result.unwrap();
    rows
}

fn staged(layer: &TestLayer) -> Vec<StagedRow> {
    staged_members(&members(layer))
}

/// The error, once it is sure that no row came before it.
fn refused(members: &[(String, Vec<u8>)]) -> String {
    let (rows, result) = try_stage(zipped(members), LIMITS);
    assert_eq!(rows, []);
    result.unwrap_err()
}

fn payloads(rows: &[StagedRow]) -> Vec<Value> {
    rows.iter().map(|row| row.payload.clone().into()).collect()
}

fn shape(row: &StagedRow) -> &MultiPolygon<f64> {
    match &row.geometry {
        Some(Geometry::MultiPolygon(shape)) => shape,
        other => panic!("{other:?}"),
    }
}

fn polygon(exterior: Ring, holes: Vec<Ring>) -> Polygon<f64> {
    Polygon::new(
        LineString::from(exterior),
        holes.into_iter().map(LineString::from).collect(),
    )
}

#[test]
fn classifies_nad83_geographic() {
    let gdal = r#"GEOGCS["NAD83",DATUM["North_American_Datum_1983",SPHEROID["GRS 1980",6378137,298.257222101,AUTHORITY["EPSG","7019"]],AUTHORITY["EPSG","6269"]],PRIMEM["Greenwich",0,AUTHORITY["EPSG","8901"]],UNIT["degree",0.0174532925199433,AUTHORITY["EPSG","9122"]],AUTHORITY["EPSG","4269"]]"#;
    let wkt2 = r#"GEOGCRS["NAD83",
        DATUM["North American Datum 1983", ELLIPSOID["GRS 1980",6378137,298.257222101]],
        PRIMEM["Greenwich",0], CS[ellipsoidal,2], ANGLEUNIT["degree",0.0174532925199433],
        ID["EPSG",4269]]"#;
    let odd_name = gdal.replace("North_American_Datum_1983", "Something");
    for text in [NAD83_PRJ, gdal, wkt2, &odd_name] {
        assert_eq!(classify(text), Crs::Nad83, "{text}");
    }
}

#[test]
fn classifies_wgs84() {
    let ensemble = r#"GEOGCRS["WGS 84",ENSEMBLE["World Geodetic System 1984 ensemble",MEMBER["World Geodetic System 1984 (G730)"]],PRIMEM["Greenwich",0],CS[ellipsoidal,2],ANGLEUNIT["degree",0.0174532925199433]]"#;
    let marked = format!("\u{feff}{WGS84_PRJ}\r\n");
    let units = r#"GEOGCRS["WGS 84",DATUM["World Geodetic System 1984",ELLIPSOID["WGS 84",6378137,298.257223563,LENGTHUNIT["metre",1]]],PRIMEM["Greenwich",0,ANGLEUNIT["degree",0.0174532925199433]],CS[ellipsoidal,2],AXIS["latitude",north,ANGLEUNIT["degree",0.0174532925199433]],AXIS["longitude",east,ANGLEUNIT["degree",0.0174532925199433]]]"#;
    for text in [WGS84_PRJ, ensemble, &marked, units] {
        assert_eq!(classify(text), Crs::Wgs84, "{text}");
    }
}

#[test]
fn everything_else_is_other() {
    assert_eq!(classify(UTM_PRJ), Crs::Other(UTM_PRJ[..80].into()));
    let harn = NAD83_PRJ.replace("D_North_American_1983", "D_North_American_1983_HARN");
    let nad27 = NAD83_PRJ.replace("1983", "1927");
    let paris = WGS84_PRJ.replace("\"Greenwich\",0.0", "\"Paris\",2.337229166666667");
    let grads = WGS84_PRJ.replace("\"Degree\",0.0174532925199433", "\"Grad\",0.0157");
    // The keyword may be written out, the meridian moved, and a unit only called a degree.
    let long = paris.replace("PRIMEM[", "PRIMEMERIDIAN[");
    let moved = WGS84_PRJ.replace("\"Greenwich\",0.0", "\"Greenwich\",0.5");
    let odd = WGS84_PRJ.replace("0.0174532925199433", "0.0157079632679");
    // The degree is that of the meridian. The coordinates are in grads.
    let mixed = WGS84_PRJ
        .replace(
            "0.0],UNIT",
            "0.0,ANGLEUNIT[\"degree\",0.0174532925199433]],UNIT",
        )
        .replace("\"Degree\",0.0174532925199433", "\"Grad\",0.0157079632679");
    let others = [
        &harn,
        &nad27,
        &paris,
        &grads,
        &long,
        &moved,
        &odd,
        &mixed,
        "",
        "LOCAL_CS[\"x\"]",
    ];
    for text in others {
        assert!(matches!(classify(text), Crs::Other(_)), "{text}");
    }
}

#[test]
fn stages_polygons_with_attributes_as_strings_and_numbers() {
    let fields = ["State", "County", "City", "Name", "RegionID:N:9"];
    let ring = square(-122.0, 37.0, 1.0);
    let values = ["CA", "Alameda", "Oakland", "Rockridge", "273767"];
    let rows = staged(&layer(&fields, vec![record(vec![ring.clone()], &values)]));
    assert_eq!(
        payloads(&rows),
        [json!({
            "State": "CA", "County": "Alameda", "City": "Oakland", "Name": "Rockridge",
            "RegionID": 273767,
        })]
    );
    assert_eq!(rows[0].artifact, "file");
    assert_eq!(*shape(&rows[0]), MultiPolygon(vec![polygon(ring, vec![])]));
    let area = &areas(&shapefiles(), &rows[0]).unwrap()[0];
    assert_eq!(area.key(), "census:county:273767");
    assert_eq!(area.geometry, rows[0].geometry);
}

#[test]
fn dbf_values_follow_the_type_rules() {
    let fields = [
        "C:C:12",
        "I:N:20",
        "D:N:24:15",
        "F:F:24:15",
        "L:L:1",
        "T:D:8",
    ];
    let rows = |values: &[[&str; 6]]| {
        let records = values.iter().map(|values| record(vec![], values)).collect();
        staged(&layer(&fields, records))
    };
    let null = json!({"C": null, "I": null, "D": null, "F": null, "L": null, "T": null});
    let seen = payloads(&rows(&[
        [
            "  a b ",
            "42",
            "1.10",
            "37.123456789012345",
            "T",
            "20250901",
        ],
        ["1", "9007199254740993", "-2", "1.5e+03", "n", "20240229"],
        ["x", "18446744073709551615", "0.0", "0", "?", "00000000"],
        ["", "", "", "", "", ""],
        ["", "****", "***", "*", " ", ""],
    ]));
    assert_eq!(
        seen,
        [
            json!({"C": "a b", "I": 42, "D": 1.1, "F": 37.123456789012345, "L": true,
                   "T": "2025-09-01"}),
            json!({"C": "1", "I": 9007199254740993_i64, "D": -2.0, "F": 1500.0, "L": false,
                   "T": "2024-02-29"}),
            json!({"C": "x", "I": u64::MAX, "D": 0.0, "F": 0.0, "L": null, "T": null}),
            null.clone(),
            null,
        ]
    );
    for (values, reason) in [
        (
            ["", "x1", "", "", "", ""],
            "column \"I\" holds \"x1\", which is not a number",
        ),
        (
            ["", "", "nan", "", "", ""],
            "column \"D\" holds \"nan\", which is not a number",
        ),
        (
            ["", "", "", "", "", "20250230"],
            "column \"T\" holds \"20250230\", which is not a date",
        ),
    ] {
        let error = refused(&members(&layer(&fields, vec![record(vec![], &values)])));
        assert_eq!(error, format!("artifact file record 1: {reason}"));
    }
}

#[test]
fn column_that_cannot_be_read_is_refused_by_name() {
    let of = |fields: &[&str]| {
        let values = vec![""; fields.len()];
        refused(&members(&layer(fields, vec![record(vec![], &values)])))
    };
    assert_eq!(
        of(&["NOTE:M:10"]),
        "artifact file .dbf: column \"NOTE\" has the type 'M', which is not read"
    );
    assert_eq!(
        of(&["A", "A"]),
        "artifact file .dbf: it has two columns named \"A\""
    );
}

#[test]
fn text_after_the_end_of_a_column_name_is_ignored() {
    let mut files = members(&layer(&["NAME"], vec![record(vec![], &["x"])]));
    files[2].1[32 + 5..32 + 11].copy_from_slice(b"garble");
    assert_eq!(payloads(&staged_members(&files)), [json!({"NAME": "x"})]);
}

#[test]
fn coordinates_are_passed_through_unchanged() {
    let ring = vec![
        (-122.123_456_789_012_34, 0.1 + 0.2),
        (-122.0, 1.0 / 3.0),
        (-121.999_999_999_999_99, 5e-324),
        (-122.123_456_789_012_34, 0.1 + 0.2),
    ];
    for prj in [NAD83_PRJ, WGS84_PRJ] {
        let mut layer = layer(&["A"], vec![record(vec![ring.clone()], &["x"])]);
        layer.prj = Some(prj.into());
        let rows = staged(&layer);
        let seen: Vec<_> = shape(&rows[0]).0[0]
            .exterior()
            .points()
            .map(|point| (point.x().to_bits(), point.y().to_bits()))
            .collect();
        let expected: Vec<_> = ring
            .iter()
            .map(|p| (p.0.to_bits(), p.1.to_bits()))
            .collect();
        assert_eq!(seen, expected);
    }
}

#[test]
fn hole_goes_to_the_exterior_that_covers_all_of_it() {
    let (a, b) = (square(0.0, 0.0, 10.0), square(20.0, 0.0, 10.0));
    let hole = reversed(square(2.0, 2.0, 1.0));
    let expected = MultiPolygon(vec![
        polygon(a.clone(), vec![hole.clone()]),
        polygon(b.clone(), vec![]),
    ]);
    let layer = layer(&["A"], vec![record(vec![a, b, hole], &["x"])]);
    assert_eq!(*shape(&staged(&layer)[0]), expected);
}

#[test]
fn hole_listed_before_its_exterior_is_still_attached() {
    let (hole, exterior) = (reversed(square(2.0, 2.0, 1.0)), square(0.0, 0.0, 10.0));
    // One that touches the exterior from within, too.
    let touching = vec![(0.0, 5.0), (1.0, 5.0), (1.0, 6.0), (0.0, 5.0)];
    let shape = assemble_rings(vec![hole.clone(), touching.clone(), exterior.clone()]).unwrap();
    assert_eq!(shape.0, [polygon(exterior, vec![hole, touching])]);
}

#[test]
fn nested_island_picks_the_smallest_covering_exterior() {
    let land = square(0.0, 0.0, 100.0);
    let lake = reversed(square(10.0, 10.0, 50.0));
    let island = square(20.0, 20.0, 20.0);
    let pond = reversed(square(25.0, 25.0, 5.0));
    let rings = [&pond, &island, &lake, &land].map(Clone::clone);
    let shape = assemble_rings(rings.to_vec()).unwrap();
    assert_eq!(
        shape.0,
        [polygon(island, vec![pond]), polygon(land, vec![lake])]
    );
}

#[test]
fn ring_that_crosses_another_is_an_error_naming_the_record() {
    let exterior = square(0.0, 0.0, 10.0);
    // Its first vertex is inside.
    let hole = reversed(square(9.0, 9.0, 5.0));
    for other in [hole, square(9.0, 9.0, 5.0)] {
        let good = record(vec![exterior.clone()], &["x"]);
        let bad = record(vec![exterior.clone(), other], &["y"]);
        let (rows, result) = try_stage(zipped(&members(&layer(&["A"], vec![good, bad]))), LIMITS);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            result.unwrap_err(),
            "artifact file record 2: two of its rings cross each other"
        );
    }
}

#[test]
fn hole_covered_by_no_exterior_is_an_error_naming_the_record() {
    let hole = reversed(square(20.0, 20.0, 1.0));
    for rings in [vec![hole.clone()], vec![square(0.0, 0.0, 10.0), hole]] {
        let error = refused(&members(&layer(&["A"], vec![record(rings, &["x"])])));
        assert!(error.starts_with("artifact file record 1: it has a counter-clockwise ring"));
    }
}

#[test]
fn ring_without_area_is_left_out_and_one_that_is_not_finite_refused() {
    let (land, line) = (
        square(0.0, 0.0, 1.0),
        vec![(0.0, 0.0), (5.0, 5.0), (0.0, 0.0)],
    );
    let shape = assemble_rings(vec![line, vec![], land.clone()]).unwrap();
    assert_eq!(shape.0, [polygon(land, vec![])]);
    let error = assemble_rings(vec![vec![(0.0, 0.0), (f64::NAN, 1.0), (1.0, 1.0)]]).unwrap_err();
    assert_eq!(error, "a coordinate is not a number");
}

#[test]
fn deleted_dbf_record_is_refused_not_misaligned() {
    let mut layer = three();
    layer.records[1].deleted = true;
    let error = refused(&members(&layer));
    assert_eq!(
        error,
        "artifact file has files that disagree: the .shp has 3 shapes, the .shx lists 3, and the \
         .dbf has 3 records, 2 of them not deleted. The attribute table has deleted records, so \
         its rows cannot be matched to the shapes; `ShapefileMode::Ogr2ogr` can read it if GDAL \
         is installed"
    );
}

#[test]
fn the_counts_must_be_equal() {
    let whole = members(&three());
    let mut short = three();
    short.records.pop();
    let short = members(&short);
    for (member, counts) in [(0, [2, 3, 3]), (1, [3, 2, 3]), (2, [3, 3, 2])] {
        let mut files = whole.clone();
        files[member] = short[member].clone();
        let [shp, shx, dbf] = counts;
        let expected = format!(
            "the .shp has {shp} shapes, the .shx lists {shx}, and the .dbf has {dbf} records, \
             {dbf} of them not deleted"
        );
        let error = refused(&files);
        assert!(error.ends_with(&expected), "{error}");
    }
    let mut layer = three();
    layer.shx_entries = Some(4);
    assert!(refused(&members(&layer)).contains("the .shx lists 4"));
}

#[test]
fn truncated_file_is_an_error_not_an_end() {
    let whole = members(&three());
    // With its header still promising more, and with one that agrees.
    for (member, says) in [
        (0, "artifact file .shp: its header says that it has"),
        (1, "artifact file .shx: its header says that it has"),
        (
            2,
            "artifact file .dbf: it ends before the last of its 3 records",
        ),
    ] {
        let mut files = whole.clone();
        let size = files[member].1.len();
        files[member].1.truncate(size - 12);
        let error = refused(&files);
        assert!(error.starts_with(says), "{error}");
    }
    let mut files = whole;
    let shp = &mut files[0].1;
    shp.truncate(shp.len() - 16);
    let words = (shp.len() / 2) as i32;
    shp[24..28].copy_from_slice(&words.to_be_bytes());
    assert_eq!(
        refused(&files),
        "artifact file .shp: record 3: the file ends within it"
    );
}

#[test]
fn record_declaring_more_than_the_feature_limit_is_refused_before_reading() {
    let mut files = members(&three());
    files[0].1[104..108].copy_from_slice(&(1i32 << 29).to_be_bytes());
    assert_eq!(
        refused(&files),
        "artifact file .shp: record 1: it states 1073741824 bytes, over the 1048576 byte limit"
    );
    files[0].1[104..108].copy_from_slice(&(-1i32).to_be_bytes());
    assert!(refused(&files).ends_with("record 1: it states a negative size"));
}

#[test]
fn polygon_that_states_more_than_it_has_is_refused() {
    // Rings, points and the start of the first ring, within the first record.
    for (at, number, says) in [
        (
            36,
            i32::MAX,
            "it states 2147483647 rings with 5 points, more than it has",
        ),
        (
            40,
            i32::MAX,
            "it states 1 rings with 2147483647 points, more than it has",
        ),
        (40, -1, "it does not state its rings and points"),
        (44, 2, "its first ring does not start at its first point"),
    ] {
        let mut files = members(&three());
        files[0].1[108 + at..112 + at].copy_from_slice(&number.to_le_bytes());
        assert_eq!(refused(&files), format!("artifact file record 1: {says}"));
    }
}

#[test]
fn shape_that_is_not_a_polygon_is_refused() {
    let mut files = members(&three());
    files[0].1[108..112].copy_from_slice(&3i32.to_le_bytes());
    let error = refused(&files);
    assert!(
        error.starts_with("artifact file record 1: it is a ") && error.contains("not a polygon"),
        "{error}"
    );
}

#[test]
fn null_shape_stages_a_row_without_geometry() {
    let mut layer = three();
    layer.records[1].rings.clear();
    let rows = staged(&layer);
    let there: Vec<_> = rows.iter().map(|row| row.geometry.is_some()).collect();
    assert_eq!(there, [true, false, true]);
    assert_eq!(rows[1].payload["RegionID"], 2);
}

#[test]
fn layer_without_records_stages_nothing() {
    assert_eq!(staged(&layer(&["A"], vec![])), []);
}

#[test]
fn projected_prj_is_an_error_naming_the_system_and_the_fallback() {
    let mut layer = three();
    layer.prj = Some(UTM_PRJ.into());
    let error = refused(&members(&layer));
    assert!(error.starts_with("artifact file is in the coordinate system PROJCS[\"NAD_1983_UTM"));
    assert!(error.contains("`ShapefileMode::Ogr2ogr`"), "{error}");
}

#[test]
fn missing_sidecar_is_an_error_naming_the_archive() {
    for extension in [".shx", ".dbf", ".prj"] {
        let mut files = members(&three());
        files.retain(|(name, _)| !name.ends_with(extension));
        assert_eq!(
            refused(&files),
            format!("artifact file is missing the {extension} member that belongs to its .shp")
        );
    }
}

#[test]
fn archive_must_have_exactly_one_shp_member() {
    let mut files = members(&three());
    files.push(("__MACOSX/._x.shp".into(), b"x".to_vec()));
    assert_eq!(
        refused(&files),
        "artifact file contains more than one .shp member (a/roads.shp, __MACOSX/._x.shp); \
         name the one to read in the artifact's `members`"
    );
    assert_eq!(
        refused(&[("readme.txt".into(), b"x".to_vec())]),
        "artifact file contains no .shp member"
    );
    assert_eq!(
        refused(&[("ROADS.SHP".into(), b"x".to_vec())]),
        "artifact file contains no .shp member; found ROADS.SHP, but the extension must be in \
         lower case"
    );
}

#[test]
fn members_of_the_artifact_name_the_layer_to_read() {
    let zones = TestLayer {
        dir: String::new(),
        stem: "zones".into(),
        ..layer(
            &["ZONE"],
            vec![record(vec![square(0.0, 0.0, 1.0)], &["AE"])],
        )
    };
    let mut files = members(&three());
    files.extend(members(&zones));
    let bytes = zipped(&files);
    let read = |wanted: &[&str]| {
        let (rows, result) = try_stage_layer(bytes.clone(), LIMITS, wanted);
        result.map(|()| payloads(&rows))
    };
    let zone = Ok(vec![json!({"ZONE": "AE"})]);
    assert_eq!(read(&["zones.shp"]), zone);
    // Its other files can be listed too.
    assert_eq!(read(&["zones.dbf", "zones.shp", "zones.shx"]), zone);
    assert_eq!(read(&["a/roads.shp"]).unwrap().len(), 3);
    assert_eq!(
        read(&["roads.shp"]).unwrap_err(),
        "artifact file does not contain roads.shp, which `members` names; its .shp members are: \
         a/roads.shp, zones.shp"
    );
    assert_eq!(
        read(&["a/roads.shp", "zones.shp"]).unwrap_err(),
        "artifact file names more than one .shp in `members` (a/roads.shp, zones.shp), but only \
         one can be read"
    );
    assert!(
        read(&["zones.dbf"])
            .unwrap_err()
            .contains("more than one .shp member")
    );
}

#[test]
fn sidecar_is_matched_by_directory_and_stem() {
    let table = |id: &str| {
        let mut other = three();
        for record in &mut other.records {
            record.values = vec![id.into()];
        }
        members(&other)[2].1.clone()
    };
    let mut files = members(&three());
    files.insert(0, ("b/roads.dbf".into(), table("8")));
    files.insert(0, ("a/other.dbf".into(), table("9")));
    let ids: Vec<_> = staged_members(&files)
        .iter()
        .map(|row| row.payload["RegionID"].clone())
        .collect();
    assert_eq!(ids, [1, 2, 3]);
    files.retain(|(name, _)| name != "a/roads.dbf");
    assert!(refused(&files).contains("missing the .dbf member"));
}

#[test]
fn members_that_differ_only_in_case_are_an_error_naming_both() {
    for extension in ["DBF", "SHP", "Prj"] {
        let mut files = members(&three());
        files.push((format!("a/ROADS.{extension}"), b"x".to_vec()));
        let expected = format!(
            "artifact file contains members that differ only in case: a/roads.{}, a/ROADS.{extension}",
            extension.to_lowercase()
        );
        assert_eq!(refused(&files), expected);
    }
}

#[test]
fn archive_with_two_members_of_one_name_is_refused() {
    let mut files = members(&three());
    files.push(("a/roadz.dbf".into(), b"x".to_vec()));
    let mut bytes = zipped(&files);
    while let Some(at) = bytes.windows(5).position(|part| part == b"roadz") {
        bytes[at + 4] = b's';
    }
    let error = try_stage(bytes, LIMITS).1.unwrap_err();
    assert_eq!(
        error,
        "artifact file contains two members with the same name"
    );
}

#[test]
fn archive_with_more_than_10_000_members_is_refused() {
    let files: Vec<_> = (0..10_001).map(|n| (n.to_string(), Vec::new())).collect();
    assert_eq!(
        refused(&files),
        "artifact file contains more than 10_000 members"
    );
}

#[test]
fn extraction_over_the_budget_is_refused() {
    let mut files = members(&three());
    files[0].1.resize(4 << 20, 0);
    let bytes = zipped(&files);
    assert!(bytes.len() < 1 << 20);
    let limits = Limits {
        extract: 1 << 20,
        ..LIMITS
    };
    let error = try_stage(bytes, limits).1.unwrap_err();
    assert_eq!(
        error,
        "artifact file extracts to more than the 1048576 bytes allowed"
    );
}

#[test]
fn member_that_leaves_the_archive_is_refused() {
    for name in [
        "../evil.shp",
        "a/../../evil.txt",
        "/evil.shp",
        "..\\evil",
        "\\evil",
    ] {
        let mut files = members(&three());
        files.push((name.into(), b"x".to_vec()));
        assert_eq!(
            refused(&files),
            format!("artifact file contains the member {name:?}, which leaves it")
        );
    }
}

#[test]
fn members_are_extracted_under_generated_names() {
    for (dir, stem) in [
        ("", "CON"),
        ("", "a:b"),
        ("ü/x y", "naïve?*"),
        ("aux", "nul.x"),
    ] {
        let mut layer = three();
        (layer.dir, layer.stem) = (dir.into(), stem.into());
        assert_eq!(staged(&layer).len(), 3, "{dir}/{stem}");
    }
}

#[test]
fn corrupt_zip_is_reported() {
    let mut bytes = zipped(&members(&three()));
    let error = try_stage(b"not a zip".to_vec(), LIMITS).1.unwrap_err();
    assert!(error.starts_with("artifact file cannot be read as a zip archive: "));
    // Within the compressed bytes of the first member.
    bytes[60] ^= 0xff;
    let error = try_stage(bytes, LIMITS).1.unwrap_err();
    assert!(
        error.starts_with("artifact file member \"a/roads.shp\": "),
        "{error}"
    );
}

#[test]
fn cpg_decides_how_text_is_decoded() {
    let of = |cpg: Option<&str>, language: u8, name: &str| {
        let mut layer = layer(&["NAME"], vec![record(vec![], &[name])]);
        layer.cpg = cpg.map(str::to_string);
        layer.language = language;
        members(&layer)
    };
    let name = |files: &[(String, Vec<u8>)]| staged_members(files)[0].payload["NAME"].clone();
    assert_eq!(name(&of(Some("UTF-8"), 0, "Cañon City")), "Cañon City");
    for cpg in ["ISO-8859-1", "ISO88591", "latin1", "1252", "CP1252\r\n", ""] {
        assert_eq!(name(&of(Some(cpg), 0, "Cañon City")), "Cañon City", "{cpg}");
    }
    // The character that this byte is in Windows-1250.
    assert_eq!(name(&of(Some("1250"), 0, "\u{f1}")), "ń");

    // Without the file, the table's header decides, and then there is a default.
    assert_eq!(name(&of(None, 0xc8, "\u{f1}")), "ń");
    for undecided in [0, 0x57] {
        assert_eq!(name(&of(None, undecided, "Cañon City")), "Cañon City");
    }

    // An unknown encoding is no obstacle to ASCII.
    for (cpg, language, encoding) in [(Some("437"), 0, "437"), (None, 1, "CP437")] {
        assert_eq!(name(&of(cpg, language, "Canon City")), "Canon City");
        let error = refused(&of(cpg, language, "Cañon City"));
        assert!(
            error.ends_with(&format!("(its text is in {encoding})")),
            "{error}"
        );
    }
}

#[test]
fn text_that_is_not_in_its_encoding_is_an_error() {
    let mut files = members(&layer(&["NAME"], vec![record(vec![], &["Cañon"])]));
    files.push(("a/roads.cpg".into(), b"UTF-8".to_vec()));
    let error = refused(&files);
    assert!(error.starts_with("artifact file record 1: "), "{error}");
    assert!(error.ends_with("(its text is in UTF-8)"), "{error}");
}

#[test]
fn an_error_from_emit_is_passed_on_and_cancelling_stops_extraction() {
    struct Full;
    impl Emit for Full {
        fn emit(&mut self, _: Vec<StagedRow>) -> Result<(), ProviderError> {
            Err("full".into())
        }
    }
    let dir = TempDir::new().unwrap();
    let manifest = shapefiles();
    let artifact = &manifest.sources()[0].artifacts[0];
    let mut source = Cursor::new(zipped(&members(&three())));
    let mut context = StageContext {
        work_dir: dir.path(),
        ..context(1 << 20)
    };
    let error = provider(&manifest)
        .stage(&manifest, artifact, &mut source, &mut Full, &context)
        .unwrap_err();
    assert_eq!(error.0, "full");
    context.cancelled = &|| true;
    let error = provider(&manifest)
        .stage(&manifest, artifact, &mut source, &mut Full, &context)
        .unwrap_err();
    assert_eq!(error.0, "artifact file the import was cancelled");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn options_are_those_of_geojson() {
    let error = try_manifest(
        "shapefile",
        "shapefile",
        json!({"area_type": "county"}),
        &["census"],
    )
    .unwrap_err();
    assert!(error.to_string().contains("code_property"), "{error}");
}

/// Counts what it gets, and how much memory the process has meanwhile.
#[derive(Default)]
struct Counted {
    rows: usize,
    largest: usize,
    points: usize,
    memory: Vec<u64>,
}

impl Emit for Counted {
    fn emit(&mut self, rows: Vec<StagedRow>) -> Result<(), ProviderError> {
        self.largest = self.largest.max(rows.len());
        for row in &rows {
            self.points += shape(row).0[0].exterior().0.len();
            if self.rows.is_multiple_of(1000) {
                self.memory.extend(resident());
            }
            self.rows += 1;
        }
        Ok(())
    }
}

/// In KiB.
fn resident() -> Option<u64> {
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    String::from_utf8(output.stdout).ok()?.trim().parse().ok()
}

fn stage_circles(count: usize, points: usize) -> Counted {
    let circle = |n: usize| -> Ring {
        let at = |k: usize| {
            let angle = -std::f64::consts::TAU * (k % (points - 1)) as f64 / (points - 1) as f64;
            ((n % 300) as f64 / 2.0 + angle.cos(), angle.sin())
        };
        (0..points).map(at).collect()
    };
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("large.zip");
    let records = (0..count).map(|n| record(vec![circle(n)], &[&n.to_string()]));
    write_shapefile_zip(&path, &layer(&["RegionID:N:9"], records.collect()));
    let manifest = shapefiles();
    let artifact = &manifest.sources()[0].artifacts[0];
    let context = StageContext {
        work_dir: dir.path(),
        max_extract_bytes: 4 << 30,
        ..context(1 << 20)
    };
    let mut counted = Counted::default();
    let mut source = File::open(&path).unwrap();
    stage_shapefile(artifact, &mut source, &mut counted, &context).unwrap();
    counted
}

#[test]
fn layer_is_streamed() {
    let counted = stage_circles(300, 2_000);
    assert_eq!((counted.rows, counted.largest), (300, 1));
    assert_eq!(counted.points, 300 * 2_000);
}

/// Run in a release build:
/// `cargo test --release --all-features --test provider_shapefile -- --ignored --nocapture large`
#[test]
#[ignore = "writes and reads a layer of 1.1 GB"]
fn large_layer_is_streamed() {
    let counted = stage_circles(34_000, 2_000);
    assert_eq!((counted.rows, counted.largest), (34_000, 1));
    println!("resident KiB at every 1000th row: {:?}", counted.memory);
}

/// What both ways of reading give for a layer whose coordinates `ogr2ogr` writes exactly.
#[test]
#[ignore = "needs GDAL"]
fn native_reader_agrees_with_ogr2ogr() {
    let rings = vec![
        square(-120.25, 30.5, 10.0),
        reversed(square(-118.0, 32.125, 1.5)),
        square(-100.0, 30.0, 2.0),
    ];
    let fields = ["NAME", "ID:N:9", "AREA:N:12:3", "OPEN:L:1", "MADE:D:8"];
    let records = vec![
        record(rings, &["Cañon City", "7", "12.125", "T", "20250901"]),
        record(vec![square(1.0, 2.0, 3.0)], &["", "", "", "", ""]),
    ];
    let mut layer = layer(&fields, records);
    layer.prj = Some(WGS84_PRJ.into());
    layer.cpg = Some("UTF-8".into());
    let native = staged(&layer);
    let limits = Limits {
        mode: ShapefileMode::Ogr2ogr,
        ..LIMITS
    };
    let (converted, result) = try_stage(zipped(&members(&layer)), limits);
    result.unwrap();
    for (native, converted) in native.iter().zip(&converted) {
        println!("{:?}\n{:?}", native.payload, converted.payload);
        assert_eq!(native.payload["NAME"], converted.payload["NAME"]);
        assert_eq!(native.payload["ID"], converted.payload["ID"]);
        assert_eq!(native.payload["AREA"], converted.payload["AREA"]);
        let parts = |shape: &Geometry<f64>| -> Vec<(f64, usize)> {
            let shape: MultiPolygon<f64> = match shape {
                Geometry::Polygon(polygon) => polygon.clone().into(),
                Geometry::MultiPolygon(shape) => shape.clone(),
                other => panic!("{other:?}"),
            };
            let part = |polygon: &Polygon<f64>| {
                (geo::Area::unsigned_area(polygon), polygon.interiors().len())
            };
            shape.iter().map(part).collect()
        };
        assert_eq!(
            parts(native.geometry.as_ref().unwrap()),
            parts(converted.geometry.as_ref().unwrap())
        );
    }
    // It leaves deleted records out.
    layer.records[0].deleted = true;
    let limits = Limits {
        mode: ShapefileMode::Ogr2ogr,
        ..LIMITS
    };
    let (rows, result) = try_stage(zipped(&members(&layer)), limits);
    result.unwrap();
    assert_eq!(rows.len(), 1);
}

/// A mainland with as many islands and lakes as the largest counties have.
#[test]
#[ignore = "a measurement"]
fn time_to_assemble_many_rings() {
    let coast: Ring = (0..100_000)
        .map(|n| {
            let angle = -std::f64::consts::TAU * (n % 99_999) as f64 / 99_999.0;
            (50.0 * angle.cos(), 50.0 * angle.sin())
        })
        .collect();
    let mut rings = vec![coast];
    for n in 0..1_250 {
        let (x, y) = ((n % 50) as f64, (n / 50) as f64);
        rings.push(reversed(square(x * 0.5, y * 0.5, 0.2)));
        // Within the bounds of the mainland but outside of it.
        rings.push(square(37.0 + x * 0.2, 37.0 + y * 0.4, 0.1));
    }
    let since = std::time::Instant::now();
    let shape = assemble_rings(rings).unwrap();
    println!("{} polygons in {:?}", shape.0.len(), since.elapsed());
}
