# GeoGenius Rust Plan 3 of 4 (Import Pipeline and Providers) Implementation Plan

> **How to use this plan.** Work through the tasks in order. In each task: write the tests, run them and see them fail, implement, run them and see them pass, stop at the checkpoint. Steps use checkbox (`- [ ]`) syntax for tracking. Nothing here needs a skill, a plugin or a sub-agent; use them if you have them.

**Goal:** Import a release from the same JSON manifests the Elixir library uses — download, verify, stage, normalize, relate, verify, and optionally publish — with async downloads, parallel CPU work, one writer, bounded memory, progress, cancellation and safe recovery from a kill.

**Architecture:** One import thread per import owns the run's lock, the registry access, the staging database, the only connection to the release file, and a private current-thread Tokio runtime used for downloads. One Rayon pool owned by the importer does the CPU work and hands results back in input order. Providers parse and never write. Every artifact is copied or downloaded into a private per-run file, hashed while it is written, and that file is the only thing a parser reads.

**Tech Stack:** as plans 1–2, plus `tokio` 1.55 (`rt`, `time`, `sync`, `fs`, `io-util`), `tokio-util` 0.7 (`CancellationToken`), `tracing` 0.1, `geojson` 1.0, `shapefile` 0.9, `zip` 9.10 (`default-features = false, features = ["deflate"]`), `csv` 1.4, `tempfile` 3.27; `reqwest` 0.13 (`optional = true, default-features = false, features = ["stream"]`) behind the two download features; dev: `wiremock` 0.6, `tokio` with `test-util`, `macros`, `rt-multi-thread`, `net`.

**Spec:** `docs/superpowers/specs/2026-12-26-geogenius-rust-design.md` sections 6.1, 7.1–7.4, 8.7, 10, 11 and Appendices B–C. Depends on plans 1 and 2.

## Revisit after plan 2

Before starting, read the hand-offs of plans 1 and 2 and `docs/measurements.md`, and adjust only what these results touch:

| Earlier result | What it changes here |
|---|---|
| Relation engine time, memory and the share of pairs per rule (plan 1 Task 11) | The thresholds of Task 13 Step 3 compare against these numbers; a reported miss there is carried forward, not re-litigated here |
| The scale the environment could run (plan 1 Task 11, plan 2 Task 12) | The scale Task 13 uses |
| Duration of `finish_run`'s registry transaction (plan 2 Task 12) | Task 13 records it again at import scale; over 5 s is a miss |
| Any change to `begin_run`, `retry_run`, `advance_run`, `record_artifact`, `finish_run`, `fail_run` or their errors (plan 2 Tasks 1–2) | Task 10 calls them as built; update the quotations here, not the code |
| Crash points and hook mechanism as built (plan 2 Task 2) | Tasks 10–12 use the same mechanism |
| Tier B recorded or not (plan 1 Task 3) | Nothing here |

## Global Constraints

- Everything in plan 1's Global Constraints and its "Test layout" applies unchanged (toolchain, Diesel and `libsqlite3-sys` rules, MIT, CompLocker read-only, `EX/` reference clone at `1ef4a47`, reuse first, **[CI]** for Windows/macOS, measurement rules, **[OWNER]** steps, checkpoints with no instruction to commit, no AI attribution, child processes by re-running the test binary).
- **Features.** `import` gains `tokio`, `tokio-util`, `tracing`, `geojson`, `shapefile`, `zip`, `csv` and `tempfile` as optional dependencies (Task 1 onward). From Task 4: `download = ["import", "dep:reqwest", "reqwest/rustls"]` joins `default`; `download-native-tls = ["import", "dep:reqwest", "reqwest/native-tls"]` is the alternative. The HTTP downloader is compiled when either is on (`#[cfg(any(feature = "download", feature = "download-native-tls"))]`). `test-support = ["import"]` and `test-hooks` are test-only. Every test target in this plan declares `required-features`: `["import"]` by default, `["test-support"]` when it generates shapefiles or uses the national generator, `["test-hooks", "test-support"]` for `hooks_import.rs`, and the download feature for `download.rs`.
- **C dependencies.** With `bundled` and `import` and no download feature, the dependency tree has no C or C++ other than SQLite. `download` adds `aws-lc` (C) through `rustls`. `download-native-tls` alone adds none. Task 4 adds CI checks for all three. The default stays `download` (rustls).
- **Threads and runtimes.** Nothing in an import runs on the caller's Tokio runtime except the futures `start` and `wait`. No use of Rayon's global pool. No thread other than the import thread, its runtime's (at most 4) blocking threads, and the importer's one Rayon pool. Only the import thread touches SQLite.
- **Limits** (all configurable, all must be positive; spec section 10): page 500 rows or 64 MiB; emit buffer 500 rows or 16 MiB; one feature 256 MiB, checked before the record is materialized; extraction 16 GiB per archive; relation wave 256 MiB and chunk 32 MiB. Tests assert counted bytes and high-water marks the code keeps; process memory is only measured and recorded.
- No logical name from a manifest is ever used as a file or directory name. Nothing downstream of artifact resolution reads the cache.
- Redirects are never followed. The HTTP client's own retries are off.
- Fixtures are synthetic: invented ids, names and coordinates. Never paste rows from a licensed or real data file. Never log file contents.

## Review Focus

1. **The bytes parsed must be the bytes verified.** A cache object changed after resolution must not affect staging (Task 3: `parsers_read_only_the_private_copy`).
2. **A shapefile must never attach attributes to the wrong shape, a hole to the wrong ring, or read another layer's sidecar** (Task 7: `deleted_dbf_record_is_refused_not_misaligned`, `hole_goes_to_the_exterior_that_covers_all_of_it`, `sidecar_is_matched_by_directory_and_stem`).
3. **A retried download must never contain bytes from an earlier attempt** (Task 4: `retry_after_partial_body_never_concatenates`).
4. **Dropping the `start` future or the handle** must end with the run recorded failed and its lock released, never a run that looks live; **`detach()`** must let it finish (Task 11: `dropping_start_future_cancels_and_records_failed`, `dropping_the_handle_cancels`, `detached_import_completes`).
5. **A process killed in any phase** must leave the published release readable and the run retryable (Task 12: `kill_in_every_phase_then_retry`).

---

## File Structure

```
crates/geogenius/src/manifest.rs             Manifest, validation, canonical JSON
crates/geogenius/src/provider/mod.rs         Provider trait, StagedRow, Area, registry
crates/geogenius/src/provider/fields.rs      trim rule, option readers
crates/geogenius/src/provider/implied.rs     implied areas and their edges
crates/geogenius/src/provider/geojson.rs     GeoJSON readers and provider
crates/geogenius/src/provider/delimited.rs   CSV reader and provider
crates/geogenius/src/provider/shapefile.rs   archive rules, reader, ring assembly
crates/geogenius/src/provider/prj.rs         .prj classifier
crates/geogenius/src/provider/simplemaps/    mod.rs, rows.rs, validation.rs, fips.rs
crates/geogenius/src/provider/testing.rs     synthetic shapefile writer (feature `test-support`)
crates/geogenius/src/staging.rs              staging.db
crates/geogenius/src/artifact/mod.rs         Cache, Downloader traits, resolution
crates/geogenius/src/artifact/http.rs        HttpDownloader (either download feature)
crates/geogenius/src/import/mod.rs           Importer, options, events, errors
crates/geogenius/src/import/engine.rs        the phases, on the import thread
crates/geogenius/src/import/front.rs         start, handle, wait, cancel, detach
crates/geogenius-us-providers/               census_tiger, zillow_neighborhoods (Task 9)
crates/geogenius/tests/fixtures/manifests/   synthetic manifests
crates/geogenius/tests/hooks_import.rs       every import test that needs `test-hooks`
```

---

### Task 1: Manifest and the provider contract

Spec 11.1, 11.3. Ports `EX/lib/geo_genius/manifest.ex`, `provider.ex`, `providers/fields.ex`, `providers/manifest_options.ex`; expectations from `EX/test/geo_genius/manifest_test.exs` — port its cases. The two are one task because each names the other: a manifest is validated by its providers, and a provider is handed the manifest.

**Files:**
- Create: `src/manifest.rs`, `src/provider/{mod,fields}.rs`, `tests/fixtures/manifests/demo/2026-01.json`, `tests/fixtures/manifests/us_locations/synthetic.json`, `tests/fixtures/manifests/us_neighborhoods/synthetic.json`
- Test: `tests/manifest.rs`, unit tests in `provider/`

**Interfaces:**
- Consumes: plan 1 Tasks 8–9 (`AuthorityDecl`, `AreaTypeDecl`, `SourceInput`, `ArtifactInput`, `NameKind`, `AssertedRelation`), plan 2 Task 1 (`Candidate`).
- Produces:
  - `Manifest` — fields are private; there is no way to hold one that has not been validated. Built by `Manifest::from_json(text: &str, providers: &ProviderRegistry) -> Result<Manifest>`, `Manifest::from_value(value: serde_json::Value, providers: &ProviderRegistry) -> Result<Manifest>` (the in-memory route; same validation) or `Manifest::load(collection: &str, release: &str, dirs: &[PathBuf], providers: &ProviderRegistry) -> Result<Manifest>`. Accessors: `collection()`, `collection_name()`, `description()`, `release()`, `provider()`, `requires_geometry() -> bool`, `source_date()`, `authorities() -> &[AuthorityDecl]`, `area_types() -> &[AreaTypeDecl]`, `sources() -> &[Source]`, `options() -> &serde_json::Map<String, serde_json::Value>`.
  - `Source { pub source_key: String, pub provider: String, pub license: String, pub attribution: Option<String>, pub release_key: String, pub source_date: Option<String>, pub artifacts: Vec<Artifact> }`; `Artifact { pub logical_name: String, pub url: Option<String>, pub operator_supplied: bool, pub format: String, pub required: bool, pub sha256: String, pub bytes: i64, pub members: Vec<String>, pub cache_key: Option<String> }` (read-only views handed out by `sources()`)
  - `Manifest::to_json(&self) -> String` (canonical); `Manifest::sha256(&self) -> String`; `Manifest::artifact(&self, logical_name: &str) -> Option<(&Source, &Artifact)>`; `Manifest::artifacts_in_order(&self) -> Vec<(&Source, &Artifact)>` (by logical name); `Manifest::narrowed_to(&self, source: &Source) -> Manifest` (the same manifest with only that source; two sources can have one key); `Manifest::candidate(&self) -> Candidate`; `Manifest::source_inputs(&self) -> Vec<SourceInput>`
  - `Error::Manifest { path: Option<PathBuf>, reason: String }`
  - `StagedRow { pub artifact: String, pub payload: serde_json::Map<String, serde_json::Value>, pub geometry: Option<geo_types::Geometry<f64>> }`
  - `Area { pub authority_key: String, pub area_type_key: String, pub code: String, pub centroid: Option<(f64, f64)>, pub geometry: Option<geo_types::Geometry<f64>>, pub names: Vec<Name>, pub codes: Vec<Code>, pub attributes: serde_json::Map<String, serde_json::Value> }` with `Area::key(&self) -> String`; `Name { pub name: String, pub kind: NameKind, pub locale: Option<String> }`; `Code { pub code_type: String, pub code_value: String }`
  - `Normalized { Skip, One(Box<Area>), Many(Vec<Area>) }`; `Relations { Rebuild, None }`; `ProviderError(pub String)` (`Display`, `From<String>`, `From<&str>`)
  - `pub trait Emit { fn emit(&mut self, rows: Vec<StagedRow>) -> std::result::Result<(), ProviderError>; }`
  - `pub trait ArtifactRead: std::io::Read + std::io::Seek + Send {}` (blanket-implemented)
  - `ShapefileMode { Native, Ogr2ogr }` (default `Native`)
  - `StageContext<'a> { pub artifact_path: &'a Path, pub work_dir: &'a Path, pub cancelled: &'a (dyn Fn() -> bool + Sync), pub shapefile_mode: ShapefileMode, pub max_feature_bytes: usize, pub max_extract_bytes: u64 }` (`artifact_path` is the run's private copy)
  - ```rust
    pub trait Provider: Send + Sync {
        fn required_options(&self) -> &'static [&'static str] { &[] }
        fn validate_options(&self, _options: &serde_json::Map<String, serde_json::Value>) -> std::result::Result<(), String> { Ok(()) }
        fn validate_manifest(&self, _manifest: &Manifest) -> std::result::Result<(), String> { Ok(()) }
        /// Asked once per source, with the manifest narrowed to that source.
        fn artifacts(&self, manifest: &Manifest) -> Vec<String> { manifest.artifacts_in_order().into_iter().map(|(_, a)| a.logical_name.clone()).collect() }
        fn stage(&self, manifest: &Manifest, artifact: &Artifact, source: &mut dyn ArtifactRead, emit: &mut dyn Emit, ctx: &StageContext<'_>) -> std::result::Result<(), ProviderError>;
        fn normalize(&self, manifest: &Manifest, row: &StagedRow) -> std::result::Result<Normalized, ProviderError>;
        fn relations(&self, _manifest: &Manifest) -> Relations { Relations::Rebuild }
        fn asserted_relations(&self, _manifest: &Manifest, _row: &StagedRow) -> Vec<AssertedRelation> { Vec::new() }
    }
    ```
  - `ProviderRegistry` (`Clone`): `new()`, `with_builtins()`, `register(&mut self, name: &str, provider: Arc<dyn Provider>)`, `get(&self, name: &str) -> Option<Arc<dyn Provider>>`, `names() -> Vec<String>`. Built-ins are added by Tasks 5–8; a later registration under the same name replaces it (`EX/lib/geo_genius/config.ex:146-147`).
  - `fields::presence(value: Option<&serde_json::Value>) -> Option<String>`; `fields::option_str`, `fields::option_str_list`; `fields::option_code_fields(options, key: &str, field_key: &str) -> std::result::Result<Vec<(String, String)>, String>` reading a list of `{"type": T, <field_key>: F}` objects

- [x] **Step 1: Write the fixtures.** `us_locations/synthetic.json` and `us_neighborhoods/synthetic.json` follow the shapes in spec Appendix B exactly (provider names `census_tiger` and `zillow_neighborhoods`, source keys containing `:`, an operator-supplied CSV with a `cache_key`, the eight area types with `city` and `zip` omitting `requires_geometry`, and no `options` key in the neighborhoods file), with `example.invalid` URLs.

- [x] **Step 2: Write the failing tests.** Error text follows Elixir's (`manifest.ex:375-740`) with Rust value formatting:

```rust
#[test] fn loads_a_valid_manifest_and_round_trips() { /* from_json(to_json(m)) has the same to_json and sha256 */ }
#[test] fn production_shaped_manifests_load() { /* both synthetic files, with test providers registered under the two names */ }
#[test] fn from_value_validates_like_from_json() { /* the same bad documents are refused with the same reasons */ }
#[test] fn absent_options_is_an_empty_object() {}
#[test] fn explicit_null_options_is_refused() { /* reason contains "options must be a map" (manifest.ex:557-562) */ }
#[test] fn omitted_and_false_requires_geometry_round_trip_differently() { /* manifest_test.exs:467-490: None stays absent in to_json; Some(false) stays false; different sha256 */ }
#[test] fn collection_name_is_validated() { assert!(reason.contains("collection \"US\" is not a valid name")); }
#[test] fn windows_device_names_are_refused_by_load_on_every_platform() { /* load("con", "2026-01", ..) and load("demo", "nul", ..) -> Err before touching disk */ }
#[test] fn sha256_must_be_64_lower_hex() {}
#[test] fn bytes_must_be_a_positive_integer_within_i64() { /* 0, -1, 1.5, 2^63 refused: "bytes must be a positive integer" */ }
#[test] fn artifact_needs_exactly_one_location() { assert!(reason.starts_with("operator_supplied must be true with no url, or false with a url present")); }
#[test] fn duplicate_logical_name_across_sources_is_refused() { assert!(reason.contains("logical_name tracts is used by more than one artifact in this release")); }
#[test] fn authorities_must_be_non_empty_and_each_named() { assert!(reason.starts_with("authorities entry ")); }
#[test] fn area_type_rank_must_be_positive_integer() { assert!(reason.starts_with("area_types entry ")); }
#[test] fn area_type_requires_geometry_must_be_boolean() {}
#[test] fn area_types_may_be_empty() {}
#[test] fn source_provider_defaults_to_release_provider() {}
#[test] fn blank_source_provider_is_refused() { assert!(reason.contains("provider must not be blank")); }
#[test] fn unknown_provider_is_named() {}
#[test] fn missing_required_option_names_key_and_provider() { assert!(reason.contains("options is missing required key \"code_property\" for provider \"geojson\"")); }
#[test] fn every_named_provider_validates_options_then_manifest() { /* manifest.ex:557-592; order asserted with two recording test providers */ }
#[test] fn source_date_must_be_iso_date() {}
#[test] fn members_must_be_non_empty_strings() {}
#[test] fn cache_key_is_validated_and_round_tripped() { /* "../x" refused naming cache_key; a valid one survives to_json */ }
#[test] fn load_takes_first_match_on_search_path() {}
#[test] fn load_names_every_directory_searched_when_missing() {}
#[test] fn load_error_carries_the_file_path() {}
#[test] fn path_traversal_in_collection_or_release_is_refused_before_touching_disk() {}
#[test] fn canonical_json_is_key_order_independent() {}
#[test] fn canonical_json_matches_elixirs_to_map_shape() { /* keys present/absent exactly as manifest.ex:225-260 and :745-775 emit them; fixture + expected text in the test */ }
#[test] fn candidate_carries_definitions_for_every_source_and_artifact() {}
#[test] fn narrowed_manifest_has_one_source_and_default_artifacts_answers_with_its_own() { /* pipeline.ex:694-721 */ }
// unit tests in provider/
#[test] fn presence_trims_and_drops_blank() {
    assert_eq!(presence(Some(&json!("  06075 "))), Some("06075".into()));
    assert_eq!(presence(Some(&json!("   "))), None);
    assert_eq!(presence(Some(&json!(6075))), Some("6075".into()));
    assert_eq!(presence(Some(&json!(1.5))), Some("1.5".into()));
    assert_eq!(presence(Some(&json!(true))), None);
    assert_eq!(presence(Some(&json!(null))), None);
    assert_eq!(presence(None), None);
}
#[test] fn area_key_composes() {}
#[test] fn later_registration_replaces_a_builtin() {}
#[test] fn code_fields_are_objects_not_pairs() { /* [{"type":"fips","property":"GEOID"}] ok; [["fips","GEOID"]] -> Err naming the option (manifest_options.ex:95-115) */ }
```

- [x] **Step 3: Run to see them fail.** `cargo test -p geogenius --test manifest`.
- [x] **Step 4: Implement** with `serde_json::Value` walked by hand in the validation order of `manifest.ex:289-340`, so each error names its field; do not rely on serde's derive errors.
- [x] **Step 5: Run.** PASS.
- [x] **Step 6: Checkpoint.** Suggested message: `feat: Load and validate import manifests; define the provider contract`.

As built: `Source` and `Artifact` are other names for `SourceInput` and `ArtifactInput`, which have the same fields, so `source_inputs()` was left out (`sources()` gives them). Keys of authorities and area types follow the release file's rule already at load.

---

### Task 2: The staging store

Ports `EX/lib/geo_genius/staging.ex`.

**Files:**
- Create: `src/staging.rs`
- Test: `tests/staging.rs`

**Interfaces:**
- Consumes: Task 1.
- Produces:
  - `staging::EmitLimits { pub rows: usize /* 500 */, pub bytes: usize /* 16 MiB */, pub max_feature_bytes: usize /* 256 MiB */ }` with `Default` and `validate(&self) -> Result<()>` (all positive)
  - `staging::Staging` with `create(path: &Path) -> Result<Staging>` (must not exist; `journal_mode=MEMORY`, `synchronous=OFF`), `sink<'a>(&'a mut self, limits: EmitLimits, cancelled: &'a (dyn Fn() -> bool + Sync)) -> StagingSink<'a>` (implements `Emit`; `finish(self) -> Result<u64>`; `peak_buffered_bytes(&self) -> usize`), `count(&mut self) -> Result<u64>`, `pages(&mut self, max_rows: usize, max_bytes: usize) -> impl Iterator<Item = Result<Vec<StagedRow>>>` (insertion order)

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn rows_round_trip_in_order_with_any_geometry_type() { /* polygon, multipolygon, point, none */ }
#[test] fn sink_flushes_by_rows_and_by_bytes() { /* 1,200 small rows -> 3 transactions; 3 rows of 10 MiB -> peak_buffered_bytes never above 16 MiB + one row */ }
#[test] fn oversized_feature_is_an_error_naming_artifact_and_record() { /* max_feature_bytes 1 MiB, a 2 MiB row -> "artifact tracts record 3 is 2097152 bytes, over the 1048576 byte limit" */ }
#[test] fn sink_stops_when_cancelled() {}
#[test] fn pages_respect_row_and_byte_limits() { /* a single row larger than max_bytes is returned alone */ }
#[test] fn zero_limits_are_refused() { /* rows 0, bytes 0, max_feature_bytes 0; pages(0, _) and pages(_, 0) */ }
#[test] fn create_refuses_an_existing_file() {}
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** Geometry is stored as WKB of whatever type the provider gave (the `wkb` crate handles every type); payload as JSON text. The sink's check is the last line of defence; readers check the feature limit earlier, before materializing (Tasks 5–7).
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Add the staging store`.

As built: `sink` and `pages` return a `Result`, because they refuse limits of zero. The sink writes before a row would take it over its byte limit, so only a single larger row can exceed it. A sink that has failed stays failed, also when the provider ignores the error.

---

### Task 3: Content-addressed cache and artifact resolution

Spec 11.2. Ports the flow of `EX/lib/geo_genius/pipeline/artifacts.ex`.

**Files:**
- Create: `src/artifact/mod.rs`
- Test: `tests/artifact_cache.rs`, `tests/artifact_resolve.rs`

**Interfaces:**
- Consumes: Tasks 1–2; plan 1 Tasks 2, 8, 9 (`Layout::artifact_copy_path`, `SourceRef`, `ArtifactObservation`, `ArtifactOrigin`).
- Produces:
  - `artifact::Observed { pub bytes: i64, pub sha256: String }`
  - `pub trait Cache: Send + Sync { fn path(&self, sha256: &str) -> Result<PathBuf>; fn copy_to(&self, sha256: &str, destination: &Path, max_bytes: i64, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Option<Observed>>; fn add(&self, file: &Path, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Observed>; }` — `copy_to` returns `None` when the object is absent; it hashes the bytes it writes to `destination` and stops with an error once `max_bytes` is passed. `add` hashes while copying into a temporary file in the cache directory, then puts it in place without replacing an existing object.
  - `artifact::DirCache::new(dir: PathBuf) -> DirCache` implementing `Cache` at `<dir>/sha256/<hex>`
  - `pub trait Downloader: Send + Sync { fn download<'a>(&'a self, url: &'a str, destination: &'a Path, max_bytes: i64, cancel: &'a CancellationToken) -> Pin<Box<dyn Future<Output = Result<Observed>> + Send + 'a>>; }` — writes `destination` and reports the digest and size of the bytes it wrote
  - `artifact::Resolved { pub logical_name: String, pub source: SourceRef, pub path: PathBuf, pub observation: ArtifactObservation }` (`path` is the private copy)
  - `artifact::ResolveMetrics { pub artifacts: u64, pub downloaded: u64, pub cached: u64, pub bytes: u64, pub required: u64, pub optional_missing: u64 }`
  - `artifact::ResolveRequest<'a> { pub manifest: &'a Manifest, pub cache: &'a dyn Cache, pub downloader: Option<Arc<dyn Downloader>>, pub destination: &'a dyn Fn(usize) -> PathBuf, pub max_concurrent: usize, pub cancel: &'a CancellationToken }`
  - `artifact::resolve_all(request: &ResolveRequest<'_>, runtime: &tokio::runtime::Runtime, on_verified: &mut dyn FnMut(&Resolved) -> Result<()>) -> Result<(Vec<Resolved>, ResolveMetrics)>` — a synchronous function for the import thread. `on_verified` is called once per artifact, as soon as that artifact's private copy is verified; results come back in logical-name order.
  - `Error::Artifact { logical_name: String, reason: String }`

- [x] **Step 1: Write the failing tests.** `tests/artifact_cache.rs`:

```rust
#[test] fn add_then_copy_to_returns_the_bytes_and_their_digest() {}
#[test] fn copy_to_of_a_missing_object_is_none_and_writes_nothing() {}
#[test] fn copy_to_stops_at_the_byte_cap() { /* object larger than max_bytes -> Err; destination removed */ }
#[test] fn copy_to_reports_what_it_wrote_not_the_objects_name() { /* object edited on disk: Observed.sha256 is the edited bytes' digest */ }
#[test] fn add_never_replaces_an_existing_object() { /* second add of the same digest leaves the bytes and mtime untouched */ }
#[test] fn concurrent_adds_of_one_digest_leave_one_whole_object() { /* 8 threads; a reader never sees a partial object */ }
#[test] fn object_names_are_hex_only() {}
#[test] fn two_artifacts_with_identical_bytes_share_one_object() {}
#[test] fn bad_digest_string_is_invalid_argument() { /* "../x" never reaches the filesystem */ }
```

`tests/artifact_resolve.rs` (plain `#[test]`s that build a current-thread runtime; a fake `Downloader` that copies from a map):

```rust
#[test] fn cache_hit_is_copied_hashed_and_counted_cached() { /* private copy at destination(n); origin Cached */ }
#[test] fn miss_is_downloaded_into_the_private_copy_verified_then_cached() { /* origin Downloaded; cache object exists afterwards */ }
#[test] fn operator_supplied_hit_has_origin_operator_supplied() {}
#[test] fn download_with_wrong_digest_is_an_error_and_is_not_cached() { /* names artifact, expected and observed digests */ }
#[test] fn download_with_wrong_size_is_an_error() {}
#[test] fn corrupt_cache_object_is_an_error_naming_the_object_and_is_not_replaced() { /* message says the cache object is corrupt and gives its path */ }
#[test] fn parsers_read_only_the_private_copy() {
    // after resolve_all returns: overwrite the cache object in place, then delete it.
    // The file at Resolved.path still holds exactly the verified bytes (re-hash it). Same assertions on every OS.
}
#[test] fn on_verified_is_called_per_artifact_as_each_is_verified() { /* three artifacts, the third fails: the callback ran for the first two before the error returned */ }
#[test] fn error_from_on_verified_stops_resolution() {}
#[test] fn missing_required_operator_file_explains_how_to_add_it() { /* message has the logical name, the digest and "geogenius cache add" */ }
#[test] fn missing_optional_operator_file_is_skipped_and_counted() { /* artifacts.ex:139-145 */ }
#[test] fn failed_download_of_a_downloadable_artifact_is_an_error_even_when_optional() { /* a url means fetch */ }
#[test] fn no_downloader_and_a_cache_miss_is_an_error_naming_the_features() {}
#[test] fn at_most_max_concurrent_downloads_run() { /* fake downloader records its high-water mark: 2 */ }
#[test] fn max_concurrent_zero_is_refused() {}
#[test] fn results_are_in_logical_name_order_and_destination_gets_that_position() {}
#[test] fn cancellation_stops_and_leaves_no_partial_files() {}
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** Order inside `resolve_all`: (1) for each artifact in logical-name order, `cache.copy_to`; a hit is verified against the manifest and reported through `on_verified`; (2) the misses that have a URL are downloaded under `runtime.block_on`, at most `max_concurrent` at a time, each verified and reported through `on_verified` as it finishes — `on_verified` runs on the calling thread between polls, never on another thread; (3) after `block_on` returns, each downloaded file is `cache.add`ed, which must report the same digest. Temp files come from `tempfile` in the cache directory and are persisted with no-clobber semantics.
- [x] **Step 4: Run.** PASS. **[CI]** `parsers_read_only_the_private_copy` and `add_never_replaces_an_existing_object` on Windows.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Resolve artifacts into verified private copies`.

**[CI]** passed in https://github.com/AppraisalCraft/GeoGeniusRust/actions/runs/52014613886.

---

### Task 4: HTTP downloader

Spec 11.2. Ports `EX/lib/geo_genius/downloaders/req.ex`; expectations from `EX/test/geo_genius/downloaders/req_test.exs`.

**Files:**
- Create: `src/artifact/http.rs` (compiled with either download feature)
- Test: `tests/download.rs` (`wiremock`, plus a hand-rolled `tokio::net::TcpListener` server for the partial-body case)

**Interfaces:**
- Consumes: Task 3 (`Downloader`, `Observed`).
- Produces:
  - The two features and the `default` change described in Global Constraints.
  - `artifact::http::DownloadPolicy { pub max_attempts: u32 /* 5 */, pub base_backoff: Duration /* 1 s */, pub max_backoff: Duration /* 60 s */, pub user_agent: String /* "geogenius/<version>" */, pub connect_timeout: Duration /* 30 s */, pub read_timeout: Duration /* 60 s between chunks */ }` with `Default`
  - `artifact::http::HttpDownloader::new(policy: DownloadPolicy) -> Result<HttpDownloader>` implementing `Downloader`
  - `Error::Download { url: String, reason: String }`

- [x] **Step 1: Write the failing tests** (`tokio::time::pause()` where a wait is asserted):

```rust
#[tokio::test] async fn streams_body_and_reports_bytes_and_sha256() {}
#[tokio::test] async fn body_at_exactly_the_cap_downloads() {}
#[tokio::test] async fn body_over_the_cap_errors_and_leaves_nothing_behind() {}
#[tokio::test] async fn over_cap_is_detected_while_streaming_without_content_length() { /* chunked 10 MB vs cap 1 MB: fewer than 2 MB are read */ }
#[tokio::test] async fn retries_429_from_the_top_and_body_is_intact() {}
#[tokio::test] async fn retry_after_seconds_sets_the_wait() { /* Retry-After: 7 -> waits 7 s */ }
#[tokio::test] async fn backoff_doubles_and_caps() { /* 1, 2, 4, 8 s across 5 attempts; base 40 s -> 40, 60, 60, 60 */ }
#[tokio::test] async fn retries_503_the_same_way() {}
#[tokio::test] async fn gives_up_after_five_attempts_naming_status_and_attempts() { /* reason contains "429" and "5 attempts"; exactly 5 requests reach the server */ }
#[tokio::test] async fn a_404_is_not_retried() { /* exactly one request */ }
#[tokio::test] async fn a_302_is_not_followed() { /* exactly one request; reason names 302; the Location target receives nothing (req.ex:123-134) */ }
#[tokio::test] async fn retry_after_partial_body_never_concatenates() {
    // attempt 1 answers 503 with a 4 KB body; attempt 2 answers 200: the file equals the 200 body and the digest is that file's.
    // Second case: attempt 1 answers 200, sends half the body and closes the socket -> Err (a transport failure is final); nothing left behind.
}
#[tokio::test] async fn transport_failure_is_final_and_the_client_does_not_retry_it() { /* a server that resets the first connection sees exactly one connection */ }
#[tokio::test] async fn failure_removes_the_destination() {}
#[tokio::test] async fn cancellation_stops_mid_body_and_cleans_up() { /* Error::Cancelled */ }
#[tokio::test] async fn cancellation_interrupts_a_backoff_sleep() { /* cancelled during a 60 s wait returns within one poll */ }
#[tokio::test] async fn only_http_and_https_are_accepted() {}
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** One fresh destination file and one fresh `Sha256` per attempt; count bytes and fail as soon as the count exceeds `max_bytes`. `reqwest::Client` built with `redirect(Policy::none())`, `retry(reqwest::retry::never())` (reqwest 0.13.5, `ClientBuilder::retry`), and the backend chosen explicitly: `tls_backend_rustls()` when feature `download` is on, else `tls_backend_native()`. Every await is raced against the cancel token.
- [x] **Step 4: Add CI checks.**
  - `no-c`: `cargo tree -p geogenius --no-default-features --features bundled,import -e normal --prefix none` lists none of `aws-lc-sys`, `ring`, `openssl-sys`, `reqwest`.
  - `native-tls-only`: `cargo tree -p geogenius --no-default-features --features bundled,download-native-tls -e normal --prefix none` lists `reqwest` and none of `aws-lc-sys`, `aws-lc-rs`, `rustls`; then `cargo test -p geogenius --no-default-features --features bundled,download-native-tls --test download` on `ubuntu-latest` (with `libssl-dev`), `windows-latest` and `macos-latest` **[CI]**.
  - `both-tls`: `cargo test -p geogenius --features download-native-tls --test download` (both features on) passes.
- [x] **Step 5: Run.** PASS. **Stop and report** if `tls_backend_native()` or `tls_backend_rustls()` does not exist or the native-only tree still contains `aws-lc`; say what the tree shows.
- [x] **Step 6: Checkpoint.** Suggested message: `feat: Download artifacts with byte cap, polite retry and no redirects`.

As built: a small scripted server in `tests/download.rs` serves every case, so `wiremock` was not added, and the client needs no `stream` feature. Backoff times are checked in a unit test, because a paused tokio clock would also run out the client's own timeouts. An ignored test fetches from example.com and census.gov with whichever TLS is built. **[CI]** passed in https://github.com/AppraisalCraft/GeoGeniusRust/actions/runs/52014613886.

---

### Task 5: GeoJSON readers and provider

Ports `EX/lib/geo_genius/providers/geo_json.ex`, `geo_json_sequence.ex`, `geo_json_geometry.ex`, `implied_areas.ex`; expectations from `EX/test/geo_genius/providers/geo_json_test.exs`, `geo_json_sequence_test.exs`, `implied_areas_test.exs`.

**Files:**
- Create: `src/provider/{geojson,implied}.rs`
- Test: `tests/provider_geojson.rs`

**Interfaces:**
- Consumes: Tasks 1–2.
- Produces:
  - `provider::geojson::stage_geojson(artifact: &Artifact, source: &mut dyn ArtifactRead, emit: &mut dyn Emit, ctx: &StageContext<'_>) -> std::result::Result<(), ProviderError>` (a `FeatureCollection`, read as a stream)
  - `provider::geojson::stage_geojson_seq(...)` (same signature; newline- or RS-delimited Features; blank records skipped)
  - `GeoJsonProvider` registered as `"geojson"`; dispatches on `artifact.format`: `"geojson"`, `"geojsonseq"`.
  - `provider::implied::{parse(options, code_key: &str) -> std::result::Result<Vec<ImpliedSpec>, String>, areas(specs, payload, default_authority) -> std::result::Result<Vec<Area>, ProviderError>, relations(specs, payload, child_key, default_authority) -> Vec<AssertedRelation>}` (`code_key` is `"code_property"` here and `"code_column"` for CSV)

- [x] **Step 1: Write the failing tests.** Options and defaults are the table at `EX/lib/geo_genius/provider.ex:159-169`:

```rust
#[test] fn stages_every_feature_with_properties_and_geometry() {}
#[test] fn not_a_feature_collection_is_an_error_naming_the_type() { /* "expected a GeoJSON FeatureCollection, got type Feature" */ }
#[test] fn features_must_be_a_list_of_objects() {}
#[test] fn null_geometry_is_allowed_non_object_geometry_is_not() { /* "expected \"geometry\" to be a JSON object or null" */ }
#[test] fn missing_properties_is_an_empty_payload() {}
#[test] fn large_document_is_streamed() { /* 200,000 generated features through a counting Emit: the largest batch handed to emit and the reader's own buffer stay under 16 MiB + one feature; resident memory growth is printed, not asserted */ }
#[test] fn sequence_accepts_newline_and_record_separator() {}
#[test] fn sequence_skips_blank_records_and_names_the_line_of_a_bad_one() {}
#[test] fn feature_over_the_size_limit_is_refused_before_it_is_buffered() { /* max_feature_bytes 1 MiB, one 40 MiB line fed by a reader that counts bytes requested: the error names artifact and line and under 2 MiB were read past the line's start */ }
#[test] fn normalize_builds_area_from_options() {
    // options {"code_property":"GEOID","area_type":"county","name_property":"NAME","alias_properties":["NAMELSAD"],
    //          "attribute_properties":["ALAND"],"code_properties":[{"type":"fips","property":"GEOID"}]}
    // payload {"GEOID":" 48201 ","NAME":"Harris","NAMELSAD":"Harris County","ALAND":4411000000}
    // -> key "census:county:48201", official "Harris", alias "Harris County", codes [fips=48201], attributes {"ALAND":4411000000}
}
#[test] fn missing_code_skips_the_row() {}
#[test] fn authority_defaults_to_the_single_declared_one_and_errors_when_ambiguous() {}
#[test] fn required_option_code_property_is_declared() {}
#[test] fn relations_is_rebuild() {}
#[test] fn implied_area_is_emitted_with_name_and_no_geometry() {}
#[test] fn implied_blank_code_implies_nothing() {}
#[test] fn implied_code_missing_from_names_fails_the_release() {}
#[test] fn implied_relation_defaults_to_contains_and_accepts_the_three_types() {}
#[test] fn implied_options_are_validated_at_manifest_load() {}
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** Use the `geojson` crate's types and its conversion to `geo_types`; use its streaming feature reader if it yields features without loading the document, otherwise a `serde::de::Visitor` over the `features` array. For a sequence, scan for the record end with a length cap before parsing the record. A `FeatureCollection` feature cannot be measured before it is parsed without a second pass, so there the cap is enforced by a reader wrapper that counts bytes consumed since the feature began and fails past the limit. Do not write a JSON parser.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Add GeoJSON provider and streaming readers`.

As built: the `geojson` crate is not used. Its feature reader takes the first `[` for the features (so a `bbox` before them breaks it) and never checks the document's type, its conversion panics on a position with fewer than two numbers, and it cannot read decimals when a host turns on `arbitrary_precision` in serde_json. `src/provider/geometry.rs` reads the coordinates with serde instead. serde_json's `float_roundtrip` is on, so numbers are read exactly. What both generic providers do with their options is in `src/provider/mapped.rs`; those options are now also type-checked when the manifest loads.

---

### Task 6: CSV reader and provider

Ports `EX/lib/geo_genius/providers/csv.ex`, `delimited.ex`; expectations from `EX/test/geo_genius/providers/csv_test.exs`.

**Files:**
- Create: `src/provider/delimited.rs`
- Test: `tests/provider_csv.rs`

**Interfaces:**
- Consumes: Tasks 1, 2, 5 (`implied`).
- Produces: `provider::delimited::stage_delimited(artifact: &Artifact, source: &mut dyn ArtifactRead, delimiter: u8, emit: &mut dyn Emit, ctx: &StageContext<'_>) -> std::result::Result<(), ProviderError>`; `CsvProvider` registered as `"csv"`.

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn header_names_become_payload_keys() {}
#[test] fn header_only_file_stages_nothing_and_succeeds() {}
#[test] fn empty_file_stages_nothing_and_succeeds() { /* delimited.ex:40-54 */ }
#[test] fn quoted_fields_with_delimiters_and_newlines() {}
#[test] fn utf8_bom_is_stripped_from_the_first_header() {}
#[test] fn bad_delimiter_passes_manifest_load_and_fails_when_staging_begins() { /* ":" loads; stage() errors naming the option (csv.ex:106-111); "," "\t" ";" "|" are accepted */ }
#[test] fn lon_and_lat_columns_must_come_together_checked_at_staging() {}
#[test] fn point_columns_set_the_centroid_not_a_boundary() {}
#[test] fn unparseable_coordinate_names_row_and_column() {}
#[test] fn short_row_lacks_its_last_columns_and_long_row_drops_extras() { /* positional pairing with the header (csv.ex:189-190); no error */ }
#[test] fn record_over_the_feature_limit_is_refused() { /* a 4 MiB quoted field with max_feature_bytes 1 MiB: error names artifact and record */ }
#[test] fn validate_options_checks_implied_areas_with_code_column() {}
#[test] fn implied_areas_and_their_asserted_edges() { /* csv.ex:117-150: row implies a parent area by code_column and asserts parent -> row edge */ }
#[test] fn normalize_uses_code_name_alias_attribute_and_code_columns() { /* code_columns is [{"type":..., "column":...}] */ }
#[test] fn values_are_trimmed_before_keys_are_built() {}
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement** on the `csv` crate with `flexible(true)`; the record cap uses the same counting reader wrapper as Task 5.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Add CSV provider`.

As built: `stage_delimited` also takes a function that gives a row its geometry. The `csv` crate accepts a quote that is never closed and takes the rest of the file for one value; `src/provider/quoted.rs` therefore checks where quotes stand and how large each record is before the crate sees the text, and a misplaced or unclosed quote is an error, as in Elixir.

---

### Task 7: Shapefile reader and provider

Spec 8.7. Ports the archive rules of `EX/lib/geo_genius/providers/shapefile.ex`; expectations from `EX/test/geo_genius/providers/shapefile_test.exs`.

**Files:**
- Create: `src/provider/{shapefile,prj,testing}.rs`
- Test: `tests/provider_shapefile.rs` (`required-features = ["test-support"]`)

**Interfaces:**
- Consumes: Tasks 1, 2, 5.
- Produces:
  - `provider::prj::Crs { Wgs84, Nad83, Other(String) }`; `provider::prj::classify(wkt: &str) -> Crs` — `Wgs84` for a `GEOGCS`/`GEOGCRS` whose datum is WGS 1984; `Nad83` for a geographic system with datum North American 1983 (`D_North_American_1983`, `North_American_Datum_1983`, or authority code 4269); anything starting `PROJCS`/`PROJCRS` or any other datum → `Other(first 80 characters)`.
  - `provider::shapefile::stage_shapefile(artifact: &Artifact, source: &mut dyn ArtifactRead, emit: &mut dyn Emit, ctx: &StageContext<'_>) -> std::result::Result<(), ProviderError>`
  - `provider::shapefile::assemble_rings(rings: Vec<Vec<(f64, f64)>>) -> std::result::Result<geo_types::MultiPolygon<f64>, String>`
  - `ShapefileProvider` registered as `"shapefile"`; `required_options`, `validate_options`, `normalize`, `relations` and `asserted_relations` delegate to `GeoJsonProvider` (`shapefile.ex:130-143`).
  - Feature `test-support`: `provider::testing::{write_shapefile_zip(path: &Path, layer: &TestLayer), TestLayer { pub dir: String, pub stem: String, pub fields: Vec<String>, pub records: Vec<TestRecord>, pub prj: Option<String>, pub cpg: Option<String>, pub extra_members: Vec<(String, Vec<u8>)>, pub shx_entries: Option<u32> }, TestRecord { pub rings: Vec<Vec<(f64, f64)>>, pub values: Vec<String>, pub deleted: bool }}` — writes rings in exactly the order and winding given, can mark a DBF record deleted (flag byte `*`), can add arbitrary extra members, and can write an index with a wrong entry count.

- [x] **Step 1: Write the failing tests:**

```rust
const NAD83_PRJ: &str = r#"GEOGCS["GCS_North_American_1983",DATUM["D_North_American_1983",SPHEROID["GRS_1980",6378137,298.257222101]],PRIMEM["Greenwich",0],UNIT["Degree",0.017453292519943295]]"#;

#[test] fn classifies_nad83_geographic() { assert_eq!(classify(NAD83_PRJ), Crs::Nad83); }
#[test] fn classifies_wgs84() {}
#[test] fn projected_system_is_other() { /* PROJCS["NAD_1983_UTM_Zone_10N", ...] */ }
#[test] fn stages_polygons_with_attributes_as_strings_and_numbers() { /* fields State/County/City/Name/RegionID */ }
#[test] fn dbf_values_follow_the_type_rules() { /* character trimmed; N with 0 decimals -> integer; N with decimals -> float; L -> bool; D "20250901" -> "2025-09-01"; blank of every type -> null */ }
#[test] fn coordinates_are_passed_through_unchanged_for_nad83() { /* bit-identical doubles */ }
#[test] fn hole_goes_to_the_exterior_that_covers_all_of_it() {
    // one record, rings in file order: exterior A, exterior B, hole lying inside A -> A has the hole, B has none
}
#[test] fn hole_listed_before_its_exterior_is_still_attached() {}
#[test] fn nested_island_picks_the_smallest_covering_exterior() { /* island in a lake in an island: outer exterior, hole, inner exterior */ }
#[test] fn hole_with_one_vertex_inside_and_the_rest_outside_is_an_error() { /* a counter-clockwise ring crossing an exterior: Err naming the record, not attached by its first vertex */ }
#[test] fn hole_covered_by_no_exterior_is_an_error_naming_the_record() {}
#[test] fn deleted_dbf_record_is_refused_not_misaligned() {
    // three shapes with distinct coordinates and RegionID 1, 2, 3; DBF record 2 marked deleted.
    // stage -> Err naming the archive, saying the attribute table has deleted records, giving the four counts,
    // and mentioning the ogr2ogr fallback. No row is emitted.
}
#[test] fn the_four_counts_must_be_equal() { /* each alone off by one: shx entries; shapes decoded; DBF header count; records yielded -> Err with all four numbers */ }
#[test] fn decoding_error_in_a_shape_or_a_record_is_an_error_not_an_end() { /* a truncated .shp and a truncated .dbf */ }
#[test] fn record_declaring_more_than_the_feature_limit_is_refused_before_reading() { /* header content length 1 GiB in a 1 KB file with max_feature_bytes 1 MiB */ }
#[test] fn null_shape_stages_a_row_without_geometry() {}
#[test] fn missing_prj_is_an_error_naming_the_archive() {}
#[test] fn projected_prj_is_an_error_naming_the_system_and_the_fallback() {}
#[test] fn archive_with_no_shp_is_an_error_naming_the_archive() { /* "<archive> contains no .shp member" */ }
#[test] fn archive_with_two_shp_members_names_both() { /* includes "__MACOSX/._x.shp"; "more than one .shp member" */ }
#[test] fn upper_case_shp_extension_reads_as_none_and_says_what_was_found() {}
#[test] fn sidecar_is_matched_by_directory_and_stem() {
    // a/roads.shp with a/roads.dbf, plus b/roads.dbf and a/other.dbf holding different rows: a/roads.dbf is used.
    // a/roads.shp with only b/roads.dbf -> Err "missing .dbf"
}
#[test] fn sidecar_duplicated_by_case_is_an_error_naming_both() { /* a/roads.dbf and a/ROADS.DBF */ }
#[test] fn archive_with_more_than_10_000_members_is_refused() {}
#[test] fn extraction_over_the_budget_is_refused() { /* max_extract_bytes 1 MiB, members inflating to 4 MiB: stops once the budget is passed, by bytes actually written, not the header's claim */ }
#[test] fn member_escaping_the_work_dir_is_refused() { /* "../evil.shp" and an absolute path */ }
#[test] fn members_are_extracted_under_generated_names() { /* a member named "CON.shp" or "a:b.shp" extracts and reads on every OS */ }
#[test] fn corrupt_zip_is_reported() {}
#[test] fn missing_dbf_or_shx_is_an_error() {}
#[test] fn cpg_utf8_decodes_non_ascii_names() { /* "Cañon City" with .cpg "UTF-8" */ }
#[test] fn no_cpg_falls_back_to_dbf_header_then_latin1() {}
#[test] fn work_dir_and_its_other_contents_are_left_alone() { /* on success and on failure */ }
#[test] fn large_layer_is_streamed() { /* 34,000 polygons x 2,000 vertices through a counting Emit: no batch above 16 MiB + one record; resident memory growth printed, not asserted */ }
#[test] fn ogr2ogr_mode_runs_the_exact_elixir_command() { /* fake `ogr2ogr` first on PATH recording argv: ["-f","GeoJSONSeq","-t_srs","EPSG:4326","-lco","RS=NO",<out>,<in.shp>] */ }
#[test] fn ogr2ogr_missing_is_reported_by_name() { /* "ogr2ogr was not found on the search path; install GDAL to stage shapefile artifacts" */ }
#[test] fn cancelling_kills_a_running_ogr2ogr() { /* fake ogr2ogr that sleeps 60 s: stage returns within 2 s of cancellation and the child is gone */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** Open the archive with `zip` from `source`; apply the member checks before extracting; extract the one `.shp` and its same-directory, same-stem `.shx`, `.dbf`, `.prj`, `.cpg` into a `tempfile` directory under `ctx.work_dir` as `layer.<ext>`, counting bytes written against `ctx.max_extract_bytes`, and remove the directory in every outcome. Read the `.shx` entry count from its header and length. Read shapes with `shapefile::ShapeReader` and records with `shapefile::dbase::Reader`, advancing both together; never the combined reader and never the crate's `geo_types::MultiPolygon` conversion. Before decoding a shape, check its record header's content length against `ctx.max_feature_bytes`. Emit nothing until the four counts agree — which means holding back emission until both readers are exhausted is **not** acceptable for memory: instead compare the three header-level counts (index entries, DBF header count, and the DBF's count of non-deleted records from a first pass over its flag bytes) before emitting anything, then stream, and fail if either reader ends early or errors. Build each polygon with `assemble_rings`: clockwise rings are exteriors; each counter-clockwise ring goes to the smallest-area exterior whose polygon `geo::Covers` the whole ring; anything else is an error. If the crate cannot expose raw rings, record headers or per-`.cpg` decoding, extend at the smallest point (for example reading the 8-byte record header yourself before handing the reader the record) and say so in the hand-off; do not write a shapefile or DBF parser.
- [x] **Step 4: Run.** PASS. **[CI]** `members_are_extracted_under_generated_names` and `cancelling_kills_a_running_ogr2ogr` on Windows. Record the `large_layer_is_streamed` memory figure.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Read shapefile archives without GDAL`.

As built: `src/provider/shapefile/{archive,table,rings,ogr2ogr}.rs` hold the parts. The `shapefile` crate's reader trusts the size a record states, so each 8-byte record header is read here and only the content is handed to the crate, after its ring and point counts are checked. The shapes are counted from those headers too, so all four counts are compared before the first row. The `dbase` crate reads type F as `f32` and does not give a column's decimals, so the header of the extracted copy is changed to call numbers and dates text, and `table.rs` reads their text. Column types other than C, N, F, D and L are refused by name, as are shapes other than polygons. An encoding that is not known is read as long as the text is ASCII. ISO-8859-1 is read as its superset Windows-1252. Rings without area are left out.

Measured in a release build: 34,000 polygons of 2,000 vertices (1.1 GB) were staged with resident memory level to within 150 KiB; a 100,000-vertex exterior with 1,250 holes and 1,250 islands takes 0.8 s to assemble. The ignored test `native_reader_agrees_with_ogr2ogr` passed with GDAL installed here; the one difference is that GDAL gives a blank logical value as false, and this reader gives null. **[CI]** passed in https://github.com/AppraisalCraft/GeoGeniusRust/actions/runs/52014613886.

---

Codex reviewed Tasks 1 to 6 (2026-12-26). Fixed, each with a test: misplaced quotes that merged CSV rows; a byte order mark that arrived in a read of its own; the exact size limit for CSV records and GeoJSON features, and one for what stands around the features; rectangles, lines and triangles in staging; codes that are numbers too large to be exact; artifact names in the staging byte limits; cancellation while a cache copy is added and while nothing is emitted; files removed that a failed download had not written; two artifacts with one destination; sources with one key; a race when a new database file is created. Kept as they are: coordinates written as strings are refused, and options that are null are refused when the manifest loads. Known gap: CI does not test a successful HTTPS download, only the ignored test does.

### Task 8: SimpleMaps provider

Ports `EX/lib/geo_genius/providers/simplemaps.ex` and `simplemaps/{rows,validation,fips}.ex`; rules in `EX/guides/ingestion.md:352-512`; expectations from `EX/test/geo_genius/providers/simplemaps*_test.exs`. **Read those sources in full before writing tests; this list is the minimum.**

**Files:**
- Create: `src/provider/simplemaps.rs`, `src/provider/simplemaps/{rows,validation,fips}.rs`, `tests/fixtures/simplemaps/{uscities.csv,uszips.csv}` (synthetic)
- Test: `tests/provider_simplemaps.rs`

**Interfaces:**
- Consumes: Tasks 1, 2, 6.
- Produces: `SimpleMapsProvider` registered as `"simplemaps"`; `provider::simplemaps::fips::state_for_prefix(prefix: &str) -> Option<&'static str>` (50 states, DC, 5 territories).

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn unknown_logical_name_loads_but_fails_at_normalize() { /* artifact "cities": manifest loads; normalize -> "unknown artifact cities" (rows.ex:175-177) */ }
#[test] fn city_row_yields_city_counties_and_state() { /* "simplemaps:city:<id>", "census:county:<fips>" for each of county_fips_all, "census:state:<state_id>" */ }
#[test] fn zip_row_yields_zip_counties_state_and_mailing_name() { /* "usps:zip:94110"; city becomes a Mailing name */ }
#[test] fn implied_counties_and_states_have_no_centroid_or_attributes() {}
#[test] fn countys_state_comes_from_fips_prefix_not_state_id() {
    // synthetic row: zip 99041, state_id "DC", county_fips "51107" -> edge census:state:VA contains census:county:51107,
    // and both census:state:DC and census:state:VA are emitted; VA carries a code and no name
}
#[test] fn one_county_is_contains_several_is_overlaps() {}
#[test] fn no_edge_between_city_and_zip() {}
#[test] fn row_without_county_hangs_zip_off_its_state() {}
#[test] fn uscities_row_without_county_fails() {}
#[test] fn county_fips_absent_from_county_fips_all_fails_naming_the_row() {}
#[test] fn six_usps_only_codes_key_under_usps() { /* AA, AE, AP, FM, PW, MH -> "usps:state:AE" with code type "usps_state" */ }
#[test] fn ordinary_states_carry_ansi_state_code() {}
#[test] fn non_census_state_area_type_moves_only_the_six() { /* "postal_region" -> "usps:postal_region:AE"; "census:state:CA" unchanged */ }
#[test] fn validate_manifest_checks_only_the_non_census_state_type() { /* declared and requires_geometry not true, else an error (simplemaps.ex:63-70); nothing else is checked at load */ }
#[test] fn relations_is_none() {}
#[test] fn fixtures_are_synthetic() { /* every id in tests/fixtures/simplemaps/*.csv starts with "99" and every population is 0 */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement,** reusing `stage_delimited`.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Add SimpleMaps provider`.

As built: a state that only a county's code names comes after the state of the row. Values in errors are cut at 64 characters, also those of the county columns, because in a damaged file one value can be a whole line.

---

### Task 9: The two US providers

Spec 11.4 is the whole specification; there is no source to port.

**Files:**
- Create: `crates/geogenius-us-providers/{Cargo.toml,LICENSE,src/lib.rs,src/fields.rs,src/census_tiger.rs,src/zillow_neighborhoods.rs}`; add to the workspace. Depends on `geogenius` with `default-features = false, features = ["import"]`; dev-dependency on `geogenius` with `test-support`.
- Test: `crates/geogenius-us-providers/tests/{census_tiger.rs,zillow_neighborhoods.rs}`

**Interfaces:**
- Consumes: Tasks 1, 5, 7 (`stage_shapefile`, `stage_geojson_seq`, `provider::testing`).
- Produces: `geogenius_us_providers::{CensusTiger, ZillowNeighborhoods}` implementing `Provider`; `geogenius_us_providers::register(registry: &mut ProviderRegistry)` (names `census_tiger`, `zillow_neighborhoods`).

- [x] **Step 1: Write the failing tests.** `tests/census_tiger.rs`:

```rust
#[test] fn state_row_maps_fields_and_codes() { /* key census:state:TX; name NAME official en-US; codes state_fips, geoid, ansi_state, usps_state; attributes == payload */ }
#[test] fn state_without_statens_has_no_ansi_code() {}
#[test] fn state_geoid_must_equal_statefp() { /* `state GEOID "49" does not equal STATEFP "48"` */ }
#[test] fn county_row_maps_fields_and_codes() { /* key census:county:48201; name NAMELSAD; county_fips; optional county_ns */ }
#[test] fn county_geoid_must_equal_statefp_plus_countyfp() { /* `county GEOID "48202" does not equal STATEFP+COUNTYFP "48201"` */ }
#[test] fn place_artifact_state_must_match_row() { /* artifact place_48 with STATEFP 06 -> error */ }
#[test] fn place_class_and_mtfcc_select_place_or_cdp() { /* every listed CLASSFP for each; G4110+U1 and G4210+C1 -> `place CLASSFP "U1" and MTFCC "G4110" do not identify a supported incorporated place or CDP` */ }
#[test] fn zcta_row_maps_fields_and_codes() { /* key census:zcta:77002; name is the code; codes zcta5, geoid */ }
#[test] fn zcta_geoid_must_equal_code() {}
#[test] fn field_errors_use_the_exact_wording() { /* missing; "must be exactly 5 digits"; "must be exactly 2 uppercase ASCII letters" */ }
#[test] fn values_are_trimmed() { /* " 48201 " */ }
#[test] fn unknown_artifact_is_named() { /* `unknown Census TIGER artifact: "tracts"` */ }
#[test] fn unsupported_format_is_named() { /* `unsupported Census TIGER artifact format: "csv"` */ }
#[test] fn stages_shapefile_and_geojsonseq() {}
#[test] fn relations_rebuild_and_no_assertions_and_no_required_options() {}
```

`tests/zillow_neighborhoods.rs`:

```rust
#[test] fn row_maps_fields_and_codes() { /* key zillow:neighborhood:99001; codes region_id, usps_state, county, city */ }
#[test] fn county_is_optional() {}
#[test] fn region_id_must_be_digits() { /* `neighborhood RegionID must be digits` */ }
#[test] fn state_must_be_two_upper_letters() {}
#[test] fn city_and_name_are_required() {}
#[test] fn missing_geometry_is_an_error() { /* `neighborhood row is missing geometry` */ }
#[test] fn non_polygon_geometry_is_an_error() { /* `neighborhood geometry must be a polygon or multipolygon` */ }
#[test] fn unsupported_format_is_named() { /* `unsupported Zillow neighborhood artifact format: "csv"` */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement** from spec 11.4. Both providers are a format dispatch plus a `normalize`; if either grows past about 150 lines, something is being rebuilt that Tasks 5 and 7 already provide.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Add Census TIGER and Zillow neighborhood providers`.

As built: written from spec 11.4 alone. The tests take their small helpers from the library's `tests/providers/mod.rs` by path.

---

### Task 10: The import engine

Spec 7.2, 7.4, 10. Ports `EX/lib/geo_genius/pipeline.ex` and `pipeline/{normalize,relate}.ex`.

**Files:**
- Create: `src/import/{mod,engine}.rs`
- Test: `tests/import_engine.rs` (`required-features = ["test-support"]`), `crates/geogenius-us-providers/tests/import.rs`, `tests/hooks_import.rs` (`required-features = ["test-hooks", "test-support"]`; add it to the `crash` CI job)

**Interfaces:**
- Consumes: Tasks 1–9; plan 1 Tasks 8–11 (`ReleaseWriter` and its `transaction`, `prepare_boundary`, `rebuild_measured`, `RelateOptions`, `finalize`, `inspect_release`); plan 2 Tasks 1–2 (`begin_run`, `retry_run`, `advance_run`, `record_artifact`, `set_progress`, `finish_run`, `fail_run`).
- Produces:
  - `import::ManifestSource { Named { collection: String, release: String }, Inline(Manifest) }`
  - `import::ImportRequest { pub manifest: ManifestSource, pub publish: bool }`
  - `import::ImportOptions { pub threads: usize, pub max_concurrent_downloads: usize /* 2 */, pub page_rows: usize /* 500 */, pub page_bytes: usize /* 64 MiB */, pub emit: EmitLimits, pub max_extract_bytes: u64 /* 16 GiB */, pub relate: RelateOptions, pub shapefile_mode: ShapefileMode }` with `Default` and `validate(&self) -> Result<()>` (every number positive)
  - `import::ImportEvent { Started { run_id: RunId, collection: String, release: String, attempt: i32 }, PhaseAdvanced { run_id: RunId, phase: RunStatus, previous_metrics: serde_json::Value }, Published { run_id: RunId, release_id: ReleaseId }, Completed { run_id: RunId }, Failed { run_id: RunId, error: String } }`
  - `import::Progress { pub run_id: RunId, pub phase: RunStatus, pub done: u64, pub total: Option<u64> }` (`Clone`)
  - `import::Unrecorded { NotStarted, OutcomeUnknown }`
  - `import::ImportError { Refused(CandidateError), Failed(Box<RunInfo>), Unrecorded { run_id: Option<RunId>, state: Unrecorded, cause: String }, Setup(Error) }`
  - `import::Importer` built by `Importer::builder(layout: Layout)` with `.manifest_dirs(Vec<PathBuf>)`, `.providers(ProviderRegistry)`, `.options(ImportOptions)`, `.cache(Arc<dyn Cache>)`, `.downloader(Arc<dyn Downloader>)`, `.observer(Arc<dyn Fn(&ImportEvent) + Send + Sync>)`, `.build() -> Result<Importer>` (validates options; creates the one Rayon pool; with a download feature on, the default downloader is `HttpDownloader`)
  - `Importer::import_blocking(&self, request: ImportRequest, cancel: &CancellationToken) -> std::result::Result<RunInfo, ImportError>`; `Importer::retry_blocking(&self, failed_run_id: &RunId, request: ImportRequest, cancel: &CancellationToken) -> std::result::Result<RunInfo, ImportError>` — both run the engine on a new import thread and join it, and return `Setup(InvalidArgument)` when called from inside a Tokio runtime
  - crate-internal: `engine::run(ctx: EngineContext, cancel: CancellationToken, progress: Arc<Mutex<Progress>>, started: impl FnOnce(std::result::Result<RunInfo, ImportError>)) -> std::result::Result<RunInfo, ImportError>` — the body of the import thread; Task 11 reuses it. The mutex is held only to copy a `Progress` in or out.
  - Hook points: `import.<phase>.begin` for every phase (callback), `import.fail.before_record`.

- [x] **Step 1: Write the failing tests** (synthetic manifests; artifacts pre-added to a temp cache or served by a fake `Downloader`). `tests/import_engine.rs`:

```rust
#[test] fn geojson_release_imports_end_to_end_and_reads_back() { /* demo manifest: areas, names, codes, boundaries, measured relations; snapshot reads after publish */ }
#[test] fn phases_run_in_order_with_elixirs_metrics() {
    // stage_metrics keys per spec 7.2: downloading {artifacts, downloaded, cached, bytes}; validating {required, optional_missing};
    // staging {staged}; normalizing {areas, boundaries, skipped, repaired, display_repaired, display_fallback};
    // relating {relations, asserted_relations}; verifying {area_count, boundary_count}
}
#[test] fn relations_metric_is_absent_when_nothing_was_rebuilt() { /* simplemaps-only release: relating has asserted_relations and no relations key */ }
#[test] fn asserted_relations_counts_edges_before_duplicates_converge() { /* 3 rows asserting the same edge -> 3; one relation row */ }
#[test] fn events_arrive_in_order_and_losslessly() { /* Started, PhaseAdvanced(downloading .. verifying [, publishing]), [Published], Completed; each PhaseAdvanced carries the previous phase's metrics */ }
#[test] fn publishing_phase_is_entered_only_when_publishing() { /* publish=false: no PhaseAdvanced(publishing), run goes verifying -> completed; publish=true: it appears between verifying and Published */ }
#[test] fn import_without_publish_leaves_the_pointer_alone() {}
#[test] fn each_artifact_is_observed_in_registry_and_release_file() { /* import_run_artifact rows and the file's artifact rows both carry digest, size and origin */ }
#[test] fn a_run_failing_on_its_third_artifact_keeps_two_observations() {}
#[test] fn each_artifact_is_staged_by_its_sources_provider() { /* release provider geojson, one source csv */ }
#[test] fn artifacts_is_asked_per_source_with_a_narrowed_manifest() { /* recording provider sees one source per call; an artifact its provider does not list is not staged */ }
#[test] fn artifacts_are_staged_in_logical_name_order() {}
#[test] fn boundary_source_release_is_the_staging_artifacts() { /* two sources: each boundary carries its own source release (normalize.ex:173-187) */ }
#[test] fn row_naming_an_unstaged_artifact_fails_the_run() { /* message from normalize.ex:173-187 */ }
#[test] fn every_provider_callback_is_called() { /* recording provider: required_options, validate_options, validate_manifest, artifacts, stage, normalize, relations, asserted_relations */ }
#[test] fn a_page_is_all_or_nothing_even_when_its_last_boundary_fails() {
    // page_rows 500, 1,200 rows; row 999 has an unrepairable geometry: run failed naming the area;
    // rows 0..499 are in the file; no area, name, code or boundary of rows 500..999 is
}
#[test] fn failing_normalize_names_the_row() {}
#[test] fn skip_rows_are_counted() {}
#[test] fn many_areas_from_one_row_are_all_written() {}
#[test] fn relations_rebuild_when_any_provider_asks() { /* mixed release: rebuilt */ }
#[test] fn asserted_edges_overwrite_measured_ones() {}
#[test] fn provider_error_fails_the_run_with_its_message() {}
#[test] fn provider_panic_fails_the_run_and_releases_the_lock() {}
#[test] fn observer_panic_does_not_fail_the_import() {}
#[test] fn verification_failure_fails_the_run_with_the_report() { /* "1 areas lack a boundary" */ }
#[test] fn area_key_owned_by_another_collection_fails_the_run() {}
#[test] fn completed_release_is_refused_as_protected() { /* ImportError::Refused(Protected); no event; nothing written */ }
#[test] fn retry_blocking_runs_every_phase_again() { /* attempt 2; fresh staging and private copies; old file gone */ }
#[test] fn result_is_identical_across_thread_counts_and_limits() { /* threads 1 vs 8, page_rows 1 vs 500, relate budgets tiny vs default: same structural digest */ }
#[test] fn inline_manifest_imports_without_a_file() { /* built with Manifest::from_value */ }
#[test] fn zero_options_are_refused_at_build() { /* threads, max_concurrent_downloads, page_rows, page_bytes, max_extract_bytes, relate budgets: each 0 -> Err(InvalidArgument) naming it */ }
#[test] fn progress_is_persisted_at_each_phase_change() { /* a recording observer reads the run's progress column on every PhaseAdvanced: its phase matches */ }
#[test] fn each_phase_is_a_tracing_span() { /* a test subscriber sees one span per phase, named after it, with the run id */ }
#[test] fn cancel_before_start_registers_then_fails_cancelled() { /* token already cancelled: run failed with error "cancelled" */ }
#[test] fn cancel_after_finish_changes_nothing() { /* observer cancels on Completed: Ok(run) completed */ }
#[test] fn only_the_import_thread_touches_sqlite_and_no_global_pool_is_used() { /* provider records thread names: normalize runs on the importer's pool threads; stage runs on the import thread */ }
#[test] fn import_blocking_refuses_to_run_inside_a_runtime() {}
```

`crates/geogenius-us-providers/tests/import.rs`:

```rust
#[test] fn production_shaped_locations_release_imports() {
    // the us_locations synthetic manifest shape with generated artifacts: state, county, place_99, zcta shapefiles
    // (via provider::testing) and synthetic uscities/uszips CSVs; providers from this crate + simplemaps.
    // Asserts: a state emitted by both sources is one area (census:state:<ST>); cities and zips are centroid-only;
    // verification passes with the requires_geometry rules; the six postal regions key under usps.
}
#[test] fn production_shaped_neighborhoods_release_imports() { /* no options key; one self-touching Broadmoor-shaped polygon is repaired, not fatal; normalizing.repaired == 1 */ }
```

`tests/hooks_import.rs`:

```rust
#[test] fn failure_inside_publishing_leaves_the_run_not_completed() { /* crash-free: a hook at import.publishing.begin makes the file unreadable -> run failed, release not completed, pointer unchanged */ }
#[test] fn unrecorded_outcome_keeps_the_original_error() { /* a hook at import.fail.before_record makes the registry unwritable after a phase error: ImportError::Unrecorded { state: OutcomeUnknown, cause: <phase error> } */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement** the phases of spec 7.2 on the import thread:
  - registration (`begin_run` or `retry_run`), then `Started`; create the `ReleaseWriter` at `guard.release_path()` with `guard.meta()`, `declare`, `put_sources`;
  - `downloading`: `resolve_all` with `destination = |n| layout.artifact_copy_path(run_id, n)`; its `on_verified` callback calls `catalog.record_artifact` and `writer.record_observations` for that one artifact;
  - `validating`: count required and optional-missing;
  - `staging`: for each source, ask its provider `artifacts(&manifest.narrowed_to(source))`; then, in logical-name order, open the private copy and call that provider's `stage` into `Staging`;
  - `normalizing`: per page — `pool.install` maps rows through `provider.normalize` in input order; `pool.install` maps `prepare_boundary` over the resulting geometries; any error fails the run before anything of the page is written; then one `writer.transaction(|w| { upsert_areas; put_names; put_codes; put_boundaries })`;
  - `relating`: `rebuild_measured` when any provider returns `Rebuild` (metric `relations` only then); then a second pass over the staged pages collecting `asserted_relations`, counting them as given, and writing each page's edges (`relate.ex:51-110`);
  - `indexing`: `finalize`, keeping the `FinalizedRelease`; `verifying`: `inspect_release` for the metrics and an early failure;
  - if publishing: `advance_run(Publishing)`; then `finish_run(&guard, finalized, metrics, publish)`; `Published` if asked; `Completed`.
  Any error: `fail_run(&guard, ..)`, `Failed`; what cannot be recorded becomes `Unrecorded` carrying the original cause (spec 7.4). Cancellation is checked between pages, waves and artifacts and inside every loop that can run longer than a second; a cancelled run fails with the error text `cancelled`. Progress is copied into the shared `Progress` after each page or wave and written with `set_progress` at each phase change and at most once a second. Each phase runs inside a `tracing` span.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Run imports end to end on one import thread`.

As built: `engine::run`'s `started` callback gets the registered run and the shared `Progress`, and is called only for a run that was registered; a refusal is just the return value. `Published`, `Completed` and `Failed` are sent after the run's lock is released, so that an observer can open the release it hears of. When an error follows the commit that completes a run, the run is read back and reported as the success it is. Hooks belong to a thread, so tests set them from an observer on `Started`. The caller's `tracing` subscriber is used on the import's thread too. The peak counters of staging and relations are reported as `tracing` debug events. Inline manifests are used by nearly every test, so `inline_manifest_imports_without_a_file` was not written separately.

---

### Task 11: The async front door — start, progress, cancel, wait, detach

Spec section 10.

**Files:**
- Create: `src/import/front.rs`
- Test: `tests/import_async.rs` (`required-features = ["test-support"]`); additions to `tests/hooks_import.rs`

**Interfaces:**
- Consumes: Task 10.
- Produces:
  - `async fn Importer::start(&self, request: ImportRequest) -> std::result::Result<ImportHandle, ImportError>` (resolves once the candidate is accepted — after `Started` — or refused)
  - `async fn Importer::retry(&self, failed_run_id: &RunId, request: ImportRequest) -> std::result::Result<ImportHandle, ImportError>`
  - `import::ImportHandle` with `run(&self) -> &RunInfo`, `progress(&self) -> Progress` (an owned copy), `cancel(&self)`, `async fn wait(&mut self) -> std::result::Result<RunInfo, ImportError>` (may be called again after it returned; it then returns the same outcome), `detach(self)`. Dropping the handle cancels the import unless `detach` was called; the type is `#[must_use]` with a message saying so.
  - Hook point: `import.thread.spawn` (makes spawning fail).

- [x] **Step 1: Write the failing tests.** `tests/import_async.rs`:

```rust
#[tokio::test(flavor = "current_thread")] async fn runs_on_a_current_thread_runtime_without_blocking_it() {
    // a 10 ms ticker task keeps ticking during the whole import: no gap above 100 ms
}
#[tokio::test(flavor = "multi_thread")] async fn runs_on_a_multi_thread_runtime() {}
#[tokio::test] async fn start_resolves_after_registration_with_the_run() {}
#[tokio::test] async fn start_returns_refusals_without_leaving_work_behind() { /* Protected, LiveImport */ }
#[tokio::test] async fn dropping_start_future_cancels_and_records_failed() {
    // poll start() once (a provider's validate_manifest blocks on a barrier so registration is in flight), drop the future,
    // release the barrier: the run - if one was registered - ends failed with error "cancelled"; its lock is free;
    // a later start() is not LiveImport
}
#[tokio::test] async fn dropping_the_handle_cancels() { /* drop mid-normalizing: await_run sees Failed with error "cancelled"; lock free */ }
#[tokio::test] async fn detached_import_completes() { /* handle.detach(); await_run sees Completed */ }
#[tokio::test] async fn dropping_the_handle_after_completion_changes_nothing() { /* wait() returned Ok, then drop: run still completed, still published */ }
#[tokio::test] async fn wait_can_be_cancelled_and_called_again() { /* a timeout around wait() elapses; the import goes on; a second wait() returns the outcome */ }
#[tokio::test] async fn cancel_then_wait_reports_failed_cancelled() { /* ImportError::Failed(run) with run.error == "cancelled"; pointer unchanged; retry succeeds */ }
#[tokio::test] async fn cancel_interrupts_a_download_backoff() { /* server answers 429 with Retry-After: 60; wait() returns within 1 s of real time after cancel */ }
#[tokio::test] async fn progress_is_an_owned_copy_of_the_latest_counters() { /* monotonic within a phase; a caller that never reads it does not slow the import */ }
#[tokio::test] async fn runtime_shutdown_cancels_an_undetached_import() {
    // start on a runtime, keep the handle inside a task, then drop the runtime mid-import (shutdown_background):
    // within 5 s the run is failed with "cancelled" and the lock is free
}
#[tokio::test] async fn two_imports_of_different_releases_run_at_once() {}
#[tokio::test] async fn second_import_of_the_same_release_is_live_import() {}
```

Added to `tests/hooks_import.rs`:

```rust
#[test] fn cancel_during_each_phase() {
    // for phase in downloading, staging, normalizing, relating, indexing: a hook at import.<phase>.begin cancels ->
    // the run ends failed with error "cancelled"; lock free; pointer unchanged; a retry then completes
}
#[test] fn thread_spawn_failure_registers_nothing() { /* hook import.thread.spawn: Err(Setup(_)); no release or run row */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** `start` spawns the import thread with `std::thread::Builder` and awaits a `tokio::sync::oneshot` carrying the registration result; a drop guard on the `start` future cancels the token. `ImportHandle` holds the token, the shared `Progress`, and a second `oneshot` (kept after it resolves, so `wait` can repeat); its `Drop` cancels unless detached. The import thread never needs the caller's runtime: nothing here calls `Handle::current()`, `block_on` or `spawn_blocking` on it.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Start, observe, cancel and await imports from async code`.

As built: written together with Task 10. `import.thread.spawn` is a new kind of hook, `set_fail_point`, which makes an operation fail once. The two runtime tests hold the import still until the runtime has done other work, instead of measuring gaps in a ticker, so they do not depend on how busy the machine is.

---

### Task 12: Kills and competing processes

Spec 7.4, 7.6.

**Files:**
- Test: `tests/import_crash.rs` (`required-features = ["test-hooks", "test-support"]`); add it to the `crash` CI job

**Interfaces:**
- Consumes: Tasks 10–11; plan 2 Tasks 2, 4.
- Produces: crash points `import.<phase>.begin` and `import.<phase>.end` for every phase, and `import.normalizing.mid_page` (armed inside the page's transaction).

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn child_entry() { /* jobs: "import:<root>:<release>:<crash point or none>:<publish>" (prints "phase <name>" lines), "read:<root>" (holds a snapshot and reads in a loop), "gc:<root>" */ }
#[test] fn kill_in_every_phase_then_retry() {
    // publish v1; then for each crash point: start v2 in a child armed with it, wait for the abort.
    // Afterwards: a snapshot still reads v1; v2's run is reported abandoned; begin_run(v2) -> Abandoned { run_id };
    // retry_blocking on that run id completes v2 with the same structural digest as an uninterrupted import;
    // gc then finds nothing to remove but leaves every lock file.
}
#[test] fn kill_after_the_finish_commit_is_a_completed_release() { /* crash point finish.after_commit (plan 2) with publish: v2 completed and published; begin_run(v2) -> Protected */ }
#[test] fn hard_kill_at_random_times() { /* 20 rounds: child printing phases is killed (SIGKILL / TerminateProcess) after a random delay; the run is either abandoned-then-retryable or completed, never anything else */ }
#[test] fn reader_in_another_process_is_unaffected_by_import_and_retire() { /* child reads v1 in a loop while the parent imports v2 with publish, retires v1 and runs gc: the child never errors; v1's file is deleted only after the child exits */ }
#[test] fn two_processes_importing_the_same_release() { /* exactly one proceeds; the other gets LiveImport and writes nothing */ }
#[test] fn two_processes_importing_different_releases_of_one_collection() { /* both complete; if both publish, the pointer is one of them and both events are recorded in order */ }
#[test] fn gc_in_another_process_during_an_import_deletes_nothing_of_it() { /* and does not mark it failed */ }
#[test] fn kill_during_download_leaves_no_partial_object_in_the_cache() { /* every file under cache/sha256 hashes to its own name */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Fix what they find.** No new mechanism is expected here: every case must already hold by construction from plan 2 Tasks 1–4 and Task 10. A failure means one of those is wrong; fix it there.
- [x] **Step 4: Run.** PASS locally. **[CI]** the whole file on Windows and macOS.
- [x] **Step 5: Checkpoint.** Suggested message: `test: Prove imports survive kills and competing processes`.

As built: no defect was found. `hard_kill_at_random_times` became `hard_kill_at_many_times`: its 20 delays are spread evenly over the time an import takes, which covers it better than chance. All pass locally, and on Windows, Linux and macOS in https://github.com/AppraisalCraft/GeoGeniusRust/actions/runs/52014613886.

---

### Task 13: Import measured at national shape

**Files:**
- Create: `crates/geogenius-us-providers/examples/national.rs` (`required-features` on its `geogenius` dev-dependency: `test-support`) — writes a synthetic manifest and artifacts, runs the import, prints the measurements
- Modify: `docs/measurements.md`; nothing else unless a miss is found

**Interfaces:**
- Consumes: everything above; plan 1 Task 11 (`testing::synth::national`, the same generator and seed plan 1 measured).

- [x] **Step 1: Generate the input.** From `national(1.0, 1)`: shapefile archives shaped like the production set (spec Appendices B–C) — one `state`, one `county` and one `zcta` archive and 56 `place_<ss>` archives holding the `place` and `cdp` layers by state, 69,711 polygons in all, with the attribute fields spec 11.4 requires filled from each feature's `state_fips`, `usps`, `code` and `name` — plus synthetic `uscities` (about 109,000 rows) and `uszips` (about 41,500 rows) CSVs, about 220,000 staged rows in total, and a manifest naming them as operator-supplied.
- [x] **Step 2: Import it** with `publish = false`, default options, and record: machine; threads; wall time per phase and in total; peak resident memory; peak size of the work directory; release file size; `RelateStats`; the staging sink's and the relation engine's byte high-water marks; rows per second in `staging` and `normalizing`; the duration of `finish_run`'s registry transaction.
- [x] **Step 3: Compare with the reference figures** of the Elixir run (spec Appendix C: 76 minutes in total, 48 in relations, about 807 MB peak memory, about 2.7 GB of working files, on an 8 GB machine). **Report as a miss:** total time above 76 minutes; peak resident memory above 2 GB; `relating` more than 25 % slower than plan 1 Task 11 recorded on the same machine; a `finish_run` transaction above 5 s; resident memory that grows with row count within a phase (compare a half-scale run). Record working-directory and file sizes without a threshold. If the environment cannot run full scale, run the largest it can, record the scale, and list the full-scale run as open.
- [x] **Step 4: Confirm the limits hold.** Run once at a scale the environment handles comfortably with `page_bytes`, `emit.bytes`, `relate.wave_bytes` and `relate.chunk_bytes` each divided by 8: the import completes with the same structural digest, and each recorded high-water mark is within its (smaller) configured limit plus one largest item. This assertion is on the counters; the change in resident memory is recorded beside it.
- [x] **Step 5: Checkpoint.** Suggested message: `perf: Measure a national-shape import and record the results`.

As built: the results are in `docs/measurements.md`. The example has two commands, so that the memory of generating the files is not counted. Half scale peaks lower than full scale in both long phases; the cause is likely the larger shapes but was not proven, so that check stays open, as do times on an idle machine. The measurement led to one change: the writer's statements are now prepared once (`src/store/cached.rs`).

---

## Hand-off at the end of this plan

As plan 1's: local results; CI-confirmed results with the run's URL; what is unconfirmed on Windows or macOS; measurements and misses; every place a named crate was extended or replaced; anything a step said to report.

## Self-review record

- Spec coverage: 6.1 observations (Tasks 3, 10), 7.1 via plan 2's `begin_run`/`retry_run` (10), 7.2 (10), 7.4 (10, 12), 8.7 (7), 10 (2, 3, 10, 11, 13), 11.1 (1), 11.2 (3, 4), 11.3 (1, 5, 6, 7, 8, 10), 11.4 (9), Appendix B manifests (1, 10).
- Signatures match earlier plans: `Manifest::candidate()` returns plan 2's `Candidate`; `area_types()` is plan 1's `AreaTypeDecl` with `Option<bool>`; `Artifact.bytes` and `Observed.bytes` are `i64` like plan 1's `ArtifactInput.bytes`; `Provider::asserted_relations` returns plan 1's `AssertedRelation`; the engine calls `writer.transaction`, `prepare_boundary`, `put_boundaries`, `rebuild_measured(writer, pool, options, cancelled, progress)`, `finalize`, `inspect_release`, `record_artifact(&guard, &observation)`, `advance_run(&guard, to, metrics)` and `finish_run(&guard, finalized, metrics, publish)` as plans 1–2 define them; private copies live at plan 1's `Layout::artifact_copy_path`; `EmitLimits` (2) and `RelateOptions` (plan 1) are fields of `ImportOptions` (10).
- Task order and features: the manifest and the provider trait are one task, so neither is used before it exists; `provider::testing` (7) precedes its users (9, 10, 13); every hook or crash-point test is in `hooks_import.rs` or `import_crash.rs`; every test target states its `required-features`; the us-providers crate's tests enable `test-support` through its dev-dependency.
- No leftovers: no open-handle scheme, no `Resolved.file`, no watch receiver, no start/wait handshake, no shared relation cache, no writer thread, no channel between stages, no second pool, no logical-name temp files, no redirect following, no `options: null` acceptance, no combined shapefile reader, no helper binaries, no memory-threshold assertions.
- Review Focus lines 1–5 name tests in Tasks 3, 7, 4, 11 and 12.
- Portability: fixtures are generated; no private paths or data; Windows/macOS checks are marked [CI]; no owner-only step in this plan; no step tells the implementer to commit.
