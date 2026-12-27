# GeoGenius for Rust and SQLite: design

Date: 2026-12-26. Revision 3, after two external reviews (Appendix A lists every finding of both
and where it was resolved). Nothing is built yet.

This document and the four plans beside it are self-contained: an implementer needs this
repository, the public internet, and nothing else. The plans are handed over one at a time, with
the owner's approval between them. Every choice in this document is settled for the implementer:
section 15 lists the ones the owner may still override, and none of them is a reason to wait.

## How to read the citations

- **`EX/`** is the root of the Elixir library this ports: <https://github.com/AppraisalCraft/GeoGeniusElixir>
  at commit `1ef4a47` (on `main`). Clone it **outside this repository** as a read-only reference:
  `git clone https://github.com/AppraisalCraft/GeoGeniusElixir ../GeoGeniusElixir && git -C ../GeoGeniusElixir checkout 1ef4a47`.
  Never copy it into this repository and never change it.
- **`SQL1`** = `EX/priv/geo_genius/sql/versions/v01/v01_up.sql`; **`SQL2`** = `EX/priv/geo_genius/sql/versions/v02/v02_up.sql`.
- Crates are cited by name, version and file inside the crate, for example
  `geo 0.34.0, src/algorithm/geodesic_area.rs`. Read them on docs.rs or in the Cargo registry.
- **CompLocker**, one of the two host apps, is public at <https://github.com/AppraisalCraft/CompLocker>.
  It is under the Elastic License 2.0; this project is MIT. It may be read to check integration.
  **No code may be copied from it.**
- The second host app, the production host that runs the Elixir library, its operations notes
  and its manifests are private. Every fact needed from them is written out here (Appendices B
  and C). Do not look for them.

"Verified" means checked on 2026-12-26 against crates.io, sqlite.org, the named file, or by
running the named command. "Believed" means from memory.

## 1. Intent

GeoGenius is a versioned catalog of named geographic areas: states, counties, ZIPs, neighborhoods,
custom territories. A host imports a reviewed data set, verifies it, publishes it as one atomic
act, and then resolves points, shapes, codes and names against it (`EX/README.md:9-19`).

The Elixir library needs PostgreSQL, PostGIS, pg_trgm and GDAL. The Rust apps that need the same
catalog are local-first programs on SQLite that run on a laptop, with no database server. This
project is a standalone port: the same functionality, including import, as a Rust library on
SQLite, with no Elixir or Postgres anywhere in the loop.

## 2. Goals, non-goals, anti-goals

Goals

1. Functional parity with Elixir GeoGenius 0.2.1 at schema version 2: import from the same JSON
   manifests, verify, publish as a separate act, roll back, retain, report status, await, retry
   failed imports explicitly, and every read (section 9).
2. A library other Rust apps link, whether or not they already use SQLite, including the two
   hosts that pin `libsqlite3-sys = "=0.38.2"` (Appendix B).
3. Joins between the host's own Diesel tables and the catalog in one SQL statement.
4. Windows, Linux and macOS as first-class targets, with the same answers on each (8.8 says
   exactly what "same" covers).
5. An import a laptop can run: bounded memory, cancellable, observable, safe to kill.
6. The owner's production manifests import unchanged (11.4, Appendix B).

Non-goals

- Syncing with, exporting from, or reading a Postgres GeoGenius. Reference values recorded once
  from PostGIS are test data only.
- Geocoding free-form addresses; raster or 3D data; non-polygonal boundaries
  (`EX/docs/design/geo-genius-design.md:646-664`).
- A host-facing SQL function API. The Rust API is the API; SQL access is for joins.
- Byte-identical geometry to PostGIS after repair (8.5).

Anti-goals

- No GEOS, PROJ, GDAL or SpatiaLite. No required C or C++ beyond SQLite in the library's core and
  import path; the one place this cannot be fully honoured, TLS for downloads, is isolated behind
  a feature (11.2).
- No second copy of something a maintained crate already does (section 13).
- Nothing in the query path may require Tokio or block a caller's async runtime.
- No derived copy of a boundary is ever a source of truth. Every answer comes from the geometry
  that was accepted at import.
- No code copied from CompLocker.

## 3. Constraints

- Rust 1.97.0, edition 2024 (both hosts use exactly this).
- Diesel 2.4 with the `sqlite` feature; not rusqlite. Diesel accepts
  `libsqlite3-sys >=0.17.2, <0.41.0` (verified on crates.io). Both hosts pin
  `libsqlite3-sys = "=0.38.2"` with `bundled`; their lockfiles resolve Diesel 2.4.1 and 2.4.0.
  Our requirement is `>=0.38.2, <0.41`, never an exact pin, and compatibility is tested against
  both exact Diesel versions. Bundled SQLite is on by default with an opt-out feature.
- `geo` 0.34 with `default-features = false, features = ["spade"]`.
- SQLite 3.38 or later with R*Tree (JSON functions are built in from 3.38; `RETURNING` needs
  3.35). FTS5 and Geopoly are not used. Nothing may require a newer system SQLite: in particular
  Diesel's `set_attach_write_enabled` needs 3.49 and is not used (9.3).

- WASM is a bonus, checked by one non-blocking CI job. It is not an acceptance gate anywhere.
- Fixtures: no secrets and no real licensed data. Synthetic rows only.
- No AI attribution and no co-author trailers in any commit, pull request or file. Whether and
  when to commit is set by the owner's instructions to whoever implements this.

## 4. Approaches

The owner has decided the shape: a full standalone port.

| Approach | Outcome |
|---|---|
| A. Postgres builds release files, Rust only reads them | Rejected by the owner. Not to be reintroduced. |
| B. Full standalone port, pure-Rust geometry, one SQLite file per release | **Chosen.** |
| C. Port the SQL onto SpatiaLite | Rejected: C/C++ dependencies, last release 2023, cannot target WASM. |
| D. One SQLite database holding every release | Rejected: publish becomes a long write transaction, retention a slow delete, and a crashed import shares a file with live data. |

Sub-decisions:

- **Diesel, not rusqlite.** One `libsqlite3-sys` per build; rusqlite 0.44 needs 0.41.
- **One immutable file per release plus a small registry database.**
- **The accepted boundary is the only geometric truth.** An R*Tree over boundary envelopes
  shortlists; the exact test runs on the stored boundary. Revision 1 stored subdivided pieces of
  each boundary, as PostGIS's `ST_Subdivide` does (`SQL1:2348`). Cutting creates new vertices
  that an integer-grid overlay can move or drop, so pieces could disagree with the boundary they
  came from. Pieces are gone. Speed-ups are allowed only when they create no new vertices (8.2).

## 5. Shape of the system

```
GeoGeniusRust/
  Cargo.toml                      workspace
  crates/geogenius/               the library
  crates/geogenius-us-providers/  the two US host providers (11.4)
  crates/geogenius-cli/           binary `geogenius`
  compat/host-a/                  own Cargo.toml + lockfile: host A's pins, Diesel =2.4.1 (Appendix B)
  compat/host-b/                  own Cargo.toml + lockfile: host B's pins, Diesel =2.4.0
  conformance/golden/             reference values that do not come from this code (8.5)
  conformance/vectors/            cases transcribed from the Elixir test suites
```

Library features:

| Feature | Default | Adds |
|---|---|---|
| `bundled` | yes | forwards to `libsqlite3-sys/bundled` |
| `import` | yes | providers, pipeline, Rayon, Tokio |
| `download` | yes | `import` plus the HTTP downloader on rustls (11.2) |
| `download-native-tls` | no | `import` plus the HTTP downloader on the platform's TLS |
| `test-hooks` | no | named crash points and callbacks; tests only |
| `test-support` | no | `import` plus a synthetic shapefile writer; tests only |
| `tier-b` | no | the PostGIS-recorded golden tests (8.5) |

A query-only host sets `default-features = false, features = ["bundled"]`.

### 5.1 Files on disk

```
<root>/registry.db               mutable, small
<root>/data/<run_id>.ggr         one SQLite file per import attempt, built in place
<root>/work/<run_id>/            staging.db, the run's private artifact copies, extracted members
<root>/locks/<run_id>.lock       one empty OS lock file per attempt; never deleted
<root>/cache/sha256/<hex>        artifact cache, addressed by content (location configurable)
```

Every name the library generates is a UUID, a hex digest, a number or a fixed word. No
collection, release, source, artifact or archive-member name is ever used as a file or directory
name, so Windows device names, case folding, trailing dots and `:` cannot matter. Manifest files
are the one exception — the operator names them — and a collection or release whose name is a
Windows device name (`con`, `prn`, `aux`, `nul`, `com1`–`com9`, `lpt1`–`lpt9`, in any case, with
or without an extension) is refused for lookup by name on every platform, with a message that
says to pass the manifest in memory instead (11.1).

The root must be a local directory. A UNC path (`\\server\share\...`) is refused with
`InvalidArgument`; other network mounts are unsupported and not detected.

A release file is written where it will live. It becomes a release when the registry says so
(7.4); until then, and after a failed or dead attempt, it is an orphan that garbage collection
removes. There is no rename and so no moment where a file and the registry disagree about where
it is.

`registry.db` holds what outlives any one release. It uses rollback-journal mode with
`synchronous=EXTRA`: WAL does not work on network filesystems (sqlite.org/wal.html), and `EXTRA`
makes a commit durable across power loss in rollback mode (sqlite.org/pragma.html).

A release file is built with `journal_mode=MEMORY, synchronous=OFF` (it is discarded if anything
goes wrong, and a memory journal still gives each batch a rollback). Finalizing it means:
`ANALYZE`; `PRAGMA journal_mode=DELETE`; close the connection; reopen the file **with write
access and without truncating** and call `sync_all` (Windows refuses to flush a read-only
handle); on Unix also `sync_all` its directory. A failed sync fails the run. After that the file
is only ever opened with `mode=ro&immutable=1`.

What this guarantees: after a process crash, every committed registry transaction and every
finalized file is intact. After power loss, the same holds on a filesystem that honours `fsync`;
a release file whose run had not finished is an orphan either way.

File URIs for SQLite are built by one function, `file_uri`. Accepts absolute local paths only. On Unix the original path bytes are percent-encoded, `/` is kept and a literal backslash becomes `%5C`. On Windows, disk paths and verbatim disk paths (`\\?\C:\...`) are accepted: separators become `/`, the verbatim prefix is removed and the drive is written `/C:/`. UNC, verbatim UNC and device-namespace paths are refused, as are relative paths. Only ASCII letters, digits, `-._~/` and the Windows drive colon are left as they are; every other byte is percent-encoded before the optional query is appended. Never use a lossy path conversion.

### 5.2 What replaces each Postgres mechanism

| Postgres / Elixir mechanism | Replacement |
|---|---|
| Schema prefix, `$SCHEMA$` templating (`EX/README.md:45-47`) | A root directory; `ATTACH` under an alias for joins. **Dropped.** |
| List partitions by release (`SQL1:518,550,588,608`) | One file per release. **Dropped.** |
| PgFlow / Task / Inline runners (`EX/lib/geo_genius/runner.ex`) | One in-process import engine (section 10). **PgFlow dropped.** |
| Advisory locks (`SQL1:819-848,1632-1690`) | `BEGIN IMMEDIATE` on the registry; one thread writes a release file. |
| Import lease, heartbeat, stale window, owner-token replay (`SQL1:3681-3800`) | An OS file lock held by the importing process. A dead process releases it. Replay is dropped (5.3 item 10). |
| Executor id fencing (`SQL1:3803-3908`) | A release file is private to the attempt that created it; registry writes for a run require its lock guard. |
| Execution guardian (`EX/lib/geo_genius/execution_guardian.ex`) | A non-terminal run whose lock is free is reported `abandoned`. |
| `complete_import` / `publish_import` by the executor (`SQL1:3324-3349,4993-5032`) | `finish_run`: one registry transaction, from `verifying` or from `publishing` (7.4). |
| Unlogged staging table (`EX/lib/geo_genius/staging.ex:15-18`) | `work/<run_id>/staging.db`. |
| Publication pointer and `publication_event` (`SQL1:373-410`) | Same two tables, in the registry. |
| Global `area_key` uniqueness (`SQL1:131-145`) | `area_key_owner` in the registry (6.1). |
| Shared `source`, `source_release`, `artifact` rows (`SQL1:193-231`) | Definition tables in the registry, compared on every registration (7.1). |
| PL/pgSQL read and write functions | Rust functions. |
| `published_*` / `release_*` views (`SQL1:5536-5710`) | Tables in a release file; "published" is the file the pointer names. |
| PostGIS types, GiST, `ST_Subdivide` | WKB blobs, SQLite R*Tree over envelopes, `geo` on the stored boundary. |
| `pg_trgm` and its GIN index (`SQL1:164`) | A trigram table written at import and the same formula in Rust (8.6). |
| `jsonb` | JSON text. |
| UUID keys | Integer row ids inside a release file; UUID text for releases and runs. `area_key` is the only identity that leaves a file. |
| EctoEvolver migrations, contract hash, `Preflight` | `PRAGMA application_id` and `user_version`, checked on open. |
| `ANALYZE` phase (`SQL1:5338-5420`) | `ANALYZE` in the `indexing` phase. |
| `ogr2ogr` (`EX/lib/geo_genius/providers/shapefile.ex:249-260`) | The `shapefile` crate; `ogr2ogr` only as an optional fallback (8.7). |
| Cache keyed by path (`EX/lib/geo_genius/cache.ex`) | Cache keyed by the manifest's SHA-256; every run reads its own verified copy (11.2). |
| Downloader, cache, command, notifier adapters (`EX/guides/ingestion.md`, "The adapters") | `Downloader` and `Cache` traits; an observer callback; `ogr2ogr` is the only command. |
| `:telemetry` spans | `tracing` spans, one per phase. |

### 5.3 Drops and changes beyond what the owner listed

These are accepted defaults (section 15); the implementer builds them as written.

1. **Stale-lease vocabulary.** With an OS lock a dead importer is distinguishable from a slow one,
   so `stale_import` becomes `abandoned`, and `retry` may be called on an abandoned run without a
   manual "fail it first" step (Appendix C). `invalid_catalog_response` has no equivalent. Every
   other candidate error is kept (7.1).
2. **`Bootstrap`, the boot-time enqueue child** (`EX/lib/geo_genius/bootstrap.ex`).
3. **`sweep_staging`**, replaced by `gc`.
4. **Display simplification tolerance** on the singular boundary write (`SQL1:2200-2350`); the
   pipeline never passes one. `display_tier` is kept as a column; only tier 0 is written.
5. **`GeoGenius.Query` / `GeoGenius.Published` query builders**, replaced by Diesel table
   definitions over an attached release file (9.3).
6. **GeoPackage-compatible blobs.** The only GeoPackage crate (`geopackage` 0.15.0) needs
   rusqlite and cannot be linked. Geometry is plain little-endian ISO WKB.
7. **`boundary_part`** (subdivided pieces). See section 4.
8. **Area retirement has no writer in Elixir** (no `UPDATE ... area` in `SQL1`; tests set
   `retired_at` by hand, `EX/test/pgtap/resolution/test_spatial.sql:62`). The column and the
   `include_retired` filter are kept and one writer is added, usable while a release is built.
   Retirement is therefore fixed per release, not live across releases.
9. **The legacy "completed and identical is a no-op" branch** (`SQL1:4095-4105`;
   `EX/test/geo_genius/public_ingestion_test.exs:463-485` calls it legacy). A completed release is
   `protected`, as current Elixir requires.
10. **Owner-token replay.** In Elixir, registering or retrying again with the same owner token
    returns the attempt that already exists. Here the owner is whoever holds the OS lock, which
    cannot be handed to a second caller, so a repeated call gets `LiveImport` (from `begin_run`)
    or `NotFailed` (from `retry_run`) and looks the run up with `Catalog::run`.

## 6. Data model

### 6.1 Registry (`registry.db`)

| Table | Columns (keys in bold) |
|---|---|
| `collection` | **key**, name, description, created_at |
| `source_def` | **(collection_key, source_key)**, provider, license |
| `source_release_def` | **(collection_key, source_key, release_key)**, source_date |
| `artifact_def` | **(collection_key, source_key, release_key, logical_name)**, definition (canonical JSON: url, operator_supplied, format, sha256, bytes, members, required, cache_key) |
| `release` | **id**, collection_key, release_key, status, manifest, manifest_sha256, source_date, run_id (the attempt whose file this is), structural_digest, area_count, boundary_count, created_at, completed_at, retired_at; unique (collection_key, release_key) |
| `import_run` | **id**, release_id, attempt, candidate_collection_key, candidate_release_key, status, manifest, manifest_sha256, pid, started_at, finished_at, stage_metrics, progress, error; unique (release_id, attempt) |
| `import_run_artifact` | **(run_id, logical_name)**, source_key, source_release_key, url, operator_supplied, format, cache_key, required, expected_sha256, expected_bytes, observed_sha256, observed_bytes, validated_at, origin |
| `publication` | **collection_key**, release_id, previous_release_id, published_at |
| `publication_event` | **sequence** (autoincrement), collection_key, release_id, previous_release_id, kind, occurred_at |
| `area_key_owner` | **area_key**, collection_key |

Statuses are the Elixir vocabulary unchanged: `pending`, `downloading`, `validating`, `staging`,
`normalizing`, `relating`, `indexing`, `verifying`, `publishing`, `completed`, `failed`
(`SQL1:255-270`). Only the next status in that order, or `failed`, is accepted; `publishing` may
be skipped (7.4). Advancing never makes a run terminal: only `finish_run` completes and only
`fail_run` fails.

`import_run_artifact` gets one row per artifact of the manifest when the run is registered — the
run's *selection*. Recording an observation ports `SQL1:3540-3620`:

- only while the run is `downloading` or `validating`;
- the artifact must be in the selection, else `artifact <name> is not attached to import run <id>`;
- the observed digest and size must equal the expected ones, else
  `artifact <name> does not match its manifest: expected <bytes> bytes with sha256 <hex>, observed <bytes> with <hex>`;
- repeating an identical observation is a no-op; a different one is refused with
  `artifact observation for run <id> and artifact <name> is immutable`.

Each observation is written as soon as its artifact is verified, so a run that fails on its
tenth artifact keeps the evidence for the first nine.

`area_key_owner` carries Postgres's rule that an `area_key` is unique across the whole catalog
(`EX/test/pgtap/catalog/test_identity.sql:40-50`): a key belongs to the first collection that
completes a release containing it, every later release of that collection may reuse it, and a
release of another collection containing it cannot complete. Rows are never removed.

Timestamps are UTC ISO-8601 text with microseconds.

### 6.2 Release file (`*.ggr`)

| Table | Columns |
|---|---|
| `meta` | key, value: format_version, collection_key, release_key, release_id, run_id, manifest_sha256, built_at, library_version |
| `authority` | id, key, name |
| `area_type` | id, key, rank (unique, > 0), requires_geometry (NULL when the manifest did not say) |
| `policy` | requires_geometry (collection-level) |
| `source` | id, source_key (unique), provider, license, attribution |
| `source_release` | id, source_id, release_key, source_date; unique (source_id, release_key) |
| `artifact` | id, source_release_id, logical_name (unique), format, url, operator_supplied, expected_sha256, expected_bytes, required, members (JSON), cache_key, observed_sha256, observed_bytes, origin |
| `area` | id, area_key (unique), authority_id, area_type_id, code, official_name, centroid_lon, centroid_lat, centroid_given, attributes, retired_at, successor_area_key |
| `area_name` | id, area_id, name, kind, locale, name_norm (indexed), trigram_count; unique (area_id, kind, name, locale) with NULL locales equal |
| `name_trigram` | (trigram, name_id), `WITHOUT ROWID` |
| `area_code` | area_id, code_type, code_value; unique (area_id, code_type, code_value); index (code_type, code_value) |
| `boundary` | area_id, display_tier, source_release_id, geom (WKB), display_geom (WKB), repaired, area_m2, valid_from, valid_to, source_properties; key (area_id, display_tier) |
| `boundary_rtree` | R*Tree over the geographic envelope (8.3) of each tier-0 boundary, id = area_id |
| `centroid_rtree` | R*Tree over centroids of areas that have no boundary, id = area_id |
| `relation` | parent_area_id, child_area_id, relation_type, intersection_area_m2, parent_coverage, child_coverage; key (parent, child); index (child, relation_type, parent) |

Constraints, each enforced by a `CHECK`, key or unique index in the DDL and again in the writer
(so its error can name the offending key):

- key formats `^[a-z_][a-z0-9_]*$` for collection, authority, area type and code type
  (`SQL1:106,121-128,180`);
- non-blank (after trimming) name, code and code value (`SQL1:156,181`);
- a successor is not the area itself;
- name kind in `official|alias|mailing|abbreviation`; `display_tier` 0..20;
- type ranks distinct and positive within a release (`SQL1:305-306`);
- relation type in `contains|mostly_contains|overlaps`; parent and child differ;
  `intersection_area_m2 > 0`; each coverage between 0 and 1; the three measurements are all
  present (measured) or all absent (asserted) (`SQL1:576-588`);
- attributes and source_properties are JSON objects;
- an area's authority and area type must be declared by the release (`SQL1:916-956`);
- authority and area-type keys are unique; there is exactly one `policy` row;
  unique (authority_id, area_type_id, code) on `area`;
- every id column that names another table is a foreign key: names, codes, trigrams, boundaries,
  source releases, artifacts and both ends of a relation. `successor_area_key` is not one, because
  a successor may belong to a different release;
- required columns are `NOT NULL`; a NULL locale equals another NULL but not an empty string;
- `valid_from` and `valid_to`, when present, are ISO dates, and `valid_from <= valid_to` when both
  are;
- an artifact's observed digest, size and origin are all present or all absent, and a present
  digest and size equal the declared ones.

Manifest file names (`^[a-z0-9][a-z0-9_.-]*$`) and catalog identifiers (`^[a-z_][a-z0-9_]*$`) are
different rules; the collection key must satisfy both.

Coordinates are longitude then latitude, EPSG:4326. R*Tree boxes are 32-bit floats rounded
outward by SQLite (sqlite.org/rtree.html), so a stored box never shrinks.

`area.official_name` follows `SQL1:2029-2052`, pinned by
`EX/test/pgtap/catalog/test_official_name.sql`.

**Centroid — a deliberate difference.** In Postgres a later membership write overwrites the
centroid unconditionally (`SQL1:2788-2791`), so an area a later row merely implies can lose it.
Here: a centroid the provider gives is kept (`centroid_given = 1`) and the latest given one wins,
within a batch and across batches; a row that gives none never removes one; an area with a
boundary and no given centroid gets an interior point of the boundary.

## 7. Lifecycle

### 7.1 Candidates

A candidate is a (collection, release) pair plus the exact manifest. `begin_run` decides in one
registry transaction, in this order, taken from `SQL1:3910-4340` and
`EX/test/pgtap/import/test_exact_registration.sql`:

| Check, in order | Outcome |
|---|---|
| Release exists and is completed, retired, published, the previous pointer, or named by any publication event | `Protected` — identical manifest or not; nothing is written (`SQL1:4020-4039`; `test_exact_registration.sql:654-729`) |
| Release exists with no run | `OrphanCandidate` (`SQL1:4046-4052`) |
| Latest run is not terminal and its lock is held | `LiveImport` |
| Latest run is not terminal and its lock is free | `Abandoned` |
| Latest run failed, manifest identical | `Failed { run_id }` |
| Latest run failed, manifest differs | `ManifestChanged { run_id }` |
| A source, source release or artifact already defined for the collection differs from the manifest's | `SourceDefinitionChanged` (`SQL1:4170-4229`) |
| Otherwise (no release yet) | Create the release, attempt 1 and its artifact selection |

Definitions compared: a source's provider and license; a source release's `source_date`; an
artifact's url, operator_supplied, format, sha256, bytes, members, required and cache_key. An
artifact not yet defined under an existing source release is added. Definitions are immutable
from the moment any attempt registers them, including an attempt that later fails
(`SQL1:4537-4634` looks them up without asking which attempt introduced them). This is why
correcting a checksum means a new source release key, not an edit.

`retry_run(failed_run_id, manifest)` is the only way to get another attempt. Checks, in order,
from `SQL1:4342-4530`:

| Check | Outcome |
|---|---|
| No such run | `NotFound` |
| The manifest names a different collection or release than the run did (`SQL1:4460-4469`) | `CandidateMismatch` |
| The release is protected (first row of the table above) | `Protected` |
| The run is not its release's latest attempt | `NotLatestAttempt` |
| The run is not failed and its lock is held — a live importer (`EX/test/pgtap/import/test_exact_retry.sql:891-925`) | `NotFailed` |
| A definition differs | `SourceDefinitionChanged` |

A run that is failed, or that is not terminal with its lock free (abandoned), passes. Every check
passes before anything is written or deleted (`test_exact_retry.sql:554-581`). Then one
transaction: an abandoned run is recorded failed with "executor process terminated before
recording an outcome"; the next attempt is inserted with the manifest given and a fresh artifact
selection; the release's manifest and source date become that manifest's and its status returns
to `pending` (`SQL1:4736-4741`). A failed attempt's own manifest, observations, metrics and error
never change. After the commit the old attempt's file and work directory are deleted under the
cleanup rule of 7.6. A retry runs every phase again from `downloading`.

### 7.2 Phases

Unchanged from `EX/lib/geo_genius/pipeline.ex:413-423`:

1. `downloading` — every artifact is resolved to a verified private copy (11.2) and its
   observation recorded at once (6.1). Metrics: `artifacts`, `downloaded`, `cached`, `bytes`.
2. `validating` — every required artifact must have a validated observation. Metrics:
   `required`, `optional_missing`.
3. `staging` — each artifact, in logical-name order (`pipeline.ex:728-730`), is parsed by the
   provider of the source that declared it. Metric: `staged`.
4. `normalizing` — staged rows are read back in pages. For each page, everything is computed and
   validated first — the provider's areas, and every boundary prepared — and only then written,
   as **one** release-file transaction. A page that fails at its last boundary writes nothing.
   Metrics: `areas`, `boundaries`, `skipped`, plus the additions `repaired`, `display_repaired`
   and `display_fallback`.
5. `relating` — measured relations are rebuilt when any provider asks, then asserted edges are
   written; an assertion overwrites a measurement for the same pair
   (`EX/lib/geo_genius/pipeline/relate.ex:13-19`). Metrics: `relations` — present only when a
   rebuild ran — and `asserted_relations`, which counts edges asserted, before duplicates
   converge (`relate.ex:51-68`).
6. `indexing` — finalize the file (5.1).
7. `verifying` — the report must be `ok`. Metrics: `area_count`, `boundary_count`
   (`pipeline.ex:800-816`).
8. `publishing` — entered only when the request asked to publish.

Events, in order (`pipeline.ex:402-538,829`): `Started`; one `PhaseAdvanced` per phase beginning
with `downloading` (and including `publishing` when it is entered), each carrying the metrics of
the phase before it; `Published` if requested; then `Completed` — or `Failed` at any point.

### 7.3 Verification

Ports `SQL1:3071-3196`. The report is `{ ok, failures, area_count, boundary_count }`; failure
strings are verbatim, except the three marked new:

- `release contains no areas`
- `<n> areas lack a boundary`
- `<n> boundaries have invalid geometry`
- `<n> boundaries reference an area or source release outside the release` (new: the pass over the
  boundaries joins these rows, and would leave such a boundary out unnoticed)
- `<n> relations reference an area outside the release`
- `release declares no source releases`
- `<n> boundary spatial index entries are missing, extraneous or too small`
- `<n> centroid spatial index entries are missing, extraneous or too small`

The last two are also new, because a stale index would silently lose matches: ids must correspond
one to one (tier-0 boundaries; areas with a centroid and no tier-0 boundary), and each stored box
must contain the envelope recomputed from the stored geometry, or the centroid.

An area needs a boundary when **the collection policy requires geometry or its area type does**
(`SQL1:3113-3126`: `collection_requires_geometry OR release_area_type.requires_geometry`). A type
that did not say counts as false in that test. So a type-level `false` cannot switch off a
collection-level `true`.

`<n> areas belong to another collection` becomes the ownership check of 7.4, reported as
`<n> area keys belong to another collection` and naming the first.

`inspect_release(path)` is the one function that reads a finished file's identity (`meta`),
verification report, counts and structural digest. Finishing and publishing both use it, so the
registry never records a number it did not read from the file itself.

It reads the boundaries once, in the order of the digest, on the calling thread. Decoding a shape
and checking it is spread over Rayon's threads (section 10), or done by the calling thread in a
build without `import`. The result does not depend on the number of threads.

### 7.4 Finishing: one transaction, and what a crash leaves

`finish_run(&guard, finalized, metrics, publish)` is the only way a run completes. The guard is borrowed,
not consumed, so the caller still holds it — and the run's lock — when finishing is refused, and
can then call `fail_run(&guard, ...)`. Steps:

1. **Before any registry write, under the run's lock:** the run must be in `verifying`
   (`publish = false`) or `publishing` (`publish = true`) exactly (`SQL1:3335-3336,5008-5009`).
   `finalized` is the `FinalizedRelease` that `ReleaseWriter::finalize` returned after every sync
   succeeded; it must name this run and its own path. `inspect_release` then reads that path: its
   `meta` must name this run, release, collection, release key and manifest digest, its
   statistics must exist, and its report must be `ok` (else `Error::Verification`). Counts and
   digests are never taken from the caller. This is the slow part and it holds no registry lock.
   An import does this step as its `verifying` phase and keeps what it found, in a type that
   nothing else can make, for the steps below. So it reads the file once; the run's lock and the
   closed writer keep the file as it was.
2. The registry connection attaches the file read-only.
3. **One `BEGIN IMMEDIATE` transaction:**
   - re-check that the run is its release's latest attempt and still in the expected status;
   - every required selected artifact has a validated observation, else
     `import run <id> has <n> required selected artifact(s) without validated observations`
     (`SQL1:3642-3658`; "artifact" for one, "artifacts" otherwise);
   - ownership, as two set statements: any `area_key` of the file owned by another collection →
     `AreaKeyConflict` naming the first and the count; otherwise
     `INSERT OR IGNORE INTO area_key_owner SELECT area_key, <collection> FROM <file>.area`;
   - mark the run `completed` with its metrics; mark the release `completed` with `run_id`,
     structural digest, counts and `completed_at`;
   - when `publish`: move the pointer, record `previous_release_id`, append the `published` event.
4. Commit, detach. The caller drops the guard, which releases the lock.

If `COMMIT` itself returns an error, `finish_run` reads the run back: completed → success;
still not terminal → the original error; unreadable → `Error::OutcomeUnknown { run_id, cause }`.
It never guesses.

`fail_run(&guard, error)` records `failed`; on a run already failed it is a no-op; on a completed
run it is an error — "import run `<id>` has completed and cannot be failed" (`SQL1:5092-5104`).
The importer maps what it cannot record to `Unrecorded { run_id, NotStarted | OutcomeUnknown }`
carrying the original error (`EX/lib/geo_genius/pipeline.ex:170-184`); a completion that committed
is never turned into a failure because a later read failed.

SQLite's commit point is the deletion of the rollback journal (sqlite.org/atomiccommit.html), so
"during a transaction" below always resolves to wholly before or wholly after.

| Crash point | State found afterwards | Recovery |
|---|---|---|
| Before `begin_run` commits | No run. Possibly an unused lock file | None needed |
| During any registry transaction (`begin_run`, `finish_run`, `fail_run`, `retry_run`, `publish`, `rollback`, `retire_releases`) | Either the state before it or the state after it, complete. The next writable open rolls a hot journal back | As for whichever state it is |
| Any phase before `finish_run` commits | Run not terminal, lock free: `abandoned`. Release not completed. Orphan file and work directory. Readers and the pointer untouched | `retry_run`, or `gc` |
| After `finish_run` commits | Run and release completed, pointer moved if asked, event recorded. A stale work directory | `gc` removes the work directory and keeps the file |
| After `retry_run` commits, importer dies | The new attempt is `abandoned`; the old attempt's files may remain | `retry_run` on the **new** run id; `gc` |
| After `retire_releases` commits, before files are deleted | Retired releases whose files remain | `gc` |
| A process killed at a random moment | One of the rows above, according to where it was | — |

There is no state in which a release is completed and its run is not, a publish was requested and
only the completion happened, or the registry names a file that was never finished.

`Catalog::inspect` (read-only) cannot roll a hot journal back. When it meets one
(`SQLITE_READONLY_ROLLBACK`) it returns `Error::RecoveryRequired`, whose message says to open the
catalog normally once.

### 7.5 Publication, rollback, retention, time travel

- `publish(release_id)` — the release must be completed and not retired, its latest run
  completed, and its required observations present (`SQL1:3263-3281`); `inspect_release` runs
  again; then one transaction moves the pointer and appends the event. Publishing the published
  release is a no-op with no event (`SQL1:3296-3303`). The outcome names the release and the one
  it replaced.
- `rollback(collection)` — checks the previous release's file as `publish` does, swaps pointer and
  previous, appends `rolled_back`, returns both. An
  unknown collection is an error ("collection `<key>` does not exist",
  `EX/lib/geo_genius.ex:342-355`); no previous release is "collection `<key>` has no previous
  release to roll back to" (`SQL1:3354-3407`).
- `retire_releases(collection, keep)` — `keep >= 1`; an unknown collection is an error
  (`SQL1:3435-3437`). Keeps `keep` releases: the published one, if any, and the newest others
  (Elixir keeps one fewer when nothing is published), ordered by
  `completed_at DESC, id DESC`; retires the rest; clears `previous_release_id` when it names a
  retired release; keeps release rows (`SQL1:3408-3488`). Returns the retired releases, the files
  it deleted and the files it had to leave because they were in use.
- `plan_publish`, `plan_rollback`, `plan_retire`, `plan_gc` — the same answers computed without
  writing; they work on a catalog opened with `Catalog::inspect`.
- `release_at(collection, as_of)` — the release of the latest event at or before `as_of`, ties by
  sequence; `None` for an unknown collection (`SQL1:984-1020`).
- `published_release`, `status`, `await_run`. `await_run` polls every 250 ms and takes
  `Wait::Default` (30 minutes), `Wait::For(duration)` or `Wait::Forever`
  (`EX/lib/geo_genius.ex:202,270-283`).
- `release_artifacts(...)`, `artifact_path(...)` — the ordered artifact list of the published or
  a named release: logical name, source and source release keys, url, operator_supplied, format,
  cache_key, required, expected and observed digest and size, validated_at, origin, the cache
  path the file would have, and whether it is present there
  (`EX/lib/geo_genius/release_artifacts.ex:17-37,117-161`). A host uses these to fill its own
  projection tables, keyed by `(release_id, area_key)`, before publishing.

### 7.6 Locks, readers and garbage collection

One lock file per attempt, `locks/<run_id>.lock`. Lock files are empty, created on first use and
never deleted, so a lock always means the same file. OS file locks cannot be downgraded or
re-taken atomically on any of the three platforms, so no step relies on that.

- **Importer:** takes the lock exclusively before `begin_run` commits and holds it until it has
  recorded a terminal outcome, then drops it.
- **Reader:** (1) reads the registry: pointer → release → `run_id`; (2) takes that lock
  **shared**, waiting if necessary and holding no registry transaction while it waits; (3) reads
  the registry again and requires the same release, completed, not retired, same `run_id`;
  (4) only then opens the file. If step 3 fails it drops the lock and starts again from the
  pointer, at most three times; retention never retires the published release, so this
  converges. Asking for a specific retired release is `ReleaseRetired`. The gap between an
  importer dropping its lock and a reader taking it is safe because a completed, unretired
  release is protected by the registry, not by the lock.
- **Cleanup (`gc`, retention, the tail of `retry_run`):** for one attempt — take its lock
  exclusively **without waiting**; if refused, skip it and report it as in use; read the
  registry again; if the run is not terminal (its importer is dead, proved by the lock), record
  it failed with "executor process terminated before recording an outcome"; delete
  `work/<run_id>/`; delete `data/<run_id>.ggr` unless a completed, unretired release names this
  run; drop the lock.
- **Liveness** is asked only of runs that are not terminal: "live" means a shared lock cannot be
  taken without waiting. The probe opens the lock file read-only and never creates it; a missing
  file means not live. A cleanup pass holding the lock can therefore make a dead run look live
  for the instant before it records it failed; callers that see `LiveImport` for a run they
  believe dead simply ask again.

Consequences: a live import (exclusive) and an open reader (shared) both make cleanup skip, on
every platform, so nothing is deleted while open; the two things cleanup may delete have
different rules — a work directory goes whenever its run's lock can be taken, a release file
only when no live release names it. Opening a catalog never deletes anything. `Catalog::inspect`
opens an existing root strictly read-only: it creates no directory, no lock file and no journal.

## 8. Geometry

All in pure Rust. Inputs are polygons and multipolygons in EPSG:4326.

Two readings of the same coordinates are in play, exactly as in the Elixir version, and each
operation uses the one PostGIS uses for it:

- **Planar** (PostGIS `geometry`): an edge is a straight line in longitude/latitude. Used for
  validity, repair, containment, intersection and overlay.
- **Geographic** (PostGIS `geography`): an edge is the shorter great-circle arc between its
  endpoints. Used for areas and distances.

A shape that crosses the antimeridian should arrive split at ±180, as RFC 7946 section 3.1.9
says. One that arrives unsplit — a ring edge spanning more than 180° of longitude — is accepted
and stored; planar operations then read it as the wide shape its coordinates draw, as Postgres
does, while its area and distances follow the arcs. The envelope rule of 8.3 keeps it findable
either way.

### 8.1 Accepting a boundary

Ports the final Elixir design (`SQL2:150-180`, `put_boundaries`), in this order with these
messages:

1. `geometry must be POLYGON or MULTIPOLYGON, got <TYPE>`
2. `geometry must not be empty`
3. `geometry coordinates are out of range for SRID 4326 (x <min>..<max>, y <min>..<max>)`
4. If invalid (`geo::Validation`), repair with `geo::MakeValid`, keep only polygons, set `repaired`.
5. Empty or still invalid: `geometry could not be repaired into a valid nonempty polygon`.
6. Rings are oriented: exterior counter-clockwise, interior clockwise (`geo::Orient`). The stored
   boundary is always in this form.
7. Display geometry: round every coordinate to six decimals; if the result is invalid, repair it
   the same way and keep only polygons; if nothing polygonal is left, store the canonical
   geometry.
8. Centroid per 6.2. `area_m2`: 8.4. Envelope: 8.3.

Two stated differences from PostGIS. There is no SRID check (a Rust geometry carries none;
reprojection is the provider's job, 8.7). `ST_QuantizeCoordinates(geom, 6)` clears low-order bits
to keep six decimal digits of precision; step 7 rounds to six decimals. The results differ in
bits, not in purpose.

### 8.2 Containment

`areas_for_point` is boundary-inclusive, as `ST_Covers` is (`SQL1:5804-5876`;
`EX/test/pgtap/resolution/test_spatial.sql:19`).

`boundary_rtree` gives the areas whose envelope contains the point; each candidate's stored
boundary is tested with `geo::Covers`. That is the whole algorithm, and it is what the SQL
function `gg_covers` runs too, so a join and the Rust API cannot disagree.

If plan 2's measurements miss their targets, speed is added in this order, each of which reads
the same vertices and so cannot change an answer:

1. keep decoded boundaries in a byte-bounded cache per snapshot;
2. wrap them in `geo::algorithm::indexed::IntervalTreeMultiPolygon`, whose `intersects(point)` is
   boundary-inclusive (`geo 0.34.0, src/algorithm/indexed/interval_tree_multipolygon.rs`, the
   type's documentation).

Whichever is used must agree with plain `Covers` on every golden and property test. A custom
index over original edges is a possible later step; it is not part of these plans.

### 8.3 Envelopes and proximity

PostGIS measures `areas_near` on geography (`SQL1:5991-6081`). An arc between two vertices at the
same latitude bulges toward the pole, so a planar bounding box can exclude a polygon that is
within the radius. Example: the edge (-10, 45) → (10, 45) reaches latitude 45.43854858674231 at
longitude 0 (tan φ = tan 45° / cos 10°).

**The stored envelope** of a boundary is the union, over every edge of every ring, of that
edge's box, then widened by 1e-9 degrees on every side and clamped to ±180 / ±90. For an edge
from (λ₁, φ₁) to (λ₂, φ₂), with Δλ = |λ₂ − λ₁|:

| Edge | Longitudes | Latitudes |
|---|---|---|
| Δλ < 180, neither endpoint at a pole | min..max of the two | the endpoints', extended to the highest or lowest latitude of the great circle through them when that point of the circle lies between the endpoints |
| Δλ > 180 (its arc crosses the antimeridian) | **−180..180** | as the row above, computed on the short arc |
| Δλ = 180, or an endpoint at a pole | **−180..180** | the endpoints', extended to the pole the arc passes (+90 when φ₁ + φ₂ > 0, −90 when < 0, both when = 0) |

The envelope therefore contains both the planar bounding box and every point of every arc, so
the one R*Tree serves containment, overlap and proximity, and a shape that crosses the
antimeridian unsplit is never missed: the edge (179, 0) → (−179, 0) is found by a search at
(180, 0).

`areas_near(lon, lat, radius_m)` — a radius of zero or less is an error, `radius must be
positive` (`SQL1:6019-6021`):

1. The search region is the box around the geodesic circle, split in two when it crosses ±180 and
   widened to all longitudes when it reaches a pole.
2. Candidates are boundaries whose envelope meets it, and centroid-only areas inside it.
3. Distance to a boundary, as PostGIS computes it (liblwgeom's geodetic distance tree finds the
   closest points on the sphere, then measures between them on the spheroid):
   - 0 when the boundary covers the point (8.2);
   - otherwise find **the one closest point on the sphere**, over every edge of every ring of
     every part, with edges as great-circle arcs — `geo::HaversineClosestPoint` per ring,
     candidates compared by haversine distance
     (`geo 0.34.0, src/algorithm/haversine_closest_point.rs`) — and then take **one** ellipsoidal
     inverse (Karney, `geographiclib-rs`) from the probe to that point.
   An area with no boundary is measured to its centroid.
4. Keep distances `<= radius_m`, order by distance then `area_key`, default limit 50, `None` for
   no limit (`EX/CHANGELOG.md`, v0.2.0, Reading).

The two steps of the distance are different measures and are tested separately (plan 1 Task 5):
the closest point against a spherical oracle, the final number against fixed values. They must
not be merged into "the smallest ellipsoidal distance", which can pick a different edge: for the
ring `(1 0, 2 0, 2 2, 0 2, 0 1.001, 1 1.001, 1 0)` and the probe (0, 0), the sphere's closest
point is (1, 0), 111,319.491 m away on the ellipsoid, although (0, 1.001) is about 110,685 m.

**Sliver rule — a stated difference.** Containment is planar; PostGIS's distance treats the
polygon as geographic. Between a planar edge and its arc the two disagree, in both directions:

- where the arc bulges *out* of the polygon (the poleward edge of a shape), a point in the sliver
  is inside to PostGIS (distance 0) and outside here (distance to the arc, at most the bulge);
- where the arc bulges *into* the polygon (the equatorward edge), a point in the sliver is
  outside to PostGIS (a small positive distance) and inside here (distance 0).

The bulge is about 1.2 m for an edge 0.1° long at latitude 45 and grows with the square of the
length; real boundary edges are far shorter. The golden corpus has a case on each side.

### 8.4 Areas and relations

**Area.** For each polygon: the absolute value of its exterior ring's signed geodesic area,
minus the absolute values of its holes', never below zero; a multipolygon is the sum. Each ring
is measured on its own with `geo::GeodesicArea::geodesic_area_signed` on a polygon made of that
ring alone (`geo 0.34.0, src/algorithm/geodesic_area.rs`). Winding does not matter, and this is
what PostGIS does (liblwgeom `lwspheroid.c`: ring areas are taken absolute).

The unsigned call must not be used: it returns the rest of the planet for a ring that runs the
other way — its own documentation shows a clockwise one-degree square as
510,053,312,945,726.94 m² — and orienting first does not rescue it, because the planar
counter-clockwise rectangle [−179, 179] × [0, 1] is, read geographically, a two-degree band
traversed clockwise (signed area about −24,619,443,759 m²).

**Planar intersection.** `geo::BooleanOps` cannot be used as it stands: it runs `i_overlay`'s
32-bit engine with a scale chosen per call, which can collapse a real overlap a few micrometres
wide, and it removes collinear vertices from the result
(`geo 0.34.0, src/algorithm/bool_ops/mod.rs`, `OverlayOptions::ogc()`;
`i_overlay 9.3.0, src/float/overlay.rs`). A vertex that is collinear in the plane is not
redundant here, because the result is measured along great circles. So the intersection calls
the same crate's 64-bit engine directly — `i_overlay::core::overlay::Overlay<i64>` with
`preserve_input_collinear` and `preserve_output_collinear` set and OGC output
(`i_overlay 9.3.0, src/core/overlay.rs`, `IntOverlayOptions`) — on coordinates multiplied by a
**fixed scale of 2⁴⁵ units per degree** and rounded to the nearest integer. ±180° is then about
2⁵²·⁵, well inside the engine's ±2⁶² range (`src/core/integer.rs`), one unit is about 3 nm, and
every pair is snapped the same way. Results are divided by the scale, oriented, and measured as
above.

What that precision promises: every golden overlap is detected, including the micrometre strips.
Grid spacing alone gives no bound on area error, so an empty result is never trusted by itself:
when the exact relation says the interiors intersect but the snapped intersection has no area, the
pair is intersected again at **2⁵³ units per degree** (±180° is then about 2⁶⁰·⁵, still inside the
engine's range, and every coordinate of magnitude 1 or more is represented exactly). If that is
empty too, the pair has no relation and is counted as `unresolved` in the relation statistics; it
never fails an import and is never dropped without being counted.

`areas_for_geometry` ports `SQL1:5880-5990`: candidates by envelope, `geo::Intersects`, then the
area of the planar intersection. Zero-area results are dropped, so edge-only contact does not
match. `coverage_of_input` and `coverage_of_area` are percentages clamped to 0..100.

**Measured relations** port `SQL1:742-782,2937-3066`:

- Pairs are (parent, child) in one release, both with a tier-0 boundary, the parent's type rank
  **lower** than the child's, envelopes meeting. Equal ranks produce nothing.
- Each pair is decided by the first rule that applies, using `geo::Relate`:

  | Rule | Result |
  |---|---|
  | The interiors do not intersect (disjoint, or touching only) | no relation |
  | The parent covers the child | `contains`; intersection area = the child's area; `child_coverage` = 1 exactly; `parent_coverage` = child area / parent area |
  | Otherwise | intersection area = area of the planar intersection; each coverage = that over the boundary's own area, clamped to 0..1; no relation when the intersection area is 0 |

- **Class**, on the clamped `child_coverage` as computed, with no rounding (`SQL1:769-775`):
  `contains` when `>= 0.999`, `mostly_contains` when `>= 0.50`, otherwise `overlaps`.
- A rebuild deletes every measured relation of the release and leaves asserted ones.

**The covered rule is a definition, and a deliberate difference from PostGIS.** PostGIS has no
such rule: it always intersects in the plane and measures the result geographically, and the
plane intersection can add a parent's vertex to a long child edge, which changes the great
circles the child is measured along. Example (a golden fixture): parent
`POLYGON((-11 30,11 30,11 45,0 45,-11 45,-11 30))` covers child
`POLYGON((-10 40,10 40,10 45,-10 45,-10 40))`; the parent's vertex (0, 45) lands on the child's
northern edge; PostGIS then measures a coverage of about 0.9577 and says `mostly_contains`. A
child that lies wholly inside its parent is `contains` here.

**The engine.** Work is grouped by parent, because the prepared form of a parent
(`geo::PreparedGeometry`) holds interior `RefCell`s and cannot be shared between threads
(`geo 0.34.0, src/algorithm/relate/geomgraph/planar_graph.rs`). The thread that owns the
connection reads a parent and a chunk of its candidate children as WKB bytes; one task decodes
them, prepares the parent, measures the chunk and returns rows; tasks run on the importer's pool
in waves whose total bytes stay under a budget; each wave's rows are written in input order as
one transaction, with progress and a cancellation check between waves. A parent or child larger
than its budget travels alone, one pair at a time. The 267,300 `contains` among the 371,260 relations of the production
run (Appendix C) suggest most pairs take the covered rule, but Census children share edges with
their parents and a coordinate differing in the last digit defeats `covers`; plan 1 measures how
often each rule applies, and the time and memory of the whole.

### 8.5 Agreement with PostGIS, and the golden corpus

| Operation | Agreement required |
|---|---|
| Point containment, including points on edges and vertices | Exact |
| Code lookup, hierarchy, cascade order, limits, tie-break order | Exact |
| Distances | Within 1 m or 0.001 %, whichever is larger; except sliver-rule cases (8.3) |
| Areas of single shapes | Within 1e-6 relative |
| Intersection areas | Within 1e-6 relative or 1 m², whichever is larger; except covered pairs (8.4) |
| Coverages | Within 1e-6 relative or (1 m² / that coverage's own denominator area), whichever is larger; except covered pairs |
| Relation class | Same; except covered pairs, pairs whose coverage is within 1e-6 of a threshold, and overlaps under 1 m² |
| Repaired geometry, interior points, display shapes | May differ; must be valid and satisfy the rows above |
| Name-search scores | Within 1e-6 for ASCII names; identical order where scores differ by more than that. Non-ASCII names: compared and reported (8.6) |

`conformance/golden/` holds reference values that do not come from this library's code, in two
tiers:

- **Tier A — required, needs no database.** Values from published sources and from constructions
  whose answer is known exactly: Karney's constants, the PostgreSQL manual's
  `similarity('word', 'two words') = 0.36363637`, containment decided by exact arithmetic,
  classification at and beside the thresholds, the envelope and distance examples of 8.3, the
  area examples of 8.4. Plan 1 writes these before any geometry and every geometry task must
  pass them.
- **Tier B — recorded from PostGIS and pg_trgm.** `conformance/record.sql` is plain SQL over
  synthetic inputs embedded in the script; it needs any PostgreSQL with `postgis` and `pg_trgm`
  and no GeoGenius schema, for example
  `docker run --rm -e POSTGRES_PASSWORD=postgres -p 5432:5432 postgis/postgis`. Whoever can start
  one records it — the implementer if the environment allows, otherwise the owner — and writes
  down the image tag and the PostgreSQL, PostGIS and GEOS versions. The recorded files are added
  to the repository and compared by a test behind feature `tier-b`, run in its own CI job.
  **Nothing else depends on tier B**: until it is recorded only that job fails. Until it is
  recorded and passing, no document of this project may claim numeric agreement with PostGIS —
  only agreement with tier A.

The library and its tests never contact a database.

### 8.6 Name search

Ports `SQL1:6221-6364`. A blank query is an error, `query is required` (`SQL1:6237-6239`). A
name matches when its trigram similarity to the query is at least 0.3 or when it starts with the
query, case-insensitively. Per area the best-scoring name wins (ties by name); results order by
score descending, matched name, `area_key`; default limit 50, `None` for no limit. Ranking and
the limit apply after the rows of every eligible release are combined, never per release.

Similarity is the `pg_trgm` definition: lowercase; split into words on non-alphanumeric
characters; pad each word with two spaces before and one after; take every three-character
window; shared distinct trigrams over total distinct trigrams. `similarity("word", "two words")`
is 4/11.

For ASCII names this is exact. Outside ASCII two things can differ: PostgreSQL classifies and
lowercases characters through the database locale, Rust through Unicode tables; and PostgreSQL
stores a hash of each multi-byte trigram, so two different trigrams can in principle collide
there and never here. Tier B is recorded on the container image's default locale (`en_US.utf8`),
its cases are tagged `ascii` or `non_ascii`, and only `ascii` cases gate; a `non_ascii` case that
differs is listed in `conformance/golden/README.md` as a known locale difference.

At import each name's distinct trigrams go into `name_trigram`. A search counts shared trigrams
per name in SQL and computes the exact score in Rust. Value lists are passed in chunks of at
most 500 bound parameters per statement, never as one unbounded `IN (...)` list.

Deliberate difference: `%` and `_` in a query are literal (Postgres: `ILIKE query || '%'`,
`SQL1:6268`).

### 8.7 Shapefiles and coordinate systems

What the production manifests use (Appendix B): one collection of 59 Census TIGER/Line shapefile
zips plus two operator-supplied CSVs; one of 42 neighborhood shapefile zips; development releases
use `geojsonseq` files.

Coordinate systems: the neighborhood archives' `.prj` is
`GEOGCS["GCS_North_American_1983",DATUM["D_North_American_1983",SPHEROID["GRS_1980",6378137,298.257222101]],PRIMEM["Greenwich",0],UNIT["Degree",0.017453292519943295]]`
(verified by downloading one). All 59 TIGER/Line files of 2025 have the same one (verified).
Elixir's exact command is `ogr2ogr -f GeoJSONSeq -t_srs EPSG:4326 -lco RS=NO`. **Corrected on
2026-12-27:** this section said that it changes no NAD83 coordinate. It does when PROJ's grid
files for the United States are installed: up to 2.03e-5 degrees, about 2 m, in the TIGER/Line
files. With PROJ's database alone it changes none. So its result depends on the machine, and
the decision to use NAD83 as it is stands.

- `.shp`/`.dbf` are read with the `shapefile` crate (0.9.0, MIT): `shapefile::ShapeReader` for
  shapes and `shapefile::dbase::Reader` for records, never the combined reader.
- The `.prj` is read. Geographic WGS 84 and geographic NAD83 are used as they are. A missing
  `.prj`, any projected system and any other datum are errors naming the system, unless the
  `ogr2ogr` fallback is enabled.
- `ShapefileMode::Ogr2ogr` runs the command Elixir runs and stages its output. Off by default; the
  only process the library can start; cancelling an import kills it.
- No pure-Rust reprojection in v1.

Four ways a shapefile can silently give wrong rows, and the rule for each:

- **The wrong sidecar.** The archive must hold exactly one `.shp` member. Its `.shx`, `.dbf`,
  `.prj` and `.cpg` are the members in the **same directory with the same stem**, compared
  exactly; a second member that matches one of them when case is ignored is an error naming both.
  A `.dbf` elsewhere in the archive is never used.
- **Record alignment.** The combined reader pairs the next shape with the next DBF record, and
  the DBF iterator silently skips deleted records (the `dbase` crate that `shapefile` 0.9.0
  depends on, `src/reading.rs`, `RecordIterator::next`), so one deleted record attaches every
  later attribute row to the wrong shape. Four numbers must be equal: the entry
  count of the `.shx` index, the record count in the DBF header, the number of shapes actually
  decoded, and the number of records actually yielded. The first two, and the DBF's count of
  records not flagged deleted (one pass over its flag bytes), are compared before any row is
  emitted; the layer is then streamed, both readers must be exhausted together, and a decoding
  error in either is an error, not an end. A failure at any point fails the run, so rows already
  staged from that layer are never normalized. A file with deleted records
  can go through the `ogr2ogr` fallback.
- **Hole assignment.** The crate's conversion to `geo_types::MultiPolygon` attaches each inner
  ring to the most recent outer ring; the format allows any ring order. Rings are assembled
  here: clockwise rings are exteriors; each counter-clockwise ring is a hole of the smallest
  exterior that **covers the whole ring** (`geo::Covers` of the exterior's polygon over the
  ring), not merely one of its points. A hole no exterior covers, or a ring that crosses
  another, is an error naming the record.
- **Oversized or malformed records.** A record's declared length is checked against the feature
  limit (section 10) before it is read.

`ogr2ogr` wrote seven decimal places; the native reader keeps full doubles, so coordinates differ
from the Elixir catalog's below about a centimetre.

DBF values: character fields as trimmed strings; numeric fields with no decimals as integers,
other numerics as floats; logical as booleans; dates as `YYYY-MM-DD` strings; an empty or
all-blank value of any type as null. Text is decoded per the archive's `.cpg`, else the DBF
header, else ISO-8859-1 (the neighborhood archives have no `.cpg`).

### 8.8 What is the same on every platform

Promised identical on every supported target, and covered by the **structural digest**:
declarations; every area's key, type, code, names, codes, attributes, retirement; given
centroids; boundary and display geometry bytes; the `repaired` flag; every relation's parent and
child and whether it is measured or asserted; and every relation's class, **except** a measured
relation whose `child_coverage` is within 1e-9 of 0.999 or of 0.50.

Not promised bit-identical, and outside the digest: geodesic areas, intersection areas,
coverages, distances, computed centroids, and the class of a relation in that 1e-9 band.
`geographiclib-rs` calls the platform's `sin`, `cos` and `atan2`
(`geographiclib-rs 0.2.7, src/geomath.rs`, `sincosd` and `atan2d`), whose last bit Rust does not
specify. These values agree across platforms to far better than the tolerances of 8.5, but a
coverage that sits on a threshold can fall either side of it. Such relations are counted
(`near_threshold` in the relation statistics) so an operator can see how many there are;
national data is expected to have none or a handful.

Parallel work is reassembled in input order before it is written.

## 9. Reading

### 9.1 API

`catalog.snapshot()` pins the published release of each collection (7.6) and answers every read
from that fixed set.

Reads, each taking a `Filter { collections, types, release, include_retired }`:
`areas_for_point`, `areas_for_geometry`, `areas_near`, `areas_by_code` (with `parent_area_key` and
`parent_max_depth`, default 1), `search_areas`, `children_of`, `ancestors_of` (with
`classifications` and `max_depth`, default 1), `related_areas`, the plural reads
`children_of_many`, `ancestors_of_many`, `related_areas_many`, `areas_by_code_many`, `resolve`,
and `boundary` (the stored and display geometry of one area, an addition).

Every read returns `AreaMatch`: `collection_key`, `release_key`, `release_id`, `area_key`,
`authority`, `area_type`, `type_rank`, `name`, `codes`, `centroid`, `attributes`, `match_method`,
`distance_m`, `intersection_area_m2`, `coverage_of_input`, `coverage_of_area`, `score`
(`SQL1:5712-5730`). `codes` is a map from code type to its values in sorted order
(`SQL1:958-975`). A plural read returns `SeededMatch { seed_key, area }`.

Semantics carried over:

- No explicit release: every collection's published release. Explicit: that release, published or
  not (`SQL1:5829-5870`). Filters apply before any limit; ordering and limits apply to the
  combined rows of all eligible releases.
- Retired areas are excluded unless `include_retired`.
- One row per `area_key`, ordered by `area_key`. Keys are unique across collections (6.1), so
  merging collections never drops a row.
- Traversal walks to `max_depth`, never revisits an area on a path, filters by class at every
  step (`SQL1:6365-6445`). `related_areas` is one level, both directions.
- Plural reads: results for `[a, b]` are a's then b's; a seed with no match contributes nothing;
  an empty list returns nothing.
- `resolve` tries `containment`, `code`, `name`, `proximity`, or the caller's order, and returns
  the first strategy that has its inputs and at least one row. `lon` and `lat` come together
  (`lon and lat must be supplied together`). Plain name search is limited to 25. With
  `parent_area_key`: the top 500 name matches (ordered by score, matched name, key) are narrowed
  to the parent's direct children, **re-sorted by score then `area_key`**, and cut to 25
  (`SQL1:6759-6771`). Proximity defaults to 25,000 m, limit 25.

Errors carried over, as `InvalidArgument` with Elixir's text: a blank search query
(`query is required`); a radius of zero or less (`radius must be positive`); a `max_depth` below
1, including `parent_max_depth` when a parent is given (`max depth must be at least 1`,
`SQL1:6385-6387,6500`); a blank code type or value (`code type and code value are required`).

One stated difference: an area with no codes has an **empty map** for `codes`. Elixir returns
null there (`jsonb_object_agg` over no rows, `SQL1:966-975`).

### 9.2 Synchronous by design

Reads are blocking functions. An async host calls them from `spawn_blocking`.

### 9.3 Joins with the host's tables

`register_functions(conn)` adds `gg_covers(geom, lon, lat)` and `gg_distance_m(geom, lon, lat)`.
They return NULL for a NULL argument; a blob that is not WKB is a SQL error, not a panic.

A release file must stay pinned (7.6) for exactly as long as SQLite has it attached. A wrapper
that hands out `&mut SqliteConnection` cannot promise that — safe code can swap the connection
out from under it — so attaching is scoped by a closure instead:

```rust
geogenius::sql::with_attached(conn, &catalog, &[Attach::published("us_locations", "geo")], |conn, attached| {
    // conn: &mut SqliteConnection with the release attached as `geo`
    // attached[0]: the ReleaseInfo that was attached
})
```

`with_attached` registers the functions, pins each release, attaches each with Diesel's own
`SqliteConnection::attach_database` (which binds its operands and accepts `file:` URIs;
`diesel 2.4.1, src/sqlite/connection/attach.rs`, present in 2.4.0 too) using
`mode=ro&immutable=1`, runs the closure, then detaches every alias and releases its pin — also
when the closure returns an error or panics. Read-only comes from the URI; nothing connection-wide
is changed. Both hosts keep their connection inside their own store type, which is why this
takes a borrowed connection. SQLite allows 10 attached databases by default.

**A pin is released only when detaching provably worked.** Before detaching, `with_attached`
checks `PRAGMA database_list` and requires the alias to name the file it attached; if it does
not, or `DETACH` fails, that pin is deliberately leaked, so the file stays protected until the
process exits, and `with_attached` returns the error. What a caller can still get wrong:

- returning from the closure with a transaction open that has read the attached database:
  `DETACH` fails, the pin is kept for the life of the process, and the alias stays attached;
- swapping another connection into `conn` inside the closure: the check above fails and the pin
  is kept, unless the swapped-in connection has the same file attached under the same alias by
  hand, which only deliberate misuse produces.

Neither can produce a wrong answer. The worst outcome is a file that `gc` cannot remove yet.

The join is the plain R*Tree join, one row per host row and area; like the Rust API it leaves
out retired areas unless the caller removes that line:

```sql
SELECT p.id, a.area_key
FROM   property p
CROSS JOIN geo.boundary_rtree r
       ON r.min_x <= p.lon AND r.max_x >= p.lon AND r.min_y <= p.lat AND r.max_y >= p.lat
CROSS JOIN geo.boundary b ON b.area_id = r.id AND b.display_tier = 0
                      AND gg_covers(b.geom, p.lon, p.lat)
CROSS JOIN geo.area a ON a.id = b.area_id
WHERE  a.retired_at IS NULL;
```

`CROSS JOIN` is not decoration. SQLite gives the same rows for a plain `JOIN` but may then
choose the order itself, and it has no way to know that `gg_covers` is expensive: measured on
1,000 host rows and 3,512 boundaries it tested every boundary against every row and took 7.35 s,
against 0.02 s in the order written here.

`geogenius::attached_tables!(alias)` expands to Diesel `table!` definitions (schema-qualified
tables and joins across attached databases are supported by both Diesel versions), so typed joins
against host tables work, including a host projection keyed by `(release_id, area_key)`.

## 10. Concurrency in an import

The owner asked for async and threads per Rust practice, with one writer and never blocking the
runtime. The model, stated once:

| Who | Owns | Does |
|---|---|---|
| Caller's async task | An `ImportHandle` | `Importer::start(request).await` resolves when the candidate is accepted or refused. Then `handle.progress()`, `handle.cancel()`, `handle.wait().await`, `handle.detach()` |
| **Import thread** (one OS thread per import) | The run's lock, all registry access for the run, the staging database, **the only connection to the release file**, and a private current-thread Tokio runtime | Drives the phases; runs downloads on its own runtime; parses artifacts; reads pages; writes every batch |
| **Importer's Rayon pool** (`threads`, default = available parallelism) | Nothing persistent | `provider.normalize`, boundary preparation, relation measurement — handed a page or a wave, returns results in input order. Checking the finished file, once the import thread has closed it — one thread of the pool reads it, and each shape is a task; at most 64 MiB of shapes wait, and beyond that the reading thread checks a shape itself. `publish` and `rollback` do the same in the pool they are called in, or in Rayon's global one |

- The host's runtime is never used for work and never blocked: nothing in the import runs on it
  except the small futures above. The import thread has its own runtime because a handle to a
  current-thread runtime cannot drive I/O from another thread (Tokio documentation,
  `runtime::Handle::block_on`). That runtime is driven with `Runtime::block_on`, with I/O and
  timers enabled and at most 4 blocking threads (Tokio's file writes use them); every download
  task has finished or been cancelled before `block_on` returns. These are the only threads an
  import has besides the pool.
- **One writer:** the import thread. There is no separate writer thread and no channel between
  stages; back-pressure is structural, because the thread reads a page only after writing the one
  before.
- **Downloads** are async on the import's runtime, at most `max_concurrent_downloads` (default 2:
  the Census site answers a burst with 429). Copying and hashing cache objects is synchronous
  work done by the import thread outside `block_on`, so it cannot stall a download. Retry rules
  are in 11.2.
- **One cancellation rule.** Dropping the `start` future, or dropping the `ImportHandle`, cancels
  the import — unless `detach()` was called, which lets it run on unobserved (watch it with
  `await_run`). A caller's runtime shutting down drops the handle and so cancels. A run that has
  already committed stays committed: cancellation after `finish_run` changes nothing. If the
  thread cannot be spawned, `start` returns the error and nothing is registered.
- **Cancellation** is one `CancellationToken`, checked between pages, waves and batches, raced
  against every download and back-off sleep, checked inside staging and copying, and it kills a
  running `ogr2ogr`. A cancelled run is `failed` with reason `cancelled`; retry is explicit.
- **Progress:** an observer callback receives every event in order and losslessly.
  `handle.progress()` returns an owned copy of the latest counters; no lock is held across the
  call, so a slow reader cannot stall the import. The same counters are written to the run's
  `progress` column at each phase change and at most once a second. Each phase is a `tracing`
  span. An observer that panics never fails an import.
- **Memory** has stated limits, all configurable and all positive:

  | Limit | Default | Applies to |
  |---|---|---|
  | page | 500 rows or 64 MiB | staged rows read back for `normalizing` |
  | emit buffer | 500 rows or 16 MiB | a provider's rows before a staging flush |
  | feature | 256 MiB | one GeoJSON feature, one CSV record, one shapefile record — checked from the declared or scanned length **before** the record is materialized; over it is an error naming the artifact and record |
  | extraction | 16 GiB per archive | total uncompressed bytes extracted from one zip |
  | relation wave | 256 MiB | WKB bytes in flight in the relation engine |
  | relation chunk | 32 MiB | children handed to one task with their parent |

  A single row, feature, parent or child larger than a row/byte budget (but within the feature
  limit) is processed alone rather than refused. The engine counts its in-flight bytes and
  reports the high-water mark, and that counter — not process memory, which depends on the
  allocator — is what tests assert. Peak process memory is measured and recorded in plans 1
  and 3.
- `import_blocking(request, cancel)` is for callers with no runtime — the CLI uses it — and
  refuses to run inside one.

Different releases may import at once, each to its own file. The same release is refused with
`LiveImport`. A killed process leaves only orphans (7.4).

## 11. Manifests and providers

### 11.1 Manifest

The JSON document is unchanged (Appendix B has synthetic samples). Ports
`EX/lib/geo_genius/manifest.ex`:

- `collection`, `release` and each `logical_name` match `^[a-z0-9][a-z0-9_.-]*$` (`:153`);
  `sha256` is 64 lowercase hex; `bytes` is a positive integer.
- `authorities` is required and non-empty. `area_types` may be empty; each entry needs `key`, a
  positive integer `rank`, and an optional boolean `requires_geometry`. Whether that field was
  present is preserved: an omitted value and an explicit `false` round-trip differently
  (`EX/test/geo_genius/manifest_test.exs:467-490`).
- `sources` is required and non-empty; a source's `provider` defaults to the release's.
- An artifact is downloadable or operator-supplied, never both or neither (`:517-530`).
  `required` defaults to true. `members` and `cache_key` are optional.
- A `logical_name` is unique across the release (`:437`).
- `options` defaults to `{}` when absent and must be an object when present; explicit `null` is
  refused, as in Elixir (`:301,557-562`).
- Every provider named validates the options and then the manifest (`:557-592`).
- A manifest built in memory goes through the same validation as one read from JSON; there is no
  way to construct an unvalidated one. Byte counts must be in `1..=i64::MAX`.
- The manifest's identity is its canonical JSON — `to_json` with sorted keys of exactly the
  normalized document Elixir's `to_map` produces — and that text's SHA-256.
- Errors name the field, and the list for `authorities` and `area_types` entries.

A manifest is loaded from `<dir>/<collection>/<release>.json` on a search path, or handed over
in memory; an import accepts either (`EX/lib/geo_genius.ex:389-396`). Lookup by name refuses
Windows device names on every platform (5.1).

### 11.2 Artifacts, cache, downloads

The manifest carries each artifact's SHA-256, so the cache is addressed by it:
`cache/sha256/<hex>`. An object is written through a temporary file in the cache directory and
put in place without replacing an existing object; if another process got there first, its
object is kept. Logical names never become file names, and two artifacts with the same bytes
share one object.

A cache object can still be altered behind the library's back, and an open handle does not
protect against that (on Unix it sees in-place writes; on Windows the default open mode lets
others write and delete). So nothing downstream ever reads the cache. **Each run reads only its
own copy:**

1. For each artifact, the run produces a private file `work/<run_id>/artifacts/<n>` (`n` is the
   artifact's position in logical-name order): on a cache hit by copying the cache object, on a
   miss by downloading straight into it. The SHA-256 and byte count are computed **on the bytes
   written to the private file, while they are written**, with the manifest's byte count a hard
   cap.
2. Digest and size must equal the manifest's, or the artifact fails — a corrupt cache object is
   reported with its path and is not replaced. A cache hit is thus verified on every run, as in
   Elixir (`EX/lib/geo_genius/pipeline/artifacts.ex:12-16`).
3. A verified download is then added to the cache.
4. The observation is recorded (6.1), the file is closed, and from here on parsers — and
   `ogr2ogr`, which needs a path — open only the private copy. No handle is held between phases.

`cache_key` is still parsed, validated and round-tripped, and is recorded with the observation,
but it no longer decides where bytes live. An operator-supplied file is added with
`geogenius cache add <file>` or `Cache::add`; a missing required one fails with its logical name,
digest and that command; a missing optional one is skipped and counted
(`artifacts.ex:139-145`). An artifact with a URL is always fetched on a miss, optional or not.

Downloading is a `Downloader` trait, as it is an adapter in Elixir. The built-in one: one fresh
file and hasher per attempt; retry only 429 and 503, from the start, honouring `Retry-After`
seconds, otherwise doubling from 1 s to a 60 s cap, 5 attempts; any other status is final;
**redirects are not followed** (`EX/lib/geo_genius/downloaders/req.ex:123-134`); the HTTP
client's own retries are switched off (`ClientBuilder::retry(reqwest::retry::never())` —
omitting a retry policy still leaves `reqwest`'s default protocol retries on); only `http` and
`https`.

**TLS.** A pure-Rust TLS stack fit for production does not exist today: `rustls-rustcrypto` is at
0.1.0-pre.0 (crates.io, verified), and `reqwest`'s `rustls` feature enables `aws-lc-rs`, which
compiles C (`reqwest 0.13.5, Cargo.toml`, features `rustls` and `__rustls-aws-lc-rs`). So the
constraint is kept by isolation. Cargo features only add, so the two TLS choices are two
features over one optional dependency that itself selects no backend:

```toml
reqwest = { version = "0.13", optional = true, default-features = false, features = ["stream"] }

download            = ["import", "dep:reqwest", "reqwest/rustls"]       # default
download-native-tls = ["import", "dep:reqwest", "reqwest/native-tls"]
```

- Neither feature: no C beyond SQLite; imports come from the cache or a host's `Downloader`.
- `download`: `rustls` with `aws-lc-rs`; needs only the C compiler bundled SQLite already needs.
- `download-native-tls` without `download`: the platform's TLS; no `aws-lc` in the tree.
- The HTTP downloader exists when **either** feature is on. When both are (feature unification
  in a larger build), it selects rustls explicitly (`ClientBuilder::tls_backend_rustls()`;
  with only native, `tls_backend_native()`).

### 11.3 Providers

A provider parses; it never writes. The trait ports `EX/lib/geo_genius/provider.ex:216-348`:
`required_options`, `validate_options`, `validate_manifest`, `artifacts`, `stage`, `normalize`
(`Skip`, one area, or several), `relations` (`Rebuild` or `None`), `asserted_relations`.

Each source names the provider that stages it. `artifacts` is asked once per source, with the
manifest narrowed to that one source, so a provider answering "all artifacts" answers with its
own source's, and each logical name maps to the provider that will parse it
(`EX/lib/geo_genius/pipeline.ex:694-721`). Relations are rebuilt when **any** of the release's
providers asks (`EX/lib/geo_genius/pipeline/relate.ex`, `rebuild?`). The shapefile provider delegates
`normalize`, `relations` and `asserted_relations` to the GeoJSON provider
(`EX/lib/geo_genius/providers/shapefile.ex:130-143`).

A staged row is `{ artifact, payload, geometry }`. An area is `{ authority_key, area_type_key,
code, centroid, geometry, names, codes, attributes }` and its key is `authority:type:code`. A
boundary's source release is the one whose artifact produced the row
(`EX/lib/geo_genius/pipeline/normalize.ex:173-187`).

Built in, under Elixir's names (`EX/lib/geo_genius/config.ex:29-32`): `geojson`, `csv`,
`shapefile`, `simplemaps`. A host registers its own under any name and may replace a built-in.
The format readers are public — `stage_geojson`, `stage_geojson_seq`, `stage_delimited`,
`stage_shapefile` — because real host providers are a format dispatch plus a `normalize`.

Ported rules:

- Strings from a payload are trimmed; blank is absent; numbers are stringified
  (`EX/lib/geo_genius/providers/fields.ex:40-49`).
- Option vocabularies: `provider.ex:159-169`. `code_properties` is a list of
  `{"type": ..., "property": ...}` objects and `code_columns` of `{"type": ..., "column": ...}`
  (`EX/lib/geo_genius/providers/manifest_options.ex:95-115`).
- `implied_areas` for both GeoJSON (`code_property`) and CSV (`code_column`), including the edges
  CSV asserts from them (`EX/lib/geo_genius/providers/csv.ex:117-150`).
- CSV: the delimiter and coordinate columns are checked when staging begins, not at manifest load
  (`csv.ex:106-111`); an empty file and a header-only file stage nothing and succeed
  (`EX/lib/geo_genius/providers/delimited.ex:40-54`); a row is paired with the header position by
  position, so a short row simply lacks its last columns (`csv.ex:189-190`).
- GeoJSON sequence: newline or RFC 8142 record-separator delimited.
- Shapefile archive: exactly one `.shp` member, matched case-sensitively; at most 10,000 members;
  no member may extract outside the working directory (`shapefile.ex:197-247`); sidecars by
  directory and stem, and the extraction budget of section 10 (8.7).
- SimpleMaps: everything in `EX/guides/ingestion.md:352-512`. At manifest load only the effective
  non-Census state type is checked (`EX/lib/geo_genius/providers/simplemaps.ex:63-70`); an
  artifact whose logical name is neither `uscities` nor `uszips` fails when its rows are
  normalized, with `unknown artifact <name>` (`simplemaps/rows.ex:175-177`).

### 11.4 The two US host providers

The production manifests name two providers that are host code, not part of the Elixir library:
`census_tiger` and `zillow_neighborhoods`. For those manifests to import unchanged, Rust
providers with the same behaviour live in `crates/geogenius-us-providers` and are registered by
the stock CLI. Their behaviour is specified here as rules; there is no source to port from.

**Format dispatch (both).** Artifact `format` `shapefile` → `stage_shapefile`; `geojsonseq` →
`stage_geojson_seq`; anything else fails with `unsupported <label> artifact format: "<format>"`,
where `<label>` is `Census TIGER` or `Zillow neighborhood`. Both: no required options, any
options accepted, all artifacts, relations rebuilt, no asserted relations.

**Field readers (both).** Values are read with the trim rule of 11.3.

- required: absent → `<row> row is missing <field>`
- required digits of width *n*: wrong → `<row> <field> must be exactly <n> digits`; with no
  width: `<row> <field> must be digits`
- required USPS state: not two upper-case ASCII letters →
  `<row> <field> must be exactly 2 uppercase ASCII letters`
- an optional code is omitted when its value is blank

**`census_tiger`.** Authority `census`; every name is `official` with locale `en-US`; attributes
are the whole payload; the geometry is the row's. The artifact's logical name selects the rule:

| Logical name | Row label | Code | Name | Checks | Codes |
|---|---|---|---|---|---|
| `state` | `state` | `STUSPS` (USPS state) | `NAME` | `STATEFP` 2 digits; `GEOID` 2 digits and equal to `STATEFP` | `state_fips`=`STATEFP`, `geoid`=`GEOID`, optional `ansi_state`=`STATENS`, `usps_state`=`STUSPS` |
| `county` | `county` | `GEOID` | `NAMELSAD` | `STATEFP` 2, `COUNTYFP` 3, `GEOID` 5 digits; `GEOID` = `STATEFP`+`COUNTYFP` | `county_fips`=`GEOID`, optional `county_ns`=`COUNTYNS` |
| `place_<ss>` (two characters) | `place` | `GEOID` | `NAME` | `STATEFP` 2, `PLACEFP` 5, `GEOID` 7 digits; `CLASSFP`, `MTFCC` required; `<ss>` = `STATEFP`; `GEOID` = `STATEFP`+`PLACEFP` | `place_fips`=`GEOID`, optional `place_ns`=`PLACENS` |
| `zcta` | `zcta` | `ZCTA5CE20` | `ZCTA5CE20` | both 5 digits; `GEOID20` = `ZCTA5CE20` | `zcta5`=`ZCTA5CE20`, `geoid`=`GEOID20` |

Area types: `state`, `county`, `zcta` as named. A place row is type `place` when `MTFCC` is
`G4110` and `CLASSFP` is one of `C1 C2 C5 C6 C7 C8 C9`; type `cdp` when `MTFCC` is `G4210` and
`CLASSFP` is one of `M2 U1 U2 U5`; otherwise the import fails with
`place CLASSFP "<c>" and MTFCC "<m>" do not identify a supported incorporated place or CDP`.
A failed equality check reads `<what> "<value>" does not equal <expected label> "<expected>"`,
for example `county GEOID "48202" does not equal STATEFP+COUNTYFP "48201"`. Any other logical
name: `unknown Census TIGER artifact: "<name>"`.

A state's key is therefore `census:state:<USPS>`, the same key the SimpleMaps provider gives
states, which is how the two sources meet in one collection.

**`zillow_neighborhoods`.** Authority `zillow`, type `neighborhood`, row label `neighborhood`.
Code `RegionID` (digits, any length); name `Name`, `official`, `en-US`; `State` (USPS state) and
`City` required; codes `region_id`, `usps_state`, optional `county` from `County`, `city`;
attributes the whole payload. Geometry is required: none → `neighborhood row is missing geometry`;
not a polygon or multipolygon → `neighborhood geometry must be a polygon or multipolygon`.

They ship as a separate crate so the library itself stays free of US-specific rules (accepted
default 4, section 15).

## 12. CLI

A binary `geogenius` replaces the mix tasks (`EX/README.md:490-503`):

| Command | Does |
|---|---|
| `geogenius import --collection C --release R [--publish]` | Run an import, showing progress until it ends |
| `geogenius retry --run RUN [--publish] [--shapefile-mode native\|ogr2ogr]` | Explicit retry of a failed or abandoned run |
| `geogenius status [--collection C] [--run RUN]` | Runs and what each collection publishes |
| `geogenius publish --collection C --release R --yes` | Publish a completed release |
| `geogenius rollback --collection C --yes` | Roll back |
| `geogenius retire --collection C --keep N --yes` | Retention |
| `geogenius gc --yes` | Remove orphans |
| `geogenius cache add <file>` | Put an operator-supplied file in the cache; prints its SHA-256 |
| `geogenius artifacts --collection C [--release R]` | List a release's artifacts with digests and local paths |
| `geogenius check` | Verify the root: file formats and identities, writable directories |
| `geogenius query point\|near\|code\|search\|children\|ancestors\|related\|resolve ...` | Run a read and print JSON |

Global flags: `--root`, `--cache`, `--json`. `--manifests` (repeatable) goes before the command or
after `import` and `retry`; all are searched, in order. `publish`, `rollback`,
`retire` and `gc` do nothing without `--yes`; without it they open the root through
`Catalog::inspect` and print what they would do. The CLI carries no defaults of its own for
timeouts or sizes. Ctrl-C (and Ctrl-Break on Windows) cancels a running import cleanly; the
handlers are installed before the import is registered, and the command waits for the run's
recorded outcome before it exits.

## 13. Reuse map

Versions verified on crates.io on 2026-12-26.

| Need | Crate |
|---|---|
| SQLite access, ATTACH, custom SQL functions | `diesel` 2.4 |
| SQLite itself | `libsqlite3-sys` `>=0.38.2, <0.41`, feature `bundled` |
| Validation, repair, orientation, covers, intersects, relate, prepared and indexed geometry, interior point, signed geodesic area, spherical closest point | `geo` 0.34.0, `geo-types` 0.7.21 |
| Planar intersection | `i_overlay` 9.x, its 64-bit engine, called directly (8.4). Already in the tree through `geo`; declared at the version `geo` resolves |
| Geodesic inverse | `geographiclib-rs` 0.2.7 |
| WKB | `wkb` 0.9.3 |
| GeoJSON | `geojson` 1.0.0 |
| Shapefile and DBF | `shapefile` 0.9.0 (shapes and records read separately, 8.7) |
| Zip | `zip` 9.10.1, `deflate` only |
| CSV | `csv` 1.4.0 |
| JSON | `serde` 1.0.230, `serde_json` 1.0.157 |
| Async runtime, cancellation | `tokio` 1.55.0, `tokio-util` 0.7.20 |
| HTTP | `reqwest` 0.13.5 (features `download`, `download-native-tls`) |
| CPU parallelism | `rayon` 1.12.0 |
| SHA-256 | `sha2` 0.11.3 |
| File locks | `std::fs::File::{lock, lock_shared, try_lock}` (stable since Rust 1.89) |
| Temporary files | `tempfile` 3.27.0 (a normal dependency of `import`) |
| Errors, ids, time, spans | `thiserror` 2.0.24, `uuid` 1.30.0, `time` 0.3.55, `tracing` 0.1.45 |
| CLI | `clap` 4.6.10, `indicatif` 0.18.6 |
| Tests | `proptest` 1.12.0, `wiremock` 0.6.5, `assert_cmd` 2.2.2, `criterion` 0.8.2 |

New code is specified only where nothing suitable exists: the geographic envelope (8.3), the
fixed-scale adapter around the overlay engine (8.4), shapefile ring assembly (8.7), `pg_trgm`
similarity (8.6), a `.prj` classifier for two systems (8.7), the SQLite file-URI encoder (5.1),
and the catalog itself. Where a named crate falls short, extending it in this repository or
using another maintained crate inside the same architecture is allowed; say so in the hand-off
with the reason.

## 14. Lessons from the Elixir version

From `EX/CHANGELOG.md`, the eighteen commits of `EX`, and the owner's notes on the production run
(Appendix C).

| # | Lesson | Source | In this design |
|---|---|---|---|
| 1 | A valid polygon became invalid when quantized to six decimals, and one such area failed a whole national import in `normalizing`. In production it was neighborhood region 275963 ("West End"); the pgTAP regression uses region 250149 ("Broadmoor"). | commit `ea77606`; Appendix C; `EX/test/pgtap/write/test_boundary_display_geometry.sql:26-47` | Display geometry is repaired after rounding and falls back to the canonical shape (8.1). Tests use the Broadmoor polygons and must prove the repair ran; the real data is plan 4's smoke test. |
| 2 | The Census site answers a burst of downloads with 429; the whole run failed. | commit `a1b5233`; Appendix C | Retry from the top with `Retry-After`; default concurrency 2. |
| 3 | An HTTP-level retry appended the second attempt to the first in one file. | `EX/lib/geo_genius/downloaders/req.ex:20-26` | Fresh partial file and hasher per attempt; transport retry off; redirects off. |
| 4 | The byte cap was passed in a way the HTTP client rejected; every download failed. | commit `0e12613` | Cap enforced in our own streaming loop; tested under, at and over. |
| 5 | Row-at-a-time writes: 1,755,328 statements, 995 s, for a phase that takes 40 s as sets. | commit `092a482`; `EX/CHANGELOG.md` v0.2.0 | One transaction per page from the first version. |
| 6 | A batch repeating a key broke the set write. | `EX/CHANGELOG.md`, "Repeats inside one batch" | Repeats are reduced field by field before writing (6.2 centroid rule; last occurrence for the rest). |
| 7 | Two set writes sorting rows differently deadlocked. | `EX/CHANGELOG.md`, "One lock order" | Does not apply: one thread writes. |
| 8 | A staging table that survived a killed machine was appended to; 150,622 rows became 301,244. | `EX/CHANGELOG.md`, "A staging pass empties" | Staging is a file named by the run id, created fresh; a retry is a new run id. |
| 9 | Implicit retry and stale-lease takeover were replaced by exact attempts. | commits `dfcdb98`, `fc11a43` | Start from that final design (7.1), including its protection, mismatch and definition checks. |
| 10 | Resetting a failed candidate took 89 s, past the connection pool's timeout. | Appendix C | Reset is deleting one file. |
| 11 | A machine restart left a run "running" forever. | Appendix C | An OS lock; `abandoned` is detected, and cleanup records it failed (7.6). |
| 12 | `rebuild_relations` was one 48-minute statement with no progress and first hit a 900 s timeout. | Appendix C | Batched, parallel, with progress and cancellation; measured before the pipeline is built on it. |
| 13 | `await`'s default was too short; a CLI default overrode the configured one. | `EX/CHANGELOG.md` | One 30-minute default; the CLI passes none. |
| 14 | Timeouts were client-side only: a call that timed out could still commit. | Appendix C | Operations are in-process; `await_run` timing out says nothing about the run, and an outcome the registry could not record is reported as unrecorded, never guessed (7.4). |
| 15 | Malformed manifest entries failed phases later inside SQL. | `EX/CHANGELOG.md`, "validated field by field" | Validated at load, naming field and list. |
| 16 | A provider callback was documented, never called, and relied on. | commit `aebc28a` | A test asserts the pipeline calls every trait method. |
| 17 | One provider per release was not enough. | commit `aebc28a` | Per-source providers. |
| 18 | The shapefile provider first loaded a whole converted document into memory. | commit `596da5e`; Appendix C | Record-by-record reading with byte limits checked before a record is read (section 10). |
| 19 | Padded codes would have forked `area_key`. | `EX/lib/geo_genius/providers/fields.ex:25-38` | Trim rule ported. |
| 20 | A county's state taken from the row's state column was wrong for 150 of 3,233 counties. | `EX/CHANGELOG.md`, SimpleMaps | FIPS-prefix rule ported with a synthetic regression row. |
| 21 | macOS-zipped archives carry `__MACOSX/._x.shp`; upper-case `.SHP` reads as none. | `EX/lib/geo_genius/providers/shapefile.ex:61-66` | Same loud errors. |
| 22 | Zip members could escape the extract directory; archives were unbounded. | commit `dfcdb98`; `shapefile.ex:197-230` | Containment check and 10,000-member cap; members are extracted only into a private directory under the run's work directory. |
| 23 | Positional `SELECT *` consumers broke when a view gained a column. | `EX/CHANGELOG.md`, Reading | `format_version`; tables read by column name. |
| 24 | A host needed to read an unpublished release and its source files to fill projections before publishing. | `EX/guides/projections.md`; Appendix C | Reads accept an explicit release; `release_artifacts` and `artifact_path` (7.5). |
| 25 | Retention did not know about host projections. | Appendix C | `retire_releases` has a dry run and returns the retired ids. |
| 26 | Cache files written by another user blocked the importer. | Appendix C | `geogenius check` reports an unwritable cache or root. |
| 27 | Windows was never a target: cache keys contain `:`. | `EX/lib/geo_genius/cache.ex:22` | No logical name is ever a file name (5.1, 11.2). |
| 28 | A checksum mismatch on a licensed file must mean a new reviewed manifest. | Appendix C | Artifact definitions are immutable per source release (7.1). |

## 15. Accepted defaults the owner may override

Everything here is decided for the purposes of building: the implementer builds it as written
and never waits on it. Each is listed because it departs from the Elixir version or from a
literal reading of the original brief, so the owner can reverse it later. Most important first.

1. **Shapefile coordinates keep full precision;** Elixir's were rounded to seven decimals by
   `ogr2ogr`. Alternative: round on read.
2. **NAD83 is used as WGS 84 with no shift,** as `ogr2ogr` does only where PROJ has no grid files
   (8.7); a
   projected shapefile is an error unless the `ogr2ogr` fallback is on.
3. **A child wholly inside its parent is `contains` with coverage 1** (8.4), where PostGIS can
   report less after adding a vertex to a long edge.
4. **The two US providers** ship as a separate crate the CLI registers (11.4). Alternatives: built
   into the library, or examples only.
5. **TLS for downloads** (11.2): default `rustls` + `aws-lc-rs` (compiles C); the platform's TLS
   and "no downloader, cache only" are the alternatives.
6. **The cache is addressed by SHA-256,** not by `cache_key` path; operator files go in with
   `geogenius cache add`; every run reads its own verified copy (11.2).
7. **No separate writer thread or channels:** the import thread is the single writer (section 10).
   The approved outline said "bounded channels; one writer thread"; this keeps the one writer and
   drops the channel because nothing else would be on the other end.
8. **Dropping an import's handle cancels it** unless `detach()` was called (section 10).
9. **Abandoned runs can be retried directly; retrying a live run is `NotFailed`; owner-token
   replay is dropped** (5.3 items 1 and 10).
10. **Retirement is per release, not live** (5.3 item 8).
11. **Unsplit antimeridian shapes are stored as given** and read planar for containment (8).
12. **The sliver rule** for distances (8.3) and **six-decimal rounding** in place of
    `ST_QuantizeCoordinates` (8.1).
13. **A shapefile with deleted DBF records, a sidecar under another stem, or a hole no exterior
    covers is an error** (8.7), not silently skipped or reinterpreted.
14. **Relation classes are compared on the raw coverage,** and a class within 1e-9 of a threshold
    is left out of the cross-platform promise (8.8).
15. **Centroid rule** differs from Postgres on purpose (6.2).
16. **`codes` is an empty map, not null,** for an area with no codes (9.1).
17. **`%` and `_` are literal in name search** (8.6).
18. **Plain WKB, not GeoPackage blobs;** `import` and `download` are default features; download
    concurrency defaults to 2; distance ties order by `area_key`; lock files are never deleted.
19. The remaining items of section 5.3.
20. **Retention keeps as many releases as asked, published or not** (7.5); Elixir keeps one fewer
    when nothing is published, so `keep = 1` retires every release. Alternative: as Elixir does.
21. **The free SimpleMaps cities file is accepted.** It has `county_fips` and no `county_fips_all`,
    and Elixir refuses it. Its cities are `mostly_contains` in that county, since others may be
    missing. A column that is there and blank is still an error. Alternative: as Elixir does.

## 16. Left to the builder

- Module layout beyond what the plans fix, private helpers, SQL text.
- Whether either containment speed-up of 8.2 is needed, decided by plan 2's measurement.
- Index choices inside a release file beyond those named in 6.2.
- Progress-bar presentation in the CLI.
- The exact geometry the synthetic generators draw, within the layers, counts, identifiers and
  proportions the plans state.

## 17. Not verified

Checked by the second review and no longer open: the one-degree square's area
(12,308,778,361.469 m²); `std::fs::File` locks stable since Rust 1.89; the `macos-15-intel`
runner label; the `shapefile` crate's separate reader types; that a Diesel 2.4 custom SQLite
function can fail a statement without panicking (through a return type whose `ToSql` fails — a
plain `Result` is not enough); that Elixir has no exemption for definitions a failed attempt
introduced.

Still open:

- That `ogr2ogr -t_srs` fails on a shapefile with no `.prj`.
- What OGR does with a deleted DBF record or a hole outside every exterior (believed: skips the
  feature; treats the ring as an exterior).
- That `geo::MakeValid`, `InteriorPoint` and the `i_overlay` integer engine give bit-identical
  output on every target (they use no trigonometry; CI pins it).
- That `i_overlay`'s 64-bit engine, driven as 8.4 describes, meets the tolerances; plan 1 Task 6
  tests it before anything depends on it. The second reviewer's reproductions (the 0.9577
  coverage, the lost 1.43 m² overlap, the −24,619,443,759 m² band, the 634 m closest-point gap)
  were computed with GEOS and GeographicLib, not inside PostGIS; tier B records them there.
- `geo::Relate` on a `PreparedGeometry` being fast enough for a 100,000-vertex parent; measured in
  plan 1.
- Whether `geo::MakeValid` splits the Broadmoor polygon the way PostGIS does (plan 1 Task 4 says
  what to do if not).
- File sizes and timings at national scale.
- Which state archive holds neighborhood region 275963.
- The contents of the 42 public neighborhood archives against the listed digests; plan 4 Task 6
  downloads them.
- Everything marked **[CI]** in the plans until a workflow run shows it.

## Appendix A. Review resolution

Every finding of the two external reviews, checked against source. Numbers 1–36 are the first
review (of revision 1); B, I and M are the second (of revision 2), which also re-examined the
first 36 — where it reopened one, the row gives the final state. "Decided" marks a resolution
that follows a decision of the owner's side rather than the review's proposed correction.

| Finding | Resolution | Location |
|---|---|---|
| 1 Completed release must be `protected`, not a no-op | Fixed | 7.1, 5.3 item 9; plan 2 Task 1; plan 4 Task 2 (exit 3) |
| 2 Retry could change candidate identity or source definitions | Fixed: ordered checks, definition tables | 6.1, 7.1; plan 2 Tasks 1–2 |
| 3 Completion and publication not atomic | Fixed: one transaction; see B1, B2, I2 | 7.4; plan 2 Tasks 1–2 |
| 4 GC could delete a file being installed | Fixed: built in place, cleanup needs the run's lock; see I1 | 5.1, 7.6; plan 2 Task 4 |
| 5 Global `area_key` identity lost | Fixed: `area_key_owner`, claimed set-based | 6.1, 7.4; plan 2 Task 1 |
| 6 Subdivision cannot guarantee exact containment | Fixed by removal | 4, 8.2 |
| 7 Displacement test measured the wrong thing | Moot: subdivision removed | — |
| 8 Proximity shortlist could miss matches | Fixed; completed by B5, B6 | 8.3; plan 1 Task 5; plan 2 Task 7 |
| 9 Geodesic area wrong for clockwise rings | Fixed; completed by B5 (signed area per ring) | 8.4; plan 1 Task 5 |
| 10 Shapefile deleted records and hole order | Fixed; completed by B8 | 8.7; plan 3 Task 7 |
| 11 Importer could stage bytes other than those verified | Fixed by B7's private copy | 11.2; plan 3 Task 3 |
| 12 Attachment guard not tied to the connection | Fixed by B10's closure | 9.3; plan 2 Task 11 |
| 13 Compat tests did not prove host integration | Fixed: exact Diesel pins, typed joins, system SQLite | Appendix B; plan 1 Task 1; plan 2 Task 11 |
| 14 SQL point join duplicated rows | Fixed; retired-area line added (I5) | 9.3; plan 2 Task 11 |
| 15 Diesel capabilities exist; function error contract | Fixed; see B11 | 9.3; plan 1 Task 1 |
| 16 Journal and durability inconsistencies | Fixed; finalize sync rule in I10 | 5.1; plan 1 Task 10 |
| 17 Runtime ownership and cancellation incomplete | Fixed by B9's one rule | 10; plan 3 Tasks 10–11 |
| 18 Memory not bounded | Fixed; completed by I6 | 10; plan 1 Task 11; plan 3 Tasks 2, 10, 13 |
| 19 Writer interfaces missing source release, observations | Fixed; `inspect_release` replaces a trusted handle (B2) | plan 1 Tasks 8–10 |
| 20 Manifest identity and option formats | Fixed; in-memory manifests validated (M2) | 11.1, 11.3; plan 3 Task 1 |
| 21 Provider behaviours changed | Fixed | 11.2, 11.3; plan 3 Tasks 4–8 |
| 22 Read and lifecycle API gaps | Fixed; plan and outcome types in I9 | 7.5, 9.1; plan 2 Tasks 3–10 |
| 23 Parent-scoped resolve ordering | Fixed | 9.1; plan 2 Task 10 |
| 24 Trigram equivalence overstated | Fixed; locale tagging in I5 | 8.5, 8.6; plan 1 Tasks 3, 7 |
| 25 Determinism claim unsupported | Fixed; narrowed again by I7 | 8.8; plan 1 Task 10 |
| 26 Windows-safe naming incomplete | Fixed; device names and UNC in I10 | 5.1, 11.1; plan 1 Task 2; plan 3 Task 1 |
| 27 Dry runs could delete | Fixed: `inspect`, `plan_*` | 7.5, 7.6; plan 2 Tasks 3–4; plan 4 Task 3 |
| 28 Windows cancel and progress tests unworkable | Fixed; signal order in I11 | 12; plan 4 Task 2 |
| 29 Terminal failure handling and event order | Fixed | 7.2, 7.4; plan 3 Task 10 |
| 30 Dependency and CI instructions | Fixed; TLS in B12, features in I8 | 11.2; plan 1 Task 1; plan 3 Task 4 |
| 31 Conformance and performance scheduled too late | Fixed: golden corpus first; tier B opt-in until recorded | 8.5; plan 1 Tasks 3, 11; plan 4 Task 5 |
| 32 Missing schema constraints | Fixed; completed by I3 | 6.2; plan 1 Task 2 |
| 33 Batch dedup changed centroids | Fixed | 6.2; plan 1 Task 8 |
| 34 Display tests could pass without repair | Fixed; stages recorded separately (I13) | 8.1; plan 1 Tasks 3–4 |
| 35 CLI argument conflicts | Fixed | 12; plan 4 Task 4 |
| 36 Wrong citations, brittle plan check | Fixed; further citations in M1 | plan 2 Tasks 6, 8 |
| B1 Finishing consumed the only authority that could record a failure | Fixed: `finish_run` and `fail_run` borrow the guard | 7.4; plan 2 Task 1 (`refused_finish_can_still_be_failed`) |
| B2 Registry could certify a different or unverified file | Fixed: the file at the run's own path is inspected (identity, manifest digest, verification, finalized) before the transaction; verification rule is collection OR type | 6.2, 7.3, 7.4; plan 1 Task 10; plan 2 Tasks 1, 3 |
| B3 Parent-covers-child shortcut changes classifications | Decided: the covered rule is the definition (`contains`, coverage 1); PostGIS's 0.9577 example is a recorded difference and a fixture | 8.4, 8.5, 15; plan 1 Tasks 3, 6 |
| B4 Relation cache not shareable; overlay loses small intersections | Fixed: work grouped by parent, each task owns its prepared parent; `i_overlay` 64-bit engine at a fixed scale, collinear points kept; overlaps of 1 m² or more always detected | 8.4, 13; plan 1 Tasks 6, 11 |
| B5 Envelopes miss crossing edges; unsigned area can return the complement | Fixed: edge spanning over 180° or touching a pole gets all longitudes; area from signed ring areas; containment stays planar, split shapes expected | 8.3, 8.4; plan 1 Tasks 3, 5 |
| B6 Closest-point test and code optimise different distances | Fixed: one closest point on the sphere across all rings, then one spheroidal inverse; each step has its own oracle | 8.3; plan 1 Tasks 3, 5 |
| B7 Content addressing does not make staged bytes immutable | Fixed: one private per-run copy, hashed while written, is all that parsers and `ogr2ogr` read | 5.1, 11.2; plan 3 Task 3 |
| B8 Shapefile can still pair wrong attributes or holes | Fixed: sidecars by directory and stem; four counts; hole needs an exterior covering the whole ring; record length checked first | 8.7; plan 3 Task 7 |
| B9 Async acceptance and shutdown contracts contradictory | Decided: one rule — dropping the start future or the handle cancels unless `detach()`; committed runs stay committed; owned progress copies. The review's handshake was not adopted | 10; plan 3 Tasks 10–11 |
| B10 Attachment does not own its connection's pin | Decided: closure-scoped `with_attached`, alias checked before detach, pin kept if detach fails; remaining misuse stated | 9.3; plan 2 Task 11 |
| B11 System-SQLite test needs an unsupported capability; immutable test can pass wrongly | Fixed: nothing newer than SQLite 3.38 is used; the immutable test has a locked-writer control | 3; plan 1 Task 1 |
| B12 TLS features do not give the advertised alternatives | Fixed: the review's feature split; rustls default, native TLS alternative, backend chosen explicitly | 11.2; plan 3 Task 4 |
| B13 Conformance runner cannot express the required tests | Decided: vectors use only supported operations; changed-after-publish states are separately built fixtures; inventory of source file, line, disposition | plan 4 Task 5 |
| I1 Lock handover needs a protocol | Fixed: reader protocol without waiting inside a transaction; permanent lock files; one cleanup protocol; liveness only for non-terminal runs | 7.6; plan 1 Task 2; plan 2 Task 4 |
| I2 Crash table had unreachable or wrong outcomes | Fixed: table rewritten; `OutcomeUnknown`, `RecoveryRequired` | 7.4; plan 2 Task 2; plan 3 Task 12 |
| I3 Registry evidence and release constraints incomplete | Fixed: selection at registration, per-artifact observations with Elixir's rules, rechecked at publish; DDL rejection tests | 6.1, 6.2; plan 1 Task 2; plan 2 Tasks 1, 3; plan 3 Tasks 3, 10 |
| I4 Page atomicity and provider dispatch | Fixed: a page is computed, then written as one transaction; `artifacts` asked per source | 7.2, 11.3; plan 1 Task 8; plan 3 Task 10 |
| I5 Read fidelity | Fixed, with one decision: blank search, zero radius and zero depth are errors; limits apply after combining releases; chunking test; retired line in the join. Decided: an area with no codes has an empty map, documented | 8.6, 9.1, 9.3, 15; plan 2 Tasks 5–11 |
| I6 Memory budget excluded the largest allocations | Fixed: limits table; feature limit checked before materializing; extraction budget; byte counters asserted, process memory only measured | 10; plan 1 Task 11; plan 3 Tasks 2, 5–7, 13 |
| I7 Nine-decimal rounding changed classification | Decided: classify on the raw clamped coverage; identical across platforms except within 1e-9 of a threshold; such classes kept out of the digest | 8.4, 8.8; plan 1 Tasks 6, 10 |
| I8 Task order and feature matrix do not compile | Fixed in all plans: definitions precede use, hook tests in gated targets, every target states its features, child processes re-run the test binary | plan 1 "Test layout"; each plan's self-review |
| I9 CLI and library interfaces disagree | Fixed: plan and outcome types, artifact fields, `--shapefile-mode` on retry, providers via the CLI wrapper, `boundary` read | 7.5, 9.1, 12; plan 2 Tasks 3–4, 6; plan 4 Tasks 1–3, 6 |
| I10 Windows URI handling and finalization | Fixed: `file_uri`, UNC refused, device names, sync with write access | 5.1; plan 1 Tasks 1, 2, 10 |
| I11 Progress, signals, observability | Fixed: `wait(&mut self)`, handlers before registration through `import_blocking(request, cancel)`, progress persisted, tracing spans, cache copying outside the runtime | 10, 12; plan 3 Tasks 3, 10, 11; plan 4 Task 2 |
| I12 National benchmark not one coherent workload | Fixed: one generator with provider-compatible identifiers, used by plans 1, 2 and 3 | plan 1 Task 11; plan 2 Task 12; plan 3 Task 13 |
| I13 Display golden recorded the wrong stage | Fixed: every stage recorded; the final display geometry is compared | 8.5; plan 1 Task 3 |
| I14 Retry semantics missing two Elixir decisions | Decided: retry of a live latest attempt is `NotFailed`, as in Elixir; owner-token replay is not ported and is documented | 5.3 item 10, 7.1; plan 2 Task 2 |
| I15 Long registry transaction can fail other imports | Decided: inspect and hash before the transaction; claim keys set-based inside it; its duration is measured, over 5 s is a miss. The review's contention test was narrowed to that measurement | 7.4; plan 2 Tasks 1, 12; plan 3 Task 13 |
| M1 Inaccurate reference values and citations | Fixed: bulge latitude 45.43854858674231; `test_spatial.sql:13`; `SQL1:6268`; missing-observation message | 8.3, 8.6; plan 1 Task 3; plan 2 Tasks 1, 6 |
| M2 Validation boundaries unspecified | Fixed: byte counts in `1..=i64::MAX`; in-memory manifests validated; every limit positive | 10, 11.1; plan 3 Tasks 1–3, 10 |
| M3 Dependency and test instructions | Fixed: no instruction to commit; a license file in each package checked by `cargo package --list`. Decided: no list of private names — path patterns only | plan 1 Task 3; plan 4 Task 7 |

Also decided: the optional custom edge index is dropped; `IntervalTreeMultiPolygon` from `geo`
remains the only planned speed-up of containment, and a custom index is mentioned only as a
future option (8.2).

## Appendix B. Facts about the two hosts and the production manifests

Everything a task needs from material the implementer cannot see.

**Host A (CompLocker, public, Elastic License 2.0).** Toolchain 1.97.0 with target
`wasm32-unknown-unknown`, edition 2024. Dependencies:
`diesel = { version = "=2.4.1", features = ["sqlite", "returning_clauses_for_sqlite_3_35", "64-column-tables"] }`,
`diesel_migrations = "=2.4.0"`, on non-WASM targets
`libsqlite3-sys = { version = "=0.38.2", features = ["bundled"] }`, on WASM
`sqlite-wasm-rs = "=0.5.5"`, `geo = { version = "0.34", default-features = false }`,
`geo-types = "0.7"`. Connection: `SqliteConnection::establish(path)`, then
`PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;` and WAL. The connection lives inside the
host's own store type.

**Host B (private).** Toolchain 1.97.0, edition 2024. Dependencies:
`diesel = { version = "2.4", features = ["sqlite", "returning_clauses_for_sqlite_3_35"] }` resolved
to **2.4.0** in its lockfile, `diesel_migrations = "2.4"`,
`libsqlite3-sys = { version = "=0.38.2", features = ["bundled"] }`. Connection pragmas:
`busy_timeout = 15000`, WAL, `synchronous = NORMAL`, `foreign_keys = OFF`. It also opens some
databases read-only by URI. The connection lives inside the host's own store type.

**Host-like tables for tests** (synthetic; not either host's schema):

```sql
CREATE TABLE property (id INTEGER PRIMARY KEY, lon DOUBLE NOT NULL, lat DOUBLE NOT NULL, zip TEXT);
CREATE TABLE area_projection (release_id TEXT NOT NULL, area_key TEXT NOT NULL, label TEXT,
                              PRIMARY KEY (release_id, area_key));
```

**Production manifests, as shapes** (URLs, digests and sizes below are placeholders; the real
files are private). A locations collection:

```json
{
  "collection": "us_locations", "release": "2025-09", "provider": "census_tiger",
  "requires_geometry": false, "source_date": "2025-09-01",
  "authorities": [{"key": "census", "name": "U.S. Census Bureau"},
                  {"key": "simplemaps", "name": "SimpleMaps"},
                  {"key": "usps", "name": "U.S. Postal Service"}],
  "area_types": [{"key": "state", "rank": 10, "requires_geometry": true},
                 {"key": "postal_region", "rank": 15, "requires_geometry": false},
                 {"key": "county", "rank": 20, "requires_geometry": true},
                 {"key": "place", "rank": 30, "requires_geometry": true},
                 {"key": "cdp", "rank": 31, "requires_geometry": true},
                 {"key": "city", "rank": 32},
                 {"key": "zcta", "rank": 40, "requires_geometry": true},
                 {"key": "zip", "rank": 41}],
  "options": {"non_census_state_area_type": "postal_region"},
  "sources": [
    {"source_key": "census:tiger2025_state", "license": "public-domain", "release_key": "2025",
     "artifacts": [{"logical_name": "state", "format": "shapefile",
                    "url": "https://example.invalid/tl_2025_us_state.zip",
                    "sha256": "<64 hex>", "bytes": 1, "members": ["tl_2025_us_state.shp", "..."]}]},
    {"source_key": "census:tiger2025_place", "license": "public-domain", "release_key": "2025",
     "artifacts": [{"logical_name": "place_01", "format": "shapefile", "url": "...", "sha256": "...", "bytes": 1}]},
    {"source_key": "simplemaps:uscities", "provider": "simplemaps", "license": "commercial",
     "release_key": "2025-09",
     "artifacts": [{"logical_name": "uscities", "format": "csv", "operator_supplied": true,
                    "cache_key": "us_locations/2025-09/uscities.csv", "sha256": "...", "bytes": 1}]}
  ]
}
```

In full it has 61 artifacts: `state`, `county`, `zcta`, 56 `place_<ss>` files, and the two
operator-supplied CSVs `uscities` and `uszips`. Note the `:` in source keys. A neighborhoods
collection: `"collection": "us_neighborhoods"`, `"release": "2018"`,
`"provider": "zillow_neighborhoods"`, one authority `zillow`, one area type
`{"key": "neighborhood", "rank": 50}`, **no `options` key**, 42 shapefile artifacts (one per
state, about 20.8 MB in total, fields `State`, `County`, `City`, `Name`, `RegionID`), licence
`CC-BY-SA-3.0`. The public archives are at
`https://raw.githubusercontent.com/greyvugrin/zillow-neighborhood-boundaries-archive/main/files/ZillowNeighborhoods-<ST>.zip`.
Development releases of both collections use operator-supplied `geojsonseq` artifacts.

## Appendix C. Facts from the production run of the Elixir version

From the owner's operations notes for the national import of 2026-09-07 (8 GB machine).

- Locations: 220,333 staged rows; normalizing wrote 535,973 area operations and 69,711 boundaries
  with 0 skipped in about 11 minutes; relations took 48 minutes in one statement and produced
  371,260 measured relations (267,300 `contains`, 15,469 `mostly_contains`, 88,491 `overlaps`)
  plus 330,297 asserted; verification took 3 seconds; the whole run took 1 hour 16 minutes.
- Areas by type (with boundaries): state 56 (56), postal_region 6 (0), county 3,235 (3,235),
  place 19,733 (19,733), cdp 12,896 (12,896), zcta 33,791 (33,791), city 109,071 (0),
  zip 41,551 (0).
- Neighborhoods: about 16,458 areas, all with boundaries.
- Resources: artifacts 852,585,462 bytes (61 files) and 20,782,724 bytes (42 files); the largest
  archive 529 MB; peak work directory about 2.7 GB during conversion; peak memory about 807 MB.
- Failures met on the way: a second attempt received HTTP 429 after 40 of 61 sequential
  downloads; the first national attempt died at a 900-second statement timeout in relations; a
  machine restart left a run marked running until an operator failed it by hand; resetting a
  failed candidate took 89 seconds and exceeded a 60-second pool timeout; a client-side timeout
  hid an operation that had in fact committed; cache files owned by another user blocked staging;
  the first neighborhoods import failed in `normalizing` on region 275963 (lesson 1).
- Operating rules that came out of it: import without publishing, review the candidate, fill host
  projections keyed by `(release_id, area_key)`, then publish; a checksum mismatch on a licensed
  file means a new reviewed manifest; never log or commit licensed file contents; retention must
  be explicit because the library does not know about host projections.
