//! What turns a source's files into areas.

mod capped;
pub mod delimited;
pub mod fields;
pub mod geojson;
mod geometry;
pub mod implied;
mod mapped;
pub mod prj;
mod quoted;
pub mod shapefile;
pub mod simplemaps;
#[cfg(feature = "test-support")]
pub mod testing;

use crate::keys::compose_area_key;
use crate::manifest::{Artifact, Manifest};
use crate::writer::{AssertedRelation, NameKind};
use geo_types::Geometry;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// One record of an artifact, as it was read.
#[derive(Clone, Debug, PartialEq)]
pub struct StagedRow {
    /// The artifact's logical name.
    pub artifact: String,
    pub payload: Map<String, Value>,
    pub geometry: Option<Geometry<f64>>,
}

/// One area, as a provider understood it.
#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    pub authority_key: String,
    pub area_type_key: String,
    pub code: String,
    /// Longitude, latitude.
    pub centroid: Option<(f64, f64)>,
    pub geometry: Option<Geometry<f64>>,
    pub names: Vec<Name>,
    pub codes: Vec<Code>,
    pub attributes: Map<String, Value>,
}

impl Area {
    /// `authority:type:code`.
    pub fn key(&self) -> String {
        compose_area_key(&self.authority_key, &self.area_type_key, &self.code)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Name {
    pub name: String,
    pub kind: NameKind,
    pub locale: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    pub code_type: String,
    pub code_value: String,
}

/// What a staged row turned out to be.
#[derive(Clone, Debug, PartialEq)]
pub enum Normalized {
    /// Nothing that belongs in the catalog.
    Skip,
    One(Box<Area>),
    Many(Vec<Area>),
}

/// Whether relations are measured from the boundaries of a release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relations {
    Rebuild,
    None,
}

/// Why a provider gave up.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ProviderError(pub String);

impl From<String> for ProviderError {
    fn from(reason: String) -> Self {
        ProviderError(reason)
    }
}

impl From<&str> for ProviderError {
    fn from(reason: &str) -> Self {
        ProviderError(reason.into())
    }
}

/// Where a provider puts the rows it reads.
pub trait Emit {
    fn emit(&mut self, rows: Vec<StagedRow>) -> std::result::Result<(), ProviderError>;
}

/// An open artifact.
pub trait ArtifactRead: std::io::Read + std::io::Seek + Send {}
impl<T: std::io::Read + std::io::Seek + Send> ArtifactRead for T {}

/// What reads a shapefile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShapefileMode {
    #[default]
    Native,
    /// The `ogr2ogr` program of GDAL, which can also reproject.
    Ogr2ogr,
}

/// What a provider may use while it reads one artifact.
pub struct StageContext<'a> {
    /// The run's own verified copy of the artifact.
    pub artifact_path: &'a Path,
    /// A directory for temporary files.
    pub work_dir: &'a Path,
    pub cancelled: &'a (dyn Fn() -> bool + Sync),
    pub shapefile_mode: ShapefileMode,
    pub max_feature_bytes: usize,
    pub max_extract_bytes: u64,
}

/// Reads the artifacts of a source and says what their records are. It writes nothing itself.
///
/// The three checks run when a manifest is loaded. Their errors name the option or field that
/// is wrong.
pub trait Provider: Send + Sync {
    /// Options that every manifest naming this provider must have.
    fn required_options(&self) -> &'static [&'static str] {
        &[]
    }

    fn validate_options(&self, _options: &Map<String, Value>) -> std::result::Result<(), String> {
        Ok(())
    }

    fn validate_manifest(&self, _manifest: &Manifest) -> std::result::Result<(), String> {
        Ok(())
    }

    /// The logical names of the artifacts to stage. Asked once per source, with the manifest
    /// narrowed to that source.
    fn artifacts(&self, manifest: &Manifest) -> Vec<String> {
        manifest
            .artifacts_in_order()
            .into_iter()
            .map(|(_, artifact)| artifact.logical_name.clone())
            .collect()
    }

    /// Read an artifact and emit its records in order.
    fn stage(
        &self,
        manifest: &Manifest,
        artifact: &Artifact,
        source: &mut dyn ArtifactRead,
        emit: &mut dyn Emit,
        ctx: &StageContext<'_>,
    ) -> std::result::Result<(), ProviderError>;

    /// Called from several threads at once.
    fn normalize(
        &self,
        manifest: &Manifest,
        row: &StagedRow,
    ) -> std::result::Result<Normalized, ProviderError>;

    /// A release's relations are measured when any of its providers asks for it.
    fn relations(&self, _manifest: &Manifest) -> Relations {
        Relations::Rebuild
    }

    /// Relations that the source itself states.
    fn asserted_relations(&self, _manifest: &Manifest, _row: &StagedRow) -> Vec<AssertedRelation> {
        Vec::new()
    }
}

/// The providers that a manifest can name.
#[derive(Clone, Default)]
pub struct ProviderRegistry {
    providers: BTreeMap<String, Arc<dyn Provider>>,
}

impl ProviderRegistry {
    /// A registry without any provider.
    pub fn new() -> Self {
        Self::default()
    }

    /// The providers that come with this library.
    pub fn with_builtins() -> Self {
        let mut registry = Self::new();
        registry.register("csv", Arc::new(delimited::CsvProvider));
        registry.register("geojson", Arc::new(geojson::GeoJsonProvider));
        registry.register("shapefile", Arc::new(shapefile::ShapefileProvider));
        registry.register("simplemaps", Arc::new(simplemaps::SimpleMapsProvider));
        registry
    }

    /// Add a provider, in place of any that has the name already.
    pub fn register(&mut self, name: &str, provider: Arc<dyn Provider>) {
        self.providers.insert(name.into(), provider);
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Provider>> {
        self.providers.get(name).cloned()
    }

    /// Sorted.
    pub fn names(&self) -> Vec<String> {
        self.providers.keys().cloned().collect()
    }

    pub(crate) fn known(&self, name: &str) -> std::result::Result<Arc<dyn Provider>, String> {
        self.get(name).ok_or_else(|| {
            format!(
                "provider {name:?} is not a known provider; known providers are {}",
                self.names().join(", ")
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Labelled(&'static [&'static str]);

    impl Provider for Labelled {
        fn required_options(&self) -> &'static [&'static str] {
            self.0
        }

        fn stage(
            &self,
            _: &Manifest,
            _: &Artifact,
            _: &mut dyn ArtifactRead,
            _: &mut dyn Emit,
            _: &StageContext<'_>,
        ) -> std::result::Result<(), ProviderError> {
            Ok(())
        }

        fn normalize(
            &self,
            _: &Manifest,
            _: &StagedRow,
        ) -> std::result::Result<Normalized, ProviderError> {
            Ok(Normalized::Skip)
        }
    }

    #[test]
    fn area_key_composes() {
        let area = Area {
            authority_key: "census".into(),
            area_type_key: "county".into(),
            code: "06075".into(),
            centroid: None,
            geometry: None,
            names: Vec::new(),
            codes: Vec::new(),
            attributes: Map::new(),
        };
        assert_eq!(area.key(), "census:county:06075");
    }

    #[test]
    fn later_registration_replaces_a_builtin() {
        let mut registry = ProviderRegistry::with_builtins();
        registry.register("geojson", Arc::new(Labelled(&["first"])));
        registry.register("geojson", Arc::new(Labelled(&["second"])));
        let found = registry.get("geojson").unwrap();
        assert_eq!(found.required_options(), ["second"]);
        let named = registry.names();
        assert_eq!(named.iter().filter(|name| *name == "geojson").count(), 1);
        assert!(registry.get("nope").is_none());
    }
}
