use crate::fields::Fields;
use geogenius::manifest::{Artifact, Manifest};
use geogenius::provider::{
    Area, ArtifactRead, Emit, Normalized, Provider, ProviderError, StageContext, StagedRow,
};

/// States, counties, places and ZIP code tabulation areas of the Census Bureau's TIGER files.
///
/// An artifact's logical name says what it holds: `state`, `county`, `zcta`, or `place_` and the
/// two digits of a state. A state's code is its postal code, as in the `simplemaps` provider, so
/// that both sources describe the same area.
pub struct CensusTiger;

impl Provider for CensusTiger {
    fn stage(
        &self,
        _: &Manifest,
        artifact: &Artifact,
        source: &mut dyn ArtifactRead,
        emit: &mut dyn Emit,
        ctx: &StageContext<'_>,
    ) -> Result<(), ProviderError> {
        crate::stage("Census TIGER", artifact, source, emit, ctx)
    }

    fn normalize(&self, _: &Manifest, row: &StagedRow) -> Result<Normalized, ProviderError> {
        let area = match row.artifact.as_str() {
            "state" => state(row),
            "county" => county(row),
            "zcta" => zcta(row),
            name => match name.strip_prefix("place_") {
                Some(state) if state.chars().count() == 2 => place(row, state),
                _ => Err(format!("unknown Census TIGER artifact: {name:?}")),
            },
        };
        Ok(Normalized::One(Box::new(area?)))
    }
}

fn state(row: &StagedRow) -> Result<Area, String> {
    let fields = Fields { kind: "state", row };
    let code = fields.usps_state("STUSPS")?;
    let fips = fields.digits("STATEFP", Some(2))?;
    let geoid = fields.digits("GEOID", Some(2))?;
    fields.equal("GEOID", &geoid, "STATEFP", &fips)?;
    let codes = [
        ("state_fips", Some(fips)),
        ("geoid", Some(geoid)),
        ("ansi_state", fields.optional("STATENS")),
        ("usps_state", Some(code.clone())),
    ];
    let name = fields.required("NAME")?;
    Ok(fields.area("census", "state", code, name, codes))
}

fn county(row: &StagedRow) -> Result<Area, String> {
    let fields = Fields {
        kind: "county",
        row,
    };
    let state = fields.digits("STATEFP", Some(2))?;
    let county = fields.digits("COUNTYFP", Some(3))?;
    let geoid = fields.digits("GEOID", Some(5))?;
    fields.equal("GEOID", &geoid, "STATEFP+COUNTYFP", &(state + &county))?;
    let codes = [
        ("county_fips", Some(geoid.clone())),
        ("county_ns", fields.optional("COUNTYNS")),
    ];
    let name = fields.required("NAMELSAD")?;
    Ok(fields.area("census", "county", geoid, name, codes))
}

fn place(row: &StagedRow, artifact_state: &str) -> Result<Area, String> {
    let fields = Fields { kind: "place", row };
    let state = fields.digits("STATEFP", Some(2))?;
    let place = fields.digits("PLACEFP", Some(5))?;
    let geoid = fields.digits("GEOID", Some(7))?;
    fields.equal("artifact state", artifact_state, "STATEFP", &state)?;
    fields.equal("GEOID", &geoid, "STATEFP+PLACEFP", &(state + &place))?;
    let class = fields.required("CLASSFP")?;
    let feature = fields.required("MTFCC")?;
    let area_type = match (feature.as_str(), class.as_str()) {
        ("G4110", "C1" | "C2" | "C5" | "C6" | "C7" | "C8" | "C9") => "place",
        ("G4210", "M2" | "U1" | "U2" | "U5") => "cdp",
        _ => {
            return Err(format!(
                "place CLASSFP {class:?} and MTFCC {feature:?} do not identify a supported \
                 incorporated place or CDP"
            ));
        }
    };
    let codes = [
        ("place_fips", Some(geoid.clone())),
        ("place_ns", fields.optional("PLACENS")),
    ];
    let name = fields.required("NAME")?;
    Ok(fields.area("census", area_type, geoid, name, codes))
}

fn zcta(row: &StagedRow) -> Result<Area, String> {
    let fields = Fields { kind: "zcta", row };
    let code = fields.digits("ZCTA5CE20", Some(5))?;
    let geoid = fields.digits("GEOID20", Some(5))?;
    fields.equal("GEOID20", &geoid, "ZCTA5CE20", &code)?;
    let codes = [("zcta5", Some(code.clone())), ("geoid", Some(geoid))];
    Ok(fields.area("census", "zcta", code.clone(), code, codes))
}
