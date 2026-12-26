-- Tier B recording. Needs PostGIS and pg_trgm only.
--   psql -X -v ON_ERROR_STOP=1 -h localhost -U postgres -d postgres -f conformance/record.sql

CREATE EXTENSION IF NOT EXISTS postgis;
CREATE EXTENSION IF NOT EXISTS pg_trgm;

\t
\a

\o conformance/golden/postgis/distance.json
SELECT json_agg(row_to_json(q) ORDER BY q.id)::text
FROM (
  SELECT id, sliver, ST_Distance(probe::geography, geom::geography) AS distance_m
  FROM (VALUES
    ('competing-edge', false, ST_SetSRID(ST_MakePoint(0,0),4326), ST_GeomFromText('POLYGON((1 0,2 0,2 2,0 2,0 1.001,1 1.001,1 0))',4326)),
    ('antimeridian-square', false, ST_SetSRID(ST_MakePoint(-179.5,0.5),4326), ST_GeomFromText('POLYGON((179 0,180 0,180 1,179 1,179 0))',4326)),
    ('north-of-45', false, ST_SetSRID(ST_MakePoint(0,46),4326), ST_GeomFromText('POLYGON((-10 40,10 40,10 45,-10 45,-10 40))',4326)),
    ('sliver-north-outside', true, ST_SetSRID(ST_MakePoint(0,45.2),4326), ST_GeomFromText('POLYGON((-10 40,10 40,10 45,-10 45,-10 40))',4326)),
    ('sliver-south-inside', true, ST_SetSRID(ST_MakePoint(0,40.2),4326), ST_GeomFromText('POLYGON((-10 40,10 40,10 45,-10 45,-10 40))',4326)),
    ('inside-square', false, ST_SetSRID(ST_MakePoint(0.5,0.5),4326), ST_GeomFromText('POLYGON((0 0,1 0,1 1,0 1,0 0))',4326)),
    ('pole-near', false, ST_SetSRID(ST_MakePoint(0,89),4326), ST_GeomFromText('POLYGON((-1 89.5,1 89.5,1 89.8,-1 89.8,-1 89.5))',4326)),
    ('antimeridian-probe', false, ST_SetSRID(ST_MakePoint(180,0),4326), ST_GeomFromText('POLYGON((179 -0.5,179.5 -0.5,179.5 0.5,179 0.5,179 -0.5))',4326))
  ) AS t(id, sliver, probe, geom)
  UNION ALL
  SELECT 'grid-' || lon || '-' || lat, false,
         ST_SetSRID(ST_MakePoint(lon, lat),4326),
         ST_GeomFromText('POLYGON((0 0,2 0,2 2,0 2,0 0))',4326)
  FROM generate_series(-2, 4) AS lon, generate_series(-2, 4) AS lat
) AS q;
\o

\o conformance/golden/postgis/area.json
SELECT json_agg(row_to_json(q) ORDER BY q.id)::text
FROM (
  SELECT 'one-degree-ccw' AS id, ST_Area(ST_GeomFromText('POLYGON((0 0,1 0,1 1,0 1,0 0))',4326)::geography) AS area_m2
  UNION ALL
  SELECT 'one-degree-cw', ST_Area(ST_GeomFromText('POLYGON((0 0,0 1,1 1,1 0,0 0))',4326)::geography)
  UNION ALL
  SELECT 'antimeridian-band', ST_Area(ST_GeomFromText('POLYGON((-179 0,179 0,179 1,-179 1,-179 0))',4326)::geography)
  UNION ALL
  SELECT 'antimeridian-band-reversed', ST_Area(ST_GeomFromText('POLYGON((-179 0,-179 1,179 1,179 0,-179 0))',4326)::geography)
  UNION ALL
  SELECT 'square-with-hole', ST_Area(ST_GeomFromText('POLYGON((0 0,2 0,2 2,0 2,0 0),(0.5 0.5,0.5 1.5,1.5 1.5,1.5 0.5,0.5 0.5))',4326)::geography)
) AS q;
\o

\o conformance/golden/postgis/intersection.json
SELECT json_agg(row_to_json(q) ORDER BY q.id)::text
FROM (
  SELECT id, covered,
         ST_Area(ST_CollectionExtract(ST_Intersection(a, b), 3)::geography) AS intersection_area_m2,
         CASE WHEN ST_Area(a::geography) = 0 THEN NULL
              ELSE ST_Area(ST_CollectionExtract(ST_Intersection(a, b), 3)::geography) / ST_Area(a::geography) END AS parent_coverage,
         CASE WHEN ST_Area(b::geography) = 0 THEN NULL
              ELSE ST_Area(ST_CollectionExtract(ST_Intersection(a, b), 3)::geography) / ST_Area(b::geography) END AS child_coverage,
         ST_Covers(a, b) AS covers,
         ST_Relate(a, b) AS relate
  FROM (VALUES
    ('covered-example', true,
      ST_GeomFromText('POLYGON((-11 30,11 30,11 45,0 45,-11 45,-11 30))',4326),
      ST_GeomFromText('POLYGON((-10 40,10 40,10 45,-10 45,-10 40))',4326)),
    ('half-overlap', false,
      ST_GeomFromText('POLYGON((0 0,2 0,2 1,0 1,0 0))',4326),
      ST_GeomFromText('POLYGON((1 0,3 0,3 1,1 1,1 0))',4326)),
    ('exact-touch', false,
      ST_GeomFromText('POLYGON((0 0,1 0,1 1,0 1,0 0))',4326),
      ST_GeomFromText('POLYGON((1 0,2 0,2 1,1 1,1 0))',4326)),
    ('contained', false,
      ST_GeomFromText('POLYGON((0 0,4 0,4 4,0 4,0 0))',4326),
      ST_GeomFromText('POLYGON((1 1,2 1,2 2,1 2,1 1))',4326)),
    ('overlap-strip', false,
      ST_GeomFromText('POLYGON((0 0,1.0000000001164153 0,1.0000000001164153 1,0 1,0 0))',4326),
      ST_GeomFromText('POLYGON((1 0,2 0,2 1,1 1,1 0))',4326)),
    ('gap', false,
      ST_GeomFromText('POLYGON((0 0,0.9999999998835847 0,0.9999999998835847 1,0 1,0 0))',4326),
      ST_GeomFromText('POLYGON((1 0,2 0,2 1,1 1,1 0))',4326)),
    ('overlap-strip-wide', false,
      ST_GeomFromText('POLYGON((-59 0,1.0000000001164153 0,1.0000000001164153 1,-59 1,-59 0))',4326),
      ST_GeomFromText('POLYGON((1 0,2 0,2 1,1 1,1 0))',4326)),
    ('exact-touch-wide', false,
      ST_GeomFromText('POLYGON((-59 0,1 0,1 1,-59 1,-59 0))',4326),
      ST_GeomFromText('POLYGON((1 0,2 0,2 1,1 1,1 0))',4326)),
    ('gap-wide', false,
      ST_GeomFromText('POLYGON((-59 0,0.9999999998835847 0,0.9999999998835847 1,-59 1,-59 0))',4326),
      ST_GeomFromText('POLYGON((1 0,2 0,2 1,1 1,1 0))',4326)),
    ('overlap-strip-shifted', false,
      ST_GeomFromText('POLYGON((100 45,101.00000000011642 45,101.00000000011642 46,100 46,100 45))',4326),
      ST_GeomFromText('POLYGON((101 45,102 45,102 46,101 46,101 45))',4326)),
    ('exact-touch-shifted', false,
      ST_GeomFromText('POLYGON((100 45,101 45,101 46,100 46,100 45))',4326),
      ST_GeomFromText('POLYGON((101 45,102 45,102 46,101 46,101 45))',4326)),
    ('gap-shifted', false,
      ST_GeomFromText('POLYGON((100 45,100.99999999988358 45,100.99999999988358 46,100 46,100 45))',4326),
      ST_GeomFromText('POLYGON((101 45,102 45,102 46,101 46,101 45))',4326))
  ) AS base(id, covered, a, b)
  UNION ALL
  SELECT 'shift-' || dx, false,
         ST_Translate(ST_GeomFromText('POLYGON((0 0,2 0,2 1,0 1,0 0))',4326), dx, 0),
         ST_Translate(ST_GeomFromText('POLYGON((1 0,3 0,3 1,1 1,1 0))',4326), dx, 0),
         ST_Area(ST_CollectionExtract(ST_Intersection(
            ST_Translate(ST_GeomFromText('POLYGON((0 0,2 0,2 1,0 1,0 0))',4326), dx, 0),
            ST_Translate(ST_GeomFromText('POLYGON((1 0,3 0,3 1,1 1,1 0))',4326), dx, 0)), 3)::geography),
         NULL, NULL,
         ST_Covers(
            ST_Translate(ST_GeomFromText('POLYGON((0 0,2 0,2 1,0 1,0 0))',4326), dx, 0),
            ST_Translate(ST_GeomFromText('POLYGON((1 0,3 0,3 1,1 1,1 0))',4326), dx, 0)),
         ST_Relate(
            ST_Translate(ST_GeomFromText('POLYGON((0 0,2 0,2 1,0 1,0 0))',4326), dx, 0),
            ST_Translate(ST_GeomFromText('POLYGON((1 0,3 0,3 1,1 1,1 0))',4326), dx, 0))
  FROM generate_series(1, 16) AS dx
) AS q;
\o

\o conformance/golden/postgis/covers.json
SELECT json_agg(row_to_json(q) ORDER BY q.id)::text
FROM (
  SELECT 'grid-' || lon || '-' || lat AS id,
         ST_Covers(
           ST_GeomFromText('POLYGON((0 0,2 0,2 2,0 2,0 0))',4326),
           ST_SetSRID(ST_MakePoint(lon * 0.5, lat * 0.5), 4326)
         ) AS covers
  FROM generate_series(0, 9) AS lon, generate_series(0, 5) AS lat
) AS q;
\o

\o conformance/golden/postgis/similarity.json
SELECT json_build_object(
  'lc', (SELECT row_to_json(s) FROM (SELECT datcollate, datctype FROM pg_database WHERE datname = current_database()) s),
  'cases', (
    SELECT json_agg(row_to_json(q) ORDER BY q.id)
    FROM (
      SELECT 'ascii-' || n AS id, 'ascii' AS tag, 'word' AS a, 'word' || n AS b, similarity('word', 'word' || n) AS similarity
      FROM generate_series(1, 30) AS n
      UNION ALL
      SELECT 'nonascii-' || n, 'non_ascii', 'cafe', 'café' || n, similarity('cafe', 'café' || n)
      FROM generate_series(1, 15) AS n
      UNION ALL
      SELECT 'mixed-' || n, 'non_ascii', 'São Paulo', 'sao paulo ' || n, similarity('São Paulo', 'sao paulo ' || n)
      FROM generate_series(1, 10) AS n
      UNION ALL
      SELECT 'decomposed-' || n, 'non_ascii', E'cafe\u0301', 'cafe ' || n, similarity(E'cafe\u0301', 'cafe ' || n)
      FROM generate_series(1, 5) AS n
    ) q
  )
)::text;
\o

\o conformance/golden/postgis/display.json
WITH stages AS (
  SELECT 'self_touching' AS id,
         ST_GeomFromText('POLYGON((-122.2896171 47.6280851, -122.2896177 47.6279214, -122.2896177 47.6279215, -122.2868289 47.6298175, -122.2896171 47.6280851))', 4326) AS input
  UNION ALL
  SELECT 'collapsing',
         ST_GeomFromText('POLYGON((-122.2896177 47.6279215, -122.28961769963256 47.627921500249805, -122.2896177 47.6279214, -122.2896177 47.6279215))', 4326)
),
canonical AS (
  SELECT id, input,
         CASE WHEN ST_IsValid(input) THEN input
              ELSE ST_CollectionExtract(ST_MakeValid(input), 3) END AS canonical
  FROM stages
),
quantized AS (
  SELECT id, input, canonical, ST_QuantizeCoordinates(canonical, 6) AS quantized
  FROM canonical
),
repaired AS (
  SELECT id, input, canonical, quantized,
         CASE WHEN ST_IsValid(quantized) THEN ST_CollectionExtract(quantized, 3)
              ELSE ST_CollectionExtract(ST_MakeValid(quantized), 3) END AS repaired
  FROM quantized
)
SELECT json_agg(json_build_object(
  'id', id,
  'input', json_build_object('wkt', ST_AsText(input), 'valid', ST_IsValid(input)),
  'canonical', json_build_object('wkt', ST_AsText(canonical), 'valid', ST_IsValid(canonical)),
  'quantized', json_build_object('wkt', ST_AsText(quantized), 'valid', ST_IsValid(quantized)),
  'repaired', json_build_object('wkt', ST_AsText(repaired), 'valid', ST_IsValid(repaired)),
  'display', json_build_object(
      'wkt', ST_AsText(CASE WHEN repaired IS NULL OR ST_IsEmpty(repaired) THEN canonical ELSE repaired END),
      'valid', ST_IsValid(CASE WHEN repaired IS NULL OR ST_IsEmpty(repaired) THEN canonical ELSE repaired END),
      'fell_back', repaired IS NULL OR ST_IsEmpty(repaired)
  )
) ORDER BY id)::text
FROM repaired;
\o
