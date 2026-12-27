# Joins with your own tables

GeoGenius uses Diesel, and a release is one SQLite file. So a release can be attached to the
connection your application already has, and joined with your tables in one statement.

This needs an application on Diesel 2.4 with SQLite, and one `libsqlite3-sys` in the build,
from 0.38.2 up to but not including 0.41.

## Attaching

`with_attached` attaches releases while a closure runs:

```rust
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use geogenius::catalog::Catalog;
use geogenius::sql::{Attach, with_attached};

#[derive(QueryableByName)]
struct Located {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Text)]
    area_key: String,
}

fn locate(conn: &mut SqliteConnection, catalog: &Catalog) -> geogenius::Result<Vec<Located>> {
    let releases = [Attach::published("us_counties", "geo")];
    with_attached(conn, catalog, &releases, |conn, _infos| {
        let rows = diesel::sql_query(
            "SELECT p.id, a.area_key
             FROM   property p
             CROSS JOIN geo.boundary_rtree r
                    ON r.min_x <= p.lon AND r.max_x >= p.lon
                   AND r.min_y <= p.lat AND r.max_y >= p.lat
             CROSS JOIN geo.boundary b
                    ON b.area_id = r.id AND b.display_tier = 0
                   AND gg_covers(b.geom, p.lon, p.lat)
             CROSS JOIN geo.area a ON a.id = b.area_id
             WHERE  a.retired_at IS NULL",
        )
        .load(conn)?;
        Ok(rows)
    })
}
```

- **Write `CROSS JOIN`, in this order.** SQLite gives the same rows for a plain `JOIN` but may
  then choose another order, and it cannot know that `gg_covers` is expensive. With 1,000
  rows and 3,512 boundaries that was 7.35 s instead of 0.02 s.
- **Keep the line with `retired_at`** unless you want areas that are no longer in use. The
  Rust reads leave them out by themselves; SQL does not.
- `Attach::release(id, alias)` attaches a certain release, published or not.
- The closure also gets the `ReleaseInfo` of each release, in the order you named them.
- The release is attached read-only. Your own tables can be written to as usual.
- SQLite attaches at most 10 databases to a connection by default.

Two functions can be used in any statement. They answer exactly as the Rust reads do, and give
NULL for a NULL argument:

| Function | |
|---|---|
| `gg_covers(geom, lon, lat)` | Whether a boundary contains a point |
| `gg_distance_m(geom, lon, lat)` | Metres from a boundary to a point, 0 inside |

`register_functions` adds them to a connection without attaching anything.

## Typed queries

`attached_tables!` defines the tables of a release for Diesel, in a module that has the name of
the alias:

```rust
use diesel::prelude::*;

diesel::table! {
    property_area (property_id) {
        property_id -> BigInt,
        area_key -> Text,
    }
}
geogenius::attached_tables!(geo);
diesel::allow_tables_to_appear_in_same_query!(property_area, geo::area);

/// Call this inside `with_attached`, with a release attached as `geo`.
fn names(conn: &mut SqliteConnection) -> QueryResult<Vec<(i64, Option<String>)>> {
    property_area::table
        .inner_join(geo::area::table.on(geo::area::area_key.eq(property_area::area_key)))
        .select((property_area::property_id, geo::area::official_name))
        .load(conn)
}
# fn main() {}
```

It defines `authority`, `area_type`, `area`, `area_name`, `area_code`, `boundary` and
`relation`. Use it once for each alias, in a crate that depends on Diesel itself. The R\*Tree
is not among them, so write the point join above in SQL.

The row ids in a release mean nothing outside its file. Keep `area_key` in your own tables.

## Projections

GeoGenius does not keep columns of your own. Keep them in a table of yours, with a row for
each release and area:

```sql
CREATE TABLE district_facts (
    release_id    TEXT NOT NULL,
    area_key      TEXT NOT NULL,
    tier          TEXT,
    PRIMARY KEY (release_id, area_key)
);
```

Fill it after the import and before publishing. Then the rows of the new release exist by the
time anyone reads it, and rows for the old one stay as they are.
`Catalog::release_artifacts` and `Catalog::artifact_path` give you the source files of a
release that is not published yet.

Join on both columns. The release id comes from the `ReleaseInfo` that the closure gets:

```sql
SELECT a.area_key, a.official_name, f.tier
FROM   geo.area a
JOIN   district_facts f ON f.area_key = a.area_key AND f.release_id = ?
WHERE  a.retired_at IS NULL;
```

## What can still go wrong

`with_attached` keeps each file from being deleted until SQLite has let go of it. Two mistakes
inside the closure prevent that:

- **Returning with a transaction open that has read a release.** SQLite then refuses to detach.
- **Putting another connection in the place of the one you were given.**

Neither gives a wrong answer. `with_attached` returns an error, and the file stays protected
until the process ends, so `gc` cannot remove it before then.
