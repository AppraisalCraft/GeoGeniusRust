# GeoGenius for Rust

> A versioned catalog of named geographic areas for Rust and SQLite.

> **Status: in design.** The [design](docs/superpowers/specs/2026-12-26-geogenius-rust-design.md)
> and [implementation plans](docs/superpowers/plans) are written, but the library is not built
> yet and nothing is published to crates.io. This README describes the planned 0.1 behavior, and
> the names in its examples may still change.

GeoGenius owns the geographic reference domain: collections of named areas (states,
counties, ZIP codes, school districts, or any other hierarchy you define), versioned
releases of that data, atomic publication and rollback, and the read-side primitives —
spatial containment, proximity, code lookup, name search, and hierarchy traversal — for
resolving one against the catalog. It also ingests that data: a reviewed manifest, an
artifact cache, format providers, and an explicitly retryable import pipeline that ends in a
verification gate. Your application owns when an import runs, any projection it builds on
top of the catalog, and presentation.

GeoGenius is not a geocoder. It resolves points, polygons, codes, and names against areas
it already knows about; it does not parse or normalize free-form street addresses.

This is a standalone port of
[GeoGenius for Elixir](https://github.com/AppraisalCraft/GeoGeniusElixir), which runs on
PostgreSQL/PostGIS. See [how the two compare](#elixir-and-rust-versions).

## What It Does

- Catalog identity: collections, authorities, ranked area types, and areas addressed by a
  stable `area_key`, with names, external codes, retirement, and successor tracking.
- Versioned releases: sources, source releases, checksummed artifacts, and a verification
  gate a release must pass before it can publish.
- Optional geometry: an area can exist without a boundary, and a collection or an area type
  can require one with `requires_geometry`.
- Relations measured from geometry or asserted from source data, traversed identically
  either way.
- Atomic publication and rollback through a single pointer swap, with a durable, sequenced
  publication event log.
- Spatial and non-spatial resolution: containment, overlap with coverage, proximity, code
  lookup, ranked name search, hierarchy traversal, and a `resolve` cascade over one input.
- Ingestion: GeoJSON, CSV, shapefile, and SimpleMaps providers, a content-addressed artifact
  cache with checksum verification, and pluggable providers, cache, and downloader.
- Imports that are cancellable, report progress, keep memory bounded, and are safe to kill.
- A `geogenius` command-line tool for importing, publishing, rolling back, and querying.

## Why GeoGenius?

- **Embeds in your app** — a library over plain SQLite files, with no server to run. It works
  whether or not your app already uses SQLite.
- **Joins with your own tables** — built on [Diesel](https://diesel.rs), so a release can be
  attached to your app's connection and joined with your tables in one SQL statement.
- **One immutable file per release** — an import builds a new file and never touches the one
  readers are using. Publishing moves one row in a small registry database, so readers never
  see a half-published state.
- **Geometry is optional, not assumed** — a hierarchy with no polygons at all, such as postal
  codes with no boundary data, is a first-class citizen.
- **Pure-Rust geometry** — no GEOS, PROJ, GDAL, or SpatiaLite to install.
- **Windows, Linux, and macOS** — all three are first-class targets, tested in CI from the
  first task.

## Architecture

A catalog is one local directory:

```
<root>/registry.db           collections, releases, runs, and the publication pointer
<root>/data/<run_id>.ggr     one SQLite file per import attempt, immutable once finished
<root>/work/<run_id>/        staging data and private artifact copies while importing
<root>/locks/<run_id>.lock   shows whether an import is still running
<root>/cache/sha256/<hex>    downloaded and operator-supplied artifacts, by content
```

Spatial reads use SQLite's R*Tree to shortlist candidates, then run the exact test in Rust
on the boundary that was accepted at import. Reads are synchronous and never need an async
runtime. An import runs on its own thread, which is the release file's only writer; downloads
are async, and CPU-heavy geometry work is spread over a thread pool.

The root must be a local directory. Network shares are not supported.

## Prerequisites

- Rust 1.97+
- A C compiler, for the bundled SQLite and the default TLS library
- Nothing else for GeoJSON, CSV, or shapefiles in longitude/latitude. Projected shapefiles
  need GDAL's optional `ogr2ogr` binary.

To use a system SQLite instead of the bundled one, it must be 3.38 or later with R*Tree and
JSON support.

## Installation

Not on crates.io yet. Once released:

```toml
[dependencies]
geogenius = "0.1"
```

| Feature               | Default | Adds                                                       |
|-----------------------|---------|------------------------------------------------------------|
| `bundled`             | yes     | Compiles SQLite into your app                              |
| `import`              | yes     | Providers and the import pipeline                          |
| `download`            | yes     | `import` plus HTTP downloads over rustls                   |
| `download-native-tls` | no      | `import` plus HTTP downloads over the platform's own TLS   |

An app that only reads a catalog can leave importing out:

```toml
geogenius = { version = "0.1", default-features = false, features = ["bundled"] }
```

GeoGenius uses Diesel 2.4 and accepts `libsqlite3-sys` from 0.38.2 up to, but not including,
0.41, so it can share one SQLite with an app that already links it.

## Usage

### Importing a collection

Write a manifest naming the collection, the release, the provider that parses it, and
every file it is built from, at `<manifest_dir>/<collection>/<release>.json`:

```json
{
  "collection": "us_counties",
  "collection_name": "US Counties",
  "release": "2026",
  "provider": "geojson",
  "requires_geometry": true,
  "authorities": [{ "key": "census", "name": "US Census Bureau" }],
  "area_types": [{ "key": "county", "rank": 200 }],
  "sources": [
    {
      "source_key": "census:counties",
      "provider": "geojson",
      "license": "public-domain",
      "release_key": "2026",
      "artifacts": [
        {
          "logical_name": "counties.geojson",
          "url": "https://example.test/counties.geojson",
          "operator_supplied": false,
          "format": "geojson",
          "required": true,
          "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
          "bytes": 4096
        }
      ]
    }
  ],
  "options": { "code_property": "GEOID", "name_property": "NAME", "area_type": "county" }
}
```

Then import it, check it, and publish it:

```bash
geogenius --root ./geo --manifests ./manifests import --collection us_counties --release 2026
geogenius --root ./geo status --collection us_counties
geogenius --root ./geo publish --collection us_counties --release 2026 --yes
```

An import produces a verified candidate; publishing is a separate act, so nothing readers
see changes until you make that call.

The same import from Rust, inside a Tokio runtime:

```rust
use geogenius::import::{ImportRequest, Importer, ManifestSource};

let importer = Importer::builder(layout)
    .manifest_dirs(vec!["./manifests".into()])
    .build()?;

let mut import = importer
    .start(ImportRequest {
        manifest: ManifestSource::Named {
            collection: "us_counties".into(),
            release: "2026".into(),
        },
        publish: false,
    })
    .await?;

let run = import.wait().await?;
```

Dropping the handle cancels the import; call `detach()` to let it continue in the background.
Apps without an async runtime use `import_blocking`. A failed or abandoned import is never
retried automatically; retrying is an explicit call that starts a new attempt.

### Reading the catalog

A snapshot reads what is published at the moment you take it, and keeps those files in place
until you drop it:

```rust
use geogenius::read::{CodeOptions, Filter};

let snapshot = catalog.snapshot()?;

let containing = snapshot.areas_for_point(-97.75, 30.5, &Filter::default())?;
let by_code = snapshot.areas_by_code("fips", "48201", &CodeOptions::default(), &Filter::default())?;
```

| Read                              | Finds                                                        |
|-----------------------------------|--------------------------------------------------------------|
| `areas_for_point`                 | Areas containing a point, including points on a boundary     |
| `areas_for_geometry`              | Areas overlapping a shape, with coverage                     |
| `areas_near`                      | Areas within a radius, nearest first                         |
| `areas_by_code`                   | Areas with an external code                                  |
| `search_areas`                    | Areas by name, ranked by similarity                          |
| `children_of` / `ancestors_of`    | Areas below or above one in the hierarchy                    |
| `related_areas`                   | Areas related to one in the ways you name                    |
| `resolve`                         | The first strategy that matches one input                    |

### Joining with your own tables

`with_attached` attaches a published release to your app's Diesel connection for the length
of a closure, and keeps its file in place while it is in use:

```rust
use geogenius::sql::{Attach, with_attached};

with_attached(conn, &catalog, &[Attach::published("us_counties", "geo")], |conn, _releases| {
    // `geo.area`, `geo.area_code`, `geo.boundary` and the rest can be joined with your tables,
    // and gg_covers(geom, lon, lat) and gg_distance_m(geom, lon, lat) can be used in SQL.
    Ok(())
})?;
```

## Command Line

| Command                | Description                                                          |
|------------------------|----------------------------------------------------------------------|
| `geogenius import`     | Import a release from its manifest; `--publish` also publishes it    |
| `geogenius retry`      | Retry a failed or abandoned import                                   |
| `geogenius status`     | Report import runs and what each collection publishes                |
| `geogenius publish`    | Publish a verified release                                           |
| `geogenius rollback`   | Roll a collection back to its previous release                       |
| `geogenius retire`     | Keep the newest releases of a collection and retire the rest         |
| `geogenius gc`         | Remove files no release or running import needs                      |
| `geogenius cache add`  | Add an operator-supplied file to the artifact cache                  |
| `geogenius artifacts`  | List a release's artifacts with their digests and paths              |
| `geogenius check`      | Check a catalog directory and its SQLite features                    |
| `geogenius query`      | Run a read and print JSON                                            |

`publish`, `rollback`, `retire`, and `gc` only print what they would do until you pass `--yes`.

## Elixir and Rust Versions

[GeoGenius for Elixir](https://github.com/AppraisalCraft/GeoGeniusElixir) is the original;
this library ports it. Both share the same concepts, import the same JSON manifests, and
address areas by the same `area_key`. Each stands alone: neither needs the other, and they do
not sync.

|                 | Elixir                                          | Rust                                               |
|-----------------|-------------------------------------------------|----------------------------------------------------|
| **Best for**    | Phoenix/Ecto apps on a shared database          | Local-first and embedded apps, with no server      |
| **Storage**     | One PostgreSQL schema inside your database      | One immutable SQLite file per release, plus a registry |
| **Geometry**    | PostGIS                                         | Pure Rust                                          |
| **Shapefiles**  | Through GDAL's `ogr2ogr`                        | Read natively; `ogr2ogr` only for projected files  |
| **Your tables** | Join through Ecto or SQL                        | Join through Diesel                                |
| **Interface**   | Elixir API, SQL functions and views, mix tasks  | Rust API and a `geogenius` command-line tool       |

Results should agree closely but not exactly. The main deliberate difference is that an area
lying wholly inside its parent is always `contains` with coverage of exactly 1 here, while
PostGIS can report slightly less along long edges.

## Documentation

- [Design](docs/superpowers/specs/2026-12-26-geogenius-rust-design.md) — what the catalog
  stores, how releases, imports, and geometry work, and why
- Implementation plans, built and reviewed one at a time:
  1. [Foundation and geometry](docs/superpowers/plans/2026-12-26-plan-1-foundation-and-geometry.md)
  2. [Lifecycle and reads](docs/superpowers/plans/2026-12-26-plan-2-lifecycle-and-reads.md)
  3. [Import](docs/superpowers/plans/2026-12-26-plan-3-import.md)
  4. [Command line and conformance](docs/superpowers/plans/2026-12-26-plan-4-cli-and-conformance.md)

## License

MIT
