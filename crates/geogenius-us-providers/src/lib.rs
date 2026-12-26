//! Providers for two US sources whose rules do not belong in the library itself: the TIGER files
//! of the Census Bureau and the neighborhoods of Zillow.

mod census_tiger;
mod fields;
mod zillow_neighborhoods;

pub use census_tiger::CensusTiger;
pub use zillow_neighborhoods::ZillowNeighborhoods;

use geogenius::manifest::Artifact;
use geogenius::provider::geojson::stage_geojson_seq;
use geogenius::provider::shapefile::stage_shapefile;
use geogenius::provider::{ArtifactRead, Emit, ProviderError, ProviderRegistry, StageContext};
use std::sync::Arc;

/// Add both, as `census_tiger` and `zillow_neighborhoods`.
pub fn register(registry: &mut ProviderRegistry) {
    registry.register("census_tiger", Arc::new(CensusTiger));
    registry.register("zillow_neighborhoods", Arc::new(ZillowNeighborhoods));
}

/// Stage either of the two formats. `source_name` is what an error calls the source.
fn stage(
    source_name: &str,
    artifact: &Artifact,
    source: &mut dyn ArtifactRead,
    emit: &mut dyn Emit,
    ctx: &StageContext<'_>,
) -> Result<(), ProviderError> {
    match artifact.format.as_str() {
        "shapefile" => stage_shapefile(artifact, source, emit, ctx),
        "geojsonseq" => stage_geojson_seq(artifact, source, emit, ctx),
        other => Err(ProviderError(format!(
            "unsupported {source_name} artifact format: {other:?}"
        ))),
    }
}
