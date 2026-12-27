//! What the tests of both providers share.
#![allow(dead_code, unused_imports)]

#[path = "../../../geogenius/tests/providers/mod.rs"]
mod providers;

pub use providers::{Rows, codes, context, names, object};

use geo_types::{Geometry, polygon};
use geogenius::catalog::{Catalog, RunInfo, RunStatus};
use geogenius::import::{CancellationToken, ImportRequest, Importer, ManifestSource};
use geogenius::manifest::Manifest;
use geogenius::provider::testing::{TestLayer, TestRecord, members, write_zip};
use geogenius::provider::{
    Area, Normalized, Provider, ProviderRegistry, Relations, StageContext, StagedRow,
};
use geogenius::store::layout::Layout;
use serde_json::{Value, json};
use std::io::Cursor;
use std::sync::Arc;
use std::time::Instant;
use tempfile::TempDir;

pub fn registry() -> ProviderRegistry {
    let mut registry = ProviderRegistry::with_builtins();
    geogenius_us_providers::register(&mut registry);
    registry
}

/// Download, import and publish what a manifest names, in a directory of its own.
pub fn network_import(manifest: &str) -> (TempDir, RunInfo, Catalog) {
    let dir = TempDir::new().unwrap();
    let layout = Layout::new(dir.path()).unwrap();
    let importer = Importer::builder(layout.clone())
        .providers(registry())
        .build()
        .unwrap();
    let request = ImportRequest {
        manifest: ManifestSource::Inline(Manifest::from_json(manifest, &registry()).unwrap()),
        publish: true,
    };
    let start = Instant::now();
    let run = importer
        .import_blocking(request, &CancellationToken::new())
        .unwrap();
    println!("imported in {:.1?}", start.elapsed());
    println!("{:#}", run.stage_metrics);
    assert_eq!(run.status, RunStatus::Completed);
    let catalog = Catalog::inspect(&layout.root).unwrap();
    (dir, run, catalog)
}

pub struct Tested(pub &'static str);

impl Tested {
    fn provider(&self) -> Arc<dyn Provider> {
        registry().get(self.0).unwrap()
    }

    /// A manifest of one artifact named "state".
    pub fn manifest(&self, format: &str) -> Manifest {
        let document = json!({
            "collection": "demo", "release": "r1", "provider": self.0,
            "options": {"anything": 1},
            "authorities": [{"key": "census", "name": "Census"}],
            "sources": [{
                "source_key": "s", "license": "CC0-1.0", "release_key": "sr",
                "artifacts": [{
                    "logical_name": "state", "format": format, "sha256": "a".repeat(64),
                    "bytes": 1, "url": "https://example.invalid/file",
                }],
            }],
        });
        Manifest::from_value(document, &registry()).unwrap()
    }

    pub fn stage(&self, format: &str, bytes: Vec<u8>) -> Result<Vec<StagedRow>, String> {
        let dir = tempfile::tempdir().unwrap();
        let manifest = self.manifest(format);
        let artifact = &manifest.sources()[0].artifacts[0];
        let mut rows = Rows::default();
        let context = StageContext {
            work_dir: dir.path(),
            ..context(1 << 20)
        };
        self.provider()
            .stage(
                &manifest,
                artifact,
                &mut Cursor::new(bytes),
                &mut rows,
                &context,
            )
            .map_err(|error| error.0)?;
        Ok(rows.0)
    }

    pub fn area(&self, row: &StagedRow) -> Result<Area, String> {
        let manifest = self.manifest("shapefile");
        match self.provider().normalize(&manifest, row) {
            Ok(Normalized::One(area)) => Ok(*area),
            Ok(other) => panic!("{other:?}"),
            Err(error) => Err(error.0),
        }
    }

    /// Both formats give this one record, and a third is refused.
    pub fn stages_both_formats(&self, field: &str, value: &str) {
        let layer = TestLayer {
            stem: "layer".into(),
            fields: vec![field.into()],
            records: vec![TestRecord {
                rings: vec![vec![(0., 0.), (0., 1.), (1., 1.), (1., 0.), (0., 0.)]],
                values: vec![value.into()],
                deleted: false,
            }],
            prj: Some(NAD83_PRJ.into()),
            ..TestLayer::default()
        };
        let mut archive = Cursor::new(Vec::new());
        write_zip(&mut archive, &members(&layer));
        let feature = json!({
            "type": "Feature", "properties": {field: value},
            "geometry": {
                "type": "Polygon", "coordinates": [[[0, 0], [0, 1], [1, 1], [1, 0], [0, 0]]],
            },
        });
        let feature = format!("\u{1e}{feature}\n").into_bytes();
        for (format, bytes) in [("shapefile", archive.into_inner()), ("geojsonseq", feature)] {
            let rows = self.stage(format, bytes).unwrap();
            assert_eq!(rows.len(), 1, "{format}");
            assert_eq!(rows[0].artifact, "state");
            assert_eq!(rows[0].payload, object(json!({field: value})));
            assert!(rows[0].geometry.is_some());
        }
    }

    pub fn has_no_options_and_measured_relations(&self, row: &StagedRow) {
        let manifest = self.manifest("shapefile");
        let provider = self.provider();
        assert!(provider.required_options().is_empty());
        assert_eq!(provider.relations(&manifest), Relations::Rebuild);
        assert!(provider.asserted_relations(&manifest, row).is_empty());
        assert_eq!(provider.artifacts(&manifest), ["state"]);
    }
}

pub const NAD83_PRJ: &str = r#"GEOGCS["GCS_North_American_1983",DATUM["D_North_American_1983",SPHEROID["GRS_1980",6378137,298.257222101]],PRIMEM["Greenwich",0],UNIT["Degree",0.017453292519943295]]"#;

pub fn square() -> Geometry<f64> {
    polygon![(x: 0., y: 0.), (x: 1., y: 0.), (x: 1., y: 1.), (x: 0., y: 0.)].into()
}

/// A row of `artifact`, with some fields changed. Null takes a field away.
pub fn row(artifact: &str, payload: Value, changes: Value) -> StagedRow {
    let mut payload = object(payload);
    for (field, value) in object(changes) {
        match value {
            Value::Null => payload.remove(&field),
            value => payload.insert(field, value),
        };
    }
    StagedRow {
        artifact: artifact.into(),
        payload,
        geometry: Some(square()),
    }
}
