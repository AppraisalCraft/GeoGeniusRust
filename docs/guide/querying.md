# Querying

Every read goes through a snapshot:

```rust
use geogenius::catalog::Catalog;
use geogenius::read::{CodeOptions, Filter, Limit};

fn look(catalog: &Catalog) -> geogenius::Result<()> {
    let snapshot = catalog.snapshot()?;
    let everywhere = Filter::default();

    snapshot.areas_for_point(-97.75, 30.5, &everywhere)?;
    snapshot.areas_by_code("fips", "48201", &CodeOptions::default(), &everywhere)?;
    snapshot.search_areas("harris", Limit::At(10), &everywhere)?;
    Ok(())
}
```

`Catalog::open` creates a catalog that is not there. `Catalog::inspect` opens an existing one
strictly read-only, which suits a program that only reads.

## Snapshots

A snapshot fixes the published release of every collection at the moment it is taken. Until
it is dropped it keeps answering from those releases, whatever is published or retired
meanwhile, and their files are not deleted. Take one for each request or task. A snapshot
that is kept for days keeps old files on the disk for days.

Taking one opens a file for each collection. It took 1.4 ms for a catalog with one national
collection. Collections are opened one after another, so when two of them publish at that very
moment, the snapshot may have the new release of one and the old one of the other. A snapshot
can be moved to another thread but not shared between threads;
`Catalog` can be shared, and cloned cheaply.

### From async code

Reads block. In an async program, run them where blocking is allowed, and take the snapshot
there too:

```rust
use geogenius::catalog::Catalog;
use geogenius::read::{AreaMatch, Filter};

async fn districts(catalog: Catalog, lon: f64, lat: f64) -> geogenius::Result<Vec<AreaMatch>> {
    let read = move || catalog.snapshot()?.areas_for_point(lon, lat, &Filter::default());
    tokio::task::spawn_blocking(read).await.expect("the read panicked")
}
```

## Which areas: `Filter`

| Field | Default | Meaning |
|---|---|---|
| `collections` | all | Only areas of these collections |
| `types` | all | Only areas of these types |
| `release` | none | Read this completed release instead of the published ones |
| `include_retired` | `false` | Also return areas that the release marks as retired |

The filter applies before any limit. With `release` you can read a release before it is
published, or an older one; a release whose file is gone is `Error::ReleaseRetired`.
`Catalog::release(collection, release_key)` finds its id and `Catalog::release_at` tells which
one was published at a given moment.

## The reads

| Method | Arguments besides the filter | Order | At most |
|---|---|---|---|
| `areas_for_point` | `lon`, `lat` | `area_key` | all |
| `areas_for_geometry` | a polygon or multipolygon | `area_key` | all |
| `areas_near` | `lon`, `lat`, `radius_m`, `Limit` | distance, then `area_key` | 50 |
| `areas_by_code` | `code_type`, `code_value`, `CodeOptions` | `area_key` | all |
| `search_areas` | `query`, `Limit` | score, matched name, `area_key` | 50 |
| `children_of`, `ancestors_of` | `area_key`, `TraverseOptions` | `area_key` | all |
| `related_areas` | `area_key`, classifications | `area_key` | all |
| `resolve` | `ResolveInput` | that of the strategy that matched | see below |
| `boundary` | `area_key` | one area | 1 |

`Limit` is `Default` (50), `None` or `At(n)`. An area is returned at most once.

**`areas_for_point`** finds areas whose boundary contains the point. A point on an edge or a
corner is contained. An area without a boundary is never found this way.

**`areas_for_geometry`** finds areas that share some surface with a shape; touching is not
enough. The shape is checked and repaired like an imported boundary, and an unusable one is
`Error::Geometry`.

**`areas_near`** finds areas within a radius in metres. Inside an area the distance is 0. An
area without a boundary is measured to its centroid.

**`areas_by_code`** compares the whole value. `CodeOptions::parent_area_key` looks only below
one area, `parent_max_depth` levels down (default 1), for codes that are unique only within a
parent.

**`search_areas`** finds names that are similar to the query (at least 0.3 of 1) or start
with it. Upper and lower case are the same, and `%` and `_` are ordinary characters. The
score is that of `pg_trgm`.

**`children_of` and `ancestors_of`** follow relations for `max_depth` levels (default 1),
only those of the given `classifications` (`contains`, `mostly_contains`, `overlaps`; default
all). The filter decides which areas are returned, not which are passed on the way.
**`related_areas`** gives one level in both directions.

**`boundary`** gives the exact shape, and one at six decimal places for drawing. It is `None`
when there is no such area or it has no boundary.

### Many inputs

`areas_by_code_many`, `children_of_many`, `ancestors_of_many` and `related_areas_many` take a
list. They return `SeededMatch { seed_key, area }`: the results of the first input, then those
of the second. An input that finds nothing contributes nothing.

### `resolve`

`resolve` takes what is known of a place and tries containment, code, name and proximity, in
this order or the order of `strategies`. The first that finds something answers. One whose
fields are missing is skipped.

```rust
use geogenius::read::{Filter, ResolveInput, Snapshot};

fn locate(snapshot: &Snapshot) -> geogenius::Result<()> {
    let input = ResolveInput {
        lon: Some(-97.75),
        lat: Some(30.5),
        name: Some("Harris County".into()),
        ..ResolveInput::default()
    };
    snapshot.resolve(&input, &Filter::default())?;
    Ok(())
}
```

Names and proximity give at most 25 areas, and proximity looks 25 km far unless `radius_m`
says otherwise. With `parent_area_key`, codes and names are looked for only among that area's
direct children; for names, the 500 best matches are considered.

## What a read returns: `AreaMatch`

| Field | |
|---|---|
| `collection_key`, `release_key`, `release_id` | Where it was found |
| `area_key`, `authority`, `area_type`, `type_rank` | What it is |
| `name` | The official name, if there is one |
| `codes` | Each code type with its values, sorted. Empty when there are none |
| `centroid` | Longitude, latitude |
| `attributes` | What the provider kept of the source's record |
| `match_method` | `containment`, `overlap`, `proximity`, `code`, `name` or `relation` |
| `distance_m` | Set by `areas_near` |
| `intersection_area_m2`, `coverage_of_input`, `coverage_of_area` | Set by `areas_for_geometry`. Coverages are percentages |
| `score` | Set by `search_areas`, from 0 to 1 |

## Errors

Finding nothing is an empty list, not an error. A question that makes no sense is
`Error::InvalidArgument`: a blank query, code or area key, a radius that is not positive, a
depth below 1, coordinates outside the range of longitude and latitude, or only one of `lon`
and `lat` for `resolve`.

## On the command line

`geogenius query` has all of these but `areas_for_geometry` and `boundary`, and prints JSON:

```bash
geogenius --root geo query near --lon -97.75 --lat 30.5 --radius-m 5000 --type county
geogenius --root geo query code --code-type fips --value 48201
geogenius --root geo query resolve --input '{"lon": -97.75, "lat": 30.5, "name": "Harris"}'
```

### A CSV file of points

`query points` adds to each row of a CSV file the areas that it is in, and prints a CSV file:

```bash
geogenius --root geo query points sales.csv --type county --type school_district --output tagged.csv
```

- For each type there is a column `geo_<type>` with the name and `geo_<type>_key` with the area
  key. Several areas of one type are separated by `; `. Without `--type` there are columns for the
  types that were found.
- `--lon-column` and `--lat-column` name the columns with the coordinates, `longitude` and
  `latitude` if not given, in upper or lower case.
- `--within <AREA_KEY>` keeps only the rows inside that area.
- A row without usable coordinates is kept, without areas, and its line is reported on stderr. If
  no row has any, the command fails.
- `--json` gives each row with all that a read returns, the release included.
- The file must be UTF-8. `--output` never replaces a file.

## Speed

With a synthetic national release of 219,711 areas and 69,711 boundaries, the 99th percentile
of `areas_for_point` was 2 to 3 ms, depending on how busy the machine was. The further
speed-ups that the design holds in reserve were not needed and not added. Name search is the
slowest read. The numbers are in [operations](operations.md#known-limits).
