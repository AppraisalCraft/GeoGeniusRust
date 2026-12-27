# Importing

An import turns a manifest into a release: one checked, immutable SQLite file. A manifest
describes one release completely, with the digest of every file it is made from. Nothing
looks for a newest version by itself; a new release exists because someone reviewed a manifest
for it.

[Getting started](getting-started.md) has a complete example. This guide is the reference.

## The manifest

A manifest is a JSON file at `<dir>/<collection>/<release>.json`, or a value that a program
builds with `Manifest::from_json` or `Manifest::from_value`. The format is the one of the
Elixir version.

| Field | Required | |
|---|---|---|
| `collection` | yes | Its key: lowercase letters, digits and `_`, starting with a letter |
| `release` | yes | Its key: lowercase letters, digits, `_`, `.` and `-`, starting with a letter or digit |
| `collection_name`, `description`, `source_date` | | |
| `provider` | yes | What reads the files, unless a source names another |
| `requires_geometry` | | `true` when every area must have a boundary |
| `authorities` | yes, at least one | `key` and `name` of who assigns the codes |
| `area_types` | | `key`, `rank` (a positive number, lower contains higher) and optionally `requires_geometry` |
| `sources` | yes, at least one | See below |
| `options` | | Settings of the providers |

Every authority and area type that an area uses must be declared.

A source has a `source_key`, `license`, `release_key` and `artifacts`, and optionally
`provider`, `attribution` and `source_date`. An artifact is one file:

| Field | Required | |
|---|---|---|
| `logical_name` | yes | Its name in this release, unique among all sources. The rule is that of `release` |
| `url` | one of the two | Where to download it, over `http` or `https`. See the warning below |
| `operator_supplied` | one of the two | `true` when you supply the file yourself |
| `format` | yes | Such as `geojson`, `geojsonseq`, `csv` or `shapefile` |
| `sha256`, `bytes` | yes | What the file must be. Anything else fails the import |
| `required` | | `false` lets the import go on without an operator-supplied file. A file with a URL is always fetched |
| `members` | | Files in an archive. With several shapefiles in it, the `.shp` to read |
| `cache_key` | | Recorded, and part of what a source is made of |

**A URL is not a place for secrets.** It is stored in the registry and in every release file, and
printed in errors. One with a user name or password is refused; a token or signature in its query
is not recognized. For a private store, use `cache add` or [your own downloader](#your-own-downloader).

What a source is made of, everything in its artifacts included, cannot change once it was
registered. For a corrected file, write a
new manifest with a new `release_key` for the source.

`con`, `nul` and the other names that Windows reserves cannot be looked up as a collection or
release, on any platform. Hand such a manifest over in memory instead.

## The digest and size of a file

Download the file, look at what it is, and let the command work out both:

```bash
geogenius --root geo --json cache add tl_2025_48_unsd.zip
```

It prints the `sha256` and `bytes` for the manifest, and keeps a copy in the cache, so that the
import need not download the file again. [`manifests`](../../manifests/README.md) has complete
manifests of real files.

## Files you supply

A licensed file that no URL can serve goes into the catalog's cache before the import:

```bash
geogenius --root geo cache add uszips.csv uscities.csv
```

The command prints the digest and size of each file, which are what the manifest needs. The
cache finds files by digest, so their names do not matter.

Every import copies what it needs from the cache and checks the copy. A file in the cache that
was changed is reported with its path and is not replaced.

## Downloads

Two files are downloaded at the same time, which `max_concurrent_downloads` or `--downloads`
changes. Some servers, the Census Bureau's among them, refuse more.

Only the answers 429 and 503 are tried again, five times in all, after the time the server asks
for or else 1, 2, 4 and 8 seconds. Redirects are not followed, because they could lead away
from the address that was reviewed: name the final address in the manifest.

### Your own downloader

Implement `geogenius::artifact::Downloader`, for a private store or a build without the
download features, and give it to the importer. Fetch into the given file, stop at `max_bytes`,
and report the size and digest of what was written. `Cache` can be replaced in the same way.

```rust
use geogenius::artifact::Downloader;
use geogenius::import::{ImportOptions, Importer};
use geogenius::store::layout::Layout;
use std::sync::Arc;

fn importer(layout: Layout, store: Arc<dyn Downloader>) -> geogenius::Result<Importer> {
    Importer::builder(layout)
        .manifest_dirs(vec!["manifests".into()])
        .downloader(store)
        .options(ImportOptions {
            threads: 4,
            ..ImportOptions::default()
        })
        .build()
}
```

## Providers

A provider reads a source's files and says which areas their records are. Four come with the
library. Text is trimmed, a blank value counts as missing, and a record without a code is
skipped, unless noted otherwise.

### `geojson` and `shapefile`

`geojson` reads the formats `geojson` (a `FeatureCollection`) and `geojsonseq` (a feature on
each line, with or without the record separator of RFC 8142). `shapefile` reads zip archives
with one shapefile each, or the one that the artifact's `members` name.

| Option | |
|---|---|
| `area_type` | Required. The type of the areas |
| `code_property` | Required. The property with the code |
| `name_property` | The property with the official name. Default `name` |
| `alias_properties` | A list of properties with other names |
| `code_properties` | More codes, as `[{"type": "fips", "property": "GEOID"}]` |
| `attribute_properties` | A list of properties to keep as `attributes` |
| `authority` | Who assigns the codes. Needed when the manifest declares several |
| `implied_areas` | See below |

**The code must be different for every area.** Two records with the same code and the same
shape are one area. With different shapes the import fails and names both records, because an
area has one boundary and the other would be lost.

#### One layer of several: FEMA's flood zones

The flood map of a county, from FEMA's [Map Service Center](https://msc.fema.gov/portal/advanceSearch),
is one archive with many shapefiles. The zones are in `S_FLD_HAZ_AR.shp`:

```json
{
  "logical_name": "flood_48453c", "format": "shapefile", "operator_supplied": true,
  "members": ["S_FLD_HAZ_AR.shp"],
  "sha256": "...", "bytes": 135502793
}
```

```json
"options": {
  "area_type": "flood_zone", "code_property": "FLD_AR_ID", "name_property": "FLD_ZONE",
  "attribute_properties": ["FLD_ZONE", "ZONE_SUBTY", "SFHA_TF", "STATIC_BFE"]
}
```

`FLD_AR_ID` is different for every polygon. `FLD_ZONE`, such as `AE`, is not: it is what the
polygon is called, not its code. FEMA replaces these files when a map changes, so supply the
file yourself instead of naming its address. The answers are good for screening; they are not an
official flood determination.

### `csv`

The first line names the columns. The areas have no boundary.

The options are those of `geojson`, with `column` in place of `property`: `code_column`,
`name_column`, `alias_columns`, `code_columns` with entries `{"type": ..., "column": ...}`, and
`attribute_columns`. In addition:

| Option | |
|---|---|
| `delimiter` | `,` (the default), `;`, `\|` or a tab |
| `lon_column`, `lat_column` | Both or neither. They give an area its centroid |

### `implied_areas`

A record can name a group that its area belongs to. This makes an area of the group and a
relation from it to the record's own area:

```json
"implied_areas": [
  { "area_type": "region", "code_property": "region", "names": { "west": "West Region" } }
]
```

`relation` can be `contains` (the default), `mostly_contains` or `overlaps`, and `authority`
can differ from the record's. For `csv`, write `code_column`. A group has no boundary. A blank
code implies nothing; a code that `names` does not have fails the import.

### `simplemaps`

Reads the US cities and US ZIP codes files of SimpleMaps, which must have the logical names
`uscities` and `uszips`. You supply the files. Declare the authorities `simplemaps`, `census`
and `usps`, and the area types `state`, `county`, `city` and `zip`.

- The free files work too. The free US cities file names only the main county of each city, so
  that relation is `mostly_contains`: about 1 % of the cities in the full file are in several
  counties, and the free file does not say which. The free US ZIP codes file has all the columns.
- Cities and ZIPs are records and have centroids. Counties and states are made from the
  columns that name them. No area has a boundary, and the relations are read from the FIPS
  columns.
- The county columns `county_fips_all` and `county_name_all` (`county_names_all` and
  `county_weights` for ZIPs) must agree with each other, and must not be blank for a city. A row
  where they do not, or without a code, fails the import.
- `AA`, `AE`, `AP`, `FM`, `MH` and `PW` are states only to the postal service. They belong to
  the authority `usps`, with the code type `usps_state` instead of `ansi_state`. If your
  states need a boundary, declare another type for these six and name it in the option
  `non_census_state_area_type`.

### `census_tiger` and `zillow_neighborhoods`

These two are in the crate `geogenius-us-providers`, and the `geogenius` command knows them.
In a program, add them with `geogenius_us_providers::register(&mut registry)` and pass the
registry to `Importer::builder(..).providers(..)`. Both read `shapefile` and `geojsonseq`, and
have no options.

`census_tiger` goes by the logical name: `state`, `county`, `zcta`, or `place_<ss>` with the
two-digit FIPS code of a state. A place is of the type `place` or, for a census-designated
one, `cdp`. `zillow_neighborhoods` makes an area of the type `neighborhood` from each
`RegionID`.

### Your own

Implement `Provider` and register it under the name your manifests use. A name that is taken
is replaced. The readers of the formats are public, so a provider is mostly the rule that turns
a record into an area:

```rust
use geogenius::manifest::{Artifact, Manifest};
use geogenius::provider::fields::presence;
use geogenius::provider::geojson::stage_geojson_seq;
use geogenius::provider::shapefile::stage_shapefile;
use geogenius::provider::{
    Area, ArtifactRead, Emit, Name, Normalized, Provider, ProviderError, ProviderRegistry,
    StageContext, StagedRow,
};
use geogenius::writer::NameKind;
use std::sync::Arc;

struct Wards;

impl Provider for Wards {
    fn stage(
        &self,
        _manifest: &Manifest,
        artifact: &Artifact,
        source: &mut dyn ArtifactRead,
        emit: &mut dyn Emit,
        ctx: &StageContext<'_>,
    ) -> Result<(), ProviderError> {
        match artifact.format.as_str() {
            "shapefile" => stage_shapefile(artifact, source, emit, ctx),
            "geojsonseq" => stage_geojson_seq(artifact, source, emit, ctx),
            other => Err(format!("unsupported ward format {other:?}").into()),
        }
    }

    fn normalize(&self, _: &Manifest, row: &StagedRow) -> Result<Normalized, ProviderError> {
        let Some(code) = presence(row.payload.get("WARD")) else {
            return Ok(Normalized::Skip);
        };
        let name = Name {
            name: format!("Ward {code}"),
            kind: NameKind::Official,
            locale: None,
        };
        Ok(Normalized::One(Box::new(Area {
            authority_key: "city".into(),
            area_type_key: "ward".into(),
            code,
            centroid: None,
            geometry: row.geometry.clone(),
            names: vec![name],
            codes: Vec::new(),
            attributes: row.payload.clone(),
        })))
    }
}

let mut registry = ProviderRegistry::with_builtins();
registry.register("wards", Arc::new(Wards));
```

`normalize` can also return several areas for a record; areas with the same key become one,
and must have the same boundary if they have any.
`relations` says whether relations are to be measured from the boundaries, which is the
default, and `asserted_relations` returns those that the source states itself. An asserted
relation replaces a measured one of the same two areas. `validate_options` and
`validate_manifest` run when a manifest is loaded, before anything is downloaded.

## Shapefiles

- **Coordinates.** Longitude and latitude in WGS 84 or NAD83 are used as they are. A projected
  file, another datum or a missing `.prj` is an error that names the system.
- **One shapefile of an archive.** If there are several, the artifact's `members` must name the
  `.shp` to read, with its path in the archive. Its `.shx`, `.dbf`, `.prj` and `.cpg` must be in the same
  directory and have the same name before the dot, in the same case.
- **Deleted records.** An attribute table with records that are marked as deleted is an error,
  because every later row could end up with the wrong shape.
- **Holes.** A hole belongs to the smallest ring that covers it, whatever the order in the file.
  A hole that no ring covers is an error.
- **Text** is decoded as the `.cpg` says, or else the attribute table's header, or else as
  ISO-8859-1.

For a projected file or one with deleted records there is GDAL's `ogr2ogr`, if it is installed:
`--shapefile-mode ogr2ogr`, or `ImportOptions::shapefile_mode`. It has to be GDAL 3.2 or later.
It is the only program that the library can start. It rounds coordinates to seven decimals, and
moves NAD83 ones by up to 2 m if PROJ's grid files are installed, so the structural digest
differs from that of the built-in reader and can differ between machines.

## Boundaries

A boundary must be a polygon or multipolygon in longitude and latitude. An invalid one is
repaired and marked as such; one that cannot be repaired fails the import. For drawing there is
a second shape, rounded to six decimal places.

A shape that crosses the antimeridian should arrive split into two at 180°, as RFC 7946 asks. A
shape that is not split is stored as it is, and then covers everything between its ends on the
wrong side of the world.

## What an import does

| Phase | Work | Metrics |
|---|---|---|
| `downloading` | Get a checked copy of every file | `artifacts`, `downloaded`, `cached`, `bytes` |
| `validating` | Make sure that no required file is missing | `required`, `optional_missing` |
| `staging` | Read the records | `staged` |
| `normalizing` | Turn records into areas and prepare boundaries | `areas`, `boundaries`, `skipped`, `repaired`, `display_repaired`, `display_fallback` |
| `relating` | Measure how areas contain and overlap each other | `relations`, `asserted_relations` |
| `indexing` | Finish the file | |
| `verifying` | Check the finished file | `area_count`, `boundary_count` |
| `publishing` | Only when asked to publish | |

`geogenius status --run <id> --json` shows the metrics of a run, as does `RunInfo::stage_metrics`. An
observer (`ImporterBuilder::observer`) is told of every change of phase, and there is a
`tracing` span for each phase.

## Starting, watching and stopping

`Importer::import_blocking` is for programs without an async runtime. In a Tokio program, use
`start`, which returns once the import is registered or refused:

```rust
use geogenius::import::{ImportError, ImportRequest, Importer};

async fn import(importer: &Importer, request: ImportRequest) -> Result<(), ImportError> {
    let mut import = importer.start(request).await?;
    println!("{:?}", import.progress());
    let run = import.wait().await?;
    println!("release {}", run.release_id);
    Ok(())
}
```

**Dropping the handle cancels the import**, and so does dropping the future of `start`. Call
`detach()` to let the import go on by itself, and wait for it with `Catalog::await_run`. A
program that ends takes its imports with it either way.

A cancelled import is a failed run with the error `cancelled`. One that has already completed
stays completed. With the command, Ctrl-C cancels.

### Trying again

Nothing is retried by itself. An import that failed, or whose process died (`abandoned`), is
tried again with `geogenius retry --run <id>` or `Importer::retry`. That is a new attempt with
a new file, which goes through every phase and reads the manifest again, so it can be corrected
in between. Files that were downloaded completely are in the cache, unless
the process was killed.

A release that is completed cannot be imported again. Use a new release key.

| `ImportError` | |
|---|---|
| `Refused` | The release cannot be imported now, and nothing was written. The command exits with 3 |
| `Failed` | The run is recorded as failed, with its error |
| `Unrecorded` | The run ended and the catalog could not be told. See [operations](operations.md#when-the-outcome-is-unknown) |
| `Setup` | The import could not begin, for example because the manifest is wrong |

## Threads and memory

Each import has a thread of its own, the only one that writes to the release's file. Downloads
are async tasks on that thread, and the geometry is computed on a pool with `threads` threads
(by default as many as the machine has). Your async runtime is never used for work and never
blocked. Different releases can be imported at the same time; the same release cannot.

An import never holds a whole file in memory. These limits are in `ImportOptions`:

| Limit | Default | |
|---|---|---|
| `page_rows`, `page_bytes` | 500 rows, 64 MiB | Records normalized and written together |
| `emit` | 500 rows, 16 MiB | Records read before they are staged. One record may have 256 MiB |
| `max_extract_bytes` | 16 GiB | What one zip archive may unpack to |
| `relate.wave_bytes`, `relate.chunk_bytes` | 256 MiB, 32 MiB | Boundaries held while measuring relations |
| `max_concurrent_downloads` | 2 | |

They bound the data that is held, not the whole memory of the process.
