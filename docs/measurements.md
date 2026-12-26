# Measurements

Machine for every local number below, unless a later section names another:

- CPU: Intel(R) Xeon(R) Processor, 4 cores, 4 threads
- Memory: 15 GiB
- OS: Ubuntu 24.04.5 LTS, Linux 6.12.120 x86_64

## Task 1

Local checks on this machine, Rust 1.97.0:

| Check | Result |
|---|---|
| `cargo test -p geogenius` | pass (5 URI unit tests, 9 capability tests) |
| `cargo test -p geogenius --no-default-features` against system SQLite | pass; system SQLite 3.45.1 |
| `cargo build -p geogenius --no-default-features` | pass |
| host-a `cargo run` / `cargo test` | pass; printed SQLite 3.53.2; one `libsqlite3-sys` 0.38.2; Diesel 2.4.1 |
| host-b `cargo run` / `cargo test` | pass; printed SQLite 3.53.2; one `libsqlite3-sys` 0.38.2; Diesel 2.4.0 |
| `fallible_nullable_custom_function_in_rtree_join` on Diesel 2.4.1 and 2.4.0 | pass on both |
| `schema_qualified_table_macro_reads_attached_db` on Diesel 2.4.1 and 2.4.0 | pass on both |
| workspace resolution of `libsqlite3-sys` | 0.40.0 (inside `>=0.38.2, <0.41`) |
| `cargo test -p geogenius --target x86_64-unknown-linux-musl` | pass |
| `cargo build -p geogenius --no-default-features --target wasm32-unknown-unknown` | pass locally |
| `cargo fmt --check` and clippy `-D warnings` | pass |

Windows and macOS: not yet confirmed on Windows/macOS. The `windows_drive_path` and `verbatim_drive_path` tests have not run here.

`detach_fails_inside_a_transaction_that_read_the_database`: `DETACH` failed while the transaction that had read `geo.area` was open, and succeeded after `COMMIT`.

## Task 2

Local checks on this machine, Rust 1.97.0:

| Check | Result |
|---|---|
| `cargo test -p geogenius --test store_open --test locks` | pass (12 store tests, 10 lock tests) |
| `cargo test -p geogenius` default features | pass |
| `cargo test -p geogenius --no-default-features` | pass |
| `cargo test -p geogenius --no-default-features --features import` | pass |
| `cargo fmt --check` and clippy `-D warnings` | pass |
| `cargo build -p geogenius --no-default-features --target wasm32-unknown-unknown` | pass locally; uuid uses the `js` feature on wasm32 |
| `cargo test -p geogenius --target x86_64-unknown-linux-musl` | pass |

`deleting_a_file_another_connection_has_open` on Linux: `remove_file` succeeded while another connection had the release file open, and that connection still read the row.

A parallel `cargo test` can observe a lock as still held for a few milliseconds after the holder drops it, because another test's `fork` copies the lock descriptor until `exec`. The lock tests wait up to 2 s for the lock to become free after release. 40 parallel repeats of `locks` passed after that wait.

Windows and macOS: not yet confirmed on Windows/macOS. Lock behaviour and the delete test have not run here on those systems.

## Task 3

Local checks on this machine, Rust 1.97.0:

| Check | Result |
|---|---|
| `cargo test -p geogenius --test golden_format` | pass |
| `cargo test -p geogenius --features tier-b --test golden_postgis` | fail, as required while tier B is absent: `tier B not recorded: run conformance/record.sql` |
| Independent GeographicLib check of the published constants | equator degree 111319.49079327357 m; meridian quadrant 10001965.729312724 m; pole to pole 20003931.458625447 m; one-degree square 12308778361.469452 m²; antimeridian band 24619443759.277206 m² |

Tier B was not recorded. This environment has no PostgreSQL, PostGIS, or Docker, and Docker was not installed. Step 5 stays open for the owner. No result is claimed to agree with PostGIS.

Windows and macOS: not yet confirmed on Windows/macOS.

## Task 4

Local checks on this machine, Rust 1.97.0:

| Check | Result |
|---|---|
| `cargo test -p geogenius --test geom_prepare --test geom_covers` | pass |
| `cargo test --workspace` | pass |
| clippy `-D warnings` and `cargo fmt --check` | pass |
| wasm32 build | pass |

`display_geometry_repaired_after_rounding`: the Broadmoor precondition held. The accepted geometry was marked repaired, `round6` of the canonical geometry was invalid, `display_repaired` was true, and the display geometry was valid. The second fixture was not needed.

Tier B `covers.json` and `display.json` comparisons are written and still fail with `tier B not recorded: run conformance/record.sql`.

Windows and macOS: not yet confirmed on Windows/macOS.

## Task 5

Local checks on this machine, Rust 1.97.0:

| Check | Result |
|---|---|
| `cargo test -p geogenius --test geom_envelope --test geom_geodesic` | pass (12 envelope tests, 11 geodesic tests) |
| `cargo test --workspace` | pass |
| clippy `-D warnings` and `cargo fmt --check` | pass |
| wasm32 build, `--no-default-features` | pass |
| `cargo test -p geogenius --features tier-b --test golden_postgis` | fail, as required while tier B is absent: `tier B not recorded: run conformance/record.sql` |

Closest-point path: `geo::HaversineClosestPoint` per ring, candidates compared by haversine distance. The great-circle fallback was not used. Worst error of `closest_point_matches_a_spherical_oracle` against the 1 m slerp oracle: 0.0000000003396962711121887 m.

`distance.json` and `area.json` comparison bodies are written. They still fail until tier B is recorded. No result is claimed to agree with PostGIS.

Windows and macOS: not yet confirmed on Windows/macOS.

## Task 6

Local checks on this machine, Rust 1.97.0:

| Check | Result |
|---|---|
| `cargo test -p geogenius --test geom_overlay` | pass (17 tests) |
| `cargo test --workspace` | pass |
| clippy `-D warnings` and `cargo fmt --check` | pass |
| wasm32 build, `--no-default-features` | pass |

The 64-bit `i_overlay` 9.5.0 engine was driven as the plan describes. `golden_overlay_cases` and `intersection_keeps_collinear_vertices` passed. No `BooleanOps` fallback was used.

Covered example: path `Covered`, child coverage exactly 1. `measure_by_overlay` child coverage was 0.9576510428146944.

`classification.json` case `coverage-below-0.999` is the decimal `0.9989999999999999`. `serde_json`'s default float parser reads that token as `0.999`. The test parses the raw token with Rust's `f64` parser, which yields the largest `f64` below `0.999`. The golden file was not changed.

`intersection.json` comparison body is written and still fails until tier B is recorded. No result is claimed to agree with PostGIS.

Windows and macOS: not yet confirmed on Windows/macOS.

## Task 7

Local checks on this machine, Rust 1.97.0:

| Check | Result |
|---|---|
| `cargo test -p geogenius --test trigram_golden --lib` | pass |
| `cargo test --workspace` | pass |
| clippy `-D warnings` and `cargo fmt --check` | pass |
| wasm32 build, `--no-default-features` | pass |
| `similarity("word", "two words")` | 4/11 |

`similarity.json` comparison body is written and still fails until tier B is recorded. No result is claimed to agree with PostGIS or pg_trgm beyond tier A.

Windows and macOS: not yet confirmed on Windows/macOS.

## Task 8

Local checks on this machine, Rust 1.97.0:

| Check | Result |
|---|---|
| `cargo test -p geogenius --test writer_areas` | pass (20 tests) |
| `cargo test --workspace` | pass |
| clippy `-D warnings` and `cargo fmt --check` | pass |
| wasm32 build, `--no-default-features` | pass |

Official name follows `SQL1:2029-2052`: official names only, unlocalized names before localized ones, then locale, then name. The nine cases of `test_official_name.sql` passed on two release files.

Windows and macOS: not yet confirmed on Windows/macOS.

## Task 9

Local checks on this machine, Rust 1.97.0:

| Check | Result |
|---|---|
| `cargo test -p geogenius --test writer_boundaries --test writer_relations` | pass (15 boundary tests, 8 relation tests) |
| `cargo test --workspace` | pass |
| `cargo test -p geogenius --no-default-features` | pass |
| clippy `-D warnings` and `cargo fmt --check` | pass |
| wasm32 build, `--no-default-features` | pass |
| `cargo test -p geogenius --target x86_64-unknown-linux-musl` | pass |

A given centroid is indexed in `centroid_rtree` only while the area has no boundary. Writing the boundary removes that row, and a later area upsert does not restore it.

Windows and macOS: not yet confirmed on Windows/macOS.

## Task 10

Local checks on this machine, Rust 1.97.0:

| Check | Result |
|---|---|
| `cargo test -p geogenius --test verify --test finalize --test digest_pin --lib` | pass (16 verify tests, 7 finalize tests, 2 digest pins, 2 finalize sync unit tests) |
| `cargo test --workspace` | pass |
| `cargo test -p geogenius --no-default-features` | pass |
| clippy `-D warnings` and `cargo fmt --check` | pass |
| wasm32 build, `--no-default-features` | pass |
| `cargo test -p geogenius --target x86_64-unknown-linux-musl` | pass |

Fixture digest: `dc5e1500c7195d4e5c02f6c3189786d08ec0e690be702dc84cfd3b8c7924ed59`.

Pinned areas (m²): 12308778361.469452, 24619443759.277206, 909307475358.5195, 12308778361.469452, 49238887518.55441, 3029449268.394951, 7892061583.206543, 12254063684.87748, 12144824143.115921, 11548563398.867828.

Pinned distances (m): 0, 222630.55747958372, 62402.98527822008, 0, 156876.14940188665, 54785.80602572494, 111139.12522889776, 110563.45239796286, 110635.84878215777, 104312.05248932177.

The digest pin and the Windows sync path are not yet confirmed on Windows/macOS.

`sha2` 0.11 was added because the structural digest needs SHA-256 and the crate was not already in the lockfile.

## Task 11

### Full-scale rebuild

The full-scale `national(1.0, 1)` rebuild meets both limits.

| Measurement | Result | Limit |
|---|---|---|
| Rebuild wall time | 26.3 s | 48 min |
| Peak resident memory of the benchmark executable, setup included | 2,290,647,040 bytes (2.29 GB) | 4 GB |
| Peak memory footprint as macOS reports it, setup included | 2,660,043,104 bytes (2.66 GB) | 4 GB |
| Setup time, reported separately | 25.7 s | none |

Machine: Apple M5, 10 cores, 32 GiB, macOS 26.6.1, Rust 1.97.0, 10 threads. Memory is from `/usr/bin/time -l` on the executable, not from cargo. The one-minute load average was 31.04 when the run started. The Postgres figure of 48 minutes was taken on a different, 8 GB machine with real data, so the two times are not a like-for-like comparison.

| `RelateStats` | Scale 0.02 | Scale 0.1 | Scale 1 |
|---|---|---|---|
| `parents` | 1405 | 7022 | 69711 |
| `pairs` | 5323 | 27565 | 238810 |
| `no_interior_contact` | 858 | 5246 | 16605 |
| `covered` | 2322 | 11595 | 113740 |
| `overlaid` | 2143 | 10724 | 108465 |
| `retried` | 0 | 0 | 0 |
| `unresolved` | 0 | 0 | 0 |
| `zero_area` | 0 | 0 | 0 |
| `contains` | 2347 | 11713 | 113740 |
| `mostly_contains` | 377 | 1899 | 20926 |
| `overlaps` | 1741 | 8707 | 87539 |
| `near_threshold` | 0 | 0 | 0 |
| `peak_inflight_bytes` | 23508712 | 185025840 | 268433890 |

Limits of this measurement:

- The synthetic data gives 222,205 measured relations. The production import gave 371,260: 267,300 `contains`, 15,469 `mostly_contains` and 88,491 `overlaps`. `overlaps` is close, `contains` is less than half. Real data will do more covered pairs than this run did.
- The overlay time share was not measured. The plan asks for it only on a miss.
- `candidates` in `src/relate.rs` finds children with a linear scan over boxes read from `boundary_rtree`, not with an rtree query as plan 1 describes. The scan is quadratic in the number of boundaries. Its share of the time was not measured.

### Speed-up

Approved by the owner after the first measurement. `measure_with` asked `geo` for `parent.covers(child)` after it had already computed the relation matrix. For these types `covers` is defined as `relate(..).is_covers()`, and that second relate did not use the prepared parent. The engine now reads `is_covers()` from the matrix it has.

The engine before and after the change wrote the same rows at scales 0.02, 0.1 and 1: the same pairs, the same classes, and areas and coverages equal to the bit (222,205 relations at scale 1). At scale 1 the rebuild took 305.6 s before and 27.2 s after, one after the other on the same machine. An earlier run of the old engine, on the same machine under heavy load from other programs, took 655.3 s.

### Generator correction

The first full-scale attempt, on the cloud machine, was stopped after 1:16:17 while still in setup. The cause was `testing::synth::national`, not the relation engine. It did not match the workload table in plan 1:

- Every place and CDP of a state was put on that state's first county.
- ZCTAs were separate 5-point rectangles. They did not tile their state.
- Counties were cut from the state with an overlay, and did not cover the parts of the state outside its nominal rectangle.
- At larger scales, state borders crossed themselves and had to be repaired, which was the slow part and broke the shared borders.

The generator now builds the shapes directly from shared border lines. `generator_has_the_national_shape` and `full_scale_states_have_the_planned_vertex_counts` in `tests/relate.rs` check the workload table. The first of them fails on the old generator. No number measured with the old generator is used here.

## CI

Run https://github.com/AppraisalCraft/GeoGeniusRust/actions/runs/51965135999 on commit `77e733e` passed on Linux x86_64, Linux arm64, Windows, macOS arm64 and macOS x86_64, and in the musl, system SQLite, host compatibility, wasm32 and lint jobs. This replaces every "not yet confirmed on Windows/macOS" note above for the code of Tasks 1–11 at that commit. The generator correction is newer than that commit.

`golden-postgis` failed in that run because tier B was not recorded yet. It has since been recorded, and the job now blocks.

## PostGIS comparison (Task 3 Step 5)

Tier B was recorded on 2026-12-26 from PostGIS 3.5.2; `conformance/golden/README.md` has the versions and the three cases that differ on purpose. All six comparisons pass on macOS arm64: distance (57 cases), area (5), intersection (28), containment (60), similarity (60) and display geometry (2).

`conformance/record.sql` had never been run and failed on two `UNION`s with different columns. Both are fixed, and the 16 `shift-` pairs now record coverages.

The display comparison first failed at 1.0075e-6 degrees against a limit of 1e-6. The limit was wrong: `round6` and `ST_QuantizeCoordinates` each move a coordinate by up to 5e-7, in different directions. Over 300,000 random points the two were up to 1.33e-6 apart. The limit is now √2 × 1e-6.
