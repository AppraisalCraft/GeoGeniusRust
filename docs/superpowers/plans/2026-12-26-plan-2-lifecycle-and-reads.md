# GeoGenius Rust Plan 2 of 4 (Registry, Lifecycle, Reads, Diesel Joins) Implementation Plan

> **How to use this plan.** Work through the tasks in order. In each task: write the tests, run them and see them fail, implement, run them and see them pass, stop at the checkpoint. Steps use checkbox (`- [ ]`) syntax for tracking. Nothing here needs a skill, a plugin or a sub-agent; use them if you have them.

**Goal:** A catalog a host can use without the import pipeline: the full run and release lifecycle with one atomic finish, publication, rollback, retention, safe deletion, every read of the Elixir API, and SQL joins from the host's own Diesel connection.

**Architecture:** `Catalog` owns a root directory: a small registry database plus one immutable file per release. Every release is produced by a run — `begin_run`, write with plan 1's `ReleaseWriter`, `finish_run` — whether the writer is a test, a host, or plan 3's importer. One OS lock file per run protects it from deletion while it is being built or read. Reads are synchronous functions over a `Snapshot` that pins the published releases.

**Tech Stack:** as plan 1. No Tokio and no Rayon anywhere in this plan.

**Spec:** `docs/superpowers/specs/2026-12-26-geogenius-rust-design.md` sections 6.1, 7, 8.2–8.6, 9 and Appendix B. Depends on plan 1 (all tasks).

## Revisit after plan 1

Before starting, read plan 1's hand-off and `docs/measurements.md`, and adjust only what these results touch:

| Plan 1 result | What it changes here |
|---|---|
| `schema_qualified_table_macro_reads_attached_db` could not pass (Task 1) | Task 11 ships documented `sql_query` helpers instead of `attached_tables!` |
| The error kind recorded by `detach_fails_inside_a_transaction_that_read_the_database` (Task 1) | The error Task 11's failed-detach test expects |
| Observed behaviour of deleting an open file on each OS (Task 2) | The Windows expectations in Task 4 |
| Which closest-point path was used and its worst error (Task 5) | Nothing in the API; Task 7's brute-force test uses the same functions |
| A reported miss in the relation engine (Task 11) | Nothing here; Task 12 can still use the generator without measured relations |
| Tier B not recorded (Task 3) | Nothing here |

If a plan 1 signature differs from what this plan quotes, plan 1's code wins: update the quotation, not the code.

## Global Constraints

- Everything in plan 1's Global Constraints and its "Test layout" applies unchanged (toolchain, Diesel and `libsqlite3-sys` rules, SQLite ≥ 3.38, no C beyond SQLite, MIT, CompLocker read-only, `EX/` reference clone at `1ef4a47`, reuse first, **[CI]** for Windows/macOS, measurement rules, **[OWNER]** steps, checkpoints with no instruction to commit, no AI attribution, synthetic fixtures, child processes by re-running the test binary).
- No function in this plan is `async` and no crate in it depends on Tokio. Everything except `Catalog` mutation and file locks must compile with `--no-default-features`; no test target in this plan needs feature `import` except Task 12's bench.
- Every registry mutation is one `BEGIN IMMEDIATE` transaction. Slow work — verifying a file, waiting for a lock — happens outside it. Nothing is deleted from disk before the transaction that makes it unreferenced has committed.
- Opening a catalog never deletes anything. Lock files are never deleted.
- Error strings quoted from Elixir are reproduced exactly.
- A test that arms a crash point or a hook lives in `tests/hooks_lifecycle.rs` (`required-features = ["test-hooks"]`), which the `crash` CI job runs on all three operating systems; plain `cargo test` never needs the feature.

## Review Focus

1. **A completed release must be `Protected`** even for a byte-identical manifest, and the refusal must write nothing (Task 1: `completed_identical_candidate_is_protected_and_writes_nothing`).
2. **A refused finish must leave the caller able to record the failure**, and a crash anywhere around finishing must leave either an abandoned run with orphan files or a fully completed (and, if asked, published) release — never half (Task 1: `refused_finish_can_still_be_failed`; Task 2: `crash_matrix`).
3. **An `area_key` owned by one collection** must stop another collection's release from completing (Task 1: `second_collection_cannot_claim_an_owned_area_key`).
4. **Cleanup must not delete a file that is being built or read**, on any OS (Task 4: `gc_skips_live_import_and_open_reader`).
5. **An attached release must stay pinned until SQLite has provably detached it** (Task 11: `pin_is_kept_when_detach_fails`, `swapped_connection_keeps_the_pin`).

---

## File Structure

```
crates/geogenius/src/catalog/mod.rs          Catalog, open / inspect
crates/geogenius/src/catalog/runs.rs         begin_run, advance, record_artifact, finish_run, fail_run, retry_run, status, await
crates/geogenius/src/catalog/definitions.rs  source / source release / artifact definition checks
crates/geogenius/src/catalog/publication.rs  publish, rollback, retire, release_at, plans
crates/geogenius/src/catalog/pins.rs         ReleasePin, cleanup, gc, release artifacts
crates/geogenius/src/test_hooks.rs           named crash points and callbacks (feature `test-hooks`)
crates/geogenius/src/read/mod.rs             Snapshot, Filter, AreaMatch, hydration
crates/geogenius/src/read/code.rs            areas_by_code(+many)
crates/geogenius/src/read/spatial.rs         areas_for_point, areas_for_geometry, areas_near, boundary
crates/geogenius/src/read/search.rs          search_areas
crates/geogenius/src/read/hierarchy.rs       children_of, ancestors_of, related_areas (+many)
crates/geogenius/src/read/resolve.rs         resolve
crates/geogenius/src/sql/mod.rs              register_functions, with_attached, attached_tables!
crates/geogenius/tests/support/fixture.rs    build a release through begin_run / finish_run
crates/geogenius/tests/hooks_lifecycle.rs    every test that needs `test-hooks`
crates/geogenius/benches/read.rs             Task 12
compat/host-a/src/main.rs, compat/host-b/src/main.rs   extended in Task 11
```

---

### Task 1: The registry, `begin_run`, and running a run to its end

Spec 6.1, 7.1, 7.2 (statuses), 7.4. Ports candidate registration (`SQL1:3910-4340`; `EX/test/pgtap/import/test_exact_registration.sql`), observation recording (`SQL1:3540-3660`) and completion (`SQL1:3324-3349,4993-5032`).

**Files:**
- Create: `src/catalog/{mod,runs,definitions}.rs`, `tests/support/fixture.rs`
- Test: `tests/catalog_begin.rs`, `tests/catalog_finish.rs`

**Interfaces:**
- Consumes: plan 1 Task 2 (`Layout`, `open_registry`, locks, ids), Tasks 8–10 (`SourceInput`, `ArtifactInput`, `SourceRef`, `ArtifactObservation`, `ReleaseWriter`, `FinalizedRelease`, `inspect_release`).
- Produces:
  - `Error` gains `Candidate(CandidateError)`, `AreaKeyConflict { area_key: String, owner: String, count: u64 }`, `ReadOnly`, `OutcomeUnknown { run_id: RunId, cause: String }`, `RecoveryRequired`.
  - `catalog::CandidateError { Protected, OrphanCandidate, LiveImport { run_id: RunId }, Abandoned { run_id: RunId }, Failed { run_id: RunId }, ManifestChanged { run_id: RunId }, SourceDefinitionChanged { what: String }, CandidateMismatch, NotFound, NotLatestAttempt, NotFailed }`
  - `catalog::Candidate { pub collection_key: String, pub collection_name: Option<String>, pub description: Option<String>, pub release_key: String, pub manifest_json: String, pub manifest_sha256: String, pub source_date: Option<String>, pub sources: Vec<SourceInput> }`
  - `catalog::RunGuard` (not `Clone`; holds the run's exclusive lock until dropped) with `run_id() -> &RunId`, `release_id() -> &ReleaseId`, `collection_key() -> &str`, `release_key() -> &str`, `attempt() -> i32`, `release_path() -> PathBuf`, `work_dir() -> PathBuf`, `meta() -> ReleaseMeta`
  - `Catalog::open(root: impl AsRef<Path>) -> Result<Catalog>`; `Catalog::open_with(layout: Layout) -> Result<Catalog>`; `Catalog::layout(&self) -> &Layout`
  - `Catalog::begin_run(&self, candidate: &Candidate) -> Result<RunGuard>`
  - `catalog::RunStatus { Pending, Downloading, Validating, Staging, Normalizing, Relating, Indexing, Verifying, Publishing, Completed, Failed }` with `as_str()`, `FromStr`, `is_terminal()`
  - `catalog::RunInfo { pub id: RunId, pub release_id: ReleaseId, pub collection_key: String, pub release_key: String, pub attempt: i32, pub status: RunStatus, pub abandoned: bool, pub started_at: String, pub finished_at: Option<String>, pub stage_metrics: serde_json::Value, pub progress: serde_json::Value, pub error: Option<String> }`
  - `Catalog::advance_run(&self, guard: &RunGuard, to: RunStatus, previous_phase_metrics: serde_json::Value) -> Result<()>`
  - `Catalog::record_artifact(&self, guard: &RunGuard, observation: &ArtifactObservation) -> Result<()>` (rules of spec 6.1)
  - `Catalog::set_progress(&self, guard: &RunGuard, progress: &serde_json::Value) -> Result<()>`
  - `catalog::Finished { pub release_id: ReleaseId, pub run_id: RunId, pub published: bool, pub previous_release_id: Option<ReleaseId> }`
  - `Catalog::finish_run(&self, guard: &RunGuard, finalized: FinalizedRelease, final_metrics: serde_json::Value, publish: bool) -> Result<Finished>`
  - `Catalog::fail_run(&self, guard: &RunGuard, error: &str) -> Result<()>`
  - `Catalog::run(&self, run_id: &RunId) -> Result<Option<RunInfo>>`; `Catalog::runs(&self, collection: Option<&str>) -> Result<Vec<RunInfo>>`
  - test support: `fixture::Spec` (authorities, types, areas, names, codes, boundaries, asserted relations, retired areas, `measure_relations: bool`), `fixture::demo() -> Spec` (one state, two counties sharing an edge, three places of which one straddles the county line and one touches it, four centroid-only ZIPs, aliases and codes), `fixture::candidate(collection, release, &Spec) -> Candidate` (one source with one artifact), `fixture::build(catalog, &RunGuard, &Spec) -> Result<()>` (writes and finalizes the file and walks the run to `verifying`, recording the artifact's observation on the way), `fixture::complete(catalog: &Catalog, collection: &str, release: &str, spec: &Spec, publish: bool) -> Finished`.

- [x] **Step 1: Write the failing tests.** `tests/catalog_begin.rs`:

```rust
#[test] fn child_entry() { /* jobs: "begin:<root>:<collection>:<release>" - begin_run, signal ready, sleep holding the guard */ }
#[test] fn first_candidate_creates_collection_release_attempt_one_and_selection() { /* release pending; run attempt 1 pending; lock held; definitions stored; one import_run_artifact row per artifact */ }
#[test] fn collection_key_must_satisfy_both_name_rules() { /* "2025" (valid file name, invalid identifier) -> InvalidArgument */ }
#[test] fn completed_identical_candidate_is_protected_and_writes_nothing() {
    // fixture::complete a release; snapshot every registry table; begin_run with the identical manifest
    // -> Err(Candidate(Protected)); every table byte-identical; no new lock, data or work file
}
#[test] fn completed_changed_candidate_is_protected() {}
#[test] fn retired_published_previous_and_event_named_releases_are_protected() { /* four cases, set up with direct registry SQL where Task 3 is not yet available */ }
#[test] fn release_without_a_run_is_orphan_candidate() { /* insert a release row by hand */ }
#[test] fn live_import_is_refused_while_lock_held() { /* second begin_run in-process and from a child process -> LiveImport { run_id } */ }
#[test] fn dead_importer_is_reported_abandoned() { /* child calls begin_run then is killed -> Abandoned { run_id } */ }
#[test] fn failed_identical_and_failed_changed_are_distinguished() { /* Failed { run_id } vs ManifestChanged { run_id } */ }
#[test] fn changed_source_definition_is_refused() {
    // second release of the same collection reusing source key + source release key with, in turn, a different:
    // provider, license, source_date, artifact sha256, bytes, url, format, required, members, cache_key, operator_supplied
    // -> SourceDefinitionChanged naming the source and the field; nothing written
}
#[test] fn definition_registered_by_a_failed_attempt_is_immutable_too() { /* attempt fails; a new release changing that artifact's sha256 is refused; a new source release key is accepted */ }
#[test] fn new_artifact_under_existing_source_release_is_accepted() {}
#[test] fn same_source_key_in_another_collection_is_independent() {}
#[test] fn concurrent_begin_for_one_candidate_has_one_winner() { /* two threads: one RunGuard, one LiveImport */ }
#[test] fn different_releases_begin_concurrently() {}
```

`tests/catalog_finish.rs`:

```rust
#[test] fn statuses_advance_only_in_order() { /* pending -> downloading ok; downloading -> staging Err; verifying -> publishing ok; any -> Completed or Failed through advance_run Err */ }
#[test] fn phase_metrics_are_stored_under_the_previous_phase() {}
#[test] fn observation_rules() {
    // outside downloading/validating -> Err; unknown artifact -> "artifact x is not attached to import run <id>";
    // wrong digest or size -> "artifact x does not match its manifest: expected <b> bytes with sha256 <h>, observed <b> with <h>";
    // identical repeat -> Ok, row unchanged; different repeat -> "artifact observation for run <id> and artifact x is immutable"
}
#[test] fn observations_of_a_failed_run_are_kept() { /* two artifacts, observe one, fail_run: the one observation is still there */ }
#[test] fn finish_completes_run_and_release_together() { /* run completed, release completed with run_id, digest, counts, completed_at; not published; lock free once the guard is dropped */ }
#[test] fn finish_with_publish_requires_publishing_and_moves_pointer() { /* from verifying with publish=true -> Err; after advance to Publishing -> pointer moved, event appended, previous_release_id set on the second */ }
#[test] fn finish_without_publish_requires_verifying() { /* from indexing -> Err; from publishing with publish=false -> Err */ }
#[test] fn finish_requires_every_required_artifact_observed() { /* "import run <id> has 1 required selected artifact without validated observations"; "2 ... artifacts" for two (SQL1:3642-3658) */ }
#[test] fn finish_reads_the_file_at_the_runs_own_path() { /* no file -> Err; a file whose meta names another run, release or manifest digest -> Err naming the mismatch; a FinalizedRelease from another run -> Err */ }
#[test] fn finish_refuses_a_release_that_fails_verification() { /* Error::Verification with the report's strings; run stays in verifying */ }
#[test] fn refused_finish_can_still_be_failed() { /* after each refusal above: fail_run(&guard, ..) succeeds and the run is failed, not abandoned */ }
#[test] fn finish_claims_area_keys_for_the_collection() {}
#[test] fn second_collection_cannot_claim_an_owned_area_key() { /* Err(AreaKeyConflict { area_key, owner, count }); nothing committed; a later release of the owning collection may reuse the key */ }
#[test] fn finish_claims_many_keys_in_set_statements() { /* 50,000 areas: completes; the registry was write-locked for under 5 s (measure BEGIN IMMEDIATE..COMMIT) */ }
#[test] fn fail_is_recorded_and_is_a_no_op_on_a_failed_run() { /* second fail_run(&guard, ..) Ok, error text unchanged */ }
#[test] fn fail_of_a_completed_run_is_an_error() { /* "import run <id> has completed and cannot be failed" (SQL1:5092-5104) */ }
#[test] fn guard_methods_refuse_another_runs_guard() {}
#[test] fn fixture_complete_builds_a_file_that_inspects_ok() {}
```

- [x] **Step 2: Run to see them fail.** `cargo test -p geogenius --test catalog_begin --test catalog_finish`.
- [x] **Step 3: Implement.**
  - `begin_run`: the order of spec 7.1's table inside one `BEGIN IMMEDIATE` transaction. The run id is generated first and its lock taken exclusively before the transaction commits. Liveness of an existing run uses `is_live`. Read `SQL1:4020-4052` and `4170-4229` before writing the checks.
  - `finish_run`: exactly the four steps of spec 7.4. Step 1 calls `inspect_release(guard.release_path())` with no registry transaction open. Step 2 attaches the file to the registry connection with `attach_database(&file_uri(path, "mode=ro&immutable=1")?, ...)`. Step 3's ownership check and claim are two set statements, not a loop. If `COMMIT` returns an error, read the run back as spec 7.4 says.
- [x] **Step 4: Run.** PASS. **[CI]** the child-process tests on Windows and macOS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Register, run and finish import attempts atomically`.

---

### Task 2: Retrying, awaiting, and crashes

Spec 7.1 (retry), 7.4 (crash table), 7.5 (`await_run`).

**Files:**
- Modify: `src/catalog/runs.rs`; Create: `src/test_hooks.rs`
- Test: `tests/catalog_retry.rs`, `tests/hooks_lifecycle.rs` (`required-features = ["test-hooks"]`)

**Interfaces:**
- Consumes: Task 1.
- Produces:
  - `Catalog::retry_run(&self, failed_run_id: &RunId, candidate: &Candidate) -> Result<RunGuard>`
  - `catalog::Wait { Default, For(std::time::Duration), Forever }`; `catalog::AwaitOutcome { Completed(RunInfo), Failed(RunInfo), Abandoned(RunInfo), TimedOut(RunInfo) }`; `Catalog::await_run(&self, run_id: &RunId, wait: Wait) -> Result<AwaitOutcome>`; `catalog::DEFAULT_WAIT: Duration` (30 minutes)
  - feature `test-hooks = []` (test-only; never in `default`)
  - `test_hooks::set_crash_point(name: &str)` and `test_hooks::crash_point(name: &'static str)` (aborts the process when armed), and `test_hooks::on(name: &str, f: Box<dyn Fn() + Send + Sync>)` with `test_hooks::point(name: &'static str)` (runs a callback at a named point, for interleaving tests). All compile to nothing without the feature. Crash points placed in this task: `begin.before_commit`, `begin.after_commit`, `finish.before_txn`, `finish.before_commit`, `finish.after_commit`, `fail.before_commit`, `fail.after_commit`, `retry.before_commit`, `retry.after_commit`, `retry.after_cleanup`.

- [x] **Step 1: Write the failing tests.** `tests/catalog_retry.rs`:

```rust
#[test] fn child_entry() { /* job "begin:..." as in catalog_begin.rs */ }
#[test] fn retry_checks_in_order_and_writes_nothing_on_refusal() {
    // NotFound; CandidateMismatch (other collection, other release); Protected; NotLatestAttempt;
    // NotFailed (latest attempt live: a child holds its guard - test_exact_retry.sql:891-925); SourceDefinitionChanged.
    // For each: registry tables and files unchanged (test_exact_retry.sql:554-581)
}
#[test] fn retry_of_failed_creates_next_attempt_and_updates_the_release() { /* attempt 2 with a fresh selection; release.manifest and source_date are the retry's; status pending (SQL1:4736-4741); attempt 1's row and observations unchanged */ }
#[test] fn retry_of_abandoned_records_it_failed_first() { /* error "executor process terminated before recording an outcome" */ }
#[test] fn retry_deletes_the_old_attempts_files_after_commit() { /* file and work dir gone; its lock file still exists */ }
#[test] fn retry_with_a_changed_checksum_needs_a_new_source_release_key() { /* the failed run registered artifact a; retry changing a's sha256 -> SourceDefinitionChanged; same change under a new source release key -> accepted */ }
#[test] fn second_retry_of_the_same_run_is_not_latest_attempt() { /* owner-token replay is not ported (spec 5.3 item 10) */ }
#[test] fn await_returns_each_outcome() { /* Completed, Failed (as an Ok outcome), Abandoned, TimedOut with For(100ms); DEFAULT_WAIT is 30 minutes */ }
```

`tests/hooks_lifecycle.rs`:

```rust
#[test] fn child_entry() { /* job "<operation>:<root>:<crash point>:<publish>": arm the point, run begin/finish/fail/retry through the fixture */ }
#[test] fn crash_matrix() {
    // for each crash point of this task, with publish = false and true where it applies: run a child armed with it, wait for it
    // to abort, reopen the catalog normally and assert the matching row of the crash table in spec 7.4:
    //  begin.before_commit            -> no run, no release; an unused lock file may exist
    //  begin.after_commit, finish.before_txn, finish.before_commit, fail.before_commit
    //                                 -> run not terminal and reported abandoned; release not completed; pointer and events unchanged;
    //                                    file and work dir are orphans
    //  finish.after_commit            -> run and release completed; pointer and event present iff publish; inspect_release(file) ok;
    //                                    gc then removes the work dir and keeps the file
    //  fail.after_commit              -> run failed with its error
    //  retry.before_commit            -> the failed run as it was
    //  retry.after_commit, retry.after_cleanup
    //                                 -> attempt 2 exists and is abandoned; retry_run on attempt 2's id gives attempt 3
    // Never: release completed while its run is not; completed without the requested publish.
}
#[test] fn inspect_reports_recovery_required_on_a_hot_journal() {
    // kill a child in the middle of a registry write transaction (crash point finish.before_commit after rows were changed
    // leaves a hot journal): Catalog::inspect -> Err(RecoveryRequired); Catalog::open -> Ok and the state is the pre-transaction one
}
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** `retry_run` follows spec 7.1's table and transaction; its cleanup of the old attempt uses the cleanup rule of spec 7.6 (Task 4 generalises it; here it is a private function in `runs.rs`). Add CI job `crash`: `cargo test -p geogenius --features test-hooks --test hooks_lifecycle` on Linux, Windows and macOS.
- [x] **Step 4: Run.** PASS locally. **[CI]** `hooks_lifecycle.rs` on Windows and macOS. If SQLite leaves no hot journal at `finish.before_commit` on some platform (the journal can still be in memory), make the test's precondition explicit — assert the `-journal` file exists before calling `inspect` — and choose the crash moment that produces one; do not delete the test.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Retry and await runs; prove crash recovery`.

---

### Task 3: Publish, rollback, retention, time travel

Spec 7.5. Ports `SQL1:3230-3488`, `984-1020`; `EX/test/pgtap/publication/test_lifecycle.sql`.

**Files:**
- Create: `src/catalog/publication.rs`
- Test: `tests/catalog_publication.rs`

**Interfaces:**
- Consumes: Tasks 1–2.
- Produces:
  - `catalog::ReleaseInfo { pub id: ReleaseId, pub collection_key: String, pub release_key: String, pub status: RunStatus, pub run_id: Option<RunId>, pub structural_digest: Option<String>, pub area_count: Option<i64>, pub boundary_count: Option<i64>, pub source_date: Option<String>, pub created_at: String, pub completed_at: Option<String>, pub retired_at: Option<String> }`
  - `catalog::PublishOutcome { pub release: ReleaseInfo, pub previous: Option<ReleaseInfo>, pub already_published: bool }`
  - `Catalog::plan_publish(&self, release_id: &ReleaseId) -> Result<PublishOutcome>`; `Catalog::publish(&self, release_id: &ReleaseId) -> Result<PublishOutcome>`
  - `catalog::RollbackOutcome { pub now: ReleaseInfo, pub was: ReleaseInfo }`; `Catalog::plan_rollback(&self, collection: &str) -> Result<RollbackOutcome>`; `Catalog::rollback(&self, collection: &str) -> Result<RollbackOutcome>`
  - `catalog::RetireOutcome { pub retired: Vec<ReleaseInfo>, pub files_deleted: Vec<PathBuf>, pub files_deferred: Vec<PathBuf> }`; `Catalog::plan_retire(&self, collection: &str, keep: u32) -> Result<Vec<ReleaseInfo>>`; `Catalog::retire_releases(&self, collection: &str, keep: u32) -> Result<RetireOutcome>` (file deletion arrives in Task 4; until then both file lists are empty)
  - `Catalog::release_at(&self, collection: &str, as_of: &str) -> Result<Option<ReleaseInfo>>`
  - `Catalog::published_release(&self, collection: &str) -> Result<Option<ReleaseInfo>>`; `Catalog::release(&self, collection: &str, release_key: &str) -> Result<Option<ReleaseInfo>>`; `Catalog::releases(&self, collection: &str) -> Result<Vec<ReleaseInfo>>`

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn publish_requires_completed_and_not_retired() {}
#[test] fn publish_reinspects_the_file_and_rechecks_observations() { /* a file swapped for one that fails verification -> Error::Verification; a required observation deleted by hand -> the missing-observations message */ }
#[test] fn republishing_the_published_release_is_a_no_op_without_event() { /* already_published == true */ }
#[test] fn publish_reports_previous_and_event_sequence_increases() {}
#[test] fn plan_publish_reports_the_same_outcome_and_writes_nothing() {}
#[test] fn rollback_swaps_pointer_and_previous_and_appends_rolled_back() { /* outcome.now / outcome.was */ }
#[test] fn rollback_of_unknown_collection_is_an_error() { /* "collection nope does not exist" */ }
#[test] fn rollback_without_previous_is_an_error() { /* "collection demo has no previous release to roll back to" */ }
#[test] fn plan_rollback_writes_nothing_and_gives_the_same_errors() {}
#[test] fn retire_keeps_published_plus_newest() { /* 5 completed, keep 2 -> published + newest other remain; 3 returned */ }
#[test] fn retire_orders_by_completed_at_then_id() { /* two releases with identical completed_at set by hand */ }
#[test] fn retire_of_unknown_collection_is_an_error() {}
#[test] fn retire_keep_zero_is_refused() {}
#[test] fn retire_clears_previous_when_it_was_retired() { /* then rollback fails with the no-previous message */ }
#[test] fn retire_keeps_release_rows_and_marks_retired_at() {}
#[test] fn plan_retire_changes_nothing_and_lists_what_retire_then_retires() {}
#[test] fn release_at_follows_events_including_rollback() { /* ties by sequence; before the first event -> None; unknown collection -> None */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** `publish` calls `inspect_release` before its transaction, as `finish_run` does.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Publish, roll back and retire releases`.

---

### Task 4: Pins, cleanup, read-only inspection, release artifacts

Spec 7.5 (artifacts), 7.6.

**Files:**
- Create: `src/catalog/pins.rs`; Modify: `src/catalog/{mod,runs,publication}.rs`, `tests/hooks_lifecycle.rs`
- Test: `tests/catalog_gc.rs`, `tests/catalog_inspect.rs`

**Interfaces:**
- Consumes: Tasks 1–3; plan 1 Task 2 (`lock_shared`, `try_lock_exclusive`, `is_live`, `is_free`).
- Produces:
  - `catalog::ReleasePin` with `info() -> &ReleaseInfo`, `path() -> &Path` (holds the run lock shared)
  - `Catalog::pin_published(&self, collection: &str) -> Result<Option<ReleasePin>>`; `Catalog::pin_release(&self, release_id: &ReleaseId) -> Result<ReleasePin>` (`ReleaseRetired`, `NotFound`, or `Constraint` when not completed)
  - `catalog::GcPlan { pub release_files: Vec<PathBuf>, pub work_dirs: Vec<PathBuf>, pub abandoned_runs: Vec<RunId>, pub in_use: Vec<RunId> }`; `Catalog::plan_gc(&self) -> Result<GcPlan>`; `Catalog::gc(&self) -> Result<GcPlan>` (what it did)
  - `Catalog::inspect(root: impl AsRef<Path>) -> Result<Catalog>` — read-only mode: every mutating method returns `Error::ReadOnly`; a root with no registry is `NotFound`; a hot journal is `RecoveryRequired`
  - `catalog::ReleaseSelector { Published(String), Release(ReleaseId) }`
  - `catalog::ReleaseArtifact { pub logical_name: String, pub source_key: String, pub source_release_key: String, pub url: Option<String>, pub operator_supplied: bool, pub format: String, pub cache_key: Option<String>, pub required: bool, pub expected_sha256: String, pub expected_bytes: i64, pub observed_sha256: Option<String>, pub observed_bytes: Option<i64>, pub validated_at: Option<String>, pub origin: Option<ArtifactOrigin>, pub path: PathBuf, pub present: bool }` (`path` is where the cache object is or would be)
  - `Catalog::release_artifacts(&self, release: &ReleaseSelector) -> Result<Vec<ReleaseArtifact>>` (ordered by logical name); `Catalog::artifact_path(&self, release: &ReleaseSelector, logical_name: &str) -> Result<PathBuf>` (an error naming the artifact, its digest and the path when the file is not there)
  - Hook points: `pin.after_pointer_read`, `cleanup.after_lock`; crash points `retire.after_commit`, `cleanup.after_work_dir`.

- [x] **Step 1: Write the failing tests.** `tests/catalog_gc.rs`:

```rust
#[test] fn child_entry() { /* jobs: "begin:..." (holds a guard mid-build), "pin:<root>:<collection>" (holds a ReleasePin) */ }
#[test] fn pin_of_retired_release_is_release_retired() {}
#[test] fn pin_waits_for_no_registry_transaction() { /* while a pin waits on a lock held exclusively by a child, another thread's registry write completes */ }
#[test] fn gc_removes_failed_leftovers_and_keeps_lock_files() { /* file and work dir of a failed run are gone; locks/<run>.lock remains */ }
#[test] fn gc_records_an_abandoned_run_failed_then_removes_its_leftovers() { /* a killed child's run: afterwards status failed, error "executor process terminated before recording an outcome"; listed in abandoned_runs */ }
#[test] fn gc_skips_live_import_and_open_reader() {
    // (a) a child holds a RunGuard mid-build: gc leaves its file and work dir, lists it in in_use, and does not mark it failed
    // (b) a ReleasePin held on a retired release: file stays; drop the pin; gc deletes it
    // (c) a child process holds the pin: same
}
#[test] fn gc_removes_a_completed_runs_work_dir_and_keeps_its_file() {}
#[test] fn gc_never_deletes_the_file_of_a_completed_unretired_release() {}
#[test] fn retire_deletes_unpinned_files_and_defers_pinned_ones() { /* RetireOutcome.files_deleted / files_deferred */ }
#[test] fn unknown_files_in_data_dir_are_left_alone() { /* a file not named <uuid>.ggr is never deleted */ }
#[test] fn plan_gc_deletes_nothing_and_matches_what_gc_then_does() {}
#[test] fn failed_run_under_cleanup_is_never_reported_live() { /* hold a failed run's lock exclusively by hand: status shows failed, begin_run gives Failed, not LiveImport */ }
#[test] fn release_artifacts_lists_every_field() { /* for a published and for an explicit unpublished release; present false and path still given when the cache object is missing */ }
#[test] fn artifact_path_errors_when_the_cache_object_is_gone() { /* message names the artifact, its digest and the path */ }
```

`tests/catalog_inspect.rs`:

```rust
#[test] fn inspect_creates_and_changes_nothing() { /* directory listing and every file's bytes and mtime identical before and after runs, plan_gc, plan_retire, plan_publish, plan_rollback, release_artifacts */ }
#[test] fn inspect_of_a_missing_root_is_not_found_and_creates_no_directory() {}
#[test] fn inspect_reports_abandoned_without_creating_lock_files() {}
#[test] fn mutations_in_inspect_mode_are_read_only_errors() {}
#[test] fn open_never_deletes() { /* a root with orphans opens with every orphan still present */ }
```

Added to `tests/hooks_lifecycle.rs`:

```rust
#[test] fn pin_published_retries_when_retired_underneath() { /* at pin.after_pointer_read: publish a newer release and retire the old one; the pin is on the newer */ }
#[test] fn cleanup_rechecks_the_registry_after_taking_the_lock() { /* at cleanup.after_lock of a failed run's file: nothing has changed -> deleted; variant where a retry committed in between -> the new attempt's files untouched */ }
#[test] fn crash_after_retire_commits_leaves_files_for_gc() { /* retire.after_commit: releases retired, files present; gc removes them */ }
#[test] fn crash_between_cleanup_steps_is_finished_by_the_next_gc() { /* cleanup.after_work_dir */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement** spec 7.6 as written: the reader's four steps; the one cleanup function (take the lock exclusively without waiting; re-read the registry; record a non-terminal run failed; delete the work directory; delete the file unless a completed, unretired release names the run; drop the lock; leave the lock file) used by `gc`, `retire_releases` and `retry_run`; liveness only for non-terminal runs. In inspect mode `plan_gc` uses `is_free` and `is_live`, which create nothing.
- [x] **Step 4: Run.** PASS. **[CI]** `gc_skips_live_import_and_open_reader` and `retire_deletes_unpinned_files_and_defers_pinned_ones` on Windows and macOS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Pin releases for readers and clean up safely`.

---

### Task 5: Read model — snapshot, filter, `AreaMatch`, code lookup

Spec 9.1. Ports `SQL1:5712-5730`, `958-975`, `6083-6220`; `EX/test/pgtap/resolution/test_lookup.sql`, `test_parent_scoping.sql`.

**Files:**
- Create: `src/read/{mod,code}.rs`
- Test: `tests/read_code.rs`

**Interfaces:**
- Consumes: Task 4 (pins).
- Produces:
  - `read::Snapshot` (holds pins and read-only connections; `Send`, not `Sync`); `Catalog::snapshot(&self) -> Result<Snapshot>`; `Snapshot::releases(&self) -> Vec<ReleaseInfo>`
  - `read::Filter { pub collections: Vec<String>, pub types: Vec<String>, pub release: Option<ReleaseId>, pub include_retired: bool }` with `Default`
  - `read::MatchMethod { Containment, Overlap, Proximity, Code, Name, Relation }` (`as_str()` gives the lowercase strings the SQL emits)
  - `read::AreaMatch { pub collection_key: String, pub release_key: String, pub release_id: ReleaseId, pub area_key: String, pub authority: String, pub area_type: String, pub type_rank: i32, pub name: Option<String>, pub codes: BTreeMap<String, Vec<String>>, pub centroid: Option<(f64, f64)>, pub attributes: serde_json::Map<String, serde_json::Value>, pub match_method: MatchMethod, pub distance_m: Option<f64>, pub intersection_area_m2: Option<f64>, pub coverage_of_input: Option<f64>, pub coverage_of_area: Option<f64>, pub score: Option<f64> }` (`release_key` is an addition to Elixir's row; `codes` is empty, never absent)
  - `read::SeededMatch { pub seed_key: String, pub area: AreaMatch }`
  - `read::CodeOptions { pub parent_area_key: Option<String>, pub parent_max_depth: u32 /* 1 */ }` with `Default`
  - `Snapshot::areas_by_code(&self, code_type: &str, code_value: &str, options: &CodeOptions, filter: &Filter) -> Result<Vec<AreaMatch>>`
  - `Snapshot::areas_by_code_many(&self, code_type: &str, code_values: &[String], options: &CodeOptions, filter: &Filter) -> Result<Vec<SeededMatch>>`
  - crate-internal: `read::MAX_BOUND_PARAMS: usize = 500`; `read::chunks(values, MAX_BOUND_PARAMS)`; `read::hydrate(...)` turning area ids of one release into `AreaMatch` rows, one statement per chunk.

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn snapshot_reads_published_releases_of_every_collection() {}
#[test] fn snapshot_is_stable_across_a_later_publish_and_retire() { /* publish v2 and retire v1 while the snapshot lives: it still answers from v1 and v1's file still exists; a new snapshot answers from v2 */ }
#[test] fn explicit_release_reads_an_unpublished_release() { /* Filter.release = completed, unpublished */ }
#[test] fn explicit_retired_release_is_release_retired() {}
#[test] fn code_lookup_returns_full_rows() { /* every AreaMatch field; match_method Code */ }
#[test] fn codes_are_grouped_and_sorted() { /* {"fips": ["48201"], "alt": ["a", "b"]} */ }
#[test] fn area_without_codes_has_an_empty_map() { /* stated difference from Elixir's null (spec 9.1) */ }
#[test] fn blank_code_type_or_value_is_invalid_argument() { /* "code type and code value are required" */ }
#[test] fn collection_and_type_filters_apply() {}
#[test] fn retired_areas_hidden_unless_included() {}
#[test] fn parent_scope_limits_to_descendants_within_depth() { /* parent_max_depth 1 vs 2; test_parent_scoping.sql */ }
#[test] fn parent_depth_zero_is_invalid_argument_when_a_parent_is_given() { /* "max depth must be at least 1" */ }
#[test] fn results_are_ordered_by_area_key_and_unique() {}
#[test] fn many_returns_seeds_in_input_order_and_skips_misses() { /* ["b","zz","a"] -> b's rows then a's; empty input -> empty */ }
#[test] fn merging_two_collections_keeps_every_row() {}
#[test] fn hydration_handles_more_ids_than_one_statement_takes() { /* 2,000 matching areas */ }
```

Unit test in `read/mod.rs`: `chunks_never_exceed_the_bind_budget` (2,000 values → four chunks of 500; 0 values → no chunk).

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** Read `SQL1:6083-6220` first; port its parent-scoping rule rather than inferring it from the tests above.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Add snapshots, area rows and code lookup`.

---

### Task 6: Point containment, geometry overlap, reading a boundary

Spec 8.2, 8.4. Ports `SQL1:5804-5990`; `EX/test/pgtap/resolution/test_spatial.sql`.

**Files:**
- Create: `src/read/spatial.rs`
- Test: `tests/read_spatial.rs`

**Interfaces:**
- Consumes: Task 5; plan 1 Tasks 4–6.
- Produces:
  - `Snapshot::areas_for_point(&self, lon: f64, lat: f64, filter: &Filter) -> Result<Vec<AreaMatch>>`
  - `Snapshot::areas_for_geometry(&self, geometry: &geo_types::Geometry<f64>, filter: &Filter) -> Result<Vec<AreaMatch>>`
  - `read::BoundaryGeometry { pub area_key: String, pub geom: MultiPolygon<f64>, pub display: MultiPolygon<f64>, pub repaired: bool, pub area_m2: f64 }`; `Snapshot::boundary(&self, area_key: &str, filter: &Filter) -> Result<Option<BoundaryGeometry>>`

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn interior_point_matches_every_containing_level() { /* match_method Containment (test_spatial.sql:7) */ }
#[test] fn point_in_the_outer_area_only_matches_one() { /* test_spatial.sql:13 */ }
#[test] fn point_on_a_shared_boundary_matches_both() { /* test_spatial.sql:19 */ }
#[test] fn types_filter_narrows_results() { /* test_spatial.sql:25 */ }
#[test] fn point_outside_everything_is_empty() {}
#[test] fn point_on_a_vertex_matches() {}
#[test] fn point_in_a_hole_does_not_match() {}
#[test] fn centroid_only_areas_never_match_a_point() {}
#[test] fn out_of_range_point_is_invalid_argument() {}
#[test] fn retired_area_hidden_unless_included() { /* fixture with area B retired while building (test_spatial.sql:62-75) */ }
#[test] fn point_lookup_matches_brute_force() { /* proptest: 2,000 random points against fixture::demo: same set as testing every boundary with covers_point */ }
#[test] fn disjoint_polygon_overlaps_nothing() { /* test_spatial.sql:38 */ }
#[test] fn edge_only_contact_is_not_an_overlap() { /* test_spatial.sql:46 */ }
#[test] fn overlap_reports_area_and_both_coverages() { /* match_method Overlap; percentages 0..100; coverage_of_input > 99.9 for the case at test_spatial.sql:54 */ }
#[test] fn input_geometry_is_accepted_like_a_boundary() { /* an invalid bowtie is repaired; a LineString is refused with the 8.1 message */ }
#[test] fn clockwise_input_gives_the_same_coverage() {}
#[test] fn boundary_returns_stored_and_display_geometry() { /* None for a centroid-only area and for an unknown key */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement** exactly spec 8.2: `boundary_rtree` shortlist, decode, `covers_point`. No cache and no index yet; Task 12 measures first. Overlap uses `geom::overlay::intersection_area_m2`.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Resolve points and shapes to areas`.

---

### Task 7: Proximity

Spec 8.3. Ports `SQL1:5991-6081`.

**Files:**
- Modify: `src/read/spatial.rs`
- Test: `tests/read_near.rs`

**Interfaces:**
- Consumes: Task 6; plan 1 Task 5.
- Produces: `read::Limit { Default, None, At(u32) }`; `Snapshot::areas_near(&self, lon: f64, lat: f64, radius_m: f64, limit: Limit, filter: &Filter) -> Result<Vec<AreaMatch>>` (`Limit::Default` is 50)

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn containing_area_has_distance_zero() {}
#[test] fn results_are_ordered_by_distance_then_area_key() { /* two areas at identical distance */ }
#[test] fn radius_is_inclusive() {}
#[test] fn default_limit_is_fifty_and_none_removes_it() { /* 60 areas in range */ }
#[test] fn limit_applies_across_collections_not_per_collection() { /* two collections with 40 areas in range each, Limit::Default -> the 50 nearest overall */ }
#[test] fn centroid_only_area_is_measured_to_its_centroid() {}
#[test] fn great_circle_bulge_case_is_found() { /* polygon [-10,10]x[40,45]; probe (0,46), radius 70_000 -> found, distance as golden distance.json */ }
#[test] fn unsplit_antimeridian_shape_is_found() { /* area whose ring has the edge (179,0)->(-179,0); probe (180, 0), on the arc, radius 1 -> found */ }
#[test] fn search_across_the_antimeridian() { /* area at lon 179.5..180, probe at -179.9 */ }
#[test] fn search_near_a_pole() {}
#[test] fn near_matches_brute_force() { /* proptest incl. radii from 10 m to 2,000 km: same set and order as measuring every area */ }
#[test] fn zero_or_negative_radius_is_invalid_argument() { /* "radius must be positive" (SQL1:6019-6021) */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement** with `radius_boxes` against `boundary_rtree` and `centroid_rtree`, then `distance_to_m`.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Find areas near a point`.

---

### Task 8: Name search

Spec 8.6. Ports `SQL1:6221-6364`.

**Files:**
- Create: `src/read/search.rs`
- Test: `tests/read_search.rs`

**Interfaces:**
- Consumes: Task 5; plan 1 Task 7.
- Produces: `Snapshot::search_areas(&self, query: &str, limit: Limit, filter: &Filter) -> Result<Vec<AreaMatch>>` (`Limit::Default` is 50)

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn similar_name_matches_with_its_score() { /* score == trigram::similarity within 1e-12; match_method Name */ }
#[test] fn prefix_matches_below_the_threshold() { /* "har" finds "Harris County" */ }
#[test] fn prefix_match_is_case_insensitive() {}
#[test] fn percent_and_underscore_are_literal() { /* "100%" does not match "1000 Oaks Boulevard Community", which is too long to be similar; "a_b" does not match "axb" */ }
#[test] fn best_name_per_area_wins_ties_by_name() { /* official vs alias */ }
#[test] fn order_is_score_then_matched_name_then_area_key() {}
#[test] fn filters_apply_before_the_limit() { /* 60 matches of type a, 5 of type b, types=[b], limit 50 -> 5 */ }
#[test] fn limit_applies_across_collections_not_per_collection() { /* two collections with 40 matches each -> the best 50 overall, interleaved by score */ }
#[test] fn blank_query_is_invalid_argument() { /* "" and "   " -> "query is required" (SQL1:6237-6239) */ }
#[test] fn search_matches_brute_force() { /* proptest over generated names and queries: same rows, order and scores as scoring every name in Rust */ }
#[test] fn search_uses_the_trigram_table() { /* EXPLAIN QUERY PLAN of the candidate statement has a SEARCH on name_trigram */ }
#[test] fn query_with_more_trigrams_than_one_statement_binds() { /* a query of 700 distinct three-letter words (over 2,000 distinct trigrams): same result as brute force */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement** per spec 8.6: candidates = names sharing a trigram with the query (bound through `read::chunks`), plus names whose `name_norm` starts with the lowercased query (range scan on the `name_norm` index); exact score in Rust.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Search areas by name`.

---

### Task 9: Traversal and the plural reads

Spec 9.1. Ports `SQL1:6365-6691`; `EX/test/pgtap/read/test_hierarchy.sql`, `test_seeded_reads.sql`, `test_result_limit.sql`.

**Files:**
- Create: `src/read/hierarchy.rs`
- Test: `tests/read_hierarchy.rs`

**Interfaces:**
- Consumes: Task 5.
- Produces:
  - `read::TraverseOptions { pub classifications: Vec<RelationType>, pub max_depth: u32 /* 1 */ }` with `Default`
  - `Snapshot::children_of(&self, area_key: &str, options: &TraverseOptions, filter: &Filter) -> Result<Vec<AreaMatch>>`; `ancestors_of` (same signature); `Snapshot::related_areas(&self, area_key: &str, classifications: &[RelationType], filter: &Filter) -> Result<Vec<AreaMatch>>`
  - `children_of_many`, `ancestors_of_many` (`area_keys: &[String]`, otherwise as the singular) and `related_areas_many`, each returning `Result<Vec<SeededMatch>>`

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn children_at_depth_one_are_direct_only() { /* match_method Relation */ }
#[test] fn depth_two_reaches_grandchildren_once() {}
#[test] fn depth_zero_is_invalid_argument() { /* children_of and ancestors_of: "max depth must be at least 1" (SQL1:6385-6387, 6500) */ }
#[test] fn blank_area_key_is_invalid_argument() { /* "area key is required" */ }
#[test] fn classification_filter_applies_at_every_step() { /* a contains-only walk does not pass through an overlaps edge */ }
#[test] fn cycles_do_not_loop() { /* asserted edges a->b->a */ }
#[test] fn ancestors_mirror_children() {}
#[test] fn related_is_one_level_both_directions() {}
#[test] fn type_filter_applies_to_results_not_to_the_path() { /* read SQL1:6365-6445 and assert what it does */ }
#[test] fn unknown_area_returns_empty() {}
#[test] fn many_keeps_seed_order_and_attribution() { /* [b, a]: b's rows then a's; a shared child appears under both seeds; a missing seed contributes nothing; empty input -> empty */ }
#[test] fn every_transcribed_hierarchy_case_passes() { /* the cases of test_hierarchy.sql and test_seeded_reads.sql rebuilt on a fixture with the same shape */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** Read the three SQL functions first; where a test name above says "assert what it does", the SQL decides.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Traverse area relations`.

---

### Task 10: The resolve cascade

Spec 9.1. Ports `SQL1:6692-6800`; `EX/test/pgtap/resolution/test_cascade.sql`, `test_parent_scoping.sql`.

**Files:**
- Create: `src/read/resolve.rs`
- Test: `tests/read_resolve.rs`

**Interfaces:**
- Consumes: Tasks 5–9.
- Produces:
  - `read::Strategy { Containment, Code, Name, Proximity }`
  - `read::ResolveInput { pub lon: Option<f64>, pub lat: Option<f64>, pub code_type: Option<String>, pub code_value: Option<String>, pub name: Option<String>, pub parent_area_key: Option<String>, pub radius_m: Option<f64>, pub strategies: Option<Vec<Strategy>> }` with `Default`
  - `Snapshot::resolve(&self, input: &ResolveInput, filter: &Filter) -> Result<Vec<AreaMatch>>`

- [x] **Step 1: Write the failing tests:**

```rust
#[test] fn default_order_is_containment_code_name_proximity() {}
#[test] fn first_strategy_with_inputs_and_rows_wins() { /* point outside everything + a code -> code rows */ }
#[test] fn strategy_without_its_inputs_is_skipped() { /* a blank name counts as no name: the name strategy is skipped, not an error */ }
#[test] fn caller_can_reorder_and_restrict_strategies() {}
#[test] fn lon_without_lat_is_invalid_argument() { /* "lon and lat must be supplied together" */ }
#[test] fn name_strategy_is_limited_to_25() {}
#[test] fn proximity_defaults_to_25_km_and_25_rows() {}
#[test] fn parent_scoped_name_resorts_by_score_then_area_key() {
    // children "Alpha Bravo" under keys z:1 and a:1 with equal scores but different matched names:
    // global order is (score, name, key); the scoped result must be (score, area_key) -> a:1 first (SQL1:6759-6771)
}
#[test] fn parent_scoped_name_takes_the_top_500_then_25() {
    // 520 equally scored matching names of which the parent's children sit at global positions 26, 500 and 501:
    // positions 26 and 500 are returned, 501 is not; with 30 children inside the top 500 exactly 25 come back
}
#[test] fn every_transcribed_cascade_case_passes() { /* test_cascade.sql rebuilt on a same-shaped fixture */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement.** Read `SQL1:6692-6800` for how a blank or missing input skips a strategy; the SQL decides.
- [x] **Step 4: Run.** PASS.
- [x] **Step 5: Checkpoint.** Suggested message: `feat: Resolve an input through the strategy cascade`.

---

### Task 11: Joins from a host's Diesel connection

Spec 9.3 and Appendix B.

**Files:**
- Create: `src/sql/mod.rs`; Modify: `compat/host-a/src/main.rs`, `compat/host-b/src/main.rs`
- Test: `tests/sql_join.rs`

**Interfaces:**
- Consumes: Task 4 (pins, `ReleaseSelector`); plan 1 Tasks 1, 4, 5.
- Produces:
  - `sql::register_functions(conn: &mut SqliteConnection) -> Result<()>` — `gg_covers(geom, lon, lat)` and `gg_distance_m(geom, lon, lat)`; NULL in → NULL out; a blob that is not WKB fails the statement
  - `sql::Attach { pub release: ReleaseSelector, pub alias: String }` with `Attach::published(collection: &str, alias: &str)` and `Attach::release(release_id: &ReleaseId, alias: &str)`
  - `sql::with_attached<T>(conn: &mut SqliteConnection, catalog: &Catalog, attach: &[Attach], f: impl FnOnce(&mut SqliteConnection, &[ReleaseInfo]) -> Result<T>) -> Result<T>`
  - `geogenius::attached_tables!(alias)` — a module named `alias` with Diesel `table!` definitions for `area`, `area_name`, `area_code`, `area_type`, `authority`, `boundary`, `relation`, plus `allow_tables_to_appear_in_same_query!` for them

- [x] **Step 1: Write the failing tests** in `tests/sql_join.rs`:

```rust
#[test] fn rtree_join_equals_the_rust_api() { /* 2,000 property rows incl. points on shared edges: the SQL of spec 9.3 returns exactly the (id, area_key) pairs areas_for_point gives, one row per pair, no DISTINCT */ }
#[test] fn join_leaves_out_retired_areas_like_the_api() { /* fixture with a retired area: absent with the WHERE line, present without it, matching include_retired */ }
#[test] fn typed_join_through_attached_tables() { /* property joined to geo::area on a host column (zip = code) via the query builder */ }
#[test] fn projection_join_on_release_id_and_area_key() { /* area_projection keyed by (release_id, area_key) joined to geo::area with the release id the closure receives */ }
#[test] fn two_aliases_at_once() { /* two collections attached as geo and hood; one statement reads both */ }
#[test] fn gg_distance_matches_the_rust_api() {}
#[test] fn null_arguments_give_null_and_junk_blob_fails_the_statement() {}
#[test] fn attached_database_is_read_only() { /* INSERT INTO geo.area fails, with no connection-wide setting changed */ }
#[test] fn alias_is_validated() { /* "main", "temp", "a b", "a;b", a duplicate alias -> InvalidArgument before anything is attached */ }
#[test] fn file_is_pinned_while_attached_and_released_after() { /* inside the closure: retire the release, gc -> file still there; after with_attached returns: alias gone from PRAGMA database_list, gc deletes the file */ }
#[test] fn closure_error_and_panic_still_detach_and_release() { /* Err from the closure is returned after detaching; a panic unwinds through a drop guard that detaches */ }
#[test] fn pin_is_kept_when_detach_fails() {
    // the closure runs BEGIN and a SELECT on geo.area (statement finished) and returns with the transaction open:
    // with_attached returns Err; the alias is still attached; retire + gc -> file still there (the pin was leaked on purpose)
}
#[test] fn swapped_connection_keeps_the_pin() {
    // the closure does std::mem::replace(conn, <another connection>) and keeps the original alive outside:
    // with_attached returns Err (alias does not name the attached file); retire + gc -> file still there;
    // the original connection still reads geo.area
}
#[test] fn eleventh_attach_reports_sqlites_limit() { /* a plain error; everything attached so far is detached and released */ }
#[test] fn host_pragmas_do_not_matter() { /* run the join on connections configured like host A and like host B (Appendix B) */ }
```

- [x] **Step 2: Run to see them fail.**
- [x] **Step 3: Implement** with `SqliteConnection::attach_database` and `detach_database` and `file_uri(path, "mode=ro&immutable=1")`; do not build `ATTACH` strings and do not call `set_attach_write_enabled`. Detaching, for each alias in reverse order: read `PRAGMA database_list`; if the alias is absent or names another file, keep the pin (`std::mem::forget`) and remember an error; otherwise `detach_database`; on failure keep the pin and remember the error. If plan 1 Task 1 recorded that the schema-qualified `table!` macro failed, replace `attached_tables!` with documented `sql_query` helpers and say so in the hand-off.
- [x] **Step 4: Extend both compat programs.** Each builds a small release with the public API (`begin_run`, `ReleaseWriter`, `finish_run`), creates the `property` and `area_projection` tables of Appendix B on its own connection configured with that host's pragmas, runs the R*Tree join, the typed join and the projection join inside `with_attached`, compares each with the Rust API, and exits non-zero on any difference. The `compat` CI job runs them; they are the proof under Diesel `=2.4.1` and `=2.4.0`. The `system-sqlite` job runs `tests/sql_join.rs` against the system library.
- [x] **Step 5: Run.** PASS locally, both compat programs exit 0. **[CI]** on Windows and macOS.
- [x] **Step 6: Checkpoint.** Suggested message: `feat: Join host tables with an attached release`.

---

### Task 12: Read-path measurements and the query-only build

Decides whether a speed-up of spec 8.2 is needed.

**Files:**
- Create: `benches/read.rs` (`required-features = ["test-support"]`)
- Modify (only if a threshold below is missed): `src/read/spatial.rs`, `src/sql/mod.rs`

**Interfaces:**
- Consumes: Tasks 5–11; plan 1 Task 11 (`testing::synth::national`).
- Produces: numbers in `docs/measurements.md`; no API change.

- [x] **Step 1: Build the fixture once:** `national(1.0, 1)` written through `begin_run`/`finish_run` without measured relations, plus 150,000 centroid-only areas with names. If the environment cannot hold it, use the largest scale it can and record the scale.
- [x] **Step 2: Measure and record** (machine, numbers): release file size; `Catalog::snapshot()` time; the duration of `finish_run`'s registry transaction; `areas_for_point` median and 99th percentile over 10,000 random points, split by whether the point falls in a 100,000-vertex area; `areas_near` at 1 km and 25 km; `search_areas` for 1,000 queries; `areas_by_code`; the spec 9.3 join over 10,000 and 100,000 host rows; resident memory after the run.
- [x] **Step 3: Apply spec 8.2's speed-ups only if needed.** Decision thresholds on the recorded machine: `areas_for_point` 99th percentile above 5 ms, or the 10,000-row join above 10 s. If either is exceeded, add step 1 of spec 8.2 (a byte-bounded cache of decoded boundaries per snapshot, and the same inside `gg_covers` keyed by blob bytes), re-measure, and only then step 2 (`IntervalTreeMultiPolygon`). After any change, every test of Tasks 6 and 11 and plan 1 Task 4 must pass unchanged. If the thresholds are still exceeded after step 2, report the numbers as a miss and stop there. Also **report as a miss** a `finish_run` transaction longer than 5 s.
- [x] **Step 4: Query-only builds.** `cargo test -p geogenius --no-default-features --features bundled` → the read tests pass without `import`; `cargo tree -p geogenius --no-default-features --features bundled -e normal` contains no `tokio`, `rayon` or `reqwest` (`-e normal` leaves out dev-dependencies, which may include them). The `wasm` CI job stays non-blocking; record whether it builds, and do not spend effort making it pass.
- [x] **Step 5: Checkpoint.** Suggested message: `perf: Measure the read path and record the results`.

---

## Hand-off at the end of this plan

As plan 1's: local results; CI-confirmed results with the run's URL; what is unconfirmed on Windows or macOS; measurements and misses; anything replaced (for example `sql_query` helpers); anything a step said to report.

## Execution notes

- The [CI] steps passed on Linux, Windows and macOS at `3bcb766`: https://github.com/AppraisalCraft/GeoGeniusRust/actions/runs/51998148911.
- Where the code was written before its tests, step 2 was replaced by breaking the code on purpose and checking that a test fails: 17 places in the catalog and 32 in the reads, the joins and the name writer. All were caught in the end but one, which changes no result (`IN ()` finds nothing in SQLite, like the early return it replaced). Three of them first needed a new or stronger test.
- `tests/read_releases.rs` was added from the Elixir version's `published_test.exs`, `test_cascade.sql` and `boundary_concurrency_test.exs`: every read against an explicit release and retired areas, blank seeds, and reading while others publish, retire and delete.
- Not tested: `finish_run` when SQLite cannot say whether the commit happened (`Error::OutcomeUnknown`).

## Self-review record

- Spec coverage: 6.1 (Task 1), 7.1 (1, 2), 7.2 statuses (1), 7.4 (1, 2), 7.5 (2, 3, 4), 7.6 (4), 8.2 (6, 12), 8.3 (7), 8.4 reads (6), 8.6 (8), 9.1 (5–10), 9.2 (Global Constraints), 9.3 (11). Import phases, providers and the CLI belong to plans 3–4.
- Signatures match plan 1: `RunGuard::meta()` returns plan 1's `ReleaseMeta` (with `manifest_sha256`); `finish_run` and `publish` call `inspect_release`; `record_artifact` takes plan 1's `ArtifactObservation`; `Candidate.sources` is plan 1's `SourceInput`; traversal uses plan 1's `RelationType`; cleanup uses `try_lock_exclusive`, dry runs `is_free`, liveness `is_live`; URIs come from `file_uri`.
- Task order and features: Task 1 defines `fixture::complete` before any test uses it; no test before Task 5 needs a `Snapshot` (crash tests use `inspect_release`); every hook or crash-point test is in `hooks_lifecycle.rs`; only Task 12's bench needs `test-support`.
- Types defined before use: `RunGuard`, `Candidate`, `Finished` (1) → `retry_run` (2); `ReleaseInfo` (3) → `ReleasePin`, `ReleaseSelector` (4) → `Snapshot` (5) → `with_attached` (11); `Limit` (7) → (8).
- No leftovers: no install-by-rename, no completed-identical no-op, no parts table, no consumed guard, no `Attached` wrapper, no lock-file deletion, no helper binaries, no `IN (...)` without chunking, no `LiveImport` from retry.
- Review Focus lines 1–5 name tests in Tasks 1, 1 and 2, 1, 4 and 11.
- Portability: no absolute paths or private sources; child-process, lock and deletion tests are marked [CI]; no owner-only step in this plan; no step tells the implementer to commit.
