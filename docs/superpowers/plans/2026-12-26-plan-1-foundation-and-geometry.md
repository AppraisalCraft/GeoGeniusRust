# GeoGenius Rust Plan 1 of 4 (Foundation, Geometry Kernel, Release Writer) Implementation Plan

> **How to use this plan.** Work through the tasks in order. In each task: write the tests, run them and see them fail, implement, run them and see them pass, stop at the checkpoint. Steps use checkbox (`- [ ]`) syntax for tracking. Nothing here needs a skill, a plugin or a sub-agent; use them if you have them.

**Goal:** A Rust workspace that links inside both host apps' dependency sets, is tested on three operating systems from the first task, and can build, verify and finalize one release file by hand, with every geometry operation checked against reference values that do not come from this code.

**Architecture:** One library crate, `geogenius`, on Diesel/SQLite. Geometry is pure Rust (`geo` 0.34, with `i_overlay`'s 64-bit engine for intersections). The accepted boundary is the only geometric truth: SQLite's R*Tree over geographic envelopes shortlists, and every exact test runs on the stored boundary. A release is one SQLite file written by `ReleaseWriter` and never changed after `finalize`.

**Tech Stack:** Rust 1.97.0 edition 2024; `diesel` 2.4 (`sqlite`); `libsqlite3-sys` `>=0.38.2, <0.41`; `geo` 0.34 (`default-features = false, features = ["spade"]`); `geo-types` 0.7; `i_overlay` 9 (`default-features = false`, the version `geo` resolves); `geographiclib-rs` 0.2.7; `wkb` 0.9; `rayon` 1.12; `sha2` 0.11; `thiserror` 2; `serde`/`serde_json` 1; `uuid` 1; `time` 0.3; dev: `tempfile` 3.27, `proptest` 1.12, `criterion` 0.8.

**Spec:** `docs/superpowers/specs/2026-12-26-geogenius-rust-design.md`. This plan relies on its sections 3, 5, 6, 7.3, 8, 13 and Appendix B; read "How to read the citations" first. Every choice there is settled — section 15 lists defaults the owner may change later, and none is a reason to stop. Plans 2–4 follow one at a time, each after the owner approves the one before.

## Global Constraints

- Rust `1.97.0`, edition `2024`, pinned in `rust-toolchain.toml` with target `wasm32-unknown-unknown` listed.
- Diesel 2.4, never rusqlite. `libsqlite3-sys` requirement is exactly `>=0.38.2, <0.41` — never `=`.
- Feature `bundled` is default and forwards to `libsqlite3-sys/bundled`; `default-features = false` must still build and pass tests against a system SQLite 3.38 or later. Use nothing that needs a newer one.
- `geo = { version = "0.34", default-features = false, features = ["spade"] }`.
- No required C/C++ dependency other than SQLite. No GEOS, PROJ, GDAL, SpatiaLite.
- No derived copy of a boundary (pieces, simplifications, tiles) is ever stored or consulted for an answer.
- License MIT. CompLocker (<https://github.com/AppraisalCraft/CompLocker>, Elastic License 2.0) may be read; never copy code from it.
- **Reference source.** `EX/` in citations is <https://github.com/AppraisalCraft/GeoGeniusElixir> at commit `1ef4a47`. Clone it outside this repository, read-only. `SQL1` is `EX/priv/geo_genius/sql/versions/v01/v01_up.sql`, `SQL2` the `v02` file.
- **Reuse first.** Use the crate the spec's reuse map (section 13) names before writing new code. Where it falls short, extend it here or use another maintained crate inside the same architecture, and say so in the hand-off with the reason. Stop and report only when a step says to.
- **Platforms.** Windows, Linux and macOS are first-class, but the implementing environment is probably Linux only. A check marked **[CI]** is proved only by the workflow from Task 1 running on Windows and macOS. Until a workflow run shows it green, a task's hand-off must say "not yet confirmed on Windows/macOS" — never that it passed.
- **Measurements.** For every measured number, record in `docs/measurements.md` the CPU model, core count, memory, OS and the result. A missed target is reported as a miss with the numbers. Never change a target, tolerance, fixture or assertion to make a result pass.
- **Owner-only steps** are marked **[OWNER]**. Nothing else depends on them; leave them open and list them in the hand-off.
- **Checkpoints.** Each task ends in a self-contained state with its tests passing and a suggested plain message. Whether and when to commit or push is set by the owner's instructions to the implementing agent; this plan never tells you to. No AI attribution and no co-author trailers anywhere.
- No secrets and no real licensed data in fixtures; synthetic rows only. No absolute local paths in any file.

**Test layout, used by every plan.**

- Shared test code lives below `crates/geogenius/tests/support/`; `support/mod.rs` starts with `#![allow(dead_code)]`, because each target uses only part of it. Create each helper module in the first task that needs it, and start a test file with `mod support;` only when it uses one. Task 1's capability tests are self-contained. Every checkpoint also passes the `lint` job's commands.
- A test that needs a second process re-runs its own test binary: `Command::new(std::env::current_exe()).args(["--exact", "child_entry", "--nocapture"])` with the job in the environment variable `GG_CHILD`. Each such test file has `#[test] fn child_entry()`, which returns at once when `GG_CHILD` is unset and otherwise does the named job and creates the file named by `GG_CHILD_READY` when it is ready. There are no helper binaries.
- A test target that needs a feature declares it: `[[test]] name = "..." required-features = ["..."]`. Plain `cargo test` must pass with default features and skip those targets.

## Review Focus

1. **A point exactly on an edge shared by two areas** must be covered by both (Task 4: `point_on_shared_edge_is_covered_by_both`; Task 3 golden `containment.json`).
2. **A polygon that only becomes invalid when rounded to six decimals** must still be stored, with the repair proved to have run (Task 4: `display_geometry_repaired_after_rounding`, `display_falls_back_to_canonical`).
3. **A ring that runs the other way, and a ring whose edges cross the antimeridian,** must measure their own area, not the rest of the planet (Task 5: `winding_never_changes_an_area`, `band_across_the_antimeridian_measures_the_band`).
4. **A long east–west edge** bulges toward the pole, and **an edge crossing ±180** has longitudes that hide it; the stored envelope must contain both or proximity silently loses matches (Task 5: `envelope_contains_great_circle_bulge`, `edge_crossing_the_antimeridian_gets_all_longitudes`).
5. **A sliver of real overlap** a few micrometres wide must not vanish in the overlay, and **a child covered by its parent** must be `contains` with coverage exactly 1 (Task 6: `tiny_real_overlap_is_detected`, `covered_child_is_contains_by_definition`).

---

## File Structure

```
Cargo.toml                                   workspace
rust-toolchain.toml
.github/workflows/ci.yml                     Task 1
crates/geogenius/Cargo.toml
crates/geogenius/src/lib.rs                  module list, re-exports
crates/geogenius/src/uri.rs                  SQLite file URIs (Task 1)
crates/geogenius/src/error.rs                Error, Result, GeometryError
crates/geogenius/src/ids.rs                  RunId, ReleaseId
crates/geogenius/src/keys.rs                 area_key composition, identifier validation
crates/geogenius/src/geom/mod.rs
crates/geogenius/src/geom/wkb.rs             MultiPolygon <-> WKB
crates/geogenius/src/geom/prepare.rs         accept, repair, orient, display, interior point (spec 8.1)
crates/geogenius/src/geom/covers.rs          boundary-inclusive point test (spec 8.2)
crates/geogenius/src/geom/envelope.rs        BBox, geographic envelope, radius boxes (spec 8.3)
crates/geogenius/src/geom/geodesic.rs        area, inverse, closest point, distance (spec 8.3, 8.4)
crates/geogenius/src/geom/overlay.rs         planar intersection, classification, pair measurement (spec 8.4)
crates/geogenius/src/trigram.rs              pg_trgm similarity (spec 8.6)
crates/geogenius/src/store/mod.rs
crates/geogenius/src/store/layout.rs         paths under a root (spec 5.1)
crates/geogenius/src/store/conn.rs           open/create, pragmas, format checks
crates/geogenius/src/store/schema_registry.rs   DDL for registry.db (spec 6.1)
crates/geogenius/src/store/schema_release.rs    DDL for *.ggr (spec 6.2)
crates/geogenius/src/store/lock.rs           shared / exclusive OS locks
crates/geogenius/src/writer/mod.rs           ReleaseWriter, inputs, transaction
crates/geogenius/src/writer/areas.rs         areas, names, codes
crates/geogenius/src/writer/boundaries.rs    boundaries, envelopes, centroids
crates/geogenius/src/writer/relations.rs     asserted and measured relations
crates/geogenius/src/writer/finalize.rs      analyze, journal switch, sync
crates/geogenius/src/verify.rs               verification report, inspect_release, structural digest (spec 7.3, 8.8)
crates/geogenius/src/relate.rs               measured-relation engine (feature `import`)
crates/geogenius/src/testing/synth.rs        national-shape generator (feature `test-support`)
crates/geogenius/tests/                      one file per task, named in each task
crates/geogenius/tests/support/{mod,golden,fixtures,child}.rs
crates/geogenius/benches/relate.rs           Task 11
compat/host-a/{Cargo.toml,src/main.rs}
compat/host-b/{Cargo.toml,src/main.rs}
conformance/golden/*.json                    tier A reference values (Task 3)
conformance/record.sql                       tier B recorder (Task 3)
conformance/golden/postgis/*.json            tier B output, when recorded
docs/measurements.md                         every measured number, per task
```

---

### Task 1: Workspace, host-link proof, and CI on three operating systems

Retires: "can this library be linked into each host at all", the Diesel behaviours the design leans on, and "nothing is checked on Windows or macOS".

**Files:**
- Create: `Cargo.toml`, `rust-toolchain.toml`, `crates/geogenius/Cargo.toml`, `crates/geogenius/src/{lib,uri}.rs`
- Create: `compat/host-a/{Cargo.toml,src/main.rs}`, `compat/host-b/{Cargo.toml,src/main.rs}`
- Create: `.github/workflows/ci.yml`, `docs/measurements.md`
- Test: `crates/geogenius/tests/sqlite_capabilities.rs`, unit tests in `uri.rs`

**Interfaces:**
- Produces:
  - crate `geogenius` with features `default = ["bundled", "import"]`, `bundled = ["libsqlite3-sys/bundled"]`, `import = ["dep:rayon"]`, `test-support = ["import"]`, `tier-b = []`.
  - `pub fn sqlite_version(conn: &mut diesel::SqliteConnection) -> diesel::QueryResult<String>`
  - `uri::UriError { NotAbsolute, Unc }`; `uri::file_uri(path: &Path, query: &str) -> std::result::Result<String, UriError>` — `file:` + the encoded path, then `?` + `query` when `query` is not empty (spec 5.1). Accepts absolute local paths only. On Unix the original path bytes are percent-encoded, `/` is kept and a literal backslash becomes `%5C`. On Windows, disk paths and verbatim disk paths (`\\?\C:\...`) are accepted: separators become `/`, the verbatim prefix is removed and the drive is written `/C:/`. UNC, verbatim UNC and device-namespace paths are refused, as are relative paths. Only ASCII letters, digits, `-._~/` and the Windows drive colon are left as they are; every other byte is percent-encoded before the optional query is appended. Never use a lossy path conversion.

- [x] **Step 1: Write the workspace and the library manifest.** `rust-toolchain.toml`: `channel = "1.97.0"`, `targets = ["wasm32-unknown-unknown"]`. Workspace members `crates/geogenius` (others join in plans 3 and 4); `exclude = ["compat"]`. In `crates/geogenius/Cargo.toml`: `diesel = { version = "2.4", default-features = false, features = ["sqlite", "returning_clauses_for_sqlite_3_35"] }`; under `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]`: `libsqlite3-sys = { version = ">=0.38.2, <0.41", default-features = false }`. License `MIT`, edition `2024`, `rust-version = "1.97.0"`.

- [x] **Step 2: Write the two compat packages** (spec Appendix B). Each is standalone (own lockfile, not in the workspace), depends on `geogenius = { path = "../../crates/geogenius" }`, and carries one host's pins:
  - `host-a`: `diesel = { version = "=2.4.1", features = ["sqlite", "returning_clauses_for_sqlite_3_35", "64-column-tables"] }`, `diesel_migrations = "=2.4.0"`, `geo = { version = "0.34", default-features = false }`, `geo-types = "0.7"`, and under `cfg(not(target_arch = "wasm32"))`: `libsqlite3-sys = { version = "=0.38.2", features = ["bundled"] }`.
  - `host-b`: `diesel = { version = "=2.4.0", features = ["sqlite", "returning_clauses_for_sqlite_3_35"] }`, `diesel_migrations = "2.4"`, `libsqlite3-sys = { version = "=0.38.2", features = ["bundled"] }`.
  Each `main.rs` opens `:memory:` with Diesel, creates the `property` table of Appendix B, calls `geogenius::sqlite_version`, prints it, and exits 0. Plan 2 extends both. Both packages also declare the self-contained `crates/geogenius/tests/sqlite_capabilities.rs` as a `[[test]]` target by relative `path`, with the same dev-dependencies, so the ATTACH, DETACH, immutable-URI, `table!` and custom-function tests run under each host's exact Diesel and SQLite pins.

- [x] **Step 3: Write the failing tests.** Unit tests in `uri.rs`:

```rust
#[cfg(unix)]
#[test] fn plain_path() { /* "/tmp/a.ggr" -> "file:/tmp/a.ggr" */ }
#[cfg(unix)]
#[test] fn query_is_appended() { /* ("/tmp/a.ggr", "mode=ro&immutable=1") -> "file:/tmp/a.ggr?mode=ro&immutable=1" */ }
#[cfg(unix)]
#[test] fn reserved_and_non_ascii_bytes_are_encoded() { /* "/t/r é l/50%?#.ggr" -> "file:/t/r%20%C3%A9%20l/50%25%3F%23.ggr" */ }
#[cfg(unix)]
#[test] fn literal_backslash_is_encoded() { /* r"/tmp/a\b" -> "file:/tmp/a%5Cb" */ }
#[cfg(windows)]
#[test] fn windows_drive_path() { /* r"C:\data\a b.ggr" -> "file:/C:/data/a%20b.ggr" */ }
#[cfg(windows)]
#[test] fn verbatim_drive_path() { /* r"\\?\C:\data\a.ggr" -> "file:/C:/data/a.ggr" */ }
#[cfg(windows)]
#[test] fn unc_path_is_refused() { /* ordinary and verbatim UNC -> Err(Unc) */ }
#[test] fn relative_path_is_refused() {}
```

`tests/sqlite_capabilities.rs`:

```rust
#[test] fn sqlite_is_at_least_3_38() {}
#[test] fn rtree_is_available() { /* CREATE VIRTUAL TABLE t USING rtree(id,min_x,max_x,min_y,max_y); insert; box query returns the row */ }
#[test] fn rtree_rounds_boxes_outward() { /* insert min 0.1, max 0.2 (not f32-representable); stored min_x <= 0.1 and max_x >= 0.2 */ }
#[test] fn json_functions_available() { /* SELECT json_extract('{"a":1}', '$.a') == 1 */ }
#[test] fn diesel_attach_database_read_only_uri() {
    // build a file db with table area(id, area_key) at <tempdir>/"r é l"/"50%?#.ggr"
    // ("50%#.ggr" on Windows, which forbids "?" in names); on another connection:
    // conn.attach_database(&file_uri(path, "mode=ro&immutable=1")?, "geo")
    // SELECT count(*) FROM geo.area works; INSERT INTO geo.area fails; conn.detach_database("geo") succeeds.
    // Nothing connection-wide is configured: set_attach_write_enabled needs SQLite 3.49 and is not used.
}
#[test] fn immutable_uri_is_honoured() {
    // rollback-journal file db. Connection W: BEGIN EXCLUSIVE (no write). Then:
    //  control: a connection opened with ?mode=ro reading the table gets SQLITE_BUSY ("database is locked");
    //  subject: a connection opened with ?mode=ro&immutable=1 reads the table successfully.
    // The control proves the lock was real; the subject proves immutable=1 took effect.
}
#[test] fn detach_fails_inside_a_transaction_that_read_the_database() {
    // attach as geo; BEGIN; SELECT count(*) FROM geo.area (statement finished); detach_database("geo") -> Err;
    // COMMIT; detach -> Ok. Records the error kind plan 2's with_attached must handle.
}
#[test] fn schema_qualified_table_macro_reads_attached_db() { /* diesel::table! { geo.area (id) { id -> BigInt, area_key -> Text } }; query builder load returns the row */ }
#[test] fn fallible_nullable_custom_function_in_rtree_join() {
    // register gg_test(blob nullable, double, double) -> nullable bool with Diesel's custom-function API.
    // NULL blob -> NULL; a blob of b"junk" -> the statement returns Err (not a panic, not a silent false);
    // usable inside JOIN ... ON <rtree box> AND gg_test(...).
    // How: the Rust callback returns a local type whose ToSql implementation returns the error; Diesel passes it to
    // SQLite (diesel 2.4.1, src/sqlite/connection/functions.rs). Returning a plain Result does not compile.
}
```

- [x] **Step 4: Run them and see them fail.** `cargo test -p geogenius` → FAIL.
- [x] **Step 5: Implement `file_uri`, `sqlite_version`** and the test helpers.

- [x] **Step 6: Write `.github/workflows/ci.yml`.** Triggers: push and pull request. Jobs:
  - `test`: matrix `ubuntu-latest`, `ubuntu-24.04-arm`, `windows-latest`, `macos-latest`, `macos-15-intel`; runs `cargo test --workspace` and then `cargo test -p geogenius --features test-support`. Later plans add lines here; feature `tier-b` is never part of it.
  - `musl`: `ubuntu-latest`, `apt-get install musl-tools`, `rustup target add x86_64-unknown-linux-musl`, `cargo test -p geogenius --target x86_64-unknown-linux-musl`.
  - `system-sqlite`: `ubuntu-latest`, `apt-get install libsqlite3-dev sqlite3`, print `sqlite3 --version`, `cargo test -p geogenius --no-default-features`, then the same with `--features import`.
  - `compat` (run the same commands locally before the checkpoint): `cargo run` and `cargo test` with `--manifest-path compat/host-a/Cargo.toml`, and the same for `host-b`; then `cargo tree --manifest-path <each> -i libsqlite3-sys` must list exactly one version, `0.38.2`, and `-i diesel` exactly `2.4.1` / `2.4.0`.
  - `wasm` (`continue-on-error: true`): `cargo build -p geogenius --no-default-features --target wasm32-unknown-unknown`.
  - `lint`: `cargo fmt --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`.

- [x] **Step 7: Run and record.** Locally: every test passes; both compat packages run; `cargo build -p geogenius --no-default-features` builds. **Pass:** all of these. **Stop and report** on: any resolution or link error (never loosen a host pin); `fallible_nullable_custom_function_in_rtree_join` impossible on either Diesel version (plan 2's SQL functions then need another error contract). If `schema_qualified_table_macro_reads_attached_db` cannot pass on either version, record it and carry on: plan 2 then ships `sql_query` helpers instead of a `table!` macro. **[CI]** the `test` matrix on Windows and macOS, including `windows_drive_path`. Record outcomes under "Task 1" in `docs/measurements.md`.

- [x] **Step 8: Checkpoint.** Suggested message: `chore: Scaffold workspace, prove host link compatibility, add CI`.

---

### Task 2: Errors, identifiers, layout, opening files, locks

**Files:**
- Create: `src/error.rs`, `src/ids.rs`, `src/keys.rs`, `src/store/{mod,layout,conn,schema_registry,schema_release,lock}.rs`, `tests/support/{mod,child}.rs`
- Test: `tests/store_open.rs`, `tests/locks.rs`, unit tests in `keys.rs`

**Interfaces:**
- Produces:
  - `pub type Result<T> = std::result::Result<T, Error>;` and `#[non_exhaustive] pub enum Error { InvalidArgument(String), NotFound(String), Constraint(String), Geometry(GeometryError), Verification(Vec<String>), ReleaseRetired { release_id: ReleaseId }, UnsupportedFormat { found: i32, supported: i32 }, NotAGeoGeniusFile { path: PathBuf }, MissingSqliteFeature(&'static str), Cancelled, Io(std::io::Error), Sqlite(diesel::result::Error), Connection(diesel::ConnectionError) }`; `From<UriError>` gives `InvalidArgument`.
  - `pub enum GeometryError { NotPolygonal(String), Empty, OutOfRange { min_x: f64, max_x: f64, min_y: f64, max_y: f64 }, Unrepairable, Wkb(String) }` with `Display` giving the exact messages of spec 8.1.
  - `ids::RunId` and `ids::ReleaseId`: newtypes over `uuid::Uuid` with `new()`, `Display`, `FromStr`, `Clone`, `Eq`, `Hash`, `Ord`.
  - `keys::compose_area_key(authority: &str, area_type: &str, code: &str) -> String`; `keys::validate_key(value: &str, field: &'static str) -> Result<()>` (`^[a-z_][a-z0-9_]*$`); `keys::validate_file_name(value: &str, field: &'static str) -> Result<()>` (`^[a-z0-9][a-z0-9_.-]*$`); `keys::is_windows_device_name(value: &str) -> bool` (spec 5.1); `keys::require_non_blank(value: &str, field: &'static str) -> Result<()>`.
  - `store::layout::Layout { pub root: PathBuf, pub cache: PathBuf }` with `new(root) -> Result<Layout>` (absolute; a UNC root is `InvalidArgument`), `with_cache(dir)`, `registry_path()`, `data_path(&RunId)` (`data/<run_id>.ggr`), `work_dir(&RunId)`, `staging_path(&RunId)`, `artifact_copy_path(&RunId, n: usize)` (`work/<run_id>/artifacts/<n>`), `lock_path(&RunId)`, `cache_object_path(sha256: &str)` (`<cache>/sha256/<hex>`), `ensure_dirs() -> Result<()>`.
  - `store::conn::{REGISTRY_APPLICATION_ID: i32 = 0x4747_5247, RELEASE_APPLICATION_ID: i32 = 0x4747_5246, FORMAT_VERSION: i32 = 1}`; `open_registry(&Layout) -> Result<SqliteConnection>` (creates; `journal_mode=DELETE`, `synchronous=EXTRA`, `busy_timeout=15000`, `foreign_keys=ON`); `open_registry_read_only(&Layout) -> Result<Option<SqliteConnection>>` (`mode=ro`; `None` when there is no registry; creates nothing); `create_release_file(path: &Path) -> Result<SqliteConnection>` (must not exist; `journal_mode=MEMORY`, `synchronous=OFF`, `foreign_keys=ON`, each read back before any transaction); `open_release_read(path: &Path) -> Result<SqliteConnection>` (`file_uri(path, "mode=ro&immutable=1")`); `assert_features(&mut SqliteConnection) -> Result<()>` (SQLite ≥ 3.38, working R*Tree, `json_valid`, `json_type` and `json_extract`; JSON can be compiled out).
  - `schema_registry::DDL: &str`, `schema_release::DDL: &str`: exactly the tables, indexes and constraints of spec 6.1 and 6.2.
  - `store::lock::{ShareGuard, ExclusiveGuard}` (release on drop; the file is never deleted); `lock_shared(path) -> Result<ShareGuard>` (waits; creates the file); `try_lock_exclusive(path) -> Result<Option<ExclusiveGuard>>` (never waits; creates the file); `is_live(path) -> Result<bool>` (never creates the file; a missing file is `false`; otherwise opens it read-only and returns `true` exactly when a shared lock cannot be taken without waiting); `is_free(path) -> Result<bool>` (never creates the file; a missing file is `true`; otherwise opens it read-only, returns whether an exclusive lock can be taken without waiting, and releases it at once — for dry runs). On `wasm32` all are no-ops.
  - test support: `support::child::{spawn(job: &str) -> Child /* waits for the ready file */, job() -> Option<String>, ready()}` per the test layout above.

- [x] **Step 1: Write the failing tests.** `tests/store_open.rs`:

```rust
#[test] fn registry_created_with_application_id_version_and_pragmas() { /* application_id 0x47475247; user_version 1; journal_mode "delete"; synchronous 3 (EXTRA) */ }
#[test] fn registry_reopen_is_idempotent() {}
#[test] fn open_registry_read_only_creates_nothing() { /* empty dir stays empty and returns None; existing registry opens and refuses INSERT; no journal file appears */ }
#[test] fn release_file_roundtrip_read_only() { /* create, write, drop, open_release_read; INSERT fails */ }
#[test] fn release_build_batch_can_roll_back() { /* journal_mode MEMORY: BEGIN; INSERT; ROLLBACK leaves no row */ }
#[test] fn open_refuses_newer_format() { /* user_version 2 -> Error::UnsupportedFormat { found: 2, supported: 1 } */ }
#[test] fn open_refuses_foreign_file() { /* application_id 0 -> Error::NotAGeoGeniusFile */ }
#[test] fn create_release_file_refuses_existing_path() {}
#[test] fn paths_with_spaces_unicode_and_uri_characters_open() { /* root = tempdir/"r é l 50%#?" on unix; tempdir/"r é l 50%#" on windows */ }
#[cfg(windows)]
#[test] fn unc_root_is_refused() {}
#[test] fn generated_paths_contain_only_safe_names() { /* every Layout path component below root matches ^[A-Za-z0-9._-]+$ and is not a Windows device name */ }
#[test] fn windows_device_names_are_recognised() { /* con, CON, nul.json, com1, LPT9.txt -> true; console, com10, nulls -> false */ }
#[test] fn release_ddl_enforces_constraints() {
    // Each case starts from a complete valid fixture whose control insert succeeds, then changes only the tested field and
    // asserts that the intended constraint (its kind, and its column where SQLite names one) refused it.
    // Raw SQL, so the DDL and not the writer refuses. PRAGMA foreign_keys is 1 and PRAGMA foreign_key_check is empty.
    // Missing foreign key of each kind; NULL in a required column; duplicate (authority, type, code); valid_from '2025-13-01';
    // valid_from after valid_to; observed digest without size; observed digest different from the declared one;
    // rank 0; duplicate rank; blank name "  "; blank code value; code_type "Fips"; duplicate (area_id, code_type, code_value);
    // display_tier 21; successor == self; relation_type "near"; relation with parent == child;
    // relation with only one of the three measurements set; intersection_area_m2 = 0; parent_coverage 1.5; child_coverage -0.1;
    // attributes '[]'; source_properties '1'
}
```

`tests/locks.rs`:

```rust
#[test] fn child_entry() { /* jobs: "shared:<path>", "exclusive:<path>" - take the lock, signal ready, sleep */ }
#[test] fn exclusive_refused_while_shared_held_in_process() {}
#[test] fn exclusive_refused_while_other_process_holds_shared() { /* child holds shared: None; kill child; Some within 2 s */ }
#[test] fn killed_process_releases_its_lock() { /* child holds exclusive, parent kills it; is_live false within 2 s */ }
#[test] fn two_shared_locks_coexist() {}
#[test] fn is_live_is_true_only_for_an_exclusive_holder() { /* nobody: false; a shared holder: false; an exclusive holder (child): true */ }
#[test] fn is_live_and_is_free_do_not_create_the_file() {}
#[test] fn is_free_is_false_while_anyone_holds_a_lock() { /* nobody: true; a shared holder: false; an exclusive holder: false; true again after release */ }
#[test] fn lock_file_survives_release() { /* dropping a guard leaves the file in place */ }
#[test] fn deleting_a_file_another_connection_has_open() {
    // cfg(windows): remove_file must be Err    cfg(unix): Ok and the open connection still reads
}
```

Unit tests in `keys.rs`: `compose_area_key("census","county","06075") == "census:county:06075"`; `validate_key("Census","authority")` is `Err`; `validate_file_name("2025-09","release")` is `Ok`; `validate_file_name("../x","release")` is `Err`; `require_non_blank("  ","name")` is `Err`.

- [x] **Step 2: Run to see them fail.** `cargo test -p geogenius --test store_open --test locks`.
- [x] **Step 3: Implement.** Locks use `std::fs::File::lock`, `lock_shared`, `try_lock` and `try_lock_shared` (stable since Rust 1.89); do not add a lock crate and do not call `flock`/`LockFileEx` directly. Never lock a file handle that already holds a lock, and never rely on converting one lock into another (the standard library leaves both unspecified). R*Tree tables are `CREATE VIRTUAL TABLE ... USING rtree(id, min_x, max_x, min_y, max_y)`.
- [x] **Step 4: Run.** PASS locally. **[CI]** `locks.rs` and `deleting_a_file_another_connection_has_open` on Windows and macOS; record the observed delete behaviour per OS under "Task 2".
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Add errors, identifiers, storage layout, file-format checks and file locks`.

---

### Task 3: Golden corpus

Reference values that do not come from this library, written before the code they judge (spec 8.5).

**Files:**
- Create: `conformance/golden/{geodesic,containment,envelope,distance,overlay,classification,trigram}.json`, `conformance/golden/README.md`
- Create: `conformance/record.sql`
- Create: `crates/geogenius/tests/support/golden.rs`
- Test: `crates/geogenius/tests/golden_format.rs`; `crates/geogenius/tests/golden_postgis.rs` (`required-features = ["tier-b"]`)

**Interfaces:**
- Produces (test support): `golden::load<T: DeserializeOwned>(file: &str) -> Vec<T>`; one case struct per file. Every case has `id`, `source` (a citation or the derivation), inputs, `expected`. Later tasks consume these files; each names which.

- [x] **Step 1: Write tier A.** Each value's `source` says where it comes from; none may be produced by running this library. Tolerances are part of each case.
  - `geodesic.json` — inverse distances: (0,0)→(1,0) = 111,319.4908 m (WGS 84: a·π/180); (0,0)→(0,90) = 10,001,965.729 m (meridian quadrant); a point to itself = 0; pole to pole = 20,003,931.458 m; all ± 1 mm. Areas, ± 1e-6 relative: the one-degree square (0,0),(1,0),(1,1),(0,1) = 12,308,778,361.469 m² (GeographicLib polygon area), given in **both** winding orders with the same expected value; a square with a hole = outer − hole, with the hole given in both winding orders; the planar counter-clockwise rectangle (−179,0),(179,0),(179,1),(−179,1) = 24,619,443,759.3 m² — the two-degree band across the antimeridian, whose signed area is negative (GeographicLib; check: 2 × 12,308,778,361.47 plus six times the 314,500 m² bulge of a one-degree edge at latitude 1) — and the same ring reversed, same value.
  - `containment.json` (decided by exact arithmetic on coordinates exactly representable in binary): unit squares A = [0,1]×[0,1] and B = [1,2]×[0,1] — (0.5,0.5) in A only; (1,0.5) on the shared edge in both; (1,1) shared vertex in both; (1.5,0.5) in B only; (2.5,0.5) in neither; a square with a hole — a point in the hole is outside, a point on the hole's ring is inside; a multipolygon's second part; a point on a vertex of a concave polygon.
  - `envelope.json` — expected unpadded `edge_box` results, ± 1e-8 degrees (the padding is tested separately through `geographic_envelope`): edge (−10,45)→(10,45) reaches latitude 45.43854858674231 at longitude 0 (tan φ = tan 45° / cos 10°); an edge along the equator and an edge along a meridian have no bulge; a southern-hemisphere mirror; edge (179,0)→(−179,0): longitudes −180..180, latitudes 0..0; edge (170,10)→(−170,10): longitudes −180..180, maximum latitude atan(tan 10° / cos 10°) = 10.151081711048134°; edge (0,80)→(180,80): longitudes −180..180, maximum latitude 90; edge (0,89)→(40,90): longitudes −180..180, maximum latitude 90; edge (0,10)→(180,−10): everything (−180..180, −90..90).
  - `distance.json` — the competing-edge case: ring `(1 0, 2 0, 2 2, 0 2, 0 1.001, 1 1.001, 1 0)`, probe (0,0): closest point (1,0), distance 111,319.491 m ± 1 mm (not the ≈110,685 m to (0,1.001)); square [179,180]×[0,1], probe (−179.5,0.5): closest point (180, 0.5000190382262163) ± 1e-6° (−180 is the same longitude), distance 55,657.640 ± 1 m; polygon [−10,10]×[40,45], probe (0,46): closest point (0, 45.43854858674231) ± 1e-6°, distance 62,402.985 ± 1 m, found with radius 70,000; two **sliver** cases on that polygon, each with `"sliver": true` and what PostGIS says: probe (0,45.2) — outside here, distance 26,511.817 ± 1 m to the arc; PostGIS 0 — and probe (0,40.2) — inside here, distance 0; PostGIS about 25.8 km (the southern edge's arc reaches latitude 40.43246108621176°).
  - `overlay.json` — squares on exactly representable coordinates: [0, 1+2⁻³³]×[0,1] with [1,2]×[0,1] → a relation exists with intersection area 1.43 ± 0.02 m² (a strip 2⁻³³° ≈ 13 µm wide and one degree tall); [0,1]×[0,1] with [1,2]×[0,1] (exact touch) → none; [0, 1−2⁻³³]×[0,1] with [1,2]×[0,1] (gap) → none. Each of the three repeated with the first square widened to start at longitude −59 (same expected values), and shifted by (+100, +45) (the strip is then 1.01 ± 0.02 m², narrower by cos 45.5°). Half overlap: [0,2]×[0,1] with [1,3]×[0,1] → intersection = the one-degree square's area (geodesic.json) at [1,2]×[0,1] ± 1e-6 relative.
  - `classification.json` — `child_coverage` → class on the raw value: 1.0, 0.999 → `contains`; the largest `f64` below 0.999, and 0.9989999996 → `mostly_contains`; 0.5 → `mostly_contains`; the largest `f64` below 0.5, and 0.4999999996 → `overlaps`; 0.0001 → `overlaps`. Near-threshold flag: 0.999 ± 5e-10 and 0.5 ± 5e-10 → true; 0.999 ± 2e-9 → false. Pairs: child = parent → `contains`, coverage 1; the covered example of spec 8.4 (parent `POLYGON((-11 30,11 30,11 45,0 45,-11 45,-11 30))`, child `POLYGON((-10 40,10 40,10 45,-10 45,-10 40))`) → `contains`, child coverage exactly 1, with a note that PostGIS reports about 0.9577 / `mostly_contains`; shared edge only → no relation.
  - `trigram.json`: `("word","two words") = 0.36363637` (PostgreSQL manual, pg_trgm); identical strings = 1; no shared trigram = 0; case-insensitive pair; punctuation-separated words; a one-letter word; an empty string = 0. Trigram sets: `"cat"` → `{"  c"," ca","cat","at "}` (manual).

- [x] **Step 2: Write `conformance/record.sql`** — tier B. Plain SQL needing only `CREATE EXTENSION IF NOT EXISTS postgis; CREATE EXTENSION IF NOT EXISTS pg_trgm;`. It embeds synthetic inputs as literals and emits JSON (`\t \a \o`) into `conformance/golden/postgis/`:
  - `distance.json`: `ST_Distance(geography, geography)` for about 40 point–polygon pairs, including every case of tier A's `distance.json` (sliver cases flagged), the antimeridian, a pole, and a point inside;
  - `area.json`: `ST_Area(geography)`, including both windings and the antimeridian band;
  - `intersection.json`: for about 30 pairs, `ST_Area(ST_Intersection(a,b)::geography)`, both coverages, `ST_Covers(a,b)` and `ST_Relate(a,b)`; includes the covered example (flagged `covered`) and every `overlay.json` pair;
  - `covers.json`: `ST_Covers` for 60 point–polygon cases;
  - `similarity.json`: `similarity(a,b)` for about 60 pairs, each tagged `ascii` or `non_ascii` (accented, decomposed, mixed-case, punctuation), plus the result of `SELECT datcollate, datctype FROM pg_database WHERE datname = current_database()` (the `lc_*` settings are gone since PostgreSQL 16);
  - `display.json`: for the two polygons at `EX/test/pgtap/write/test_boundary_display_geometry.sql:26-47` (`self_touching`, `collapsing`), each stage of `SQL2:150-180` separately, as WKT with `ST_IsValid` beside it: the input; the canonical geometry (after `ST_MakeValid` and polygon extraction when invalid); the raw `ST_QuantizeCoordinates(canonical, 6)`; the repaired polygonal extraction of that; and the final display geometry after the empty-means-canonical fallback.
  The README gives the recipe: `docker run --rm -e POSTGRES_PASSWORD=postgres -p 5432:5432 postgis/postgis`, then `psql -X -v ON_ERROR_STOP=1 -h localhost -U postgres -d postgres -f conformance/record.sql`, and says to write down the image tag and the output of `SELECT version(), postgis_full_version()`.

- [x] **Step 3: Write `golden_format.rs`** (fails until the files exist): every tier A file parses, every case has a non-empty unique `id` and `source`, no expected value is null.

- [x] **Step 4: Write `golden_postgis.rs`** (feature `tier-b`): one test per tier B file comparing this library's results under spec 8.5. It fails with `tier B not recorded: run conformance/record.sql` when a file is absent. Rules for flagged cases: `sliver` and `covered` cases assert this library's own stated answer and print PostGIS's; `non_ascii` similarity cases that differ are printed and must be listed in the README, not failed; `display.json` compares this library's stored display geometry with PostGIS's **final** display geometry (both valid; Hausdorff distance at most √2 × 1e-6 degrees, because the two sides round differently and each may move a coordinate by 5e-7; and the same answer to "did it fall back to the canonical shape"). Add CI job `golden-postgis` (`cargo test -p geogenius --features tier-b --test golden_postgis`, `continue-on-error: true` until the files exist). The bodies are completed by Tasks 4–7 as each function appears.

- [x] **Step 5: Record tier B if you can.** If the environment can start PostgreSQL with PostGIS (container or package), run `record.sql`, leave the output files in `conformance/golden/postgis/` and note the versions in the README. Otherwise this is **[OWNER]**: leave it open and say so in the hand-off. Nothing else in any plan depends on it. Until it is recorded and green, write nowhere that results agree with PostGIS — only that they agree with tier A.

- [x] **Step 6: Run.** `cargo test -p geogenius --test golden_format` → PASS.
- [x] **Step 7: Checkpoint.** Suggested message: `test: Add golden reference values and the PostGIS recording script`.

---

### Task 4: Accepting, repairing, encoding and testing a boundary

Ports the final Elixir boundary write (spec 8.1, 8.2; `SQL2:150-180`).

**Files:**
- Create: `src/geom/{mod,wkb,prepare,covers}.rs`
- Test: `tests/geom_prepare.rs`, `tests/geom_covers.rs`

**Interfaces:**
- Produces:
  - `geom::wkb::encode(geom: &MultiPolygon<f64>) -> Vec<u8>` (little-endian ISO WKB, always MultiPolygon); `geom::wkb::decode(bytes: &[u8]) -> std::result::Result<MultiPolygon<f64>, GeometryError>`.
  - `geom::prepare::Accepted { pub geom: MultiPolygon<f64>, pub display: MultiPolygon<f64>, pub repaired: bool, pub display_repaired: bool, pub display_fell_back: bool, pub interior_point: (f64, f64) }`
  - `geom::prepare::accept(input: &geo_types::Geometry<f64>) -> std::result::Result<Accepted, GeometryError>`
  - `geom::prepare::round6(geom: &MultiPolygon<f64>) -> MultiPolygon<f64>`
  - `geom::covers::covers_point(geom: &MultiPolygon<f64>, lon: f64, lat: f64) -> bool`

- [x] **Step 1: Write the failing tests.** `tests/geom_prepare.rs`:

```rust
#[test] fn rejects_non_polygonal_with_exact_message() { /* LineString -> "geometry must be POLYGON or MULTIPOLYGON, got LINESTRING" */ }
#[test] fn rejects_empty_with_exact_message() { /* "geometry must not be empty" */ }
#[test] fn rejects_out_of_range_with_exact_message() { /* x 181 -> "geometry coordinates are out of range for SRID 4326 (x 0..181, y 0..1)" */ }
#[test] fn valid_polygon_is_not_marked_repaired() {}
#[test] fn bowtie_is_repaired_into_valid_polygons() { /* repaired == true; Validation::is_valid; area > 0 */ }
#[test] fn unrepairable_collapses_to_exact_message() { /* a zero-area sliver -> "geometry could not be repaired into a valid nonempty polygon" */ }
#[test] fn stored_rings_are_oriented() { /* clockwise exterior in -> counter-clockwise exterior, clockwise interiors out */ }
#[test] fn unsplit_antimeridian_ring_is_accepted_as_given() { /* (-179,0),(179,0),(179,1),(-179,1): accepted, not repaired, coordinates unchanged */ }
#[test] fn display_geometry_repaired_after_rounding() {
    // The `self_touching` Broadmoor polygon from EX/test/pgtap/write/test_boundary_display_geometry.sql:26-47, copied as WKT.
    // It is invalid as given; its repair is a polygon plus a sliver, and rounding that pair makes it invalid again.
    // Preconditions asserted in the test: accepted.repaired == true AND round6(&accepted.geom) is invalid.
    // Then: display_repaired == true and display is valid.
}
#[test] fn display_falls_back_to_canonical() {
    // The `collapsing` polygon from the same file: valid as given, but once rounded to six decimals no polygon survives repair.
    // Preconditions: the input is valid; round6(input) is invalid or has zero area.
    // Then: display_fell_back == true and display == geom.
}
#[test] fn interior_point_is_covered() { /* proptest over generated valid polygons incl. C-shapes and holes */ }
#[test] fn wkb_roundtrip_is_bit_exact() { /* proptest: decode(encode(g)) == g, comparing f64::to_bits */ }
#[test] fn decode_rejects_junk() { /* b"junk" and a truncated blob -> GeometryError::Wkb */ }
```

`tests/geom_covers.rs`:

```rust
#[test] fn golden_containment_cases() { /* every case in conformance/golden/containment.json */ }
#[test] fn point_on_shared_edge_is_covered_by_both() {
    // two generated neighbours sharing an edge with 500 common vertices; every shared vertex and every
    // midpoint of a shared axis-aligned segment is covered by both
}
#[test] fn covers_agrees_with_exact_reference() {
    // proptest: polygons on an integer grid, probes on the half-integer grid;
    // reference = exact integer cross-product point-in-polygon written in the test (not shared with src/)
}
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement** with `geo::Validation`, `geo::MakeValid`, `geo::Orient`, `geo::InteriorPoint`, `geo::Covers` and the `wkb` crate. Do not write a point-in-polygon or a repair routine in `src/`. Fill in the `covers.json` and `display.json` bodies of `golden_postgis.rs`.
- [x] **Step 4: Run.** PASS. If a precondition of `display_geometry_repaired_after_rounding` does not hold (this library repairs the shape differently, so rounding no longer invalidates it), do not weaken the test: keep the Broadmoor case as a plain acceptance test (stored, valid display) and construct a second fixture in the test that does satisfy the precondition. Record which happened.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Accept, repair, orient and encode boundaries`.

---

### Task 5: Envelopes, geodesic area, closest point and distance, radius boxes

Spec 8.3 and the area rule of 8.4.

**Files:**
- Create: `src/geom/{envelope,geodesic}.rs`
- Test: `tests/geom_envelope.rs`, `tests/geom_geodesic.rs`

**Interfaces:**
- Consumes: Task 4 (`covers_point`).
- Produces:
  - `geom::envelope::BBox { pub min_x: f64, pub min_y: f64, pub max_x: f64, pub max_y: f64 }` with `contains_point`, `intersects`.
  - `geom::envelope::planar_bbox(geom: &MultiPolygon<f64>) -> BBox`
  - `geom::envelope::edge_box(a: (f64, f64), b: (f64, f64)) -> BBox` — one row of the table in spec 8.3, without padding
  - `geom::envelope::ENVELOPE_PAD_DEG: f64 = 1e-9`
  - `geom::envelope::geographic_envelope(geom: &MultiPolygon<f64>) -> BBox` — union of every edge's box, padded, clamped
  - `geom::envelope::radius_boxes(lon: f64, lat: f64, radius_m: f64) -> Vec<BBox>` (one box, or two when the region crosses ±180; all longitudes when it reaches a pole)
  - `geom::geodesic::ring_area_m2(ring: &LineString<f64>) -> f64` — absolute signed geodesic area of one ring
  - `geom::geodesic::area_m2(geom: &MultiPolygon<f64>) -> f64` — per polygon: exterior ring area minus the hole ring areas, floored at 0; summed
  - `geom::geodesic::inverse_m(a: (f64, f64), b: (f64, f64)) -> f64`
  - `geom::geodesic::closest_point(geom: &MultiPolygon<f64>, lon: f64, lat: f64) -> (f64, f64)` — the one closest point on the sphere over all rings of all parts
  - `geom::geodesic::distance_to_m(geom: &MultiPolygon<f64>, lon: f64, lat: f64) -> f64` — 0 when covered, else `inverse_m(probe, closest_point(..))`

- [x] **Step 1: Write the failing tests.** `tests/geom_geodesic.rs`:

```rust
#[test] fn golden_geodesic_cases() { /* geodesic.json */ }
#[test] fn winding_never_changes_an_area() { /* proptest: any generated polygon with holes, every ring reversed in every combination -> same area_m2 to 1e-9 relative */ }
#[test] fn band_across_the_antimeridian_measures_the_band() { /* the (-179..179) rectangle and its reverse: 24_619_443_759.3 +/- 1e-6 relative; never ~5.1e14 */ }
#[test] fn hole_larger_than_its_exterior_floors_at_zero() {}
#[test] fn golden_distance_cases() { /* distance.json: closest_point and distance_to_m, incl. the competing-edge case and both sliver cases */ }
#[test] fn distance_is_zero_inside_and_on_the_boundary() {}
#[test] fn closest_point_matches_a_spherical_oracle() {
    // 200 generated (polygon, outside point) pairs incl. high latitudes, several rings and several parts.
    // Oracle, written in the test: each edge's short great-circle arc sampled by unit-vector slerp at most 1 m apart,
    // minimum haversine distance to the probe on the sphere geo::Haversine uses. Keep each case's total perimeter
    // under 20 km so debug-mode CI stays fast; no antipodal edges. Long and polar arcs are covered by distance.json.
    // |haversine(probe, closest_point(..)) - oracle| <= 1 m. This judges the projection only, on the sphere.
}
#[test] fn distance_is_one_inverse_to_the_spherical_closest_point() {
    // proptest over probes the geometry does not cover: distance_to_m == inverse_m(probe, closest_point(..)) exactly.
    // Covered probes: distance_to_m == 0.
}
#[test] fn competing_parts_are_compared_on_the_sphere() {
    // parts [1,2]x[0,0.25] and [0,0.25]x[1.001,2], probe (0,0), both part orders: closest point (1,0),
    // distance 111,319.491 m +/- 1 mm. The other part's 110,684.963 m (shorter on the ellipsoid) must not win.
}
#[test] fn closest_point_considers_every_ring_and_part() { /* nearest point lies on a hole ring; on the second part */ }
#[test] fn distance_from_a_pole_is_finite() {}
```

`tests/geom_envelope.rs`:

```rust
#[test] fn golden_envelope_cases() { /* envelope.json through edge_box */ }
#[test] fn envelope_contains_great_circle_bulge() { /* polygon [-10,10]x[40,45]: geographic max_y >= 45.4385485; planar max_y == 45 */ }
#[test] fn edge_crossing_the_antimeridian_gets_all_longitudes() { /* ring with edge (179,0)->(-179,0): min_x -180, max_x 180; contains (180,0) */ }
#[test] fn edge_touching_a_pole_gets_all_longitudes() {}
#[test] fn envelope_is_padded_and_clamped() { /* 1e-9 wider than the union of edge boxes on each side; never beyond +/-180, +/-90 */ }
#[test] fn envelope_contains_planar_bbox_always() { /* proptest */ }
#[test] fn envelope_contains_every_point_of_every_arc() { /* proptest incl. wrapping and polar edges: sample each edge's short great-circle arc; every sample inside the envelope */ }
#[test] fn far_edge_within_radius_is_found() { /* polygon [-10,10]x[40,45], probe (0,46), radius 70_000: some radius box intersects the envelope; distance_to_m <= 70_000 */ }
#[test] fn wrapping_edge_is_found_by_a_one_metre_search() { /* ring with edge (179,0)->(-179,0); radius_boxes(180, 0, 1.0) intersects its envelope */ }
#[test] fn radius_boxes_split_at_antimeridian() { /* (179.9, 10), 50 km -> two boxes, one ending at 180, one starting at -180 */ }
#[test] fn radius_boxes_cover_all_longitudes_near_pole() { /* (10, 89.9), 50 km -> min_x -180, max_x 180, max_y 90 */ }
#[test] fn radius_boxes_never_miss() { /* proptest: any point within radius_m (by inverse_m) of the centre lies in some box */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.**
  - Area: build a hole-less `Polygon` from one ring and call `geo::GeodesicArea::geodesic_area_signed`; take the absolute value. Never call `geodesic_area_unsigned`.
  - Inverse: `geographiclib-rs`.
  - Closest point: for each ring, `geo::HaversineClosestPoint`; compare candidates across rings by `geo::Haversine` distance; keep one. `Closest::Intersection(p)` is that point; `Closest::Indeterminate` (a degenerate ring) falls back to that ring's nearest vertex by haversine distance.
  - Envelope: per edge, the table of spec 8.3. For an edge that does not wrap, the extreme latitude of its great circle counts only when that point of the circle lies between the endpoints. For Δλ > 180, compute the same on the short arc (shift one longitude by 360°) and set longitudes to −180..180.
  - Fill in `distance.json` and `area.json` in `golden_postgis.rs`.
- [x] **Step 4: Run.** PASS. **Stop and report** if `closest_point_matches_a_spherical_oracle` fails by more than 1 m: give the worst case. The fallback is a great-circle point-to-arc projection written in `geodesic.rs`, judged by the same tests. Record under "Task 5" which path was used and its worst error.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Add geographic envelopes, geodesic area and distance to a boundary`.

---

### Task 6: Planar intersection, classification, measuring a pair

Spec 8.4.

**Files:**
- Create: `src/geom/overlay.rs`
- Test: `tests/geom_overlay.rs`

**Interfaces:**
- Consumes: Task 5 (`area_m2`).
- Produces:
  - `geom::overlay::SCALE_UNITS_PER_DEGREE: f64 = 35_184_372_088_832.0` (2⁴⁵); `geom::overlay::RETRY_UNITS_PER_DEGREE: f64 = 9_007_199_254_740_992.0` (2⁵³)
  - `geom::overlay::intersection(a: &MultiPolygon<f64>, b: &MultiPolygon<f64>) -> MultiPolygon<f64>` — planar, oriented, collinear vertices kept
  - `geom::overlay::intersection_area_m2(a: &MultiPolygon<f64>, b: &MultiPolygon<f64>) -> f64`
  - `geom::overlay::RelationType { Contains, MostlyContains, Overlaps }` with `as_str()` / `FromStr` (`contains`, `mostly_contains`, `overlaps`)
  - `geom::overlay::classify(child_coverage: f64) -> RelationType` (raw comparison: `>= 0.999`, `>= 0.50`)
  - `geom::overlay::near_threshold(child_coverage: f64) -> bool` (within 1e-9 of 0.999 or of 0.50)
  - `geom::overlay::Measurement { pub intersection_area_m2: f64, pub parent_coverage: f64, pub child_coverage: f64, pub relation_type: RelationType }`
  - `geom::overlay::MeasurePath { ZeroArea, NoInteriorContact, Covered, Overlay, OverlayRetried, Unresolved }`
  - `geom::overlay::ParentMeasurer<'a>` — `new(parent: &'a MultiPolygon<f64>, parent_area_m2: f64) -> Self` builds the prepared form once; `measure(&self, child: &MultiPolygon<f64>, child_area_m2: f64) -> (Option<Measurement>, MeasurePath)`. It is not `Sync`: create it inside the task that uses it.
  - `geom::overlay::measure_pair(parent: &MultiPolygon<f64>, parent_area_m2: f64, child: &MultiPolygon<f64>, child_area_m2: f64) -> (Option<Measurement>, MeasurePath)` — the same rules without preparing
  - `geom::overlay::measure_by_overlay(parent, parent_area_m2, child, child_area_m2) -> Option<Measurement>` — the third rule only, always intersecting; for tests and tier B

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn golden_classification_cases() { /* classification.json: thresholds, near_threshold, the three pair cases */ }
#[test] fn golden_overlay_cases() { /* overlay.json */ }
#[test] fn tiny_real_overlap_is_detected() { /* [0,1+2^-33]x[0,1] vs [1,2]x[0,1] and its two other placements in overlay.json: Some(_), intersection area as the file says */ }
#[test] fn exact_touch_and_tiny_gap_yield_nothing() { /* path NoInteriorContact; measure_by_overlay also None */ }
#[test] fn covered_child_is_contains_by_definition() {
    // the spec 8.4 example: path Covered; relation_type Contains; child_coverage == 1.0 exactly;
    // intersection_area_m2 == child area exactly; measure_by_overlay gives child_coverage < 0.999 (print it)
}
#[test] fn child_sharing_an_edge_inside_parent_is_covered() { /* child [0,1]x[0,1], parent [0,2]x[0,2] */ }
#[test] fn child_equal_to_parent_is_covered() {}
#[test] fn partial_overlap_takes_overlay_path() {}
#[test] fn overlap_lost_by_the_first_grid_is_recovered() {
    // [0,10]x[44,45+2^-47] vs [0,10]x[45,46] with an extra vertex (5,45) on its lower edge: the 2^45 grid rounds both
    // edges to 45. Path OverlayRetried, Some(_), intersection area > 0.
}
#[test] fn intersection_keeps_collinear_vertices() { /* a vertex of one input lying on a straight edge of the other appears in the result ring */ }
#[test] fn intersection_result_is_oriented_and_valid() { /* proptest */ }
#[test] fn coverages_are_clamped() { /* never above 1.0 or below 0.0 */ }
#[test] fn zero_area_inputs_yield_none() { /* either area 0.0 -> None, no division */ }
#[test] fn classification_uses_the_raw_coverage() { /* 0.9989999996 -> MostlyContains (not rounded up) */ }
#[test] fn prepared_and_unprepared_agree_exactly() { /* proptest + golden pairs: ParentMeasurer::measure == measure_pair, bit for bit */ }
#[test] fn rules_agree_with_plain_overlay_where_they_must() {
    // proptest. Generators: nested, nested with shared edges, partial overlap, touching, disjoint-with-overlapping-boxes,
    // child with a hole, parent with a hole containing the child.
    //  NoInteriorContact  => measure_by_overlay is None or its intersection is under 1 m2
    //  Overlay, OverlayRetried => identical to measure_by_overlay
    //  Unresolved         => measure_by_overlay is None
    //  Covered            => relation_type Contains, child_coverage == 1.0, intersection_area_m2 == child_area_m2,
    //                        parent_coverage == (child_area_m2 / parent_area_m2).clamp(0.0, 1.0)
    // Short edges do not bound how far the overlay's coverage is from 1 when a child is very thin, so assert no bound.
    // Regression: parent [-1/2048,17/2048]x[45-2^-10,45] with an extra vertex (1/256,45) on its northern edge covers
    // child [0,1/128]x[45-2^-17,45]: path Covered, coverage exactly 1; measure_by_overlay gives about 0.99562.
}
#[test] fn parent_measurer_is_usable_from_many_threads_when_each_builds_its_own() { /* std::thread::scope, 8 threads, same results */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.**
  - Intersection: `i_overlay::core::overlay::Overlay::<i64>` with `IntOverlayOptions { preserve_input_collinear: true, preserve_output_collinear: true, ogc: true, output_direction: CounterClockwise, min_output_area: 0 }`, the intersect rule, and the fill rule `geo`'s own `BooleanOps::intersection` uses (`geo 0.34.0, src/algorithm/bool_ops/mod.rs`). Coordinates in: `(degrees * SCALE_UNITS_PER_DEGREE).round() as i64`; out: divide by the scale; then `geo::Orient`. Do not call `geo::BooleanOps` (32-bit engine, per-call scale, collinear vertices dropped).
  - Measuring a pair, in this order: either area ≤ 0 → `(None, ZeroArea)`; `geo::Relate` — interiors do not intersect → `(None, NoInteriorContact)`; parent covers child → `Covered` with intersection = child area, child coverage = 1.0, parent coverage = (child area / parent area) clamped; otherwise intersect, measure with `area_m2`, clamp both coverages to 0..1 (`Overlay`). When that area is 0, intersect once more at `RETRY_UNITS_PER_DEGREE`: a positive area is measured the same way (`OverlayRetried`), otherwise `(None, Unresolved)` (spec 8.4). `intersection`, `intersection_area_m2` and `measure_by_overlay` apply the same retry.
  - `ParentMeasurer` holds a `geo::PreparedGeometry` of the parent; `measure_pair` relates without preparing.
  - Fill in `intersection.json` in `golden_postgis.rs`.
- [x] **Step 4: Run.** PASS. **Stop and report** if the 64-bit engine cannot be driven as described, or `golden_overlay_cases` or `intersection_keeps_collinear_vertices` cannot pass with it: give the failing case. Do not fall back to `BooleanOps` silently.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Measure and classify how two boundaries overlap`.

---

### Task 7: Trigram similarity

Spec 8.6.

**Files:**
- Create: `src/trigram.rs`
- Test: unit tests in `trigram.rs`, `tests/trigram_golden.rs`

**Interfaces:**
- Produces: `trigram::normalize(s: &str) -> String` (lowercase); `trigram::trigrams(s: &str) -> BTreeSet<String>`; `trigram::similarity(a: &str, b: &str) -> f64`; `trigram::SIMILARITY_THRESHOLD: f64 = 0.3`.

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn golden_trigram_cases() { /* trigram.json; scores within 1e-6 */ }
#[test] fn word_two_words_is_four_elevenths() { assert!((similarity("word", "two words") - 4.0 / 11.0).abs() < 1e-12); }
#[test] fn cat_trigrams_match_the_manual() {}
#[test] fn similarity_is_symmetric_and_bounded() { /* proptest */ }
#[test] fn non_alphanumerics_split_words() { /* "St. Louis" and "st louis" score 1.0 */ }
#[test] fn accented_letters_are_letters() { /* "Cañon City" keeps ñ inside a word */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement** per spec 8.6 (`char::is_alphanumeric`, `str::to_lowercase`). Fill in `similarity.json` in `golden_postgis.rs`: an `ascii` pair that differs by more than 1e-6 fails; a `non_ascii` pair that differs is printed with its strings.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Add pg_trgm-compatible trigram similarity`.

---

### Task 8: ReleaseWriter — declarations, sources, areas, names, codes

Ports the set writes (`SQL1:1755-2200`, `2695-2800`) into one file with one writer.

**Files:**
- Create: `src/writer/{mod,areas}.rs`
- Test: `tests/writer_areas.rs`

**Interfaces:**
- Consumes: Tasks 2 and 7.
- Produces (all in `writer`):
  - `ReleaseMeta { pub release_id: ReleaseId, pub run_id: RunId, pub collection_key: String, pub release_key: String, pub manifest_sha256: String }`
  - `AuthorityDecl { pub key: String, pub name: String }`; `AreaTypeDecl { pub key: String, pub rank: i32, pub requires_geometry: Option<bool> }` (`None` = the manifest did not say; stored as NULL)
  - `SourceInput { pub source_key: String, pub provider: String, pub license: String, pub attribution: Option<String>, pub release_key: String, pub source_date: Option<String>, pub artifacts: Vec<ArtifactInput> }`
  - `ArtifactInput { pub logical_name: String, pub format: String, pub url: Option<String>, pub operator_supplied: bool, pub sha256: String, pub bytes: i64, pub required: bool, pub members: Vec<String>, pub cache_key: Option<String> }` (`bytes` must be ≥ 1)
  - `SourceRef { pub source_key: String, pub release_key: String }`
  - `AreaInput { pub authority_key: String, pub area_type_key: String, pub code: String, pub centroid: Option<(f64, f64)>, pub attributes: serde_json::Map<String, serde_json::Value> }`
  - `NameKind { Official, Alias, Mailing, Abbreviation }`; `NameInput { pub area_key: String, pub name: String, pub kind: NameKind, pub locale: Option<String> }`
  - `CodeInput { pub area_key: String, pub code_type: String, pub code_value: String }`
  - `ReleaseWriter::create(path: &Path, meta: &ReleaseMeta) -> Result<ReleaseWriter>`
  - `ReleaseWriter::declare(&mut self, authorities: &[AuthorityDecl], area_types: &[AreaTypeDecl], requires_geometry: bool) -> Result<()>`
  - `ReleaseWriter::put_sources(&mut self, sources: &[SourceInput]) -> Result<()>`
  - `ReleaseWriter::upsert_areas(&mut self, areas: &[AreaInput]) -> Result<()>`
  - `ReleaseWriter::put_names(&mut self, names: &[NameInput]) -> Result<()>`
  - `ReleaseWriter::put_codes(&mut self, codes: &[CodeInput]) -> Result<()>`
  - `ReleaseWriter::transaction<T>(&mut self, f: impl FnOnce(&mut ReleaseWriter) -> Result<T>) -> Result<T>` — everything written inside `f` commits together or not at all
  - `ReleaseWriter::connection(&mut self) -> &mut SqliteConnection`
  Every write method called on its own is one transaction: all of the slice or none of it. Called inside `transaction`, it joins that transaction.

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn meta_records_identity_and_manifest_digest() {}
#[test] fn area_key_is_composed_and_unique() {}
#[test] fn repeated_area_in_one_batch_converges() { /* same area three times in one slice -> one row */ }
#[test] fn batch_reduction_is_field_by_field() { /* centroids [None, Some((1,2)), None] with attributes [{}, {"a":1}, {"b":2}] -> centroid (1,2), centroid_given 1, attributes {"b":2} */ }
#[test] fn latest_given_centroid_wins() { /* [Some((1,2)), Some((3,4))] -> (3,4); across two batches too */ }
#[test] fn centroid_is_not_removed_by_a_later_row_without_one() {}
#[test] fn attributes_last_write_wins() {}
#[test] fn undeclared_authority_names_the_key() { /* message contains "authority key acme" (SQL1 assert_resolved wording) */ }
#[test] fn undeclared_area_type_names_the_key() {}
#[test] fn blank_code_and_blank_name_are_refused() { /* "  " for each */ }
#[test] fn failed_batch_writes_nothing() {}
#[test] fn transaction_commits_several_writes_together() {}
#[test] fn transaction_rolls_back_everything_when_the_last_write_fails() { /* areas, names and codes succeed, a later put_codes fails: no area, name or code row remains */ }
#[test] fn name_for_unknown_area_names_the_key() {}
#[test] fn duplicate_names_converge_with_null_locale_equal() { /* SQL1:150-162 NULLS NOT DISTINCT */ }
#[test] fn name_writes_trigrams_and_count() { /* "Harris County": name_norm "harris county"; trigram_count and name_trigram rows == trigrams(..).len() */ }
#[test] fn official_name_follows_elixir_rule() { /* every case of EX/test/pgtap/catalog/test_official_name.sql; rule at SQL1:2029-2052 */ }
#[test] fn codes_are_idempotent_and_indexed() { /* (fips, 48201) twice -> one row; EXPLAIN QUERY PLAN of the lookup has a SEARCH on area_code, not a SCAN */ }
#[test] fn key_formats_are_enforced() { /* authority "Census", area type "County", code type "Fips" -> Err */ }
#[test] fn sources_record_every_declared_field() { /* attribution, members, cache_key, operator_supplied round-trip; a source key with ':' is accepted; bytes 0 is refused */ }
```

- [x] **Step 2: Run to see them fail.** `cargo test -p geogenius --test writer_areas`.
- [x] **Step 3: Implement.** Read `SQL1:2029-2052` and `test_official_name.sql` before writing `official_name` maintenance; port that rule. Reduce each slice per key before writing: centroid = the last `Some`, attributes = the last occurrence.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Write areas, names and codes into a release file`.

---

### Task 9: ReleaseWriter — boundaries, relations, retirement, observations

Ports `put_boundaries` (`SQL2`) and the relation writes (`SQL1:2800-3066`).

**Files:**
- Create: `src/writer/{boundaries,relations}.rs`
- Test: `tests/writer_boundaries.rs`, `tests/writer_relations.rs`

**Interfaces:**
- Consumes: Tasks 4, 5, 6, 8.
- Produces:
  - `BoundaryInput { pub area_key: String, pub geometry: geo_types::Geometry<f64>, pub source: SourceRef, pub valid_from: Option<String>, pub valid_to: Option<String>, pub source_properties: serde_json::Map<String, serde_json::Value> }`
  - `PreparedBoundary` (opaque; `Send`; holds the area key, WKB of canonical and display geometry, flags, interior point, `area_m2`, envelope, source and properties) with `bytes(&self) -> usize`
  - `writer::prepare_boundary(input: &BoundaryInput) -> Result<PreparedBoundary>` — pure CPU work, safe to call from any thread; an error names the area key
  - `BoundaryStats { pub written: u64, pub repaired: u64, pub display_repaired: u64, pub display_fell_back: u64 }`
  - `ReleaseWriter::put_boundaries(&mut self, prepared: &[PreparedBoundary]) -> Result<BoundaryStats>`
  - `AssertedRelation { pub parent_area_key: String, pub child_area_key: String, pub relation_type: RelationType }`
  - `MeasuredRelation { pub parent_area_id: i64, pub child_area_id: i64, pub measurement: Measurement }`
  - `ReleaseWriter::put_asserted_relations(&mut self, edges: &[AssertedRelation]) -> Result<u64>` (rows written after duplicates converge)
  - `ReleaseWriter::delete_measured_relations(&mut self) -> Result<u64>`
  - `ReleaseWriter::put_measured_relations(&mut self, rows: &[MeasuredRelation]) -> Result<u64>`
  - `ReleaseWriter::retire_area(&mut self, area_key: &str, retired_at: &str, successor_area_key: Option<&str>) -> Result<()>`
  - `ArtifactOrigin { Downloaded, Cached, OperatorSupplied }`; `ArtifactObservation { pub logical_name: String, pub sha256: String, pub bytes: i64, pub origin: ArtifactOrigin }`
  - `ReleaseWriter::record_observations(&mut self, observations: &[ArtifactObservation]) -> Result<()>`

- [x] **Step 1: Write the failing tests.** `tests/writer_boundaries.rs`:

```rust
#[test] fn boundary_row_and_envelope_are_written() { /* geom decodes to the accepted shape; boundary_rtree has one row whose box contains geographic_envelope */ }
#[test] fn stored_envelope_is_geographic() { /* polygon [-10,10]x[40,45]: rtree max_y >= 45.4385485; a ring with edge (179,0)->(-179,0): rtree min_x <= -180, max_x >= 180 */ }
#[test] fn boundary_source_release_is_the_named_one() { /* two sources; each boundary's source_release_id is the SourceRef's, not the first source's */ }
#[test] fn unknown_source_ref_is_refused() {}
#[test] fn unknown_area_names_the_key() {}
#[test] fn invalid_geometry_error_names_the_area() { /* "census:county:06075: geometry must not be empty" */ }
#[test] fn rewriting_a_boundary_replaces_it() { /* rewrite with a disjoint polygon: one boundary row, one rtree row, the new envelope inside the stored box, and a box query at the old place finds nothing */ }
#[test] fn repeated_boundary_in_one_batch_keeps_the_last() {}
#[test] fn stats_count_repairs_and_display_outcomes() { /* a bowtie, the Broadmoor shape, the collapsing shape */ }
#[test] fn area_without_given_centroid_gets_an_interior_point() { /* centroid_given 0; point is covered by the boundary */ }
#[test] fn given_centroid_survives_a_boundary_write() {}
#[test] fn centroid_rtree_holds_only_areas_without_boundary() { /* a given centroid adds a row; changing it moves the row; adding a boundary removes it; a later area upsert does not bring it back */ }
#[test] fn failed_batch_writes_nothing() {}
#[test] fn page_of_areas_and_boundaries_is_atomic() { /* inside transaction(): upsert_areas, put_names, put_codes, then put_boundaries naming an unknown source -> nothing of the page remains */ }
#[test] fn prepare_boundary_is_callable_from_other_threads() { /* std::thread::scope, results collected in input order */ }
```

`tests/writer_relations.rs`:

```rust
#[test] fn asserted_relation_has_no_measurements() {}
#[test] fn assertion_overwrites_measurement_for_the_same_pair() { /* EX/lib/geo_genius/pipeline/relate.ex:13-19 */ }
#[test] fn repeated_assertions_converge_to_one_row() { /* 3 identical edges in -> returns 1 */ }
#[test] fn delete_measured_leaves_asserted() {}
#[test] fn relation_to_unknown_area_names_the_key() {}
#[test] fn self_relation_is_refused() {}
#[test] fn retire_area_sets_fields_and_refuses_self_successor() {}
#[test] fn observations_are_recorded_per_artifact() {
    // unknown logical_name, wrong digest, wrong size -> Err each; an identical repeat is a no-op, a conflicting one Err;
    // an optional artifact that was missing keeps NULL observations; a failed batch changes nothing stored before it
}
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** `prepare_boundary` = `accept` + `area_m2` + `geographic_envelope` + `wkb::encode`.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Write boundaries, relations and artifact observations`.

---

### Task 10: Verification, finalize, inspecting a finished file, structural digest

Spec 7.3, 5.1, 8.8.

**Files:**
- Create: `src/verify.rs`, `src/writer/finalize.rs`, `tests/support/fixtures.rs` (`small_fixture()`)
- Test: `tests/verify.rs`, `tests/finalize.rs`, `tests/digest_pin.rs`

**Interfaces:**
- Consumes: Tasks 8, 9.
- Produces:
  - `verify::VerificationReport { pub ok: bool, pub failures: Vec<String>, pub area_count: i64, pub boundary_count: i64 }`
  - `verify::verify_release(conn: &mut SqliteConnection) -> Result<VerificationReport>`
  - `verify::structural_digest(conn: &mut SqliteConnection) -> Result<String>` (lowercase hex SHA-256)
  - `verify::ReleaseSummary { pub meta: ReleaseMeta, pub report: VerificationReport, pub structural_digest: String, pub has_statistics: bool }`
  - `verify::inspect_release(path: &Path) -> Result<ReleaseSummary>` — opens a closed release file read-only, checks the application id and format, reads `meta`, verifies, digests. `has_statistics` says whether `sqlite_stat1` exists. Nothing in the file proves that it was synced, and this function does not claim it.
  - `writer::FinalizedRelease` — opaque, not `Clone`, private fields; `path(&self) -> &Path`, `meta(&self) -> &ReleaseMeta`. Its only constructor is `ReleaseWriter::finalize(self) -> Result<FinalizedRelease>`, which returns it only after `ANALYZE` succeeded, the connection reported `delete` journal mode and closed, and every required sync succeeded. Plan 2's `finish_run` takes it, so a file whose sync failed cannot be completed.

- [x] **Step 1: Write the failing tests.** `tests/verify.rs` — one test per failure string of spec 7.3, each asserting the exact string and `ok == false`; for each of the two spatial indexes, three corruptions made directly in SQL (an entry deleted, an orphan entry inserted, a bound shrunk), each failing verification; plus:

```rust
#[test] fn geometry_is_required_by_collection_or_by_type() {
    // the full table (SQL1:3113-3126: collection OR type; an absent type value counts as false):
    //  collection true,  type Some(true)  -> boundary required
    //  collection true,  type Some(false) -> required (a type cannot switch the collection rule off)
    //  collection true,  type None        -> required
    //  collection false, type Some(true)  -> required
    //  collection false, type Some(false) -> not required
    //  collection false, type None        -> not required
}
#[test] fn counts_are_reported() {}
#[test] fn inspect_release_reads_identity_report_and_digest() {}
#[test] fn inspect_release_reports_missing_statistics() { /* has_statistics == false before finalize() */ }
#[test] fn inspect_release_refuses_a_foreign_file() {}
```

`tests/finalize.rs`:

```rust
#[test] fn finalized_file_is_in_delete_journal_mode_with_no_sidecars() { /* PRAGMA journal_mode == "delete"; no -wal, -shm or -journal file beside it */ }
#[test] fn finalized_file_opens_read_only_and_has_statistics() { /* sqlite_stat1 exists */ }
#[test] fn finalized_release_names_its_path_and_identity() {}
// The next two inject a failing sync through a crate-private function, so they are unit tests in src/writer/finalize.rs:
#[test] fn failed_file_sync_returns_no_finalized_release() {}
#[cfg(unix)]
#[test] fn failed_directory_sync_returns_no_finalized_release() {}
#[test] fn digest_ignores_insertion_order() { /* same content written in two orders -> same digest */ }
#[test] fn digest_ignores_run_identity_and_derived_measurements() { /* different release_id/run_id/built_at, and area_m2 or a coverage nudged by 1e-9 directly in SQL -> same digest */ }
#[test] fn digest_changes_with_structure() { /* each changes it: a name, a code, one coordinate bit, a relation's class, measured vs asserted, repaired flag, a given centroid */ }
#[test] fn digest_ignores_the_class_of_a_near_threshold_relation() {
    // a measured relation with child_coverage 0.9990000004 stored as contains vs one with 0.9989999996 stored as mostly_contains
    // -> same digest; the same pair of classes at coverages 0.9995 / 0.9985 -> different digests
}
```

`tests/digest_pin.rs`:

```rust
#[test] fn fixture_release_digest_is_pinned() {
    // builds tests/support/fixtures.rs::small_fixture() (about 40 areas: nested, shared-edge, overlapping, one repaired bowtie,
    // one Broadmoor shape, one square ending at longitude 180, one unsplit antimeridian band; no coverage within 1e-6 of a threshold)
    // with measured relations from geom::overlay::measure_pair, and compares the digest with a constant in this file.
}
#[test] fn derived_measurements_are_within_tolerance_of_pinned_values() { /* 10 areas and 10 distances pinned as decimal constants; 1e-9 relative */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** `finalize`: `ANALYZE`; `PRAGMA journal_mode=DELETE`; close the connection; reopen the file with `OpenOptions::new().write(true)` (no truncate) and `sync_all`; on Unix `sync_all` the directory too; any sync error is returned. Digest input (spec 8.8): tables in a fixed order, rows ordered by natural key with row ids replaced by `area_key`; included — declarations, sources, artifacts with observed digest and size, area fields, given centroids, names, codes, geometry and display bytes, `repaired`, each relation's pair and measured/asserted flag, and its class unless it is measured with `near_threshold(child_coverage)`; excluded — `meta`, `area_m2`, intersection areas, coverages, computed centroids, origins.
- [x] **Step 4: Run, then pin.** Run once, paste the digest and the decimal constants into `digest_pin.rs`, run again → PASS. **[CI]** both tests on every matrix target with the same constants, and the Windows sync path. A target whose digest differs is reported with the first differing table row; do not move a field out of the digest to make it pass.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Verify and finalize release files with a structural digest`.

---

### Task 11: Measured-relation engine, measured at national shape

Spec 8.4. Retires: "is pure-Rust relation building fast enough, and how often does each rule apply".

**Files:**
- Create: `src/relate.rs` (feature `import`), `src/testing/synth.rs` (feature `test-support`), `benches/relate.rs` (`required-features = ["test-support"]`)
- Test: `tests/relate.rs` (`required-features = ["test-support"]`)

**Interfaces:**
- Consumes: Tasks 6, 9.
- Produces:
  - `relate::RelateOptions { pub wave_bytes: usize /* 256 MiB */, pub chunk_bytes: usize /* 32 MiB */ }` with `Default`; both must be positive
  - `relate::RelateProgress { pub parents_done: u64, pub parents_total: u64, pub relations: u64 }`
  - `relate::RelateStats { pub parents: u64, pub pairs: u64, pub no_interior_contact: u64, pub covered: u64, pub overlaid: u64, pub retried: u64 /* also counted in overlaid */, pub unresolved: u64, pub zero_area: u64, pub contains: u64, pub mostly_contains: u64, pub overlaps: u64, pub near_threshold: u64, pub peak_inflight_bytes: u64 }`
  - `relate::rebuild_measured(writer: &mut ReleaseWriter, pool: &rayon::ThreadPool, options: &RelateOptions, cancelled: &(dyn Fn() -> bool + Sync), progress: &mut dyn FnMut(RelateProgress)) -> Result<RelateStats>`
  - `testing::synth::national(scale: f64, seed: u64) -> National`; `National { pub layers: Vec<Layer> }`; `Layer { pub name: &'static str, pub rank: i32, pub features: Vec<Feature> }`; `Feature { pub state_fips: String, pub usps: String, pub code: String, pub name: String, pub geometry: MultiPolygon<f64> }`; `National::areas(&self) -> Vec<(AreaInput, BoundaryInput)>` (authority `census`, area type = layer name, code = `code`) and `National::declarations(&self) -> (Vec<AuthorityDecl>, Vec<AreaTypeDecl>)`. `National::source(&self) -> SourceInput` returns the one synthetic source every boundary names (`source_key` `synthetic:national`, `release_key` `v1`, `provider` and `license` `synthetic`, no attribution, date or artifacts); a fixture calls `put_sources` with it first.

  The generator is the one workload both this plan and plan 3 measure, so its shape is fixed here. At `scale = 1.0`, deterministic for a seed:

  | Layer | Rank | Features | `code` | Shape |
  |---|---|---|---|---|
  | `state` | 10 | 56 | the USPS code | a jagged tiling of longitude −125..−67, latitude 25..49; 20,000–100,000 vertices each; neighbours share border vertices exactly |
  | `county` | 20 | 3,235 | state FIPS + 3 digits | tile each state; reuse the state's border vertices exactly; share edges with each other |
  | `place` | 30 | 19,733 | state FIPS + 5 digits | 20–400 vertices; of places and CDPs together about 70 % lie strictly inside one county, 10 % share part of a county border exactly, 20 % straddle a county border |
  | `cdp` | 31 | 12,896 | state FIPS + 5 digits (distinct from places) | as `place` |
  | `zcta` | 40 | 33,791 | 5 digits | tile each state independently of its counties, so most cut across places and some across counties |

  That is 69,711 boundaries, the production count (spec Appendix C). `state_fips`/`usps` are the 56 real pairs (50 states, DC 11, AS 60, GU 66, MP 69, PR 72, VI 78), so plan 3 can write the same features as provider-shaped files. For `0 < scale <= 1` each non-state count is `max(1, round(count × scale))`, halves up; states number 56 at `scale >= 0.1` and `max(1, round(560 × scale))` below it. At 0.01 the counts are 6, 32, 197, 129 and 338 (702 in all). State vertex counts scale down in proportion; the ranges above are for scale 1.

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn equal_ranks_produce_nothing() {}
#[test] fn parent_rank_must_be_lower() { /* relation rows only where parent rank < child rank */ }
#[test] fn rebuild_deletes_measured_and_keeps_asserted() {}
#[test] fn result_is_independent_of_thread_count_and_budgets() { /* 1 vs 8 threads; wave_bytes/chunk_bytes tiny vs default: identical relation rows (pairs and classes); measurements equal to the bit on one machine */ }
#[test] fn engine_matches_measure_pair_on_scaled_fixture() { /* national(0.01, 1): every pair's Option-ness, class and measurements equal measure_pair's */ }
#[test] fn cancellation_stops_between_waves() { /* cancelled() true after the first progress call -> Err(Error::Cancelled); waves already written are whole */ }
#[test] fn progress_is_reported_per_wave_and_ends_at_total() {}
#[test] fn inflight_bytes_stay_within_the_wave_budget() {
    // national(0.01, 1) with wave_bytes = 4 MiB, chunk_bytes = 1 MiB:
    // peak_inflight_bytes <= max(wave_bytes, largest single parent blob + child blob)
}
#[test] fn oversized_parent_or_child_travels_alone() {
    // an oversized parent and an oversized child, separately; and wave_bytes 1 MiB with chunk_bytes 32 MiB over many small
    // children: the peak bound above holds, and relations equal those of the default budgets
}
#[test] fn generator_is_deterministic_and_shaped() { /* same seed -> identical bytes; layer counts at scale 0.01; every geometry valid; codes match the rules above */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** The calling thread owns the connection and walks parents, and each parent's candidates of higher rank (through `boundary_rtree`), in `area_key` order.
  - It reads candidate ids and WKB lengths before loading any blob. Every live WKB buffer counts toward `peak_inflight_bytes`: the parent, chunks being built, and units waiting in the wave.
  - A unit of work is one parent and one chunk of children. A chunk holds at most `chunk_bytes`, and at most what the wave has left after its parent. The wave runs before a unit that would not fit is loaded.
  - A single parent–child pair that alone exceeds a budget is processed with nothing else in flight. That exception never admits several children.
  - `pool.install` runs a wave: each task decodes its unit, builds its own `ParentMeasurer`, measures and returns rows. The calling thread writes them in input order as one transaction, reports progress and checks `cancelled`.
  - A measured row never replaces an asserted row for the same pair. No other pool, no channel, no shared cache.
- [x] **Step 4: Test, then measure.** `cargo test -p geogenius --features test-support --test relate` → PASS. Declare `[[bench]] name = "relate"` with `harness = false`; run `cargo bench -p geogenius --features test-support --bench relate`. It times one complete rebuild of a prebuilt `national(1.0, 1)` (setup time reported separately, no automatic repeats); take peak memory from the benchmark executable, not from cargo. Record under "Task 11": machine, threads, wall time, peak resident memory (for example from `/usr/bin/time -v`), and every field of `RelateStats`. Reference figure: the Postgres version took 48 minutes for this boundary count on an 8 GB machine (spec Appendix C). **Report as a miss** if wall time exceeds 48 minutes or peak resident memory exceeds 4 GB, with the share of time spent in pairs that took the overlay rule; do not add a speed-up without the owner's go-ahead. If the environment cannot run the full scale (time or memory limits), run the largest scale it can, record that scale, and list the full-scale run as open.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Build measured relations in parallel with progress and cancellation`.

---

## Hand-off at the end of this plan

Report, in this order: what passed locally; what a CI run confirmed (with its URL) and what is still unconfirmed on Windows or macOS; whether tier B was recorded; every measured number and every miss (`docs/measurements.md`); every place a named crate fell short and what was done; anything a step told you to stop and report. Plan 2 starts only after the owner has read this.

## Self-review record

- Spec coverage: 3 and Appendix B (Task 1, Global Constraints), 5.1 (Tasks 1, 2, 10), 6.1/6.2 (Tasks 2, 8, 9), 7.3 (Task 10), 7.6 primitives (Task 2), 8.1–8.2 (4), 8.3 (5), 8.4 (5, 6, 11), 8.5 (3), 8.6 formula (7), 8.8 (10). Sections 7.1–7.2, 7.4–7.5, 9–12 belong to plans 2–4.
- Types defined before use: `file_uri` (1) → `open_release_read` (2); `RunId`, `ReleaseId` (2) → `ReleaseMeta` (8) → `ReleaseSummary` (10); `BBox` (5) → `PreparedBoundary` (9); `Measurement`, `RelationType`, `ParentMeasurer` (6) → `MeasuredRelation` (9) → `rebuild_measured` (11); `SourceRef` (8) → `BoundaryInput` (9); `AreaInput`, `BoundaryInput`, declarations (8, 9) → `National` (11).
- Task order and features: no task uses a later task's code; tests needing `import` or the generator are in targets with `required-features = ["test-support"]` (Task 11 only); `tier-b` gates `golden_postgis.rs`; nothing in Tasks 1–10 needs Rayon.
- No leftovers of dropped designs: no subdivision, parts, margins, WAL release files, rename-into-place, lock crate, lock deletion, helper binaries, `BooleanOps`, unsigned geodesic area, coverage rounding, shared prepared-geometry cache, `set_attach_write_enabled`, or bit-pinned distances.
- Review Focus lines 1–5 name tests in Tasks 4, 4, 5, 5 and 6.
- Portability: no absolute paths, no private sources; every Windows/macOS claim is marked [CI]; the only owner-only step is Task 3 Step 5, and nothing consumes it; no step tells the implementer to commit.
