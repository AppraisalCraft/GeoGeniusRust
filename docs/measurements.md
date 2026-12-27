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

Windows and macOS: confirmed later by CI, see [CI](#ci).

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

Windows and macOS: confirmed later by CI, see [CI](#ci).

## Task 3

Local checks on this machine, Rust 1.97.0:

| Check | Result |
|---|---|
| `cargo test -p geogenius --test golden_format` | pass |
| `cargo test -p geogenius --features tier-b --test golden_postgis` | fail, as required while tier B is absent: `tier B not recorded: run conformance/record.sql` |
| Independent GeographicLib check of the published constants | equator degree 111319.49079327357 m; meridian quadrant 10001965.729312724 m; pole to pole 20003931.458625447 m; one-degree square 12308778361.469452 m²; antimeridian band 24619443759.277206 m² |

Tier B was not recorded. This environment has no PostgreSQL, PostGIS, or Docker, and Docker was not installed. Step 5 stays open for the owner. No result is claimed to agree with PostGIS.

Windows and macOS: confirmed later by CI, see [CI](#ci).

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

Windows and macOS: confirmed later by CI, see [CI](#ci).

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

Windows and macOS: confirmed later by CI, see [CI](#ci).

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

Windows and macOS: confirmed later by CI, see [CI](#ci).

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

Windows and macOS: confirmed later by CI, see [CI](#ci).

## Task 8

Local checks on this machine, Rust 1.97.0:

| Check | Result |
|---|---|
| `cargo test -p geogenius --test writer_areas` | pass (20 tests) |
| `cargo test --workspace` | pass |
| clippy `-D warnings` and `cargo fmt --check` | pass |
| wasm32 build, `--no-default-features` | pass |

Official name follows `SQL1:2029-2052`: official names only, unlocalized names before localized ones, then locale, then name. The nine cases of `test_official_name.sql` passed on two release files.

Windows and macOS: confirmed later by CI, see [CI](#ci).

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

Windows and macOS: confirmed later by CI, see [CI](#ci).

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

The digest pin and the Windows sync path were confirmed later by CI, see [CI](#ci).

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

Run https://github.com/AppraisalCraft/GeoGeniusRust/actions/runs/51965135999 on commit `77e733e` passed on Linux x86_64, Linux arm64, Windows, macOS arm64 and macOS x86_64, and in the musl, system SQLite, host compatibility, wasm32 and lint jobs. It covers the code of Tasks 1–11 at that commit. The generator correction is newer than that commit.

`golden-postgis` failed in that run because tier B was not recorded yet. It has since been recorded, and the job now blocks.

## PostGIS comparison (Task 3 Step 5)

Tier B was recorded on 2026-12-26 from PostGIS 3.5.2; `conformance/golden/README.md` has the versions and the three cases that differ on purpose. All six comparisons pass on macOS arm64: distance (57 cases), area (5), intersection (28), containment (60), similarity (60) and display geometry (2).

`conformance/record.sql` had never been run and failed on two `UNION`s with different columns. Both are fixed, and the 16 `shift-` pairs now record coverages.

The display comparison first failed at 1.0075e-6 degrees against a limit of 1e-6. The limit was wrong: `round6` and `ST_QuantizeCoordinates` each move a coordinate by up to 5e-7, in different directions. Over 300,000 random points the two were up to 1.33e-6 apart. The limit is now √2 × 1e-6.

# Plan 2

## Reads at full scale (Task 12)

`cargo bench -p geogenius --features test-support --bench read`: `national(1.0, 1)` plus 150,000 areas with only a centroid, 219,711 areas and 69,711 boundaries in all, each with a name and a code. Machine: Apple M5, 10 cores, 32 GiB, macOS 26.6.1, Rust 1.97.0.

Other programs were compiling on the machine during the measurements, and the times follow the load. The table has the run with the least load (one-minute average 8 at the start, 5 at the end) and the one with the most (11 to 20). They are the same reads of the same data.

| Measurement | Least load | Most load | Limit |
|---|---|---|---|
| `areas_for_point`, median | 0.60 ms | 1.03 ms | none |
| `areas_for_point`, 99th percentile | 1.97 ms | 3.09 ms | 5 ms |
| Join of 10,000 host rows (spec 9.3) | 3.09 s | 10.42 s | 10 s |
| Join of 100,000 host rows | 31.9 s | not finished | none |
| `areas_near`, 1 km, median and 99th percentile | 0.72 and 7.1 ms | 1.20 and 11.3 ms | none |
| `areas_near`, 25 km, median and 99th percentile | 2.4 and 14.4 ms | 3.9 and 24.2 ms | none |
| `areas_by_code`, median and 99th percentile | 0.02 and 0.12 ms | 0.02 and 0.35 ms | none |
| `Catalog::snapshot()` | 1.4 ms | 1.5 ms | none |
| `finish_run`, inspection of the file included | 7.8 s | 12.6 s | none |
| Release file | 1,020 MiB | the same | none |
| Resident memory after the run | 58 MiB | not finished | none |

A third run, with a load in between, had a 99th percentile of 6.49 ms for `areas_for_point` and took 8.30 s for the 10,000-row join.

- **The speed-ups of spec 8.2 were not added.** The least disturbed run is well inside both limits. The other two each pass one of them, so the margin is not large on a busy machine. The numbers should be taken again on an idle one.
- `finish_run` spends its time reading the file, before its registry transaction begins. The transaction was too short to tell from the variation of that reading: `finish_run` and the same inspection on its own differed by -2.5 s to 0.6 s. That is below the 5 s limit.
- 46 synthetic states have 50,000 vertices or more; the generator stops just short of 100,000. In the most loaded run points in those had a 99th percentile of 3.19 ms, and points elsewhere 2.62 ms.
- `search_areas` is the slowest read: a median of 151 ms and a 99th percentile of 280 ms in the least loaded run. There is no limit for it. The 219,711 synthetic names are made of 24 words and 8 endings, so a query shares trigrams with far more of them than it would with real names; measure it again on real data. Letting SQLite leave out the names that share too few trigrams was tried and not kept: at scale 0.2, side by side, the median went from 33.5 ms to 32.1 ms.

### What the measurements found

- The join as the spec first wrote it, with plain `JOIN`, let SQLite choose the order. It tested every boundary against every row: 7.35 s for 1,000 rows and 3,512 boundaries, against 0.02 s with `CROSS JOIN`. The spec, the documentation of `with_attached` and both host programs now use `CROSS JOIN`, and `the_join_searches_the_rtree_once_per_row` checks the plan.
- `put_names` read every name in the release for each area it touched, because no index served its query. Writing 219,711 names had not finished after nine minutes; now the whole setup takes under two. `choosing_an_official_name_never_scans_every_name` checks the plan.

## Query-only build

`cargo test -p geogenius --no-default-features --features bundled` passes. `cargo tree` for the same features, without dev-dependencies, has no `tokio`, `rayon` or `reqwest`. The wasm32 build without default features passes; nothing has been run on wasm32.

Both host programs (Diesel 2.4.1 and 2.4.0) build a release, join it with their own tables in three ways, and agree with the Rust API.

# Plan 3

## An import of national shape (Task 13)

`cargo run --release -p geogenius-us-providers --example national -- generate <dir> 1`, then `-- import <dir>`: shapefiles made from `national(1.0, 1)` (one `state`, one `county`, one `zcta` and 56 `place_<ss>` archives with 69,711 polygons), 109,000 made-up cities and 41,500 made-up ZIPs, 348 MB of files in all, already in the cache. Not published, default options, 10 threads. Machine: Apple M5, 10 cores, 32 GiB, macOS 26.6.1, Rust 1.97.0.

**Other programs kept the machine busy throughout**, with a one-minute load average between 22 and 46. The times are therefore upper bounds, and differ by up to a factor of two between equal runs. Take them again on an idle machine before comparing them with anything.

| | Elixir, real data, 8 GB machine | Rust, synthetic data, before | after |
|---|---|---|---|
| Total | 76 min | 220 s | 126 s |
| Downloading (copies from the cache) | | 0.4 s | 0.6 s |
| Staging, 220,211 rows | | 5.2 s | 7.9 s |
| Normalizing | | 77.8 s | 36.8 s |
| Relating | 48 min | 96.7 s | 50.7 s |
| Indexing | | 2.2 s | 0.7 s |
| Verifying, and finishing the run | | 37.7 s | 29.3 s |
| Transaction of `finish_run` | | 0.09 s | 0.16 s |
| Peak resident memory | about 807 MB | 716 MiB | 716 MiB |
| Largest work directory | about 2.7 GB | 1,005 MiB | 1,021 MiB |
| Release file | | 1,077 MiB | 1,077 MiB |

The two columns for Rust are the same import before and after the change below. In rows per second, the later run staged about 28,000 and normalized about 6,000. The data and the machines differ from those of the Elixir run, so the first column only shows the scale.

`RelateStats`: 69,711 parents, 238,810 pairs, 16,605 without interior contact, 113,740 covered, 108,465 overlaid, none retried or unresolved; 113,740 `contains`, 20,926 `mostly_contains`, 87,539 `overlaps`. These are the 222,205 relations that plan 1 measured. Another 301,000 were asserted.

Against the limits of the plan:

- Total time, peak memory (limit 2 GB) and the finishing transaction (limit 5 s) are far inside theirs.
- `relating` took 96.7 s, and plan 1's benchmark of the same rebuild (27.2 s when it was recorded) took 89.9 s right after it, under the same load. That is 8 % more, and the import also wrote the asserted relations. No miss (limit 25 %).
- Memory, half scale against full scale: the peak was 191 to 208 MiB against 343 to 361 MiB in normalizing, and 504 to 553 MiB against 710 to 716 MiB in relating. **So the peaks do grow with the scale, and why was not measured.** In some runs memory fell back to 36 to 86 MiB by the end of these phases, which speaks against something being kept for each row. The generator also gives states more vertices at a larger scale, so the largest shapes, and what their overlays need, grow too. That is the likely cause and is not proven.

### The limits hold

At scale 0.5 with `page_bytes`, `emit.bytes`, `relate.wave_bytes` and `relate.chunk_bytes` divided by 8, the structural digest is the same as with the defaults.

| Counter | Default limit | Peak, scale 1 | Limit / 8 | Peak, scale 0.5 |
|---|---|---|---|---|
| Bytes buffered by a staging sink | 16,777,216 | 16,301,962 | 2,097,152 | 2,097,119 |
| Bytes of a relation wave | 268,435,456 | 268,433,890 | 33,554,432 | 33,553,174 |

Peak resident memory was 273 MiB, against 566 MiB with the default limits.

### What the measurement found

While normalizing, SQLite spent much of its time parsing: `diesel::sql_query` prepares its statement again on every call, and the writer has several statements for each row. `src/store/cached.rs` is a raw query that Diesel's own statement cache accepts, and the writer and the staging file now use it. The structural digests at both scales are the same as before.

# Plan 4

## The real neighborhood archives (Task 6)

`cargo test --release -p geogenius-us-providers --test network_neighborhoods -- --ignored --nocapture`: the 42 public Zillow archives of 2018 (20,782,724 bytes), downloaded over HTTPS, imported and published. Machine: Apple M5, 10 cores, 32 GiB, macOS 26.6.1, Rust 1.97.0.

| Measurement | Run 1 | Run 2 |
|---|---|---|
| Time, downloads included | 26.3 s | 48.7 s |
| One-minute load average at the start | 5 to 6 | 8.3 |
| Peak resident memory | 71.9 MB | not measured |

The time is mostly that of the downloads, two at a time: from the cache the same import took 3.06 s with the release build of the command.

| | |
|---|---|
| Digests that matched | 42 of 42 |
| Records staged, skipped | 16,458 and 0 |
| Areas, each with a boundary | 16,371 |
| `repaired` | 25 |
| `display_repaired` | 2 |
| `display_fallback` | 0 |

- 84 neighborhoods that cross a county line have a record for each county, with the same shape. That is why there are 87 more records than areas. Such an area keeps the codes of all its counties.
- Region 275963 (West End, Augusta), whose shape failed the first import by the Elixir version, and region 250149 (Broadmoor, Seattle) have valid display shapes, and a point read at their centroids finds them.
- With the command, every kind of `geogenius query` on this release answered in about 10 ms or less, start of the process included. The hierarchy reads find nothing, because the collection has one area type.

## The real SimpleMaps files

The free ("Basic") files, from the cache, with the release build of the command: US ZIP codes 1.95.1 (33,782 records) and US cities 1.94 (31,257 records). Same machine. The files are not in the repository.

- As downloaded, the import fails at the first city: `county_fips 36081 is not among county_fips_all []`. The free cities file has no `county_fips_all`. The ZIP codes file has every column.
- With a copy of the cities file that has `county_fips` as its only `county_fips_all`, the import took 10.8 s and 118 MB: 65,039 records staged, 68,328 areas, 156,992 asserted relations, published.
- Texas has 254 counties and 1,836 cities two levels down. ZIP 78701 is below Travis County and Texas. `san fransisco` finds San Francisco first. The slowest query took 0.11 s, start of the process included.

- Since then the free cities file is accepted: a city is `mostly_contains` in its main county.
  Tested with synthetic rows, and with a copy of the full cities file without the two columns
  that the free one lacks, in the import below. The free file itself was not imported again.

## The real Census files

The manifest of a production catalog of the Elixir version: 59 TIGER/Line files of 2025 from the
Census Bureau and the full SimpleMaps files, 852,585,462 bytes. The licensed files are not in the
repository. Same machine, **with other programs running** (one-minute load average 13 to 20).
`cargo run --release -p geogenius-us-providers --example national -- import <dir>`, files cached.

The counts equal those of the Elixir version's production import:

| | |
|---|---|
| Records staged, skipped | 220,333 and 0 |
| Areas written, areas in the release | 535,973 and 220,339 |
| Boundaries; repaired; replaced for drawing | 69,711; 0; 0 |
| Relations in the release | 371,260: 267,300 `contains`, 15,469 `mostly_contains`, 88,491 `overlaps` |
| Release file | 2,911 MiB |

| | Run 1 | Run 2 | Limits / 8 |
|---|---|---|---|
| Total | 336 s | 234 s | 290 s |
| Staging | 21.9 s | 12.1 s | 15.1 s |
| Normalizing | 86.2 s, 197 MiB | 92.2 s, 193 MiB | 80.6 s, 157 MiB |
| Relating | 203.2 s, 495 MiB | 111.0 s, 543 MiB | 166.4 s, 277 MiB |
| Verifying | 21.7 s, 545 MiB | 16.4 s, 485 MiB | 26.0 s, 514 MiB |
| Transaction of `finish_run` | 0.05 s | 0.08 s | 0.11 s |

- The structural digest is the same in all three, and before and after the change below:
  `dbea3f747ed989008b2d6971eafc616156289cd2e89689daa3027c0adc7c41ed`. The largest work directory
  had 3,216 MiB.
- The first import, downloads included, took 330 s. No download was refused.
- `network_census`, a test that is run by hand, imports the 59 public files alone: 278 s,
  downloads included.
- With the shapefile mode `ogr2ogr` the release has the same areas, pairs and types of relations.
  In a seventh of the boundaries, every shape has the same number of points, and coordinates
  differ by up to 2.03e-5 degrees. That is GDAL's shift from NAD83 to WGS 84, which it makes only
  if PROJ's grid files are installed. The relative areas differ by up to 0.00024.
- With the cities file cut down to the columns of the free one, all 109,071 cities are
  `mostly_contains` in their main county, and the 1,378 relations to other counties are missing.

### Checking the file

`inspect_release` read every shape three times, on one thread, and an import called it twice. It
now reads them once, spreads the checks over Rayon's threads, and an import calls it once.

| | Before | After |
|---|---|---|
| Phase `verifying`, real files | 96.0 and 97.6 s | 16.4 and 21.7 s |
| `publish`, real files | 52 s | 21.7 and 41.7 s |

What is left is mostly reading: checking all shapes takes 4.1 s on 10 threads and 33.8 s on one.
Reading through a memory map or with a larger page cache made no clear difference, and was not
kept.

The synthetic import of plan 3 took 73.4 and 54.0 s in this version, with peaks of 1,011 and
981 MiB. **The timings of plans 1 to 3 on this machine may be too high:** for some of that time
a test process that had been left behind used one core. Tests now end such processes themselves.
