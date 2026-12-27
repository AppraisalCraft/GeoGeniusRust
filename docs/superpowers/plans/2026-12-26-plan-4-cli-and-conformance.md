# GeoGenius Rust Plan 4 of 4 (CLI, Conformance, Documentation) Implementation Plan

> **How to use this plan.** Work through the tasks in order. In each task: write the tests, run them and see them fail, implement, run them and see them pass, stop at the checkpoint. Steps use checkbox (`- [ ]`) syntax for tracking. Nothing here needs a skill, a plugin or a sub-agent; use them if you have them.

**Goal:** A `geogenius` command that replaces the Elixir mix tasks, a conformance suite transcribed from the Elixir tests, one import of real public data, and the documentation a host needs.

**Architecture:** `geogenius-cli` is a thin binary over the library: it parses arguments, registers the built-in and US providers, calls one library function, and prints text or JSON. It holds no defaults of its own and starts no async runtime. Conformance cases are data files run by one test, with an inventory that accounts for every Elixir SQL assertion.

**Tech Stack:** as plans 1–3, plus `clap` 4.6 (`derive`, `env`), `indicatif` 0.18, `ctrlc` 3; dev: `assert_cmd` 2.2.

**Spec:** `docs/superpowers/specs/2026-12-26-geogenius-rust-design.md` sections 8.5, 12, 15 and Appendix B. Depends on plans 1–3.

## Revisit after plan 3

Before starting, read the hand-offs of plans 1–3 and `docs/measurements.md`, and adjust only what these results touch:

| Earlier result | What it changes here |
|---|---|
| Tier B recorded or not (plan 1 Task 3) | Task 7's differences document may say "agrees with PostGIS" only for what tier B recorded green; otherwise it says "agrees with the reference values of tier A" |
| `attached_tables!` shipped, or `sql_query` helpers instead (plan 2 Task 11) | What Task 7's `diesel-joins.md` documents |
| Read-path speed-ups applied or not (plan 2 Task 12) | One sentence in `querying.md` |
| Every measured miss (plans 1–3) | Listed in `operations.md` under known limits, with the numbers |
| Shapefile crate extended or replaced (plan 3 Task 7) | What Task 6 reports when an archive is refused |
| Final names of `ImportError`, `CandidateError`, plan/outcome types (plans 2–3) | The exit-code mapping of Task 2 and the JSON shapes of Task 3; the code as built wins |

## Global Constraints

- Everything in plan 1's Global Constraints and its "Test layout" applies unchanged (toolchain, MIT, CompLocker read-only, `EX/` reference clone at `1ef4a47`, reuse first, **[CI]** for Windows/macOS, measurement rules, **[OWNER]** steps, checkpoints with no instruction to commit, no AI attribution, synthetic fixtures).
- The CLI adds no behaviour: every rule lives in the library and is tested there. The CLI carries no default for a timeout, a size, a limit or a thread count; an absent flag means the library's default.
- `publish`, `rollback`, `retire` and `gc` change nothing without `--yes`, and without it open the root through `Catalog::inspect` and call the library's `plan_*` function.
- Exit codes: 0 success; 1 the operation failed; 2 usage error; 3 the candidate was refused (`CandidateError`); 130 cancelled by the user.
- Results go to stdout; progress and diagnostics go to stderr.
- Nothing is published to crates.io and no release is tagged.

## Review Focus

1. **A dry run must change nothing on disk**, including lock files and journals (Task 3: `without_yes_nothing_changes`).
2. **Ctrl-C, and Ctrl-Break on Windows, must cancel an import cleanly** — even when it arrives before the run is registered — with the run recorded failed with `cancelled`, the lock released, and retry working (Task 2: `interrupt_cancels_cleanly`, `interrupt_before_registration_is_not_lost`).
3. **Importing a completed release must be refused as protected**, exit 3, not reported as success (Task 2: `import_of_a_completed_release_exits_3_protected`).
4. **No Elixir SQL assertion may be dropped silently:** every one has a row in the inventory (Task 5: `inventory_accounts_for_every_assertion`).
5. **The real data that broke the Elixir import must import here** (Task 6: `network_neighborhoods_import`).

---

## File Structure

```
crates/geogenius-cli/Cargo.toml, LICENSE
crates/geogenius-cli/src/main.rs             argument parsing, provider registration, dispatch
crates/geogenius-cli/src/output.rs           text and JSON printing, exit codes
crates/geogenius-cli/src/cmd/{check,cache,import,status,lifecycle,artifacts,query}.rs
crates/geogenius-cli/tests/                  one file per task
crates/geogenius/src/catalog/check.rs        Catalog::check
conformance/vectors/*.json                   Task 5
conformance/inventory.tsv                    Task 5: source file, line, disposition
conformance/README.md
crates/geogenius/tests/conformance.rs
crates/geogenius/tests/support/vector_fixtures.rs
crates/geogenius-us-providers/tests/network_neighborhoods.rs   Task 6
README.md, LICENSE, crates/*/LICENSE, docs/guide/*.md           Task 7
```

---

### Task 1: CLI scaffold, global flags, `check`, `cache add`

**Files:**
- Create: `crates/geogenius-cli/{Cargo.toml,src/main.rs,src/output.rs,src/cmd/check.rs,src/cmd/cache.rs}`, `crates/geogenius/src/catalog/check.rs`; add the CLI to the workspace
- Test: `crates/geogenius-cli/tests/cli_basics.rs`

**Interfaces:**
- Consumes: plan 2 `Catalog::open_with`, `Layout`; plan 1 `assert_features`, `inspect_release`; plan 3 `DirCache`, `Cache::add`, `ProviderRegistry::with_builtins`, `geogenius_us_providers::register`.
- Produces:
  - binary `geogenius` with global flags `--root <dir>` (env `GEOGENIUS_ROOT`), `--manifests <dir>` (repeatable; env `GEOGENIUS_MANIFESTS`, separated as the platform separates path lists), `--cache <dir>` (env `GEOGENIUS_CACHE`; default `<root>/cache`), `--json`, `-v/--verbose`
  - `geogenius check`; `geogenius cache add <file>...`
  - library: `Catalog::check(&self) -> Result<CheckReport>` with `CheckReport { pub sqlite_version: String, pub rtree: bool, pub json: bool, pub root_writable: bool, pub cache_writable: bool, pub registry_format: i32, pub releases_ok: Vec<String>, pub problems: Vec<String> }`. The library does not know which providers a binary registered, so the CLI's `check --json` document is the report plus a `providers` array the CLI adds from its own registry.

- [x] **Step 1: Write the failing tests** (`assert_cmd`):

```rust
#[test] fn help_lists_every_command() { /* import, retry, status, publish, rollback, retire, gc, cache, artifacts, check, query */ }
#[test] fn missing_root_is_a_usage_error() { /* exit 2; names --root and GEOGENIUS_ROOT */ }
#[test] fn check_on_fresh_root_passes_and_creates_it() { /* exit 0; prints the SQLite version and "rtree: yes" */ }
#[test] fn check_reports_unwritable_cache() { /* exit 1; names the cache path */ }
#[test] fn check_reports_a_release_file_with_wrong_format() {}
#[test] fn check_json_is_one_document_with_the_report_and_providers() { /* "providers" holds geojson, csv, shapefile, simplemaps, census_tiger, zillow_neighborhoods */ }
#[test] fn cache_add_stores_by_digest_and_prints_it() { /* prints "<sha256>  <bytes>  <file>"; object exists at <cache>/sha256/<hex>; adding again is a no-op */ }
#[test] fn cache_add_of_a_missing_file_exits_1() {}
#[test] fn paths_with_spaces_and_unicode() { /* --root "<tmp>/gé o root" --manifests "<tmp>/m a" */ }
#[test] fn env_vars_supply_flags_and_flags_win() {}
```

- [x] **Step 2: Run to see them fail.** `cargo test -p geogenius-cli --test cli_basics`.
- [x] **Step 3: Implement.**
- [x] **Step 4: Run.** PASS. **[CI]** `paths_with_spaces_and_unicode` and `env_vars_supply_flags_and_flags_win` on Windows (path-list separator `;`).
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Add geogenius CLI with check and cache commands`.

As built: `serde` is a normal dependency of the library now, because the types the command prints implement `Serialize` in every build. `Catalog::inspect_with(layout)` was added so that `--cache` reaches read-only commands, and `Catalog::check` so that the checks are in the library. `--verbose` prints the library's `tracing` output. An `InvalidArgument` from any command exits with 2. A relative `--root` is made absolute. **[CI]** waits for the next push.

---

### Task 2: `import`, `retry`, `status`

Replaces `mix geo_genius.import` and `mix geo_genius.status` (`EX/README.md:490-503`).

**Files:**
- Create: `src/cmd/{import,status}.rs`
- Test: `tests/cli_import.rs`

**Interfaces:**
- Consumes: plan 3 `Importer::{import_blocking, retry_blocking}`, `ImportError`, `ImportEvent`; plan 2 `Catalog::{inspect, runs, run, published_release, releases}`.
- Produces: `geogenius import --collection C --release R [--publish] [--threads N] [--downloads N] [--shapefile-mode native|ogr2ogr]`; `geogenius retry --run RUN [--publish] [--threads N] [--downloads N] [--shapefile-mode native|ogr2ogr]` (loads the manifest named by the run's own collection and release, then calls `retry_blocking`); `geogenius status [--collection C] [--run RUN]`. `import` and `retry` always run in this process and show progress until the run ends.

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn import_runs_to_completion_and_prints_run_and_release_ids() { /* exit 0; stdout names run id, release id, "completed", "not published" */ }
#[test] fn import_json_reports_final_status_with_metrics() {}
#[test] fn import_publish_publishes() {}
#[test] fn failed_import_exits_1_and_prints_phase_message_and_retry_hint() { /* "geogenius retry --run <id>" */ }
#[test] fn second_import_of_a_failed_release_exits_3_naming_the_run() {}
#[test] fn import_of_a_completed_release_exits_3_protected() { /* identical manifest; message says the release is protected; registry unchanged */ }
#[test] fn import_of_a_live_release_exits_3() {}
#[test] fn unrecorded_outcome_exits_1_and_says_the_outcome_is_unknown() { /* ImportError::Unrecorded: prints the run id when there is one, the original cause, and "geogenius status --run" */ }
#[test] fn retry_runs_a_new_attempt() {}
#[test] fn retry_loads_the_manifest_named_by_the_run() { /* an edited manifest file is picked up: attempt 2 records the new manifest */ }
#[test] fn retry_accepts_shapefile_mode() { /* a run that failed on a projected .prj succeeds on retry with --shapefile-mode ogr2ogr and a fake ogr2ogr on PATH */ }
#[test] fn retry_of_an_unknown_run_exits_3_not_found() {}
#[test] fn retry_of_a_live_run_exits_3_not_failed() {}
#[test] fn retry_of_an_abandoned_run_works_directly() {}
#[test] fn interrupt_cancels_cleanly() {
    // spawn `import` against a local server that stalls; poll `geogenius status --json` (not stdout text) until the run is
    // "downloading"; then send SIGINT (unix), or CTRL_BREAK_EVENT to the child's own process group (windows:
    // child created with CREATE_NEW_PROCESS_GROUP) -> exit 130; status shows failed with error "cancelled";
    // the lock is free; a following `retry` succeeds
}
#[test] fn interrupt_before_registration_is_not_lost() {
    // env GG_CLI_TEST_PAUSE_BEFORE_IMPORT=<file> (honoured only in debug builds) makes the command wait, after installing
    // its handler and before calling the library, until the file exists. Send the signal during the pause, then create the file:
    // exit 130, and the run - registered by then or not - is not left live (status shows none, or failed "cancelled")
}
#[test] fn status_lists_runs_and_published_release_per_collection() {}
#[test] fn status_of_an_abandoned_run_says_abandoned_and_how_to_retry() {}
#[test] fn status_run_shows_progress_for_a_live_run() {}
#[test] fn status_on_a_missing_root_exits_1_and_creates_nothing() { /* status uses Catalog::inspect */ }
#[test] fn absent_flags_use_library_defaults() { /* --threads/--downloads reach ImportOptions; without them ImportOptions::default() is used unchanged */ }
#[test] fn unknown_manifest_names_the_directories_searched() {}
#[test] fn missing_operator_file_says_how_to_add_it() { /* stderr contains "geogenius cache add" */ }
#[test] fn progress_goes_to_stderr_not_stdout() {}
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** No async runtime in the CLI. Order inside `import` and `retry`: create a `CancellationToken`; install the handler — `ctrlc::set_handler(move || token.cancel())`, which covers Ctrl-C and, on Windows, Ctrl-Break — **before** anything is registered; build the `Importer` with an observer that drives the progress display; call `import_blocking(request, &token)` / `retry_blocking(..)`, which returns only when the run's outcome is recorded; map the result to an exit code (a run that failed with error `cancelled` after the handler fired is 130). If `ctrlc` does not deliver Ctrl-Break on Windows (the [CI] run of `interrupt_cancels_cleanly` shows it), use `SetConsoleCtrlHandler` through the `windows-sys` crate for that platform and say so in the hand-off. Progress bars via `indicatif`, off when stderr is not a terminal.
- [x] **Step 4: Run.** PASS on Linux. **[CI]** both interrupt tests on Windows and macOS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Import, retry and inspect runs from the CLI`.

As built: `import --json` prints a failed run on stdout too and still exits with 1 or 130. An import without `--manifests` or `GEOGENIUS_MANIFESTS` is a usage error. Both interrupt tests fail when the handler does not cancel, which was tried. **[CI]** waits for the next push.

---

### Task 3: `publish`, `rollback`, `retire`, `gc`, `artifacts`

**Files:**
- Create: `src/cmd/{lifecycle,artifacts}.rs`
- Test: `tests/cli_lifecycle.rs`

**Interfaces:**
- Consumes: plan 2 `Catalog::{inspect, plan_publish, publish, plan_rollback, rollback, plan_retire, retire_releases, plan_gc, gc, release, published_release, release_artifacts}` and their outcome types (`PublishOutcome`, `RollbackOutcome`, `RetireOutcome`, `GcPlan`, `ReleaseArtifact`), which gain `serde::Serialize` here.
- Produces: `geogenius publish --collection C --release R [--yes]`; `geogenius rollback --collection C [--yes]`; `geogenius retire --collection C --keep N [--yes]`; `geogenius gc [--yes]`; `geogenius artifacts --collection C [--release R]`. Dry-run output: text lines beginning `Would `; with `--json`, one document `{"dry_run": true, "would": <the plan function's result>}`. A real run prints `{"dry_run": false, "did": <the outcome>}`.

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn without_yes_nothing_changes() {
    // for each of publish, rollback, retire, gc, with and without --json: exit 0; text output starts "Would ",
    // JSON output has "dry_run": true; the directory listing and every file's bytes and mtime are identical before and after
    // (no lock file, no journal, no deleted orphan)
}
#[test] fn dry_run_on_a_missing_root_exits_1_and_creates_nothing() {}
#[test] fn dry_run_reports_the_same_refusal_the_real_run_would() { /* publish of an unknown release; rollback with no previous: exit 1 with the library's message, with and without --yes */ }
#[test] fn publish_yes_moves_the_pointer_and_prints_release_and_previous() {}
#[test] fn publish_of_the_published_release_says_already_published() {}
#[test] fn publish_of_unverifiable_release_exits_1_listing_failures() {}
#[test] fn rollback_yes_swaps_and_prints_both_releases() { /* "now" and "was" */ }
#[test] fn rollback_errors_use_the_library_messages() { /* unknown collection; no previous release */ }
#[test] fn retire_dry_run_lists_exactly_what_retire_yes_then_retires() {}
#[test] fn retire_prints_release_ids_so_a_host_can_prune_its_projections() {}
#[test] fn retire_reports_files_deleted_and_files_deferred_because_in_use() {}
#[test] fn retire_keep_zero_is_a_usage_error() {}
#[test] fn gc_yes_removes_leftovers_and_reports_them_the_runs_it_marked_failed_and_what_it_skipped() {}
#[test] fn artifacts_lists_every_field_for_published_and_named_release() {
    // JSON per artifact: logical_name, source_key, source_release_key, url, operator_supplied, format, cache_key, required,
    // expected_sha256, expected_bytes, observed_sha256, observed_bytes, validated_at, origin, path, present
}
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.**
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Publish, roll back, retire and collect garbage from the CLI`.

As built: with `--yes`, a root without a catalog is an error, not a new empty catalog. `without_yes_nothing_changes` also removes a lock file first, because that is what shows whether a dry run opened the catalog for writing; it fails when one does, which was tried.

---

### Task 4: `query`

**Files:**
- Create: `src/cmd/query.rs`
- Test: `tests/cli_query.rs`

**Interfaces:**
- Consumes: every `Snapshot` read of plan 2; `ResolveInput`, `AreaMatch`, `SeededMatch` gain `serde` derives here (field names as in spec 9.1; `Strategy` and `MatchMethod` as lowercase strings).
- Produces:
  - `geogenius query point --lon X --lat Y`
  - `query near --lon X --lat Y --radius-m R [--limit N | --no-limit]`
  - `query code --code-type T --value V [--parent KEY] [--parent-depth N]`
  - `query search <text> [--limit N | --no-limit]`
  - `query children|ancestors <area_key> [--depth N] [--classification c]...`
  - `query related <area_key> [--classification c]...` (no `--depth`: one level by definition)
  - `query resolve --input '<json>'`
  - shared filters: `--collection C`... `--type T`... (area types) `--release-id ID` `--include-retired`
  - Output: a JSON array of `AreaMatch`, always.

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn point_returns_area_matches_as_json() { /* objects with area_key, release_key, match_method "containment", codes as an object of arrays ({} when none) */ }
#[test] fn near_with_and_without_limit() {}
#[test] fn code_uses_code_type_and_type_filters_area_types() { /* `--code-type fips --value 48201 --type county`; `--type` alone never means a code type */ }
#[test] fn code_with_parent_scope_and_depth() {}
#[test] fn search_text_with_spaces_and_quotes() {}
#[test] fn children_and_ancestors_honour_depth_and_classification() {}
#[test] fn related_rejects_depth() { /* exit 2 */ }
#[test] fn resolve_takes_the_elixir_shaped_json() { /* '{"lon":0.25,"lat":0.25,"strategies":["code","containment"]}' */ }
#[test] fn library_argument_errors_exit_2_with_the_library_message() { /* out-of-range coordinates; `search ""` -> "query is required"; `--radius-m 0` -> "radius must be positive"; `--depth 0` -> "max depth must be at least 1" */ }
#[test] fn release_id_filter_reads_an_unpublished_release() {}
#[test] fn empty_result_is_an_empty_array_and_exit_0() {}
#[test] fn negative_longitude_parses_as_a_value_not_a_flag() { /* --lon -122.4 */ }
#[test] fn query_on_a_root_being_imported_into_reads_the_published_release() {}
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.**
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Query the catalog from the CLI`.

As built: tried on the real neighborhood release too; see `docs/measurements.md`.

---

### Task 5: Conformance vectors from the Elixir tests

Spec 8.5 states what must agree exactly and what may differ. This task turns the Elixir SQL test suites into data, one runner, and an inventory. (Numeric reference values from PostGIS are plan 1 Task 3; this task is behaviour.)

**Files:**
- Create: `conformance/README.md`, `conformance/inventory.tsv`, `conformance/vectors/{spatial,lookup,cascade,parent_scoping,hierarchy,seeded_reads,result_limit,publication,verification,official_name,identity,registration,retry}.json`
- Create: `crates/geogenius/tests/conformance.rs`, `crates/geogenius/tests/support/vector_fixtures.rs`

**Interfaces:**
- Produces: the vector file format —

```json
{
  "source": "test/pgtap/resolution/test_spatial.sql",
  "setup": [
    { "op": "complete", "collection": "demo", "release": "r1", "fixture": "nested", "publish": true }
  ],
  "cases": [
    { "line": 7,  "name": "an interior point matches both nested areas",
      "call": { "read": "areas_for_point", "lon": 0.25, "lat": 0.25 },
      "expect": { "count": 2 } },
    { "line": 13, "name": "a point in the outer area only matches one area",
      "call": { "read": "areas_for_point", "lon": 0.75, "lat": 0.75 },
      "expect": { "count": 1 } },
    { "line": 19, "name": "a point on the shared boundary matches both",
      "call": { "read": "areas_for_point", "lon": 0.0, "lat": 0.0 },
      "expect": { "count": 2 } },
    { "line": 62, "name": "a retired area is hidden",
      "steps": [ { "op": "complete", "collection": "demo_retired", "release": "r1", "fixture": "nested_b_retired", "publish": true } ],
      "call": { "read": "areas_for_point", "lon": 0.25, "lat": 0.25, "filter": { "collections": ["demo_retired"] } },
      "expect": { "count": 1 } }
  ]
}
```

  (The `expect` values above for lines 7, 13 and 19 are what `EX/test/pgtap/resolution/test_spatial.sql` asserts; take every other case's inputs and expectation from its own source line.)

  - `setup` and a case's `steps` are operations run in order against one fresh catalog per file. Only operations the library has: `complete` (build a named fixture through `begin_run`/`finish_run`, optionally publishing), `begin`, `fail`, `retry`, `publish`, `rollback`, `retire` (`keep`), `gc`. A case's `steps` persist for the cases after it, as the statements of a pgTAP file do.
  - **A released file is never changed.** Where a pgTAP file changes rows after publishing (for example `test_spatial.sql:62` retires an area with an `UPDATE`), the vector uses a separately built fixture that already has that state — `nested_b_retired` above — in its own collection or release.
  - `call` is a read (any `Snapshot` method, with its options, filter and — for plural reads — seeds) or a `lifecycle` query (`published_release`, `release_at`, `releases`, `runs`, `inspect_release`).
  - `expect` supports `count`; `keys` (ordered); `keys_unordered`; `rows` (ordered partial objects: any `AreaMatch` field, `seed_key`, grouped `codes`, `name`); `error_contains`; `candidate_error`; lifecycle fields (`release`, `previous`, `retired`, `events`, `status`, `failures`); and numbers with a tolerance class — `{"field": "coverage_of_input", "gt": 99.9}`, `{"field": "distance_m", "approx": 1234.5, "class": "distance"}`. Classes are spec 8.5's.
  - Named fixtures are built in `vector_fixtures.rs` with the public API; each reproduces the rows its pgTAP file inserts (read each file's own setup statements and any shared seed `EX/test/pgtap/run.sh` loads).

  The inventory, `conformance/inventory.tsv`, has three tab-separated columns — **source file, line, disposition** — and one row per assertion of every pgTAP file. `line` is the source line of the assertion, or `*` for a single row that covers a whole file. `disposition` is one of:

  | Disposition | Meaning |
  |---|---|
  | `vector` | a case with this source and line exists in `conformance/vectors/` |
  | `rust-test <test name>` | covered by the named Rust test (for writer, DDL and lifecycle assertions that are not a read) |
  | `differs <spec section>` | a deliberate difference; a vector or Rust test asserts the Rust behaviour |
  | `not-ported <reason>` | Postgres-only mechanics (partitions, schema installation, leases, executor fencing, SQLSTATE codes, view definitions, NULL-argument checks) |

  The pgTAP files and their assertion counts (each file's `plan(N)` at commit `1ef4a47`; 818 in all):

  | File under `EX/test/pgtap/` | N | | File | N |
  |---|---|---|---|---|
  | `catalog/test_identity.sql` | 15 | | `invariants/test_required_arguments.sql` | 97 |
  | `catalog/test_metadata_only.sql` | 22 | | `publication/test_lifecycle.sql` | 10 |
  | `catalog/test_official_name.sql` | 9 | | `read/test_hierarchy.sql` | 10 |
  | `catalog/test_partition_index_propagation.sql` | 5 | | `read/test_published_views.sql` | 23 |
  | `catalog/test_release_schema.sql` | 14 | | `read/test_release_views.sql` | 27 |
  | `catalog/test_spatial_tables.sql` | 11 | | `read/test_result_limit.sql` | 6 |
  | `import/test_attempt_execution.sql` | 23 | | `read/test_seeded_reads.sql` | 14 |
  | `import/test_attempt_fencing.sql` | 58 | | `resolution/test_cascade.sql` | 16 |
  | `import/test_exact_attempt_artifacts.sql` | 5 | | `resolution/test_lookup.sql` | 10 |
  | `import/test_exact_registration.sql` | 43 | | `resolution/test_parent_scoping.sql` | 5 |
  | `import/test_exact_retry.sql` | 59 | | `resolution/test_spatial.sql` | 18 |
  | `import/test_executor_identity_fencing.sql` | 15 | | `schema/test_install.sql` | 40 |
  | `import/test_ingestion_writes.sql` | 62 | | `write/test_boundary_display_geometry.sql` | 11 |
  | `import/test_lifecycle_transitions.sql` | 43 | | `write/test_set_boundary_writes.sql` | 12 |
  | `import/test_staging.sql` | 37 | | `write/test_set_writes.sql` | 21 |
  | `import/test_state_machine.sql` | 21 | | `write/test_upsert.sql` | 10 |
  | `invariants/test_error_contracts.sql` | 19 | | | |
  | `invariants/test_lifecycle_invariants.sql` | 27 | | | |

- [x] **Step 1: Write the runner tests and the first vector file** (`spatial.json`, all 18 assertions of `test_spatial.sql`, with its later cases — the relocated release and the never-published collection — built from further `complete` steps):

```rust
#[test] fn conformance_vectors_pass() { /* load every conformance/vectors/*.json; one fresh catalog per file; run setup, then each case; collect all failures; assert none; print the case count per file */ }
#[test] fn failing_vector_reports_its_origin() { /* an in-memory vector expecting count 99: failure text contains "test/pgtap/resolution/test_spatial.sql:7" and the case name */ }
#[test] fn steps_persist_across_cases_and_files_are_isolated() {}
#[test] fn rows_expectation_checks_order_grouped_codes_and_seed_keys() {}
#[test] fn unknown_operation_or_field_in_a_vector_is_an_error() { /* a typo never passes silently; in particular there is no operation that edits a completed release */ }
#[test] fn inventory_accounts_for_every_assertion() {
    // the table above is embedded as constants. For every file: either one row with line "*", or exactly N rows with
    // distinct numeric lines. Every `vector` row matches a case (same source, same line) and every case has a row.
    // Every `rust-test` name exists in the workspace's test sources. Every `differs` names a section heading of the spec.
    // No row has an empty reason.
}
```

- [x] **Step 2: Run to see them fail.** `cargo test -p geogenius --test conformance`.
- [x] **Step 3: Implement the runner, then transcribe.** Vector sources: `resolution/*` (four files), `read/{test_hierarchy,test_seeded_reads,test_result_limit}`, `publication/test_lifecycle` (including retention), the `verify_release` cases of `invariants/test_lifecycle_invariants` (its foreign-collection case, lines 47–60, becomes an `AreaKeyConflict` case), `catalog/test_official_name`, `catalog/test_identity` (global `area_key`), `import/test_exact_registration`, `import/test_exact_retry`. The writer suites (`write/*`, `import/test_ingestion_writes`, `import/test_staging`, `catalog/test_metadata_only`) are `rust-test` rows pointing at the tests plans 1–3 wrote from them; add a Rust test where a row has none. Known `differs` rows: retry of a live latest attempt keeps Elixir's `not_failed` (so it is a `vector`), while owner-token replay is `differs 5.3`; an area with no codes is `differs 9.1`; the covered-child rule is `differs 8.4`.
- [x] **Step 4: Run.** PASS. Record the case count per file and the totals per disposition in `conformance/README.md`.
- [x] **Step 5: Checkpoint.** Suggested message: `test: Add conformance vectors and the assertion inventory`.

As built: 168 vector cases in 13 files, and 818 inventory rows: 168 `vector`, 331 `rust-test`, 16 `differs`, 303 `not-ported`. Assertions that no Rust test covered got one. One of those tests found a difference that is fixed: `release_artifacts` showed what an unfinished run had observed. `Snapshot::boundary` is not in the vector format; Rust tests cover it. Nothing can change a completed release, so cases of the source that do use a second release.

---

### Task 6: Import of real public data (needs network)

The neighborhood archives are public (CC BY-SA 3.0) and are the data whose region 275963 failed the first Elixir import (spec lesson 1). This is the only test that touches the network; it is ignored by default and no other task depends on it.

**Files:**
- Create: `crates/geogenius-us-providers/tests/network_neighborhoods.rs` (`#[ignore]`), `crates/geogenius-us-providers/tests/fixtures/us_neighborhoods/2018.json`

**Interfaces:**
- Consumes: plan 3's importer, `HttpDownloader`, `zillow_neighborhoods` provider; plan 2's `Snapshot::boundary`.
- Produces: a manifest with the production shape (spec Appendix B): `"collection": "us_neighborhoods"`, `"release": "2018"`, `"provider": "zillow_neighborhoods"`, `"requires_geometry": true`, authority `{"key": "zillow", "name": "Zillow"}`, area type `{"key": "neighborhood", "rank": 50}`, no `options` key, one source `{"source_key": "zillow:neighborhoods_2018", "release_key": "2018-03", "license": "CC-BY-SA-3.0", "attribution": "Zillow Neighborhood Boundaries (https://www.zillow.com), CC BY-SA 3.0, via https://github.com/greyvugrin/zillow-neighborhood-boundaries-archive"}` and the 42 artifacts below, each `{"logical_name": "<st>", "format": "shapefile", "operator_supplied": false, "required": true, "url": "https://raw.githubusercontent.com/greyvugrin/zillow-neighborhood-boundaries-archive/main/files/ZillowNeighborhoods-<ST>.zip", "bytes": ..., "sha256": ...}`:

| st | bytes | sha256 |
|---|---|---|
| ak | 253493 | 61d5a8539767056c84216f3b82351388232f11fb19d5a5b2f7301e3c69fd7670 |
| al | 751111 | 3e5bf86d5add1ee2ed49ebbc4534a37305d6a511d2023d67570582f5a9aed15d |
| ar | 127269 | 863d8059000ce120a8589a73d05fb39f27aa281551500709edfe44b41dd065b0 |
| az | 531364 | e06e0c8b8d087ae396912ad518085a82ad9044003138442cc7236b19675da0b7 |
| ca | 2467550 | 1e763bf807d3b7c412936b5723efa864ae2aa135f81580887532fe196d181efa |
| co | 482904 | aee28b5b24294cedef9e5163184f019eda8b5aaff9fd1e9777a4afcbe5044964 |
| ct | 249644 | 95fe265fde1c80f3e91ed64020dc36ec068f2312af4f108a0bc04085bd412bd7 |
| dc | 275935 | f17464495f31b6a809d4eeb6d4b874bd1ec957d1773cef910a621f924224db9c |
| fl | 1544815 | 8cf4dca0130e19e6170355f06d10a72a4dcc0aafe98bfe9b7b4e6404807a2db4 |
| ga | 436691 | 40b0c32520baca0bdfb36039951c273dfa1f836ced6c8ab247ab44dbb46137a5 |
| hi | 143632 | 7fd98b0f50a6bd4b5e0259136ba3514410e4f0c6a0136a84aa201413d9d279e9 |
| ia | 98465 | e4376491296388d4838f3a210212a0f77bdfc527d3de905d1b372d198a5193b2 |
| id | 66570 | bff0e51f433f2badf8727e413745364a8ca76bd9f2aa3eb5d2410e1e15865333 |
| il | 280729 | f41b47236d702684fcea9310673d82c3088b35d6599f478cb391f799cc9eb810 |
| in | 252891 | a21aa9f6a3a4866ddda2993283fefbdc034190a1ffb20e13d70f326258211817 |
| ks | 89373 | 570f4b553c3842d7c2f74d249db29e616613cd38fd745367e06f2a645c1ea217 |
| ky | 100375 | c3e96faa5ddf31736867341b217cdf1248a593f6ecd2025abd378db245df48d9 |
| la | 286883 | 03713dec194e40edd6faad94ea5214a7492a87bc858f9f6b0cb17bf0d46cc031 |
| ma | 559526 | 3a2c5fc79f0fa0a514e3c46c6e59f42bfa8632e57fd423c6ba582eed1d31cf05 |
| md | 614528 | 18642183d3ba96e9f3c5f878a962d70675a4361e3f27dc11200bdb8b8f1eafb5 |
| me | 114968 | 5d36631dff2dc49b169fa0ae51b040ce3bd16b66d666d6ca61a18e401738324c |
| mi | 250565 | 2ec15a0baca360757cb9d59d46a16fdebad05b121d10e001bdf4291664c8c6b3 |
| mn | 220430 | 065aa366ebd07a86b82cbe2f6633204e05a5b8614aa003d7996944fca7ac95b8 |
| mo | 316623 | 00f26efa37b490d28b9dff17a149ec1eaed3d3b3c7a4a0bf3fa6c1e3177c5422 |
| ms | 99534 | 367228bd2b1ad67380f9959810f853afa58e3601da0cfd184247fcfdc998e584 |
| mt | 162311 | 638115139d5ffb17d184ac4b4a105062a76ba617a4a75527cf37c5eac34b5a93 |
| nc | 816682 | 50b387122230dbd960d0bef37da11ac271f2237bf2abda0a5fa04e30ce654dd2 |
| ne | 22793 | 0e48b909b62df5f14280f05068d28566b7d54c942dabba7f7fed740b51347cda |
| nj | 258899 | 2254c4ae32bc2d6040c7029c5eadc71ca50e8c1265991baa50992b512f07d7f3 |
| nm | 203483 | 20c79616f0f51ca9aee5b6b3d313ce43e2dac7d8d22cb588cd6ae9c12768c5cc |
| nv | 184741 | 416c3a525a0a24ee8f5c2768e59595bef65e5ca2d8e886598e87627e7848e741 |
| ny | 1074605 | 05825c7449fd8c747a52ee2a7ea69aa9da2ee683b2415e3c140da557347a429b |
| oh | 865688 | acfb01ff5285a964cd1f4898300217b4306d7376ec845db43471530648eae8d4 |
| or | 381040 | 7f931cbae927dff00cf4be674dc85b2b55ce773a2784f3e202a2e75a7d15cf5d |
| pa | 411424 | 95b4a889a08402ed4a79cb67ed62e58e0187e408d0a500b67c466cb5d4055701 |
| ri | 122278 | 8ac0b90a865e0345a9ff0559a075cfdcd1b05629627a954261fabbb9b53d277a |
| tn | 1272855 | c4c6c0b6c5aea330caf293085064106629720d4e6b642e18faa38f5e617c28e5 |
| tx | 2602089 | 6540bb6c02418513578d89aef98f66664def377debade9fa2918f9db001cbcb7 |
| ut | 79554 | b149f56a8f2fd567fe5307092c2e5d19ca5202fb00889dddfd5ca2951c366c0e |
| va | 653324 | 4855840616979431a77ceccd7c52bbcb5cee35fdfe35cee0f2f1d50a9954fd9e |
| wa | 767943 | a5c7b5687c0dd0b8287f6067b9a6d9797d7156cf9e9cb7b58bc4c2302e284a61 |
| wi | 287147 | d396db87da79d783cc2a22d4945beece27a2f58a59cd0ec8fd4185c8132d3793 |

  (20,782,724 bytes in total. These are the digests the production manifest reviewed; a mismatch means the public archive changed and is reported, not worked around.)

- [x] **Step 1: Write the ignored test** `network_neighborhoods_import`: import with `publish = true` into a temp root, default options, native shapefile mode. Assert: the run completes; `area_count == boundary_count`; the count is between 16,000 and 17,000 (the Elixir run published about 16,458); `skipped == 0`; no archive was refused for deleted DBF records, mismatched counts or an unassignable hole (if one is, report the archive and record — that is a finding about spec 8.7's rules, not a reason to relax them); `areas_by_code("region_id", "275963")` returns one area and `boundary` of that area returns a valid `display` geometry; `areas_by_code("region_id", "250149")` (Broadmoor) likewise; a point query at any one neighborhood's centroid returns it.
- [x] **Step 2: Run it if the environment has network access** — `cargo test -p geogenius-us-providers --test network_neighborhoods -- --ignored` — and record under "Plan 4 Task 6": machine, duration, peak memory, area count, the `normalizing` metrics `repaired`, `display_repaired` and `display_fallback`, and the state archive that holds region 275963. If there is no network access this step is **[OWNER]**; leave it open and say so.
- [x] **Step 3: Checkpoint.** Suggested message: `test: Add opt-in import of the public neighborhood archives`.

As built: the import passed twice; `docs/measurements.md` has the numbers. Region 275963 is in the archive of Georgia.

---

### Task 7: Documentation and package hygiene

**Files:**
- Create: `README.md`, `LICENSE` (MIT), a copy of `LICENSE` in each of `crates/geogenius`, `crates/geogenius-us-providers` and `crates/geogenius-cli` (a package can only include files inside its own directory), `docs/guide/{getting-started,importing,querying,diesel-joins,operations,differences-from-elixir}.md`
- Modify: the three crates' `Cargo.toml` (`description`, `license = "MIT"`, `repository = "https://github.com/AppraisalCraft/GeoGeniusRust"`, `include`), `crates/geogenius/src/lib.rs` (crate docs with a runnable example)
- Test: doc tests; `crates/geogenius/tests/package.rs`

**Interfaces:** none new.

- [x] **Step 1: Write the failing checks:**

```rust
#[test] fn every_package_ships_its_license_and_no_fixtures() {
    // for each of the three packages: `cargo package -p <name> --list --allow-dirty` contains LICENSE and Cargo.toml,
    // and nothing under tests/fixtures/, compat/, conformance/; no *.csv, *.zip, *.ggr
}
#[test] fn license_copies_are_identical() {}
#[test] fn readme_example_is_the_lib_doc_example() {}
#[test] fn differences_doc_lists_every_accepted_default() { /* each numbered item of spec section 15 has a heading in differences-from-elixir.md */ }
#[test] fn docs_and_sources_contain_no_local_paths() {
    // nothing under docs/, README.md, conformance/ or the crates' sources matches an absolute home-directory pattern:
    // "/Users/<name>/", "/home/<name>/", "C:\Users\<name>\" (regexes built in the test so the test file itself does not match).
    // Path patterns only: there is no list of names to look for.
}
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Write the documents.** Required contents:
  - `getting-started.md`: add the dependency (with and without `bundled`; `default-features = false` for query-only; the `download` and `download-native-tls` features and what each compiles); open a catalog; import the demo manifest; publish; one point query.
  - `importing.md`: manifest reference; the four built-in providers and their options; the two US providers; writing a provider that reuses `stage_shapefile` / `stage_geojson_seq`; operator-supplied files and `geogenius cache add`; supplying your own `Downloader`; shapefile coordinate systems, sidecar matching, deleted records, hole rules and the `ogr2ogr` fallback; phases and metrics; retry and abandoned runs; the one cancellation rule and `detach()`; the threading model of spec section 10 and its limits; shapes that cross the antimeridian should arrive split (RFC 7946).
  - `querying.md`: every read with its arguments, defaults, errors, ordering and `AreaMatch` fields; snapshots; explicit releases; `boundary`; calling from async code with `spawn_blocking`.
  - `diesel-joins.md`: `with_attached`, the R*Tree join with its retired-area line, the table macro (or the helpers that replaced it), joining a projection keyed by `(release_id, area_key)`, the ten-attachment limit, and what can still be misused (spec 9.3).
  - `operations.md`: directory layout; what is safe to delete (nothing by hand — use `gc`; lock files stay); import without publishing, review, fill projections, then publish; rollback; retention and host projections; a checksum mismatch means a new reviewed manifest and a new source release key; `OutcomeUnknown` and `RecoveryRequired` and what to do; network filesystems and UNC roots unsupported; Windows notes; known limits with the measured numbers.
  - `differences-from-elixir.md`: the replacement table (spec 5.2), the drops and changes (5.3), the agreement table (8.5) worded as the "Revisit" note above requires, what is identical across platforms (8.8), and every accepted default (15), each with how the owner can change it.
- [x] **Step 4: Run** `cargo test --workspace --doc`, `cargo test -p geogenius --test package`, `cargo doc --workspace --no-deps` with `RUSTDOCFLAGS="-D warnings"` → all pass.
- [x] **Step 5: Full-suite gate.** `cargo test --workspace`, `cargo test -p geogenius --features test-support`, the `crash` job's targets with `--features test-hooks,test-support`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo fmt --check`, both compat programs, the query-only build, the `no-c` and `native-tls-only` tree checks. In the hand-off, list separately: what passed locally; what is confirmed by a CI run (with the run's URL); what is still unconfirmed on Windows or macOS; every open **[OWNER]** step (plan 1 Task 3 Step 5, plan 4 Task 6 Step 2 if not run); and every measured miss.
- [x] **Step 6: Checkpoint.** Suggested message: `docs: Add guides, differences from the Elixir version and package metadata`.

As built: the examples in the guides are compiled as doc tests with the feature `test-support`, every command of `getting-started.md` is run by `getting_started_works`, and links between the documents are checked. CI builds the documentation with warnings as errors.

---

## Self-review record

- Spec coverage: 12 (Tasks 1–4), 8.5 behaviour (5), lesson 1 on real data (6), 15 and the documentation of every difference (7).
- Signatures match earlier plans: the CLI calls `Catalog::inspect`, `plan_publish`, `plan_rollback`, `plan_retire`, `plan_gc`, `release_artifacts`, `Importer::import_blocking(request, &cancel)` and `retry_blocking(run_id, request, &cancel)` as plans 2–3 define them; `query code` maps to `areas_by_code(code_type, code_value, &CodeOptions, &Filter)`; `related` has no depth because `related_areas` takes none; Task 6 reads display geometry through `Snapshot::boundary`.
- Task order and features: nothing in Tasks 1–4 needs a later task; the conformance runner uses only the public API of plans 1–3; the network test is `#[ignore]`.
- No leftovers: no async runtime in the CLI, no `--no-wait`, no `--type` meaning a code type, no operation that edits a completed release in a vector, no name deny-list, no "owner call" wording, no private manifest path.
- Review Focus lines 1–5 name tests in Tasks 3, 2, 2, 5 and 6.
- Portability: the 42 public archive digests and the 34 pgTAP assertion counts are written out; no local paths; Windows/macOS checks are marked [CI]; the one possibly owner-only step (Task 6 Step 2) has nothing depending on it; no step tells the implementer to commit.
