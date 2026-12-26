//! Load tier A golden cases from `conformance/golden/`.

use serde::de::DeserializeOwned;
use std::path::PathBuf;

pub fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/golden")
}

pub fn load<T: DeserializeOwned>(file: &str) -> Vec<T> {
    let path = golden_dir().join(file);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("parse {}: {error}", path.display()))
}

#[derive(Debug, serde::Deserialize)]
pub struct CaseHead {
    pub id: String,
    pub source: String,
    pub expected: serde_json::Value,
}
