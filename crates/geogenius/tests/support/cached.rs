//! Not part of `support`, because a build that only reads has no cache.

use geogenius::artifact::{Cache, DirCache};
use geogenius::store::layout::Layout;
use serde_json::{Value, json};
use tempfile::NamedTempFile;

/// Put a file in the cache and describe it as an artifact that an operator supplies.
pub fn cached_artifact(layout: &Layout, name: &str, format: &str, bytes: &[u8]) -> Value {
    let incoming = NamedTempFile::new().unwrap();
    std::fs::write(incoming.path(), bytes).unwrap();
    let cache = DirCache::new(layout.cache.clone());
    let added = cache.add(incoming.path(), &|| false).unwrap();
    json!({
        "logical_name": name, "format": format, "operator_supplied": true,
        "sha256": added.sha256, "bytes": added.bytes,
    })
}
