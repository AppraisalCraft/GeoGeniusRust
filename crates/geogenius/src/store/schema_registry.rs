//! DDL for `registry.db`.

pub const DDL: &str = r#"
CREATE TABLE IF NOT EXISTS collection (
    key TEXT PRIMARY KEY NOT NULL CHECK (key GLOB '[a-z_]*' AND key NOT GLOB '*[^a-z0-9_]*'),
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    description TEXT,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS source_def (
    collection_key TEXT NOT NULL REFERENCES collection(key),
    source_key TEXT NOT NULL,
    provider TEXT NOT NULL,
    license TEXT NOT NULL,
    PRIMARY KEY (collection_key, source_key)
);
CREATE TABLE IF NOT EXISTS source_release_def (
    collection_key TEXT NOT NULL,
    source_key TEXT NOT NULL,
    release_key TEXT NOT NULL,
    source_date TEXT,
    PRIMARY KEY (collection_key, source_key, release_key),
    FOREIGN KEY (collection_key, source_key) REFERENCES source_def(collection_key, source_key)
);
CREATE TABLE IF NOT EXISTS artifact_def (
    collection_key TEXT NOT NULL,
    source_key TEXT NOT NULL,
    release_key TEXT NOT NULL,
    logical_name TEXT NOT NULL,
    definition TEXT NOT NULL CHECK (json_valid(definition) AND json_type(definition) = 'object'),
    PRIMARY KEY (collection_key, source_key, release_key, logical_name),
    FOREIGN KEY (collection_key, source_key, release_key)
        REFERENCES source_release_def(collection_key, source_key, release_key)
);
CREATE TABLE IF NOT EXISTS release (
    id TEXT PRIMARY KEY NOT NULL,
    collection_key TEXT NOT NULL REFERENCES collection(key),
    release_key TEXT NOT NULL,
    status TEXT NOT NULL,
    manifest TEXT NOT NULL,
    manifest_sha256 TEXT NOT NULL,
    source_date TEXT,
    run_id TEXT,
    structural_digest TEXT,
    area_count INTEGER,
    boundary_count INTEGER,
    created_at TEXT NOT NULL,
    completed_at TEXT,
    retired_at TEXT,
    UNIQUE (collection_key, release_key)
);
CREATE TABLE IF NOT EXISTS import_run (
    id TEXT PRIMARY KEY NOT NULL,
    release_id TEXT NOT NULL REFERENCES release(id),
    attempt INTEGER NOT NULL,
    candidate_collection_key TEXT NOT NULL,
    candidate_release_key TEXT NOT NULL,
    status TEXT NOT NULL,
    manifest TEXT NOT NULL,
    manifest_sha256 TEXT NOT NULL,
    pid INTEGER,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    stage_metrics TEXT,
    progress TEXT,
    error TEXT,
    UNIQUE (release_id, attempt)
);
CREATE TABLE IF NOT EXISTS import_run_artifact (
    run_id TEXT NOT NULL REFERENCES import_run(id),
    logical_name TEXT NOT NULL,
    source_key TEXT NOT NULL,
    source_release_key TEXT NOT NULL,
    url TEXT,
    operator_supplied INTEGER NOT NULL,
    format TEXT NOT NULL,
    cache_key TEXT,
    required INTEGER NOT NULL,
    expected_sha256 TEXT NOT NULL,
    expected_bytes INTEGER NOT NULL,
    observed_sha256 TEXT,
    observed_bytes INTEGER,
    validated_at TEXT,
    origin TEXT,
    PRIMARY KEY (run_id, logical_name)
);
CREATE TABLE IF NOT EXISTS publication (
    collection_key TEXT PRIMARY KEY NOT NULL REFERENCES collection(key),
    release_id TEXT NOT NULL REFERENCES release(id),
    previous_release_id TEXT REFERENCES release(id),
    published_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS publication_event (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    collection_key TEXT NOT NULL,
    release_id TEXT NOT NULL,
    previous_release_id TEXT,
    kind TEXT NOT NULL,
    occurred_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS area_key_owner (
    area_key TEXT PRIMARY KEY NOT NULL,
    collection_key TEXT NOT NULL REFERENCES collection(key)
);
"#;
