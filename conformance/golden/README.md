# Golden corpus

Tier A files in this directory are reference values. None of them was produced by running this library.

| File | Source |
|---|---|
| `geodesic.json` | WGS 84 constants and GeographicLib inverse and polygon area |
| `containment.json` | Exact arithmetic on coordinates that are exact in binary64 |
| `envelope.json` | Spec 8.3 edge boxes, including the published bulge latitudes |
| `distance.json` | Spec 8.3 examples and GeographicLib distances |
| `overlay.json` | Exact planar constructions; the one-degree intersection reuses `geodesic.json` |
| `classification.json` | Spec 8.4 thresholds and the covered example |
| `trigram.json` | PostgreSQL manual, `pg_trgm` |

Each case has `id`, `source`, and `expected`. Tolerances are fields on the case.

## Tier B

Tier B is recorded from PostgreSQL with PostGIS and `pg_trgm`, in `postgis/`. The `golden-postgis` CI job compares this library with it.

Recorded on 2026-12-26 from `postgis/postgis:17-3.5` (`sha256:01a6a70e41e6c4467c8f55f6063555ed72db2d6662cd0d571040d42eadaeb6f6`, linux/amd64): PostgreSQL 17.5, PostGIS 3.5.2, GEOS 3.9.0, PROJ 7.2.1, database locale `en_US.utf8`.

To record it again:

```text
docker run --rm -e POSTGRES_PASSWORD=postgres -p 5432:5432 postgis/postgis:17-3.5
mkdir -p conformance/golden/postgis
psql -X -v ON_ERROR_STOP=1 -h localhost -U postgres -d postgres -f conformance/record.sql
cargo test -p geogenius --features tier-b --test golden_postgis
```

Write down the image tag and the output of `SELECT version(), postgis_full_version()` here.

Results that differ from PostGIS on purpose (spec 8.3 and 8.4):

| Case | This library | PostGIS |
|---|---|---|
| `sliver-north-outside`, distance | 26,511.817 m | 0 |
| `sliver-south-inside`, distance | 0 | 25,812.645 m |
| `covered-example`, child coverage | 1 | 0.95765 |

No recorded `similarity` case differs, `non_ascii` ones included. A `non_ascii` case that differs in a later recording is listed here rather than failed.
