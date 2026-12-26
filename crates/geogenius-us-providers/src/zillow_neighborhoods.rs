use crate::fields::Fields;
use geo_types::Geometry;
use geogenius::manifest::{Artifact, Manifest};
use geogenius::provider::{
    ArtifactRead, Emit, Normalized, Provider, ProviderError, StageContext, StagedRow,
};

/// The neighborhood boundaries that Zillow published.
pub struct ZillowNeighborhoods;

impl Provider for ZillowNeighborhoods {
    fn stage(
        &self,
        _: &Manifest,
        artifact: &Artifact,
        source: &mut dyn ArtifactRead,
        emit: &mut dyn Emit,
        ctx: &StageContext<'_>,
    ) -> Result<(), ProviderError> {
        crate::stage("Zillow neighborhood", artifact, source, emit, ctx)
    }

    fn normalize(&self, _: &Manifest, row: &StagedRow) -> Result<Normalized, ProviderError> {
        let fields = Fields {
            kind: "neighborhood",
            row,
        };
        let code = fields.digits("RegionID", None)?;
        let name = fields.required("Name")?;
        let codes = [
            ("region_id", Some(code.clone())),
            ("usps_state", Some(fields.usps_state("State")?)),
            ("county", fields.optional("County")),
            ("city", Some(fields.required("City")?)),
        ];
        match &row.geometry {
            None => return Err("neighborhood row is missing geometry".into()),
            Some(Geometry::Polygon(_) | Geometry::MultiPolygon(_)) => {}
            Some(_) => {
                return Err("neighborhood geometry must be a polygon or multipolygon".into());
            }
        }
        let area = fields.area("zillow", "neighborhood", code, name, codes);
        Ok(Normalized::One(Box::new(area)))
    }
}
