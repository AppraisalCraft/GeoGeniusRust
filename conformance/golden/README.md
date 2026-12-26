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

Tier B is recorded from PostgreSQL with PostGIS and `pg_trgm`. It has not been recorded in this repository.

Recipe, when a database is available:

```text
docker run --rm -e POSTGRES_PASSWORD=postgres -p 5432:5432 postgis/postgis
psql -X -v ON_ERROR_STOP=1 -h localhost -U postgres -d postgres -f conformance/record.sql
```

Write down the image tag and the output of `SELECT version(), postgis_full_version()`. Create `conformance/golden/postgis/` first. The script writes `distance.json`, `area.json`, `intersection.json`, `covers.json`, `similarity.json` and `display.json` there.

Until those files exist and the `tier-b` test is green, results are compared with tier A only.

Non-ASCII `similarity` cases that differ from this library, once recorded, are listed here rather than failed.
