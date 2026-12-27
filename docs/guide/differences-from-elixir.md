# Differences from the Elixir version

[GeoGenius for Elixir](https://github.com/AppraisalCraft/GeoGeniusElixir) keeps its catalog in
PostgreSQL with PostGIS. This library keeps it in SQLite files. Concepts, manifests and area
keys are the same; neither needs the other and they do not exchange data.

This page lists what is different. The [design](../superpowers/specs/2026-12-26-geogenius-rust-design.md)
has the reasons.

## What takes the place of what

| Elixir and PostgreSQL | Here |
|---|---|
| A schema in your database, under a prefix | A directory. A release can be attached to your own SQLite connection |
| A partition for each release | A file for each release |
| Runners: PgFlow, Task, Inline | One import engine in the process. No PgFlow |
| Advisory locks | A transaction on the registry; one thread writes a release |
| Import lease, heartbeat and owner token | A file lock, which the system releases when the process dies |
| Execution guardian | A run whose lock is free is reported as `abandoned` |
| `complete_import`, `publish_import` | One registry transaction that completes a run and, if asked, publishes it |
| Staging table | A temporary SQLite file for each run |
| `published_*` and `release_*` views | Tables in the release's file |
| PostGIS, GiST, `ST_Subdivide` | Geometry in Rust, with SQLite's R\*Tree over envelopes |
| `pg_trgm` | A trigram table written at import, and the same formula in Rust |
| `jsonb` | JSON text |
| UUIDs for areas | `area_key`. Row ids mean nothing outside a file |
| EctoEvolver migrations | A format number in each file, checked when it is opened |
| `ogr2ogr` for shapefiles | A reader in Rust; `ogr2ogr` only when asked for |
| Cache by path | Cache by digest |
| Adapters for downloader, cache, command and notifier | The traits `Downloader` and `Cache`, and an observer |
| `:telemetry` | `tracing` spans |
| Mix tasks | The `geogenius` command |

## Dropped or changed

- **`stale_import` is `abandoned`,** and an abandoned run can be retried without failing it
  first. `invalid_catalog_response` does not exist.
- **`GeoGenius.Bootstrap`** does not exist. Call the importer when your program starts.
- **`sweep_staging`** is `gc`.
- **No simplification of display shapes** when a boundary is written. Only tier 0 is written.
- **No query builders** (`GeoGenius.Query`, `GeoGenius.Published`). Use Diesel tables over an
  attached release: [joins](diesel-joins.md).
- **Geometry is plain WKB,** not GeoPackage.
- **No `boundary_part`.** Boundaries are not subdivided.
- **Retiring an area** is possible only while its release is built.
- **Importing a completed release again** is always refused, even with an identical manifest.
- **Two different boundaries for one area** fail the import. The Elixir version keeps the last.
  Repeating the same boundary is fine in both.
- **An area without attributes** leaves those that another source gave it, as it does with
  centroids. In the Elixir version it removes them: a county of the Census Bureau loses its
  attributes when a SimpleMaps file that names it is imported after it.
- **`members`** picks the shapefile to read from an archive with several. The Elixir version only
  records it, and refuses such an archive.
- **No replay by owner token.** A repeated call gets `LiveImport` or `NotFailed`; look the run
  up with `Catalog::run`.

## How closely results agree

These cases were recorded from PostGIS 3.5.2 and PostgreSQL 17.5 and are compared in CI: 60 of
containment, 57 of distance, 28 of intersection, 5 of area, 60 of name similarity and 2 of
display shapes. The library agrees with PostGIS on all of them within these limits, but for
the three below.

| | Agreement |
|---|---|
| Points in areas, edges and corners included | Exact |
| Distances | 1 m or 0.001 %, whichever is larger |
| Areas of shapes | 1 part in a million |
| Areas of intersections | 1 part in a million or 1 m², whichever is larger |
| Name similarity | 1 in a million for ASCII names |

Codes, hierarchy, the order of results and limits follow the same rules. They were not
recorded from PostgreSQL. Instead, each of the 818 assertions in the Elixir version's database
tests has a row in [`conformance`](../../conformance/README.md) that says which test covers it
here, or why none does.

Repaired shapes, centroids and display shapes can differ in detail and are valid.

Three recorded cases differ on purpose. Two are distances from a point between the straight line
and the curve that join two distant corners. PostGIS tests containment with the line and
measures distance with the curve, so it can answer 0 for a point it calls outside, and more
than 0 for one it calls inside. Here a point inside is always at distance 0, and one outside is
measured to the curve. The third is the
coverage of an area inside its parent, [below](#3-an-area-inside-its-parent-is-contains-with-coverage-1).

## What is the same on every platform

Two imports of the same files give the same areas, names, codes, attributes, boundaries and
relations on Windows, Linux and macOS, and the same structural digest.

Measured areas, coverages, distances and computed centroids can differ in their last digits,
because processors and systems compute sines differently. So can the class of a relation whose
coverage is within 0.000000001 of a threshold; `near_threshold` in the relation statistics
counts those.

## Decisions you can change

Each of these departs from the Elixir version or was a choice between good options. Most
important first.

### 1. Shapefile coordinates keep their full precision

`ogr2ogr` rounds to seven decimals, so coordinates differ from the Elixir catalog's by up to
about a centimetre. *To change it:* round in the shapefile reader, or use the shapefile mode
`ogr2ogr`.

### 2. NAD83 is used as WGS 84, without a shift

What `ogr2ogr` does with NAD83 depends on the machine. Where PROJ's grid files for the United
States are installed, it moves each point, by up to 2 m in the Census files; where they are not,
it moves none. So one import by the Elixir version can give other coordinates than the next.
Here they are always those of the file. In the Census files the shift changed no relation's
type. A projected shapefile is an error. *To change it:* use
the shapefile mode `ogr2ogr`, or reproject the files first.

### 3. An area inside its parent is `contains` with coverage 1

PostGIS can report less when an edge of the parent has an extra corner. *To change it:* remove
the case of covered pairs in `geom/overlay.rs`, so that these are measured like others.

### 4. The two US providers are a crate of their own

`geogenius-us-providers` has them and the command registers them. *To change it:* move them into
the library, or register your own under the same names.

### 5. Downloads use `rustls` with `aws-lc-rs`

That compiles C. *To change it:* choose `default-features = false, features = ["bundled",
"download-native-tls"]`, or neither download feature and fill the cache yourself. With both
features, `rustls` is used.

### 6. The cache goes by digest

`cache_key` is kept and has no effect. Files are added with `geogenius cache add`, and every
import reads its own checked copy. *To change it:* implement `Cache`.

### 7. The import's thread is the only writer

There is no separate writer thread and no channel between the phases. *To change it:* this
would be a redesign of the import engine; nothing measured so far asks for it.

### 8. Dropping an import's handle cancels it

*To change it:* call `detach()`.

### 9. An abandoned run can be retried directly

Retrying a run that is still alive is `NotFailed`, and there is no owner token. *To change it:*
require `fail_run` first, in `retry_run`.

### 10. Retiring an area belongs to a release

It cannot be done to a finished release. *To change it:* keep retirements in the registry and
read them with every query.

### 11. A shape across the antimeridian is stored as it comes

Unless it is split, it covers the wrong side of the world. *To change it:* split such shapes in
your provider.

### 12. Distance agrees with containment, and display shapes are rounded

A point inside a boundary is always at distance 0, which PostGIS does not promise. Display shapes are
rounded to six decimals, where `ST_QuantizeCoordinates` clears bits. *To change it:* both rules
are in the `geom` module.

### 13. A doubtful shapefile is an error

That is one with deleted records, a companion file under another name, or a hole that no ring
covers. *To change it:* repair the file, or use the shapefile mode `ogr2ogr`.

### 14. Relations are classified by the unrounded coverage

A class within 0.000000001 of a threshold is not promised to be the same on every platform. *To
change it:* round the coverage before it is classified, in `relate.rs`.

### 15. Centroids follow another rule

The last centroid that a provider gives is kept, even when a later record of the same area has
none. Without one it is an interior point of the boundary. *To change it:* the rule is in the release writer.

### 16. An area without codes has an empty map

Elixir returns null. *To change it:* treat an empty map as you treated null.

### 17. `%` and `_` are ordinary characters in a name search

In PostgreSQL they are wildcards. *To change it:* the comparison is in `read/search.rs`.

### 18. Smaller choices

Plain WKB; `import` and `download` are on by default; two downloads at a time; areas at the same
distance are ordered by `area_key`; lock files are never deleted. *To change them:* features and
`ImportOptions` cover the second and third.

### 19. The rest of what was dropped

See [Dropped or changed](#dropped-or-changed).

### 20. Retention keeps as many releases as you ask for

When nothing is published yet, the Elixir version keeps one fewer, so keeping one release retires
them all. *To change it:* subtract one from `keep` in the query of `retire_releases`.

### 21. The free SimpleMaps cities file can be imported

The Elixir version refuses it, because it has no `county_fips_all`. Here a city from it is
`mostly_contains` in its main county, the only one the file names. *To change it:* remove
`main_county_only` from `provider/simplemaps/rows.rs`.
