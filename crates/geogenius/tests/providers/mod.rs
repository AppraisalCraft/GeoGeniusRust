//! What the tests of the providers share.
#![allow(dead_code)]

use geogenius::manifest::Manifest;
use geogenius::provider::{
    Area, Emit, Normalized, Provider, ProviderError, ProviderRegistry, ShapefileMode, StageContext,
    StagedRow,
};
use geogenius::writer::NameKind;
use serde_json::{Map, Value, json};
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

pub fn object(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

/// A manifest of one artifact named "file".
pub fn try_manifest(
    provider: &str,
    format: &str,
    options: Value,
    authorities: &[&str],
) -> geogenius::Result<Manifest> {
    let authorities: Vec<_> = authorities
        .iter()
        .map(|key| json!({"key": key, "name": key}))
        .collect();
    let document = json!({
        "collection": "demo", "release": "r1", "provider": provider, "options": options,
        "authorities": authorities,
        "sources": [{
            "source_key": "s", "license": "CC0-1.0", "release_key": "sr",
            "artifacts": [{
                "logical_name": "file", "format": format, "sha256": "a".repeat(64), "bytes": 1,
                "url": "https://example.invalid/file",
            }],
        }],
    });
    Manifest::from_value(document, &ProviderRegistry::with_builtins())
}

pub fn manifest(provider: &str, format: &str, options: Value) -> Manifest {
    try_manifest(provider, format, options, &["census"]).unwrap()
}

pub fn provider(manifest: &Manifest) -> Arc<dyn Provider> {
    ProviderRegistry::with_builtins()
        .get(manifest.provider())
        .unwrap()
}

#[derive(Default)]
pub struct Rows(pub Vec<StagedRow>);

impl Emit for Rows {
    fn emit(&mut self, rows: Vec<StagedRow>) -> Result<(), ProviderError> {
        self.0.extend(rows);
        Ok(())
    }
}

pub fn context(max_feature_bytes: usize) -> StageContext<'static> {
    StageContext {
        artifact_path: Path::new("unused"),
        work_dir: Path::new("unused"),
        cancelled: &|| false,
        shapefile_mode: ShapefileMode::Native,
        max_feature_bytes,
        max_extract_bytes: 1 << 30,
    }
}

/// The rows of a file with these bytes, or the provider's error.
pub fn stage(manifest: &Manifest, bytes: impl AsRef<[u8]>) -> Result<Vec<StagedRow>, String> {
    stage_within(manifest, bytes, 1 << 20)
}

pub fn stage_within(
    manifest: &Manifest,
    bytes: impl AsRef<[u8]>,
    max_feature_bytes: usize,
) -> Result<Vec<StagedRow>, String> {
    let mut rows = Rows::default();
    let artifact = &manifest.sources()[0].artifacts[0];
    provider(manifest)
        .stage(
            manifest,
            artifact,
            &mut Cursor::new(bytes.as_ref()),
            &mut rows,
            &context(max_feature_bytes),
        )
        .map_err(|error| error.to_string())?;
    Ok(rows.0)
}

pub fn row(payload: Value) -> StagedRow {
    StagedRow {
        artifact: "file".into(),
        payload: object(payload),
        geometry: None,
    }
}

/// The areas of a row. None when it is skipped.
pub fn areas(manifest: &Manifest, row: &StagedRow) -> Result<Vec<Area>, String> {
    match provider(manifest).normalize(manifest, row) {
        Ok(Normalized::Skip) => Ok(Vec::new()),
        Ok(Normalized::One(area)) => Ok(vec![*area]),
        Ok(Normalized::Many(areas)) => Ok(areas),
        Err(error) => Err(error.to_string()),
    }
}

pub fn names(area: &Area) -> Vec<(&str, NameKind)> {
    area.names
        .iter()
        .map(|name| (name.name.as_str(), name.kind))
        .collect()
}

pub fn codes(area: &Area) -> Vec<(&str, &str)> {
    area.codes
        .iter()
        .map(|code| (code.code_type.as_str(), code.code_value.as_str()))
        .collect()
}

/// Parent, child and type of each relation that a row asserts.
pub fn asserted(manifest: &Manifest, row: &StagedRow) -> Vec<(String, String, &'static str)> {
    provider(manifest)
        .asserted_relations(manifest, row)
        .into_iter()
        .map(|edge| {
            (
                edge.parent_area_key,
                edge.child_area_key,
                edge.relation_type.as_str(),
            )
        })
        .collect()
}
