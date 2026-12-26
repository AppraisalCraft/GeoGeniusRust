//! One national relation rebuild. Setup is timed separately.
//!
//! Takes an optional scale, 1.0 by default: `relate 0.1`.

use geogenius::ids::{ReleaseId, RunId};
use geogenius::relate::{RelateOptions, rebuild_measured};
use geogenius::testing::synth::national;
use geogenius::writer::{ReleaseMeta, ReleaseWriter};
use std::time::Instant;

fn main() {
    let scale = std::env::args()
        .skip(1)
        .find_map(|arg| arg.parse::<f64>().ok())
        .unwrap_or(1.0);
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("national.ggr");
    let setup = Instant::now();
    let national = national(scale, 1);
    let mut writer = ReleaseWriter::create(
        &path,
        &ReleaseMeta {
            release_id: ReleaseId::new(),
            run_id: RunId::new(),
            collection_key: "synth".into(),
            release_key: "national".into(),
            manifest_sha256: "synthetic".into(),
        },
    )
    .expect("create");
    let (authorities, types) = national.declarations();
    writer.declare(&authorities, &types, true).expect("declare");
    writer.put_sources(&[national.source()]).expect("source");
    let rows = national.areas();
    let areas: Vec<_> = rows.iter().map(|(area, _)| area.clone()).collect();
    writer.upsert_areas(&areas).expect("areas");
    let prepared: Vec<_> = rows
        .iter()
        .map(|(_, boundary)| geogenius::writer::prepare_boundary(boundary).expect("prepare"))
        .collect();
    writer.put_boundaries(&prepared).expect("boundaries");
    drop((national, rows, areas, prepared));
    println!("scale {scale}");
    println!("setup_s {}", setup.elapsed().as_secs_f64());
    let pool = rayon::ThreadPoolBuilder::new().build().expect("pool");
    let started = Instant::now();
    let stats = rebuild_measured(
        &mut writer,
        &pool,
        &RelateOptions::default(),
        &|| false,
        &mut |_| {},
    )
    .expect("rebuild");
    let wall_s = started.elapsed().as_secs_f64();
    println!("wall_s {wall_s}");
    println!("threads {}", pool.current_num_threads());
    println!("parents {}", stats.parents);
    println!("pairs {}", stats.pairs);
    println!("no_interior_contact {}", stats.no_interior_contact);
    println!("covered {}", stats.covered);
    println!("overlaid {}", stats.overlaid);
    println!("retried {}", stats.retried);
    println!("unresolved {}", stats.unresolved);
    println!("zero_area {}", stats.zero_area);
    println!("contains {}", stats.contains);
    println!("mostly_contains {}", stats.mostly_contains);
    println!("overlaps {}", stats.overlaps);
    println!("near_threshold {}", stats.near_threshold);
    println!("peak_inflight_bytes {}", stats.peak_inflight_bytes);
}
