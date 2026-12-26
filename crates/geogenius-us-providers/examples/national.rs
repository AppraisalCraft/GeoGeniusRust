//! One import with the size and the shape of a whole country, from made-up files.
//!
//! `national generate <dir> [scale]` writes the files and their manifest, and
//! `national import <dir> [divisor]` imports them and prints what it took. They are apart so
//! that the memory of the second is the import's own. The divisor makes the limits on buffered
//! bytes smaller.

use geogenius::artifact::{Cache, DirCache};
use geogenius::import::{
    CancellationToken, ImportEvent, ImportOptions, ImportRequest, Importer, ManifestSource,
};
use geogenius::provider::ProviderRegistry;
use geogenius::provider::testing::{TestLayer, TestRecord, write_shapefile_zip};
use geogenius::store::layout::Layout;
use geogenius::test_hooks::on;
use geogenius::testing::synth::{Feature, national};
use geogenius::verify::inspect_release;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SHAPE: &str =
    include_str!("../../geogenius/tests/fixtures/manifests/us_locations/synthetic.json");
const CITIES: f64 = 109_000.0;
const ZIPS: f64 = 41_500.0;
const PRJ: &str = r#"GEOGCS["GCS_North_American_1983",DATUM["D_North_American_1983",SPHEROID["GRS_1980",6378137,298.257222101]],PRIMEM["Greenwich",0],UNIT["Degree",0.017453292519943295]]"#;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let number = args
        .get(2)
        .map_or(1.0, |arg| arg.parse().expect("a number"));
    match args.first().map(String::as_str) {
        Some("generate") => generate(Path::new(&args[1]), number),
        Some("import") => import(Path::new(&args[1]), number as usize),
        _ => panic!("national generate|import <dir> [scale|divisor]"),
    }
}

fn layout(dir: &Path) -> Layout {
    Layout::new(dir.join("root")).unwrap()
}

/// Writes a line about something in a county, at a latitude and longitude.
type WriteRow = dyn Fn(&mut String, usize, &Feature, (f64, f64));

/// Files go straight into the cache, and are named in the manifest by their digests.
struct Files<'a> {
    dir: &'a Path,
    cache: DirCache,
}

impl Files<'_> {
    fn add(&self, name: &str, format: &str, write: impl FnOnce(&Path)) -> Value {
        let path = self.dir.join("incoming");
        write(&path);
        let added = self.cache.add(&path, &|| false).unwrap();
        json!({
            "logical_name": name, "format": format, "operator_supplied": true,
            "sha256": added.sha256, "bytes": added.bytes,
        })
    }

    fn layer(&self, name: &str, fields: &[&str], records: Vec<TestRecord>) -> Value {
        let layer = TestLayer {
            stem: format!("tl_2025_{name}"),
            fields: fields.iter().map(|field| field.to_string()).collect(),
            records,
            prj: Some(PRJ.into()),
            ..TestLayer::default()
        };
        self.add(name, "shapefile", |path| write_shapefile_zip(path, &layer))
    }
}

fn record(feature: &Feature, values: &[&str]) -> TestRecord {
    // Outer rings go clockwise in a shapefile, and holes the other way.
    let ring = |ring: &geo_types::LineString<f64>| -> Vec<_> {
        ring.0.iter().rev().map(|c| (c.x, c.y)).collect()
    };
    let rings = feature.geometry.iter().flat_map(|polygon| {
        std::iter::once(polygon.exterior())
            .chain(polygon.interiors())
            .map(ring)
    });
    TestRecord {
        rings: rings.collect(),
        values: values.iter().map(|value| value.to_string()).collect(),
        deleted: false,
    }
}

fn generate(dir: &Path, scale: f64) {
    std::fs::create_dir_all(dir).unwrap();
    let files = Files {
        dir,
        cache: DirCache::new(layout(dir).cache),
    };
    let national = national(scale, 1);
    let features = |name: &str| {
        let layer = national.layers.iter().find(|layer| layer.name == name);
        &layer.unwrap().features
    };
    let states = features("state").iter().map(|f| {
        record(
            f,
            &[&f.state_fips, &f.state_fips, "01779801", &f.usps, &f.name],
        )
    });
    let state = files.layer(
        "state",
        &["STATEFP", "GEOID", "STATENS", "STUSPS", "NAME"],
        states.collect(),
    );
    let counties = features("county").iter().map(|f| {
        record(
            f,
            &[&f.state_fips, &f.code[2..], &f.code, "01383886", &f.name],
        )
    });
    let county = files.layer(
        "county",
        &["STATEFP", "COUNTYFP", "GEOID", "COUNTYNS", "NAMELSAD"],
        counties.collect(),
    );
    let zctas = features("zcta")
        .iter()
        .map(|f| record(f, &[&f.code, &f.code]));
    let zcta = files.layer("zcta", &["ZCTA5CE20", "GEOID20"], zctas.collect());

    let mut places: BTreeMap<&str, Vec<TestRecord>> = BTreeMap::new();
    for (layer, class, feature) in [("place", "C1", "G4110"), ("cdp", "U1", "G4210")] {
        for f in features(layer) {
            let place = &f.code[2..];
            let values = [
                &f.state_fips,
                place,
                &f.code,
                "02410796",
                &f.name,
                class,
                feature,
            ];
            places
                .entry(&f.state_fips)
                .or_default()
                .push(record(f, &values));
        }
    }
    let fields = [
        "STATEFP", "PLACEFP", "GEOID", "PLACENS", "NAME", "CLASSFP", "MTFCC",
    ];
    let places: Vec<_> = places
        .into_iter()
        .map(|(state, records)| files.layer(&format!("place_{state}"), &fields, records))
        .collect();

    let counties = features("county");
    let text = |header: &str, count: f64, row: &WriteRow| {
        let mut text = format!("{header}\n");
        for n in 0..(count * scale) as usize {
            let county = &counties[n % counties.len()];
            let at = county.geometry.0[0].exterior().0[0];
            row(&mut text, n, county, (at.y, at.x));
            text.push('\n');
        }
        text
    };
    let cities = text(
        r#""city","city_ascii","city_alt","state_id","state_name","county_fips","county_name","county_fips_all","county_name_all","lat","lng","population","timezone","id""#,
        CITIES,
        &|text, n, county, (lat, lng)| {
            let Feature {
                code, name, usps, ..
            } = county;
            write!(
                text,
                r#""City {n}","City {n}","","{usps}","State {usps}","{code}","{name}","{code}","{name}","{lat:.4}","{lng:.4}","1","America/Chicago","{}""#,
                9_900_000_000 + n
            )
            .unwrap();
        },
    );
    let zips = text(
        r#""zip","lat","lng","city","state_id","state_name","zcta","parent_zcta","population","county_fips","county_name","county_weights","county_names_all","county_fips_all","imprecise","military","timezone""#,
        ZIPS,
        &|text, n, county, (lat, lng)| {
            let Feature {
                code, name, usps, ..
            } = county;
            write!(
                text,
                r#""{}","{lat:.4}","{lng:.4}","City {n}","{usps}","State {usps}","TRUE","","1","{code}","{name}","{{""{code}"": 100}}","{name}","{code}","FALSE","FALSE","America/Chicago""#,
                10_000 + n
            )
            .unwrap();
        },
    );
    let cities = files.add("uscities", "csv", |path| {
        std::fs::write(path, cities).unwrap()
    });
    let zips = files.add("uszips", "csv", |path| std::fs::write(path, zips).unwrap());

    let mut manifest: Value = serde_json::from_str(SHAPE).unwrap();
    for source in manifest["sources"].as_array_mut().unwrap() {
        source["artifacts"] = match source["source_key"].as_str().unwrap() {
            "census:tiger2025_state" => json!([state]),
            "census:tiger2025_county" => json!([county]),
            "census:tiger2025_zcta" => json!([zcta]),
            "census:tiger2025_place" => json!(places),
            "simplemaps:uscities" => json!([cities]),
            "simplemaps:uszips" => json!([zips]),
            other => panic!("{other}"),
        };
    }
    let to = dir.join("manifests/us_locations");
    std::fs::create_dir_all(&to).unwrap();
    std::fs::write(to.join("synthetic.json"), manifest.to_string()).unwrap();
}

fn size(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return std::fs::metadata(path).map_or(0, |file| file.len());
    };
    entries.flatten().map(|entry| size(&entry.path())).sum()
}

/// Resident memory of this process in KiB, by the system's own count.
fn resident() -> u64 {
    let id = std::process::id().to_string();
    let output = Command::new("ps").args(["-o", "rss=", "-p", &id]).output();
    let text = String::from_utf8(output.unwrap().stdout).unwrap();
    text.trim().parse().unwrap_or(0)
}

/// What was seen of one phase.
struct Phase {
    name: String,
    began: Instant,
    /// The largest and the last of what was sampled.
    peak_kib: u64,
    end_kib: u64,
    peak_work: u64,
}

fn import(dir: &Path, divisor: usize) {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .init();
    let layout = layout(dir);
    let mut options = ImportOptions::default();
    options.page_bytes /= divisor;
    options.emit.bytes /= divisor;
    options.relate.wave_bytes /= divisor;
    options.relate.chunk_bytes /= divisor;
    println!("{options:?}");

    let phases: Arc<Mutex<Vec<Phase>>> = Arc::default();
    let begin = {
        let phases = phases.clone();
        move |name: String| {
            phases.lock().unwrap().push(Phase {
                name,
                began: Instant::now(),
                peak_kib: 0,
                end_kib: 0,
                peak_work: 0,
            });
        }
    };
    let observer = move |event: &ImportEvent| match event {
        ImportEvent::Started { .. } => {
            begin("starting".into());
            on(
                "finish.before_txn",
                Box::new(|| {
                    let began = Instant::now();
                    let done = move || println!("finish transaction: {:?}", began.elapsed());
                    on("finish.after_commit", Box::new(done));
                }),
            );
        }
        ImportEvent::PhaseAdvanced { phase, .. } => begin(phase.to_string()),
        other => {
            begin("ended".into());
            println!("{other:?}");
        }
    };
    let done = Arc::new(AtomicBool::new(false));
    let sampler = std::thread::spawn({
        let (phases, done, work) = (phases.clone(), done.clone(), layout.root.join("work"));
        move || {
            while !done.load(Ordering::Relaxed) {
                let (kib, bytes) = (resident(), size(&work));
                if let Some(phase) = phases.lock().unwrap().last_mut() {
                    phase.peak_kib = phase.peak_kib.max(kib);
                    phase.end_kib = kib;
                    phase.peak_work = phase.peak_work.max(bytes);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });

    let mut providers = ProviderRegistry::with_builtins();
    geogenius_us_providers::register(&mut providers);
    let importer = Importer::builder(layout.clone())
        .manifest_dirs(vec![dir.join("manifests")])
        .providers(providers)
        .options(options)
        .observer(Arc::new(observer))
        .build()
        .unwrap();
    let request = ImportRequest {
        manifest: ManifestSource::Named {
            collection: "us_locations".into(),
            release: "synthetic".into(),
        },
        publish: false,
    };
    let began = Instant::now();
    let run = importer.import_blocking(request, &CancellationToken::new());
    let whole = began.elapsed();
    done.store(true, Ordering::Relaxed);
    sampler.join().unwrap();
    let run = run.unwrap();

    println!("| phase | seconds | peak MiB | MiB at the end | work directory MiB |");
    for pair in phases.lock().unwrap().windows(2) {
        let phase = &pair[0];
        println!(
            "| {} | {:.1} | {} | {} | {} |",
            phase.name,
            (pair[1].began - phase.began).as_secs_f64(),
            phase.peak_kib >> 10,
            phase.end_kib >> 10,
            phase.peak_work >> 20,
        );
    }
    println!("total: {whole:?}");
    println!(
        "{}",
        Value::Object(run.stage_metrics.as_object().unwrap().clone())
    );
    let file = layout.data_path(&run.id);
    println!("release file: {} MiB", size(&file) >> 20);
    println!(
        "digest: {}",
        inspect_release(&file).unwrap().structural_digest
    );
}
