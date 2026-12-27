# <img src="docs/assets/geogenius.png" alt="" width="48" height="48" align="left"> GeoGenius for Rust

> A versioned catalog of named geographic areas for Rust and SQLite.

> **Status: 0.1.** The library and the command are built and tested. The library is not on
> crates.io yet, and names may still change.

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
- **Windows, Linux, and macOS** — all three are first-class targets, tested in CI on
  every change.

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

### The command

Each [release](https://github.com/AppraisalCraft/GeoGeniusRust/releases/latest) has the
`geogenius` command ready to use, together with the manifests of this repository:

| Computer | Download |
|---|---|
| Mac, Apple silicon or Intel | [`geogenius-universal-apple-darwin.tar.gz`](https://github.com/AppraisalCraft/GeoGeniusRust/releases/latest/download/geogenius-universal-apple-darwin.tar.gz) |
| Windows | [`geogenius-x86_64-pc-windows-msvc.zip`](https://github.com/AppraisalCraft/GeoGeniusRust/releases/latest/download/geogenius-x86_64-pc-windows-msvc.zip) |
| Linux, Intel or AMD | [`geogenius-x86_64-unknown-linux-musl.tar.gz`](https://github.com/AppraisalCraft/GeoGeniusRust/releases/latest/download/geogenius-x86_64-unknown-linux-musl.tar.gz) |
| Linux, ARM | [`geogenius-aarch64-unknown-linux-musl.tar.gz`](https://github.com/AppraisalCraft/GeoGeniusRust/releases/latest/download/geogenius-aarch64-unknown-linux-musl.tar.gz) |

Run it from its folder as `./geogenius`, or move it to a folder on your `PATH`.

The downloads are not signed with an Apple or Microsoft certificate, so macOS and Windows may
warn about them or block them. With Rust installed, you can build the command from a checkout
instead: `cargo install --locked --path crates/geogenius-cli`.

### The library

Not on crates.io yet, so depend on the repository:

```toml
[dependencies]
geogenius = { git = "https://github.com/AppraisalCraft/GeoGeniusRust" }
```

| Feature               | Default | Adds                                                       |
|-----------------------|---------|------------------------------------------------------------|
| `bundled`             | yes     | Compiles SQLite into your app                              |
| `import`              | yes     | Providers and the import pipeline                          |
| `download`            | yes     | `import` plus HTTP downloads over rustls                   |
| `download-native-tls` | no      | `import` plus HTTP downloads over the platform's own TLS   |

An app that only reads a catalog can leave importing out:

```toml
geogenius = { git = "https://github.com/AppraisalCraft/GeoGeniusRust", default-features = false, features = ["bundled"] }
```

GeoGenius uses Diesel 2.4 and accepts `libsqlite3-sys` from 0.38.2 up to, but not including,
0.41, so it can share one SQLite with an app that already links it.

## Usage

### Tag a spreadsheet with the areas its rows are in

[`manifests`](manifests/README.md) has manifests of real, public files that import as they are.
In the folder of the download, or in a checkout, this downloads the school districts of Texas
(17 MB) and publishes them:

```bash
geogenius --root geo --manifests manifests import --collection tx_school_districts --release 2025 --publish
```

Take a CSV file with a longitude and a latitude for each sale, `sales.csv`:

```csv
id,longitude,latitude
1,-97.7404,30.2747
2,-95.3693,29.7602
```

Every row gets the names and keys of the areas that it is in:

```bash
geogenius --root geo query points sales.csv --output tagged.csv
```

```csv
id,longitude,latitude,geo_school_district,geo_school_district_key
1,-97.7404,30.2747,Austin Independent School District,census:school_district:4808940
2,-95.3693,29.7602,Houston Independent School District,census:school_district:4823640
```

And `--within` keeps only the rows inside one area:

```bash
geogenius --root geo query points sales.csv --within census:school_district:4808940
```

GeoGenius needs the coordinates; it does not look up addresses.

### Importing a collection

Write a manifest naming the collection, the release, the provider that parses it, and
every file it is built from, at `<manifest_dir>/<collection>/<release>.json`. This is the one
used above:

```json
{
  "collection": "tx_school_districts",
  "collection_name": "Texas School Districts",
  "release": "2025",
  "provider": "shapefile",
  "requires_geometry": true,
  "authorities": [{ "key": "census", "name": "U.S. Census Bureau" }],
  "area_types": [{ "key": "school_district", "rank": 50 }],
  "sources": [
    {
      "source_key": "census:tiger2025_unsd_48",
      "release_key": "TIGER2025",
      "license": "public-domain",
      "attribution": "U.S. Census Bureau TIGER/Line 2025 unified school districts",
      "artifacts": [
        {
          "logical_name": "districts",
          "format": "shapefile",
          "url": "https://www2.census.gov/geo/tiger/TIGER2025/UNSD/tl_2025_48_unsd.zip",
          "bytes": 16906575,
          "sha256": "eb09241316f0814abf4d015f5981dd0c20347dc813ee2d6e204bf01378d1c2ab"
        }
      ]
    }
  ],
  "options": {
    "area_type": "school_district",
    "code_property": "GEOID",
    "name_property": "NAME"
  }
}
```

`geogenius --root geo --json cache add <file>` prints the `sha256` and `bytes` of a file. Then
import it, check it, and publish it:

```bash
geogenius --root geo --manifests manifests import --collection tx_school_districts --release 2025
geogenius --root geo status --collection tx_school_districts
geogenius --root geo publish --collection tx_school_districts --release 2025 --yes
```

An import produces a verified candidate; publishing is a separate act, so nothing readers
see changes until you make that call.

The same in Rust, with a read at the end:

```rust
use geogenius::catalog::Catalog;
use geogenius::import::{CancellationToken, ImportRequest, Importer, ManifestSource};
use geogenius::read::Filter;
use geogenius::store::layout::Layout;

// Import what manifests/demo/r1.json describes, and publish it.
let importer = Importer::builder(Layout::new(&root)?)
    .manifest_dirs(vec![manifests])
    .build()?;
let request = ImportRequest {
    manifest: ManifestSource::Named {
        collection: "demo".into(),
        release: "r1".into(),
    },
    publish: true,
};
importer.import_blocking(request, &CancellationToken::new())?;

// Which areas is this point in?
let snapshot = Catalog::open(&root)?.snapshot()?;
for area in snapshot.areas_for_point(-97.5, 30.5, &Filter::default())? {
    println!("{} {}", area.area_key, area.name.unwrap_or_default());
}
```

In an async program, `importer.start(request).await` returns a handle that reports progress.
Dropping the handle cancels the import; call `detach()` to let it go on in the background. A
failed or abandoned import is never retried automatically; retrying is an explicit call that
starts a new attempt.

### Reading the catalog

A snapshot fixes the published release of each collection when you take it, and keeps those
files in place until you drop it:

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
| `geogenius query points` | Add the areas that each row of a CSV file is in                    |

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

- [Getting started](docs/guide/getting-started.md)
- [Importing](docs/guide/importing.md) — manifests, providers, and what an import does
- [Querying](docs/guide/querying.md) — every read, with its defaults and errors
- [Joins with your own tables](docs/guide/diesel-joins.md)
- [Operations](docs/guide/operations.md) — publishing, rolling back, cleaning up, known limits
- [Differences from the Elixir version](docs/guide/differences-from-elixir.md)
- [Design](docs/superpowers/specs/2026-12-26-geogenius-rust-design.md) and
  [implementation plans](docs/superpowers/plans)

## License

MIT
