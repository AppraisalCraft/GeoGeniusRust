mod support;

use diesel::prelude::*;
use geo_types::{Coord, Geometry, LineString, Polygon};
use geogenius::geom::geodesic::area_m2;
use geogenius::geom::overlay::measure_pair;
use geogenius::geom::wkb::decode;
use geogenius::ids::{ReleaseId, RunId};
use geogenius::relate::{RelateOptions, RelateProgress, rebuild_measured};
use geogenius::testing::synth::national;
use geogenius::writer::{
    AreaInput, AreaTypeDecl, AssertedRelation, AuthorityDecl, BoundaryInput, MeasuredRelation,
    ReleaseMeta, ReleaseWriter, SourceInput, SourceRef,
};
use std::collections::BTreeMap;
use support::fixtures::{rect, source, source_ref};
use tempfile::TempDir;

fn pool(threads: usize) -> rayon::ThreadPool {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap()
}

fn empty_writer(path: &std::path::Path) -> ReleaseWriter {
    ReleaseWriter::create(
        path,
        &ReleaseMeta {
            release_id: ReleaseId::new(),
            run_id: RunId::new(),
            collection_key: "demo".into(),
            release_key: "r1".into(),
            manifest_sha256: "abc".into(),
        },
    )
    .unwrap()
}

fn declare_types(writer: &mut ReleaseWriter, types: &[(&str, i32)]) {
    let decls: Vec<_> = types
        .iter()
        .map(|(key, rank)| AreaTypeDecl {
            key: (*key).into(),
            rank: *rank,
            requires_geometry: Some(true),
        })
        .collect();
    writer
        .declare(
            &[AuthorityDecl {
                key: "census".into(),
                name: "Census".into(),
            }],
            &decls,
            true,
        )
        .unwrap();
    writer.put_sources(&[source()]).unwrap();
}

fn write_area(writer: &mut ReleaseWriter, area_type: &str, code: &str, geometry: Geometry<f64>) {
    writer
        .upsert_areas(&[AreaInput {
            authority_key: "census".into(),
            area_type_key: area_type.into(),
            code: code.into(),
            centroid: None,
            attributes: serde_json::Map::new(),
        }])
        .unwrap();
    let prepared = geogenius::writer::prepare_boundary(&BoundaryInput {
        area_key: format!("census:{area_type}:{code}"),
        geometry,
        source: source_ref(),
        valid_from: None,
        valid_to: None,
        source_properties: serde_json::Map::new(),
    })
    .unwrap();
    writer.put_boundaries(&[prepared]).unwrap();
}

fn relation_rows(
    conn: &mut diesel::SqliteConnection,
) -> Vec<(String, String, String, Option<f64>)> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Text)]
        parent: String,
        #[diesel(sql_type = diesel::sql_types::Text)]
        child: String,
        #[diesel(sql_type = diesel::sql_types::Text)]
        relation_type: String,
        #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Double>)]
        child_coverage: Option<f64>,
    }
    diesel::sql_query(
        "SELECT parent.area_key AS parent, child.area_key AS child, relation.relation_type, relation.child_coverage
         FROM relation
         JOIN area AS parent ON parent.id = relation.parent_area_id
         JOIN area AS child ON child.id = relation.child_area_id
         ORDER BY parent.area_key, child.area_key",
    )
    .load::<Row>(conn)
    .unwrap()
    .into_iter()
    .map(|row| (row.parent, row.child, row.relation_type, row.child_coverage))
    .collect()
}

fn write_national(path: &std::path::Path, scale: f64, seed: u64) -> ReleaseWriter {
    let national = national(scale, seed);
    let mut writer = empty_writer(path);
    let (authorities, types) = national.declarations();
    writer.declare(&authorities, &types, true).unwrap();
    writer.put_sources(&[national.source()]).unwrap();
    let rows = national.areas();
    let areas: Vec<_> = rows.iter().map(|(area, _)| area.clone()).collect();
    writer.upsert_areas(&areas).unwrap();
    let prepared: Vec<_> = rows
        .iter()
        .map(|(_, boundary)| geogenius::writer::prepare_boundary(boundary).unwrap())
        .collect();
    writer.put_boundaries(&prepared).unwrap();
    writer
}

#[test]
fn equal_ranks_produce_nothing() {
    let dir = TempDir::new().unwrap();
    let mut writer = empty_writer(&dir.path().join("r1.ggr"));
    declare_types(&mut writer, &[("county", 20)]);
    write_area(&mut writer, "county", "A", rect(0.0, 0.0, 2.0, 2.0));
    write_area(&mut writer, "county", "B", rect(1.0, 1.0, 3.0, 3.0));
    let stats = rebuild_measured(
        &mut writer,
        &pool(2),
        &RelateOptions::default(),
        &|| false,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(stats.relations_written(), 0);
    assert!(relation_rows(writer.connection()).is_empty());
}

#[test]
fn parent_rank_must_be_lower() {
    let dir = TempDir::new().unwrap();
    let mut writer = empty_writer(&dir.path().join("r1.ggr"));
    declare_types(&mut writer, &[("state", 10), ("county", 20)]);
    write_area(&mut writer, "state", "AA", rect(0.0, 0.0, 4.0, 4.0));
    write_area(&mut writer, "county", "001", rect(1.0, 1.0, 2.0, 2.0));
    rebuild_measured(
        &mut writer,
        &pool(2),
        &RelateOptions::default(),
        &|| false,
        &mut |_| {},
    )
    .unwrap();
    let rows = relation_rows(writer.connection());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, "census:state:AA");
    assert_eq!(rows[0].1, "census:county:001");
}

#[test]
fn rebuild_deletes_measured_and_keeps_asserted() {
    let dir = TempDir::new().unwrap();
    let mut writer = empty_writer(&dir.path().join("r1.ggr"));
    declare_types(&mut writer, &[("state", 10), ("county", 20)]);
    write_area(&mut writer, "state", "AA", rect(0.0, 0.0, 4.0, 4.0));
    write_area(&mut writer, "county", "001", rect(10.0, 10.0, 11.0, 11.0));
    write_area(&mut writer, "county", "002", rect(1.0, 1.0, 2.0, 2.0));
    let parent = id_of(writer.connection(), "census:state:AA");
    let far = id_of(writer.connection(), "census:county:001");
    writer
        .put_measured_relations(&[MeasuredRelation {
            parent_area_id: parent,
            child_area_id: far,
            measurement: geogenius::geom::overlay::Measurement {
                intersection_area_m2: 1.0,
                parent_coverage: 0.1,
                child_coverage: 0.8,
                relation_type: geogenius::geom::overlay::RelationType::MostlyContains,
            },
        }])
        .unwrap();
    writer
        .put_asserted_relations(&[AssertedRelation {
            parent_area_key: "census:state:AA".into(),
            child_area_key: "census:county:001".into(),
            relation_type: geogenius::geom::overlay::RelationType::Overlaps,
        }])
        .unwrap();
    rebuild_measured(
        &mut writer,
        &pool(2),
        &RelateOptions::default(),
        &|| false,
        &mut |_| {},
    )
    .unwrap();
    let rows = relation_rows(writer.connection());
    assert!(rows.iter().any(|row| {
        row.0 == "census:state:AA" && row.1 == "census:county:001" && row.3.is_none()
    }));
    assert!(rows.iter().any(|row| {
        row.0 == "census:state:AA" && row.1 == "census:county:002" && row.3.is_some()
    }));
    assert!(
        !rows
            .iter()
            .any(|row| row.1 == "census:county:001" && row.3.is_some())
    );
}

#[test]
fn result_is_independent_of_thread_count_and_budgets() {
    let dir = TempDir::new().unwrap();
    let mut one = write_national(&dir.path().join("a.ggr"), 0.01, 1);
    let mut eight = write_national(&dir.path().join("b.ggr"), 0.01, 1);
    rebuild_measured(
        &mut one,
        &pool(1),
        &RelateOptions {
            wave_bytes: 64 * 1024,
            chunk_bytes: 16 * 1024,
        },
        &|| false,
        &mut |_| {},
    )
    .unwrap();
    rebuild_measured(
        &mut eight,
        &pool(8),
        &RelateOptions::default(),
        &|| false,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(
        measured_bits(one.connection()),
        measured_bits(eight.connection())
    );
}

#[test]
fn engine_matches_measure_pair_on_scaled_fixture() {
    let dir = TempDir::new().unwrap();
    let mut writer = write_national(&dir.path().join("r1.ggr"), 0.01, 1);
    rebuild_measured(
        &mut writer,
        &pool(4),
        &RelateOptions::default(),
        &|| false,
        &mut |_| {},
    )
    .unwrap();
    let stored = measured_full(writer.connection());
    let geoms = load_geoms(writer.connection());
    let mut expected = BTreeMap::new();
    for (parent_key, parent_rank, parent, parent_area) in &geoms {
        for (child_key, child_rank, child, child_area) in &geoms {
            if parent_rank >= child_rank {
                continue;
            }
            let (measurement, _) = measure_pair(parent, *parent_area, child, *child_area);
            if let Some(measurement) = measurement {
                expected.insert(
                    (parent_key.clone(), child_key.clone()),
                    (
                        measurement.relation_type.as_str().to_string(),
                        measurement.intersection_area_m2,
                        measurement.parent_coverage,
                        measurement.child_coverage,
                    ),
                );
            }
        }
    }
    assert_eq!(stored.len(), expected.len());
    for (pair, measurement) in expected {
        let got = stored.get(&pair).expect("missing pair");
        assert_eq!(got.0, measurement.0);
        assert_eq!(got.1.to_bits(), measurement.1.to_bits());
        assert_eq!(got.2.to_bits(), measurement.2.to_bits());
        assert_eq!(got.3.to_bits(), measurement.3.to_bits());
    }
}

#[test]
fn cancellation_stops_between_waves() {
    let dir = TempDir::new().unwrap();
    let mut writer = write_national(&dir.path().join("r1.ggr"), 0.01, 1);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let err = rebuild_measured(
        &mut writer,
        &pool(2),
        &RelateOptions {
            wave_bytes: 32 * 1024,
            chunk_bytes: 8 * 1024,
        },
        &|| calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0,
        &mut |_| {},
    )
    .unwrap_err();
    assert!(matches!(err, geogenius::Error::Cancelled));
    let rows = relation_rows(writer.connection());
    assert!(!rows.is_empty());
}

#[test]
fn progress_is_reported_per_wave_and_ends_at_total() {
    let dir = TempDir::new().unwrap();
    let mut writer = write_national(&dir.path().join("r1.ggr"), 0.01, 1);
    let mut seen = Vec::new();
    rebuild_measured(
        &mut writer,
        &pool(2),
        &RelateOptions {
            wave_bytes: 64 * 1024,
            chunk_bytes: 16 * 1024,
        },
        &|| false,
        &mut |progress: RelateProgress| seen.push(progress),
    )
    .unwrap();
    assert!(!seen.is_empty());
    let last = seen.last().unwrap();
    assert_eq!(last.parents_done, last.parents_total);
    assert!(last.parents_total > 0);
}

#[test]
fn inflight_bytes_stay_within_the_wave_budget() {
    let dir = TempDir::new().unwrap();
    let mut writer = write_national(&dir.path().join("r1.ggr"), 0.01, 1);
    let wave_bytes = 4 * 1024 * 1024;
    let stats = rebuild_measured(
        &mut writer,
        &pool(2),
        &RelateOptions {
            wave_bytes,
            chunk_bytes: 1024 * 1024,
        },
        &|| false,
        &mut |_| {},
    )
    .unwrap();
    let largest = largest_blob(writer.connection());
    assert!(
        stats.peak_inflight_bytes <= (wave_bytes as u64).max(largest),
        "{} > {}",
        stats.peak_inflight_bytes,
        (wave_bytes as u64).max(largest)
    );
}

#[test]
fn oversized_parent_or_child_travels_alone() {
    let dir = TempDir::new().unwrap();
    let mut writer = empty_writer(&dir.path().join("r1.ggr"));
    declare_types(&mut writer, &[("state", 10), ("county", 20)]);
    write_area(
        &mut writer,
        "state",
        "AA",
        dense_rect(0.0, 0.0, 4.0, 4.0, 400),
    );
    for i in 0..12 {
        let x = 0.2 * f64::from(i);
        write_area(
            &mut writer,
            "county",
            &format!("{i:03}"),
            rect(x, 0.5, x + 0.3, 1.5),
        );
    }
    let wave_bytes = 1024 * 1024;
    let stats = rebuild_measured(
        &mut writer,
        &pool(2),
        &RelateOptions {
            wave_bytes,
            chunk_bytes: 32 * 1024 * 1024,
        },
        &|| false,
        &mut |_| {},
    )
    .unwrap();
    let largest = largest_blob(writer.connection());
    assert!(stats.peak_inflight_bytes <= (wave_bytes as u64).max(largest));

    let mut baseline = empty_writer(&dir.path().join("b.ggr"));
    declare_types(&mut baseline, &[("state", 10), ("county", 20)]);
    write_area(
        &mut baseline,
        "state",
        "AA",
        dense_rect(0.0, 0.0, 4.0, 4.0, 400),
    );
    for i in 0..12 {
        let x = 0.2 * f64::from(i);
        write_area(
            &mut baseline,
            "county",
            &format!("{i:03}"),
            rect(x, 0.5, x + 0.3, 1.5),
        );
    }
    rebuild_measured(
        &mut baseline,
        &pool(2),
        &RelateOptions::default(),
        &|| false,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(
        measured_bits(writer.connection()),
        measured_bits(baseline.connection())
    );

    let mut child_heavy = empty_writer(&dir.path().join("c.ggr"));
    declare_types(&mut child_heavy, &[("state", 10), ("county", 20)]);
    write_area(&mut child_heavy, "state", "AA", rect(0.0, 0.0, 4.0, 4.0));
    write_area(
        &mut child_heavy,
        "county",
        "001",
        dense_rect(1.0, 1.0, 2.0, 2.0, 400),
    );
    let stats = rebuild_measured(
        &mut child_heavy,
        &pool(1),
        &RelateOptions {
            wave_bytes: 2048,
            chunk_bytes: 1024,
        },
        &|| false,
        &mut |_| {},
    )
    .unwrap();
    // The pair exceeds the budget, so it is in flight alone: exactly its two blobs.
    assert_eq!(
        stats.peak_inflight_bytes,
        blob_bytes(child_heavy.connection(), "sum")
    );
    assert_eq!(relation_rows(child_heavy.connection()).len(), 1);
}

#[test]
fn generator_is_deterministic_and_shaped() {
    let left = national(0.01, 1);
    let right = national(0.01, 1);
    assert_eq!(left.layers.len(), 5);
    let counts: Vec<_> = left
        .layers
        .iter()
        .map(|layer| (layer.name, layer.features.len()))
        .collect();
    assert_eq!(
        counts,
        vec![
            ("state", 6),
            ("county", 32),
            ("place", 197),
            ("cdp", 129),
            ("zcta", 338),
        ]
    );
    for (a, b) in left.layers.iter().zip(right.layers.iter()) {
        assert_eq!(a.features.len(), b.features.len());
        for (fa, fb) in a.features.iter().zip(b.features.iter()) {
            assert_eq!(fa.code, fb.code);
            assert_eq!(fa.geometry, fb.geometry);
            for polygon in &fa.geometry.0 {
                use geo::Validation;
                if let Err(errors) = polygon.check_validation() {
                    panic!("{} {} {:?}", a.name, fa.code, errors);
                }
            }
            assert!(!fa.geometry.0.is_empty());
        }
    }
    let state = &left.layers[0];
    for feature in &state.features {
        assert_eq!(feature.code, feature.usps);
        assert_eq!(feature.usps.len(), 2);
    }
    for feature in &left.layers[1].features {
        assert_eq!(feature.code.len(), 5);
        assert!(feature.code.starts_with(&feature.state_fips));
    }
    for layer in &left.layers[2..4] {
        for feature in &layer.features {
            assert_eq!(feature.code.len(), 7);
            assert!(feature.code.starts_with(&feature.state_fips));
        }
    }
    let place_codes: std::collections::BTreeSet<_> = left.layers[2]
        .features
        .iter()
        .map(|feature| feature.code.clone())
        .collect();
    for feature in &left.layers[3].features {
        assert!(!place_codes.contains(&feature.code));
    }
    for feature in &left.layers[4].features {
        assert_eq!(feature.code.len(), 5);
    }
    let source = left.source();
    assert_eq!(source.source_key, "synthetic:national");
    assert_eq!(source.release_key, "v1");
    assert!(source.artifacts.is_empty());
    let _ = SourceInput {
        source_key: source.source_key,
        provider: source.provider,
        license: source.license,
        attribution: source.attribution,
        release_key: source.release_key,
        source_date: source.source_date,
        artifacts: source.artifacts,
    };
    let _ = SourceRef {
        source_key: "synthetic:national".into(),
        release_key: "v1".into(),
    };
}

/// The parts of the plan's workload table that decide how much work a rebuild is.
#[test]
fn generator_has_the_national_shape() {
    use geo::{Contains, Intersects};
    let national = national(0.05, 1);
    let layer = |name: &str| {
        &national
            .layers
            .iter()
            .find(|layer| layer.name == name)
            .unwrap()
            .features
    };
    let bits = |geom: &geo_types::MultiPolygon<f64>| {
        geom.0[0]
            .exterior()
            .0
            .iter()
            .map(|c| (c.x.to_bits(), c.y.to_bits()))
            .collect::<std::collections::BTreeSet<_>>()
    };

    // Counties and ZCTAs each tile their state and reuse its border vertices exactly.
    for name in ["county", "zcta"] {
        for state in layer("state") {
            let tiles: Vec<_> = layer(name)
                .iter()
                .filter(|tile| tile.state_fips == state.state_fips)
                .collect();
            let tiled: f64 = tiles.iter().map(|tile| area_m2(&tile.geometry)).sum();
            let whole = area_m2(&state.geometry);
            assert!(
                (tiled - whole).abs() / whole < 1e-9,
                "{name} {}",
                state.code
            );
            let mut vertices = std::collections::BTreeSet::new();
            for tile in &tiles {
                vertices.extend(bits(&tile.geometry));
            }
            assert!(vertices.is_superset(&bits(&state.geometry)));
        }
    }

    // Places and CDPs: 70 % inside one county, 10 % on its border, 20 % across a border.
    let counties: Vec<_> = layer("county")
        .iter()
        .map(|county| (county, bits(&county.geometry)))
        .collect();
    let (mut inside, mut sharing, mut straddling) = (0, 0, 0);
    let mut per_county = BTreeMap::new();
    for spot in layer("place").iter().chain(layer("cdp")) {
        let vertices = bits(&spot.geometry);
        assert!((20..=400).contains(&vertices.len()), "{}", vertices.len());
        let touched: Vec<_> = counties
            .iter()
            .filter(|(county, _)| county.geometry.intersects(&spot.geometry))
            .collect();
        for (county, _) in &touched {
            *per_county.entry(county.code.clone()).or_insert(0) += 1;
        }
        if touched
            .iter()
            .any(|(_, border)| border.intersection(&vertices).count() >= 2)
        {
            sharing += 1;
        } else if touched.len() == 1 && touched[0].0.geometry.contains(&spot.geometry) {
            inside += 1;
        } else {
            straddling += 1;
        }
    }
    let total = f64::from(inside + sharing + straddling);
    assert!((f64::from(inside) / total - 0.7).abs() < 0.03, "{inside}");
    assert!((f64::from(sharing) / total - 0.1).abs() < 0.03, "{sharing}");
    assert!(
        (f64::from(straddling) / total - 0.2).abs() < 0.03,
        "{straddling}"
    );
    // Spread over the counties, not piled on one of them.
    assert_eq!(per_county.len(), counties.len());
    assert!(per_county.values().all(|count| *count <= 30));
}

#[test]
fn full_scale_states_have_the_planned_vertex_counts() {
    let national = national(1.0, 1);
    let counts: Vec<_> = national.layers.iter().map(|l| l.features.len()).collect();
    assert_eq!(counts, [56, 3235, 19733, 12896, 33791]);
    for state in &national.layers[0].features {
        let vertices = state.geometry.0[0].exterior().0.len() - 1;
        assert!((20_000..=100_000).contains(&vertices), "{vertices}");
        assert!(geo::Validation::is_valid(&state.geometry), "{}", state.code);
    }
}

/// Many parents, each smaller than what is left of the wave until its child is loaded.
#[test]
fn peak_counts_every_blob_and_never_passes_the_budget() {
    let dir = TempDir::new().unwrap();
    let mut writer = empty_writer(&dir.path().join("r1.ggr"));
    declare_types(&mut writer, &[("state", 10), ("county", 20)]);
    for i in 0..6 {
        let x = 5.0 * f64::from(i);
        let state = dense_rect(x, 0.0, x + 4.0, 4.0, 90);
        write_area(&mut writer, "state", &format!("S{i}"), state);
        let county = dense_rect(x + 1.0, 1.0, x + 2.0, 2.0, 120);
        write_area(&mut writer, "county", &format!("{i:03}"), county);
    }
    let all = blob_bytes(writer.connection(), "sum");
    let pair = all / 6;
    let mut peak = |wave_bytes: u64| {
        rebuild_measured(
            &mut writer,
            &pool(2),
            &RelateOptions {
                wave_bytes: wave_bytes as usize,
                chunk_bytes: 1024 * 1024,
            },
            &|| false,
            &mut |_| {},
        )
        .unwrap()
        .peak_inflight_bytes
    };
    assert_eq!(peak(all), all);
    assert_eq!(peak(all - 1), 5 * pair);
    assert_eq!(peak(pair + pair / 2), pair);
}

trait StatsExt {
    fn relations_written(&self) -> u64;
}

impl StatsExt for geogenius::relate::RelateStats {
    fn relations_written(&self) -> u64 {
        self.contains + self.mostly_contains + self.overlaps
    }
}

fn id_of(conn: &mut diesel::SqliteConnection, key: &str) -> i64 {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        v: i64,
    }
    diesel::sql_query("SELECT id AS v FROM area WHERE area_key = ?")
        .bind::<diesel::sql_types::Text, _>(key)
        .load::<Row>(conn)
        .unwrap()
        .remove(0)
        .v
}

fn measured_bits(
    conn: &mut diesel::SqliteConnection,
) -> Vec<(String, String, String, u64, u64, u64)> {
    measured_full(conn)
        .into_iter()
        .map(|((parent, child), (kind, a, b, c))| {
            (parent, child, kind, a.to_bits(), b.to_bits(), c.to_bits())
        })
        .collect()
}

fn measured_full(
    conn: &mut diesel::SqliteConnection,
) -> BTreeMap<(String, String), (String, f64, f64, f64)> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Text)]
        parent: String,
        #[diesel(sql_type = diesel::sql_types::Text)]
        child: String,
        #[diesel(sql_type = diesel::sql_types::Text)]
        relation_type: String,
        #[diesel(sql_type = diesel::sql_types::Double)]
        intersection_area_m2: f64,
        #[diesel(sql_type = diesel::sql_types::Double)]
        parent_coverage: f64,
        #[diesel(sql_type = diesel::sql_types::Double)]
        child_coverage: f64,
    }
    diesel::sql_query(
        "SELECT parent.area_key AS parent, child.area_key AS child, relation.relation_type,
                relation.intersection_area_m2, relation.parent_coverage, relation.child_coverage
         FROM relation
         JOIN area AS parent ON parent.id = relation.parent_area_id
         JOIN area AS child ON child.id = relation.child_area_id
         WHERE relation.intersection_area_m2 IS NOT NULL
         ORDER BY parent.area_key, child.area_key",
    )
    .load::<Row>(conn)
    .unwrap()
    .into_iter()
    .map(|row| {
        (
            (row.parent, row.child),
            (
                row.relation_type,
                row.intersection_area_m2,
                row.parent_coverage,
                row.child_coverage,
            ),
        )
    })
    .collect()
}

fn load_geoms(
    conn: &mut diesel::SqliteConnection,
) -> Vec<(String, i32, geo_types::MultiPolygon<f64>, f64)> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Text)]
        area_key: String,
        #[diesel(sql_type = diesel::sql_types::Integer)]
        rank: i32,
        #[diesel(sql_type = diesel::sql_types::Binary)]
        geom: Vec<u8>,
        #[diesel(sql_type = diesel::sql_types::Double)]
        area_m2: f64,
    }
    diesel::sql_query(
        "SELECT area.area_key, area_type.rank, boundary.geom, boundary.area_m2
         FROM boundary
         JOIN area ON area.id = boundary.area_id
         JOIN area_type ON area_type.id = area.area_type_id
         WHERE boundary.display_tier = 0
         ORDER BY area.area_key",
    )
    .load::<Row>(conn)
    .unwrap()
    .into_iter()
    .map(|row| {
        (
            row.area_key,
            row.rank,
            decode(&row.geom).unwrap(),
            row.area_m2,
        )
    })
    .collect()
}

fn blob_bytes(conn: &mut diesel::SqliteConnection, function: &str) -> u64 {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        v: i64,
    }
    diesel::sql_query(format!(
        "SELECT {function}(length(geom)) AS v FROM boundary"
    ))
    .load::<Row>(conn)
    .unwrap()
    .remove(0)
    .v as u64
}

fn largest_blob(conn: &mut diesel::SqliteConnection) -> u64 {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        v: i64,
    }
    let parent = diesel::sql_query("SELECT coalesce(max(length(geom)), 0) AS v FROM boundary")
        .load::<Row>(conn)
        .unwrap()
        .remove(0)
        .v as u64;
    parent + parent
}

fn dense_rect(min_x: f64, min_y: f64, max_x: f64, max_y: f64, steps: usize) -> Geometry<f64> {
    let mut coords = Vec::new();
    for i in 0..steps {
        let t = i as f64 / steps as f64;
        coords.push(Coord {
            x: min_x + (max_x - min_x) * t,
            y: min_y,
        });
    }
    for i in 0..steps {
        let t = i as f64 / steps as f64;
        coords.push(Coord {
            x: max_x,
            y: min_y + (max_y - min_y) * t,
        });
    }
    for i in 0..steps {
        let t = i as f64 / steps as f64;
        coords.push(Coord {
            x: max_x - (max_x - min_x) * t,
            y: max_y,
        });
    }
    for i in 0..steps {
        let t = i as f64 / steps as f64;
        coords.push(Coord {
            x: min_x,
            y: max_y - (max_y - min_y) * t,
        });
    }
    coords.push(coords[0]);
    Geometry::Polygon(Polygon::new(LineString(coords), Vec::new()))
}

fn _use_area_m2(geom: &geo_types::MultiPolygon<f64>) -> f64 {
    area_m2(geom)
}
