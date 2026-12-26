//! DDL for a `*.ggr` release file.

pub const DDL: &str = r#"
CREATE TABLE meta (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
CREATE TABLE authority (
    id INTEGER PRIMARY KEY,
    key TEXT NOT NULL UNIQUE CHECK (key GLOB '[a-z_]*' AND key NOT GLOB '*[^a-z0-9_]*'),
    name TEXT NOT NULL CHECK (length(trim(name)) > 0)
);
CREATE TABLE area_type (
    id INTEGER PRIMARY KEY,
    key TEXT NOT NULL UNIQUE CHECK (key GLOB '[a-z_]*' AND key NOT GLOB '*[^a-z0-9_]*'),
    rank INTEGER NOT NULL UNIQUE CHECK (rank > 0),
    requires_geometry INTEGER CHECK (requires_geometry IS NULL OR requires_geometry IN (0, 1))
);
CREATE TABLE policy (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    requires_geometry INTEGER NOT NULL CHECK (requires_geometry IN (0, 1))
);
CREATE TABLE source (
    id INTEGER PRIMARY KEY,
    source_key TEXT NOT NULL UNIQUE,
    provider TEXT NOT NULL,
    license TEXT NOT NULL,
    attribution TEXT
);
CREATE TABLE source_release (
    id INTEGER PRIMARY KEY,
    source_id INTEGER NOT NULL REFERENCES source(id),
    release_key TEXT NOT NULL,
    source_date TEXT,
    UNIQUE (source_id, release_key)
);
CREATE TABLE artifact (
    id INTEGER PRIMARY KEY,
    source_release_id INTEGER NOT NULL REFERENCES source_release(id),
    logical_name TEXT NOT NULL UNIQUE,
    format TEXT NOT NULL,
    url TEXT,
    operator_supplied INTEGER NOT NULL CHECK (operator_supplied IN (0, 1)),
    expected_sha256 TEXT NOT NULL,
    expected_bytes INTEGER NOT NULL CHECK (expected_bytes >= 1),
    required INTEGER NOT NULL CHECK (required IN (0, 1)),
    members TEXT NOT NULL CHECK (json_valid(members)),
    cache_key TEXT,
    observed_sha256 TEXT,
    observed_bytes INTEGER,
    origin TEXT,
    CHECK (
        (observed_sha256 IS NULL AND observed_bytes IS NULL AND origin IS NULL)
        OR (observed_sha256 IS NOT NULL AND observed_bytes IS NOT NULL AND origin IS NOT NULL)
    ),
    CHECK (observed_sha256 IS NULL OR observed_sha256 = expected_sha256),
    CHECK (observed_bytes IS NULL OR observed_bytes = expected_bytes)
);
CREATE TABLE area (
    id INTEGER PRIMARY KEY,
    area_key TEXT NOT NULL UNIQUE,
    authority_id INTEGER NOT NULL REFERENCES authority(id),
    area_type_id INTEGER NOT NULL REFERENCES area_type(id),
    code TEXT NOT NULL CHECK (length(trim(code)) > 0),
    official_name TEXT,
    centroid_lon REAL,
    centroid_lat REAL,
    centroid_given INTEGER NOT NULL CHECK (centroid_given IN (0, 1)),
    attributes TEXT NOT NULL CHECK (json_valid(attributes) AND json_type(attributes) = 'object'),
    retired_at TEXT,
    successor_area_key TEXT,
    UNIQUE (authority_id, area_type_id, code),
    CHECK (successor_area_key IS NULL OR successor_area_key <> area_key)
);
CREATE TABLE area_name (
    id INTEGER PRIMARY KEY,
    area_id INTEGER NOT NULL REFERENCES area(id),
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    kind TEXT NOT NULL CHECK (kind IN ('official', 'alias', 'mailing', 'abbreviation')),
    locale TEXT,
    name_norm TEXT NOT NULL,
    trigram_count INTEGER NOT NULL
);
CREATE UNIQUE INDEX area_name_locale ON area_name (area_id, kind, name, locale) WHERE locale IS NOT NULL;
CREATE UNIQUE INDEX area_name_null_locale ON area_name (area_id, kind, name) WHERE locale IS NULL;
CREATE INDEX area_name_norm ON area_name (name_norm);
CREATE TABLE name_trigram (
    trigram TEXT NOT NULL,
    name_id INTEGER NOT NULL REFERENCES area_name(id),
    PRIMARY KEY (trigram, name_id)
) WITHOUT ROWID;
CREATE TABLE area_code (
    area_id INTEGER NOT NULL REFERENCES area(id),
    code_type TEXT NOT NULL CHECK (code_type GLOB '[a-z_]*' AND code_type NOT GLOB '*[^a-z0-9_]*'),
    code_value TEXT NOT NULL CHECK (length(trim(code_value)) > 0),
    UNIQUE (area_id, code_type, code_value)
);
CREATE INDEX area_code_lookup ON area_code (code_type, code_value);
CREATE TABLE boundary (
    area_id INTEGER NOT NULL REFERENCES area(id),
    display_tier INTEGER NOT NULL CHECK (display_tier BETWEEN 0 AND 20),
    source_release_id INTEGER NOT NULL REFERENCES source_release(id),
    geom BLOB NOT NULL,
    display_geom BLOB NOT NULL,
    repaired INTEGER NOT NULL CHECK (repaired IN (0, 1)),
    area_m2 REAL NOT NULL,
    valid_from TEXT,
    valid_to TEXT,
    source_properties TEXT NOT NULL CHECK (json_valid(source_properties) AND json_type(source_properties) = 'object'),
    PRIMARY KEY (area_id, display_tier),
    CHECK (valid_from IS NULL OR (valid_from GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]' AND date(valid_from) IS NOT NULL AND date(valid_from) = valid_from)),
    CHECK (valid_to IS NULL OR (valid_to GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]' AND date(valid_to) IS NOT NULL AND date(valid_to) = valid_to)),
    CHECK (valid_from IS NULL OR valid_to IS NULL OR valid_from <= valid_to)
);
CREATE VIRTUAL TABLE boundary_rtree USING rtree(id, min_x, max_x, min_y, max_y);
CREATE VIRTUAL TABLE centroid_rtree USING rtree(id, min_x, max_x, min_y, max_y);
CREATE TABLE relation (
    parent_area_id INTEGER NOT NULL REFERENCES area(id),
    child_area_id INTEGER NOT NULL REFERENCES area(id),
    relation_type TEXT NOT NULL CHECK (relation_type IN ('contains', 'mostly_contains', 'overlaps')),
    intersection_area_m2 REAL,
    parent_coverage REAL,
    child_coverage REAL,
    PRIMARY KEY (parent_area_id, child_area_id),
    CHECK (parent_area_id <> child_area_id),
    CHECK (
        (intersection_area_m2 IS NULL AND parent_coverage IS NULL AND child_coverage IS NULL)
        OR (intersection_area_m2 IS NOT NULL AND parent_coverage IS NOT NULL AND child_coverage IS NOT NULL)
    ),
    CHECK (intersection_area_m2 IS NULL OR intersection_area_m2 > 0),
    CHECK (parent_coverage IS NULL OR (parent_coverage >= 0 AND parent_coverage <= 1)),
    CHECK (child_coverage IS NULL OR (child_coverage >= 0 AND child_coverage <= 1))
);
CREATE INDEX relation_child ON relation (child_area_id, relation_type, parent_area_id);
"#;
