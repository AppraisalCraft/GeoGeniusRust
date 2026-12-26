//! The US cities and ZIP codes of SimpleMaps.
//!
//! Two comma-delimited files, `uscities` and `uszips`, that repeat the whole hierarchy in every
//! row. Counties and states are only columns there, so they are derived from the rows. The files
//! have centroids and no boundaries, so relations are read from the FIPS columns and none are
//! measured.

pub mod fips;
mod rows;
mod validation;

use super::delimited::stage_delimited;
use super::{
    ArtifactRead, Emit, Normalized, Provider, ProviderError, Relations, StageContext, StagedRow,
};
use crate::manifest::{Artifact, Manifest};
use crate::writer::AssertedRelation;
use serde_json::{Map, Value};

const NON_CENSUS_TYPE: &str = "non_census_state_area_type";

/// The provider `simplemaps`. No option is required.
///
/// The six codes that only the USPS defines (`AA`, `AE`, `AP`, `FM`, `MH` and `PW`) are of the
/// area type `state`, like other states. When those need a boundary, the option
/// `non_census_state_area_type` names another declared type for the six.
pub struct SimpleMapsProvider;

impl Provider for SimpleMapsProvider {
    fn validate_options(&self, options: &Map<String, Value>) -> Result<(), String> {
        non_census_type(options).map(drop)
    }

    fn validate_manifest(&self, manifest: &Manifest) -> Result<(), String> {
        let key = non_census_type(manifest.options())?;
        let declared = manifest.area_types().iter().find(|kind| kind.key == key);
        match declared {
            None => Err(format!(
                "{NON_CENSUS_TYPE} {key:?} must name an entry in area_types"
            )),
            Some(kind) if kind.requires_geometry == Some(true) => Err(format!(
                "{NON_CENSUS_TYPE} {key:?} must have requires_geometry false"
            )),
            Some(_) => Ok(()),
        }
    }

    fn stage(
        &self,
        _: &Manifest,
        artifact: &Artifact,
        source: &mut dyn ArtifactRead,
        emit: &mut dyn Emit,
        ctx: &StageContext<'_>,
    ) -> Result<(), ProviderError> {
        stage_delimited(artifact, source, b',', &|_| Ok(None), emit, ctx)
    }

    fn normalize(&self, manifest: &Manifest, row: &StagedRow) -> Result<Normalized, ProviderError> {
        let areas = rows::areas(row, non_census_type(manifest.options())?)?;
        Ok(Normalized::Many(areas))
    }

    fn relations(&self, _: &Manifest) -> Relations {
        Relations::None
    }

    fn asserted_relations(&self, manifest: &Manifest, row: &StagedRow) -> Vec<AssertedRelation> {
        non_census_type(manifest.options())
            .map(|area_type| rows::relations(row, area_type))
            .unwrap_or_default()
    }
}

fn non_census_type(options: &Map<String, Value>) -> Result<&str, String> {
    match options.get(NON_CENSUS_TYPE) {
        None => Ok("state"),
        Some(Value::String(key)) if !key.trim().is_empty() => Ok(key),
        Some(other) => Err(format!(
            "{NON_CENSUS_TYPE} must be a non-blank string, got: {other}"
        )),
    }
}
