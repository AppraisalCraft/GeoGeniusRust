//! How long the reads of one national release take. Setup is timed separately.
//!
//! Takes an optional scale, 1.0 by default: `read 0.1`. Times are comparable only between runs
//! on a machine that does nothing else.

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::BigInt;
use geo::CoordsIter;
use geogenius::catalog::{Candidate, Catalog, RunStatus};
use geogenius::read::{CodeOptions, Filter, Limit, Snapshot};
use geogenius::sql::{Attach, with_attached};
use geogenius::testing::synth::national;
use geogenius::verify::inspect_release;
use geogenius::writer::{
    AreaInput, AreaTypeDecl, ArtifactObservation, ArtifactOrigin, CodeInput, NameInput, NameKind,
    ReleaseWriter, prepare_boundary,
};
use serde_json::json;
use std::collections::HashSet;
use std::time::Instant;

/// The generator stops just short of 100,000.
const LARGE_VERTICES: usize = 50_000;
const WORDS: [&str; 24] = [
    "Lake", "Spring", "Oak", "River", "North", "South", "East", "West", "Fair", "Green", "Cedar",
    "Pleasant", "Union", "Franklin", "Harris", "Madison", "Clinton", "Salem", "Bristol", "Dover",
    "Hudson", "Milton", "Newport", "Ashland",
];
const ENDINGS: [&str; 8] = [
    "field", "ville", " City", " Heights", "ton", " Park", "burg", " Grove",
];

/// Numbers that look random and are the same on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn between(&mut self, low: f64, high: f64) -> f64 {
        low + (self.next() >> 11) as f64 / (1u64 << 53) as f64 * (high - low)
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.next() as usize % from.len()]
    }

    /// Somewhere in the synthetic country.
    fn place(&mut self) -> (f64, f64) {
        (self.between(-125.0, -67.0), self.between(25.0, 49.0))
    }

    fn name(&mut self) -> String {
        let (first, second) = (self.pick(&WORDS), self.pick(&WORDS));
        format!("{first} {second}{}", self.pick(&ENDINGS))
    }
}

fn main() {
    let scale = std::env::args()
        .skip(1)
        .find_map(|arg| arg.parse::<f64>().ok())
        .unwrap_or(1.0);
    println!("scale {scale}");
    let dir = tempfile::tempdir().expect("temp dir");
    let catalog = Catalog::open(dir.path()).expect("open");
    let started = Instant::now();
    let large = build(&catalog, scale);
    println!("setup_s {:.1}", started.elapsed().as_secs_f64());
    println!("areas_with_{LARGE_VERTICES}_vertices {}", large.len());

    let started = Instant::now();
    let snapshot = catalog.snapshot().expect("snapshot");
    println!("snapshot_ms {:.3}", millis(started));
    reads(&snapshot, &large);
    for rows in [10_000, 100_000] {
        join(&catalog, rows);
    }
    let pid = std::process::id().to_string();
    if let Ok(output) = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid])
        .output()
    {
        println!("rss_kib {}", String::from_utf8_lossy(&output.stdout).trim());
    }
}

/// Publish the release. Returns the keys of the areas with the largest boundaries.
fn build(catalog: &Catalog, scale: f64) -> HashSet<String> {
    let national = national(scale, 1);
    let source = national.source();
    let run = catalog
        .begin_run(&Candidate {
            collection_key: "synth".into(),
            collection_name: None,
            description: None,
            release_key: "national".into(),
            manifest_json: "{}".into(),
            manifest_sha256: "synthetic".into(),
            source_date: None,
            sources: vec![source.clone()],
        })
        .expect("begin");
    let advance = |phases: &[RunStatus]| {
        for phase in phases {
            catalog
                .advance_run(&run, *phase, json!({}))
                .expect("advance");
        }
    };
    advance(&[RunStatus::Downloading]);
    for artifact in &source.artifacts {
        let seen = ArtifactObservation {
            logical_name: artifact.logical_name.clone(),
            sha256: artifact.sha256.clone(),
            bytes: artifact.bytes,
            origin: ArtifactOrigin::OperatorSupplied,
        };
        catalog.record_artifact(&run, &seen).expect("artifact");
    }

    let mut rng = Rng(42);
    let (authorities, mut types) = national.declarations();
    types.push(AreaTypeDecl {
        key: "zip".into(),
        rank: 900,
        requires_geometry: Some(false),
    });
    let mut writer = ReleaseWriter::create(&run.release_path(), &run.meta()).expect("create");
    writer
        .declare(&authorities, &types, false)
        .expect("declare");
    writer.put_sources(&[source]).expect("source");
    let mut areas = Vec::new();
    let mut large = HashSet::new();
    let mut names = Vec::new();
    let mut codes = Vec::new();
    let mut prepared = Vec::new();
    for (area, boundary) in national.areas() {
        if boundary.geometry.coords_count() >= LARGE_VERTICES {
            large.insert(boundary.area_key.clone());
        }
        names.push(name(&boundary.area_key, rng.name()));
        codes.push(CodeInput {
            area_key: boundary.area_key.clone(),
            code_type: "own".into(),
            code_value: area.code.clone(),
        });
        prepared.push(prepare_boundary(&boundary).expect("prepare"));
        areas.push(area);
    }
    drop(national);
    for i in 0..(150_000.0 * scale) as usize {
        let area_key = format!("census:zip:{i:06}");
        names.push(name(&area_key, rng.name()));
        codes.push(CodeInput {
            area_key,
            code_type: "own".into(),
            code_value: format!("{i:06}"),
        });
        areas.push(AreaInput {
            authority_key: "census".into(),
            area_type_key: "zip".into(),
            code: format!("{i:06}"),
            centroid: Some(rng.place()),
            attributes: Default::default(),
        });
    }
    println!("areas {}", areas.len());
    println!("boundaries {}", prepared.len());
    writer.upsert_areas(&areas).expect("areas");
    writer.put_names(&names).expect("names");
    writer.put_codes(&codes).expect("codes");
    writer.put_boundaries(&prepared).expect("boundaries");
    let finalized = writer.finalize().expect("finalize");
    advance(&[
        RunStatus::Validating,
        RunStatus::Staging,
        RunStatus::Normalizing,
        RunStatus::Relating,
        RunStatus::Indexing,
        RunStatus::Verifying,
        RunStatus::Publishing,
    ]);
    let size = run.release_path().metadata().expect("file").len();
    println!("file_mib {:.1}", size as f64 / 1_048_576.0);
    // `finish_run` inspects the file and then writes the registry in one transaction. The first
    // inspection here only brings the file into memory, so that the other two are alike.
    inspect_release(&run.release_path()).expect("inspect");
    let started = Instant::now();
    inspect_release(&run.release_path()).expect("inspect");
    let inspect = started.elapsed().as_secs_f64();
    let started = Instant::now();
    catalog
        .finish_run(&run, finalized, json!({}), true)
        .expect("finish");
    let finish = started.elapsed().as_secs_f64();
    println!("inspect_s {inspect:.2}");
    println!("finish_s {finish:.2}");
    println!("finish_without_inspect_s {:.2}", finish - inspect);
    large
}

fn name(area_key: &str, name: String) -> NameInput {
    NameInput {
        area_key: area_key.into(),
        name,
        kind: NameKind::Official,
        locale: None,
    }
}

fn reads(snapshot: &Snapshot, large: &HashSet<String>) {
    let all = Filter::default();
    let mut rng = Rng(7);
    let (mut in_large, mut elsewhere) = (Vec::new(), Vec::new());
    for _ in 0..10_000 {
        let (lon, lat) = rng.place();
        let started = Instant::now();
        let found = snapshot.areas_for_point(lon, lat, &all).expect("point");
        let took = millis(started);
        if found.iter().any(|area| large.contains(&area.area_key)) {
            in_large.push(took);
        } else {
            elsewhere.push(took);
        }
    }
    report("point_in_a_large_area", &in_large);
    report("point_elsewhere", &elsewhere);
    in_large.extend(elsewhere);
    report("point_all", &in_large);
    for (label, radius, count) in [("near_1km", 1_000.0, 1_000), ("near_25km", 25_000.0, 200)] {
        report(
            label,
            &timed(count, || {
                let (lon, lat) = rng.place();
                snapshot
                    .areas_near(lon, lat, radius, Limit::Default, &all)
                    .expect("near");
            }),
        );
    }
    report(
        "search",
        &timed(1_000, || {
            let query = rng.name();
            snapshot
                .search_areas(&query, Limit::Default, &all)
                .expect("search");
        }),
    );
    report(
        "code",
        &timed(10_000, || {
            let code = format!("{:06}", rng.next() % 150_000);
            snapshot
                .areas_by_code("own", &code, &CodeOptions::default(), &all)
                .expect("code");
        }),
    );
}

fn join(catalog: &Catalog, rows: usize) {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }
    let mut conn = SqliteConnection::establish(":memory:").expect("host");
    let mut rng = Rng(9);
    let mut sql = String::from(
        "BEGIN; CREATE TABLE property (id INTEGER PRIMARY KEY, lon DOUBLE, lat DOUBLE);",
    );
    for i in 0..rows {
        let (lon, lat) = rng.place();
        sql.push_str(&format!("INSERT INTO property VALUES ({i}, {lon}, {lat});"));
    }
    sql.push_str("COMMIT;");
    conn.batch_execute(&sql).expect("properties");
    let attach = [Attach::published("synth", "geo")];
    let (pairs, seconds) = with_attached(&mut conn, catalog, &attach, |conn, _| {
        let started = Instant::now();
        let pairs: Vec<Row> = diesel::sql_query(
            "SELECT count(*) AS v FROM property p
             CROSS JOIN geo.boundary_rtree r
               ON r.min_x <= p.lon AND r.max_x >= p.lon AND r.min_y <= p.lat AND r.max_y >= p.lat
             CROSS JOIN geo.boundary b ON b.area_id = r.id AND b.display_tier = 0
                                AND gg_covers(b.geom, p.lon, p.lat)
             CROSS JOIN geo.area a ON a.id = b.area_id WHERE a.retired_at IS NULL",
        )
        .load(conn)?;
        Ok((pairs[0].v, started.elapsed().as_secs_f64()))
    })
    .expect("join");
    println!("join_{rows}_rows_s {seconds:.2} ({pairs} pairs)");
}

fn timed(count: usize, mut read: impl FnMut()) -> Vec<f64> {
    (0..count)
        .map(|_| {
            let started = Instant::now();
            read();
            millis(started)
        })
        .collect()
}

fn millis(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1_000.0
}

fn report(label: &str, times: &[f64]) {
    if times.is_empty() {
        println!("{label} none");
        return;
    }
    let mut times = times.to_vec();
    times.sort_by(f64::total_cmp);
    let at = |share: f64| times[((times.len() - 1) as f64 * share).round() as usize];
    println!(
        "{label} n {} median_ms {:.3} p99_ms {:.3} max_ms {:.3}",
        times.len(),
        at(0.5),
        at(0.99),
        at(1.0)
    );
}
