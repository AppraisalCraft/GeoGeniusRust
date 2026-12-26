//! Whole imports of releases shaped like the two that are built from these files.

mod support;

use geogenius::artifact::{Cache, DirCache};
use geogenius::catalog::{Catalog, RunInfo};
use geogenius::import::{CancellationToken, ImportRequest, Importer, ManifestSource};
use geogenius::manifest::Manifest;
use geogenius::provider::testing::{TestLayer, TestRecord, write_shapefile_zip};
use geogenius::read::{CodeOptions, Filter, Snapshot, TraverseOptions};
use geogenius::store::layout::Layout;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use support::{NAD83_PRJ, registry};
use tempfile::TempDir;

const LOCATIONS: &str =
    include_str!("../../geogenius/tests/fixtures/manifests/us_locations/synthetic.json");
const NEIGHBORHOODS: &str =
    include_str!("../../geogenius/tests/fixtures/manifests/us_neighborhoods/synthetic.json");

type Ring = Vec<(f64, f64)>;

/// Clockwise, as the outer rings of shapefiles are.
fn square(x: f64, y: f64, size: f64) -> Ring {
    vec![
        (x, y),
        (x, y + size),
        (x + size, y + size),
        (x + size, y),
        (x, y),
    ]
}

fn layer(stem: &str, fields: &[&str], records: &[(Ring, &[&str])]) -> TestLayer {
    let records = records.iter().map(|(ring, values)| TestRecord {
        rings: vec![ring.clone()],
        values: values.iter().map(|value| value.to_string()).collect(),
        deleted: false,
    });
    TestLayer {
        stem: stem.into(),
        fields: fields.iter().map(|field| field.to_string()).collect(),
        records: records.collect(),
        prj: Some(NAD83_PRJ.into()),
        ..TestLayer::default()
    }
}

struct Site {
    _dir: TempDir,
    layout: Layout,
    incoming: PathBuf,
}

impl Site {
    fn new() -> Site {
        let dir = TempDir::new().unwrap();
        Site {
            layout: Layout::new(dir.path().join("root")).unwrap(),
            incoming: dir.path().join("incoming"),
            _dir: dir,
        }
    }

    /// Put a file in the cache. Gives its digest and size.
    fn cached(&self, write: impl FnOnce(&Path)) -> (String, i64) {
        write(&self.incoming);
        let cache = DirCache::new(self.layout.cache.clone());
        let added = cache.add(&self.incoming, &|| false).unwrap();
        (added.sha256, added.bytes)
    }

    /// Import a manifest whose artifacts are these files, and read from what it published.
    fn import(&self, manifest: &str, files: HashMap<&str, (String, i64)>) -> (RunInfo, Snapshot) {
        let mut document: Value = serde_json::from_str(manifest).unwrap();
        for source in document["sources"].as_array_mut().unwrap() {
            for artifact in source["artifacts"].as_array_mut().unwrap() {
                let (sha256, bytes) = &files[artifact["logical_name"].as_str().unwrap()];
                artifact["sha256"] = json!(sha256);
                artifact["bytes"] = json!(bytes);
            }
        }
        let manifest = Manifest::from_value(document, &registry()).unwrap();
        let importer = Importer::builder(self.layout.clone())
            .providers(registry())
            .build()
            .unwrap();
        let request = ImportRequest {
            manifest: ManifestSource::Inline(manifest),
            publish: true,
        };
        let run = importer.import_blocking(request, &CancellationToken::new());
        let snapshot = Catalog::open(&self.layout.root).unwrap().snapshot();
        (run.unwrap(), snapshot.unwrap())
    }
}

const CITIES: &str = r#""city","city_ascii","city_alt","state_id","state_name","county_fips","county_name","county_fips_all","county_name_all","lat","lng","population","timezone","id"
"Houston","Houston","","TX","Texas","48201","Harris","48201","Harris","1.5","1.5","0","America/Chicago","9900000001"
"#;

/// A ZIP in a county, and one for each region that only the USPS has.
fn zips() -> String {
    let mut text = String::from(
        r#""zip","lat","lng","city","state_id","state_name","zcta","parent_zcta","population","county_fips","county_name","county_weights","county_names_all","county_fips_all","imprecise","military","timezone"
"77002","1.6","1.6","Houston","TX","Texas","TRUE","","0","48201","Harris","{""48201"": 100}","Harris","48201","FALSE","FALSE","America/Chicago"
"#,
    );
    for (n, region) in ["AA", "AE", "AP"].iter().enumerate() {
        text += &format!(
            "\"0900{n}\",\"\",\"\",\"APO\",\"{region}\",\"\",\"FALSE\",\"\",\"0\",\"\",\"\",\"\",\
             \"\",\"\",\"FALSE\",\"TRUE\",\"\"\n"
        );
    }
    for (n, region) in ["FM", "MH", "PW"].iter().enumerate() {
        text += &format!(
            "\"9694{n}\",\"8.5\",\"150.2\",\"Atoll\",\"{region}\",\"Compact\",\"FALSE\",\"96949\",\
             \"0\",\"\",\"\",\"\",\"\",\"\",\"FALSE\",\"FALSE\",\"Pacific/Testzone\"\n"
        );
    }
    text
}

#[test]
fn production_shaped_locations_release_imports() {
    let site = Site::new();
    let place = |state: &str, ring: Ring, feature: &str, class: &str| {
        let geoid = format!("{state}35000");
        let fields = [
            "STATEFP", "PLACEFP", "GEOID", "PLACENS", "NAME", "CLASSFP", "MTFCC",
        ];
        let values = [state, "35000", &geoid, "02410796", "Middle", class, feature];
        layer(
            &format!("tl_2025_place_{state}"),
            &fields,
            &[(ring, &values)],
        )
    };
    let layers = [
        (
            "state",
            layer(
                "tl_2025_state",
                &["STATEFP", "GEOID", "STATENS", "STUSPS", "NAME"],
                &[
                    (square(0., 0., 4.), &["48", "48", "01779801", "TX", "Texas"]),
                    (
                        square(10., 0., 4.),
                        &["01", "01", "01779775", "AL", "Alabama"],
                    ),
                ],
            ),
        ),
        (
            "county",
            layer(
                "tl_2025_county",
                &["STATEFP", "COUNTYFP", "GEOID", "COUNTYNS", "NAMELSAD"],
                &[(
                    square(1., 1., 2.),
                    &["48", "201", "48201", "01383886", "Harris County"],
                )],
            ),
        ),
        (
            "zcta",
            layer(
                "tl_2025_zcta",
                &["ZCTA5CE20", "GEOID20"],
                &[(square(1.4, 1.4, 0.4), &["77002", "77002"])],
            ),
        ),
        ("place_01", place("01", square(11., 1., 1.), "G4110", "C1")),
        ("place_02", place("02", square(20., 1., 1.), "G4210", "U1")),
    ];
    let mut files = HashMap::new();
    for (name, layer) in &layers {
        let write = |path: &Path| write_shapefile_zip(path, layer);
        files.insert(*name, site.cached(write));
    }
    for (name, text) in [("uscities", CITIES.to_string()), ("uszips", zips())] {
        files.insert(
            name,
            site.cached(|path| std::fs::write(path, text).unwrap()),
        );
    }
    let (run, snapshot) = site.import(LOCATIONS, files);

    // Two states, a county, a ZCTA, a place and a CDP; a city, seven ZIPs and six regions.
    assert_eq!(run.stage_metrics["verifying"]["area_count"], 20);
    assert_eq!(run.stage_metrics["verifying"]["boundary_count"], 6);
    let filter = Filter::default();
    // The one area with this code, and whether it has a boundary.
    let coded = |code_type: &str, code: &str| {
        let options = CodeOptions::default();
        let mut found = snapshot
            .areas_by_code(code_type, code, &options, &filter)
            .unwrap();
        assert_eq!(found.len(), 1, "{code_type} {code}");
        let area = found.remove(0);
        let shape = snapshot.boundary(&area.area_key, &filter).unwrap();
        (area, shape.is_some())
    };
    // One area with the codes of the first source, though both have it.
    let (texas, has_boundary) = coded("usps_state", "TX");
    assert_eq!(texas.area_key, "census:state:TX");
    assert_eq!(texas.codes["state_fips"], ["48"]);
    assert!(has_boundary);
    let (zip, has_boundary) = coded("usps_zip", "77002");
    assert!(zip.centroid.is_some() && !has_boundary);
    let below = snapshot
        .children_of("census:county:48201", &TraverseOptions::default(), &filter)
        .unwrap();
    let city = below.iter().find(|area| area.area_type == "city").unwrap();
    assert_eq!(city.area_key, "simplemaps:city:9900000001");
    assert!(city.centroid.is_some());
    assert!(
        snapshot
            .boundary(&city.area_key, &filter)
            .unwrap()
            .is_none()
    );
    for region in ["AA", "AE", "AP", "FM", "MH", "PW"] {
        let (area, has_boundary) = coded("usps_state", region);
        assert_eq!(area.area_key, format!("usps:postal_region:{region}"));
        assert!(!has_boundary);
    }
    let at = snapshot.areas_for_point(1.5, 1.5, &filter).unwrap();
    let keys: Vec<_> = at.iter().map(|area| area.area_key.as_str()).collect();
    assert_eq!(keys.len(), 3, "{keys:?}");
}

#[test]
fn production_shaped_neighborhoods_release_imports() {
    let site = Site::new();
    let fields = ["RegionID", "Name", "State", "County", "City"];
    // Valid in a shapefile: a hole that hangs on the outer ring by one point.
    let touching = vec![
        (0., 0.),
        (0., 4.),
        (4., 4.),
        (4., 0.),
        (2., 0.),
        (3., 1.),
        (2., 2.),
        (1., 1.),
        (2., 0.),
        (0., 0.),
    ];
    let one = layer(
        "aa",
        &fields,
        &[(touching, &["250149", "Broadmoor", "WA", "King", "Seattle"])],
    );
    let two = layer(
        "bb",
        &fields,
        &[(
            square(8., 8., 1.),
            &["250150", "Leschi", "WA", "King", "Seattle"],
        )],
    );
    let files = [("aa", one), ("bb", two)]
        .map(|(name, layer)| (name, site.cached(|path| write_shapefile_zip(path, &layer))));
    let (run, snapshot) = site.import(NEIGHBORHOODS, HashMap::from(files));
    assert_eq!(run.stage_metrics["normalizing"]["repaired"], 1);
    assert_eq!(run.stage_metrics["normalizing"]["boundaries"], 2);
    let filter = Filter::default();
    let names = |x, y| -> Vec<_> {
        let found = snapshot.areas_for_point(x, y, &filter).unwrap();
        found.into_iter().filter_map(|area| area.name).collect()
    };
    assert_eq!(names(0.5, 2.0), ["Broadmoor"]);
    assert!(names(2.0, 1.0).is_empty());
}
