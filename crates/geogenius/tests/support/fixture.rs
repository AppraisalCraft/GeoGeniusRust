//! Releases built the way a host builds them: through a catalog's runs. No licensed data.

use super::fixtures::{rect, source, source_ref};
use geo_types::{Geometry, MultiPolygon};
use geogenius::Result;
use geogenius::catalog::{Candidate, Catalog, Finished, RunGuard, RunStatus};
use geogenius::geom::overlay::RelationType;
use geogenius::writer::{
    AreaInput, AreaTypeDecl, ArtifactObservation, ArtifactOrigin, AssertedRelation, AuthorityDecl,
    BoundaryInput, CodeInput, FinalizedRelease, NameInput, NameKind, ReleaseWriter, SourceInput,
};
use serde_json::json;
use sha2::{Digest, Sha256};

/// The contents of one release.
#[derive(Clone)]
pub struct Spec {
    /// The authority the helpers below give to every area.
    pub authority: String,
    /// The collection's policy, on top of each type's own.
    pub requires_geometry: bool,
    pub authorities: Vec<AuthorityDecl>,
    pub types: Vec<AreaTypeDecl>,
    pub sources: Vec<SourceInput>,
    pub areas: Vec<AreaInput>,
    pub names: Vec<NameInput>,
    pub codes: Vec<CodeInput>,
    pub boundaries: Vec<BoundaryInput>,
    pub asserted: Vec<AssertedRelation>,
    /// Area key, time, successor.
    pub retired: Vec<(String, String, Option<String>)>,
    pub measure_relations: bool,
}

impl Spec {
    pub fn empty() -> Spec {
        let kind = |key: &str, rank, requires_geometry| AreaTypeDecl {
            key: key.into(),
            rank,
            requires_geometry: Some(requires_geometry),
        };
        Spec {
            authority: "census".into(),
            requires_geometry: false,
            authorities: vec![AuthorityDecl {
                key: "census".into(),
                name: "Census".into(),
            }],
            types: vec![
                kind("state", 10, true),
                kind("county", 20, true),
                kind("place", 30, true),
                kind("zip", 40, false),
            ],
            sources: vec![source()],
            areas: Vec::new(),
            names: Vec::new(),
            codes: Vec::new(),
            boundaries: Vec::new(),
            asserted: Vec::new(),
            retired: Vec::new(),
            measure_relations: false,
        }
    }

    fn key(&self, area: &str) -> String {
        format!("{}:{area}", self.authority)
    }

    pub fn area(&mut self, area_type: &str, code: &str, name: &str) -> &mut AreaInput {
        self.name(area_type, code, name, NameKind::Official);
        self.unnamed(area_type, code)
    }

    pub fn unnamed(&mut self, area_type: &str, code: &str) -> &mut AreaInput {
        self.areas.push(AreaInput {
            authority_key: self.authority.clone(),
            area_type_key: area_type.into(),
            code: code.into(),
            centroid: None,
            attributes: serde_json::Map::new(),
        });
        self.areas.last_mut().unwrap()
    }

    pub fn shape(&mut self, area_type: &str, code: &str, name: &str, geometry: Geometry<f64>) {
        self.area(area_type, code, name);
        self.boundaries.push(BoundaryInput {
            area_key: self.key(&format!("{area_type}:{code}")),
            geometry,
            source: source_ref(),
            valid_from: None,
            valid_to: None,
            source_properties: serde_json::Map::new(),
        });
    }

    pub fn name(&mut self, area_type: &str, code: &str, name: &str, kind: NameKind) {
        self.names.push(NameInput {
            area_key: self.key(&format!("{area_type}:{code}")),
            name: name.into(),
            kind,
            locale: None,
        });
    }

    /// An asserted relation between two areas given as `type:code`.
    pub fn relate(&mut self, parent: &str, child: &str, relation_type: RelationType) {
        self.asserted.push(AssertedRelation {
            parent_area_key: self.key(parent),
            child_area_key: self.key(child),
            relation_type,
        });
    }

    pub fn retire(&mut self, area: &str) {
        self.retired
            .push((self.key(area), "2025-01-01T00:00:00Z".into(), None));
    }

    pub fn code(&mut self, area_type: &str, code: &str, code_type: &str, value: &str) {
        self.codes.push(CodeInput {
            area_key: self.key(&format!("{area_type}:{code}")),
            code_type: code_type.into(),
            code_value: value.into(),
        });
    }
}

/// One point area: the smallest release that verifies.
pub fn small() -> Spec {
    let mut spec = Spec::empty();
    spec.area("zip", "1", "One").centroid = Some((1.0, 1.0));
    spec
}

/// An empty catalog in a directory of its own.
pub fn catalog() -> (tempfile::TempDir, Catalog) {
    let dir = tempfile::TempDir::new().unwrap();
    let catalog = Catalog::open(dir.path()).unwrap();
    (dir, catalog)
}

/// One state; two counties sharing the edge x = 2; a place inside the first, one across the
/// county line and one touching it; four ZIPs that are only points.
pub fn demo() -> Spec {
    let mut spec = Spec::empty();
    spec.measure_relations = true;
    spec.shape("state", "AA", "Alphaland", rect(0.0, 0.0, 4.0, 2.0));
    spec.shape("county", "001", "West County", rect(0.0, 0.0, 2.0, 2.0));
    spec.shape("county", "002", "East County", rect(2.0, 0.0, 4.0, 2.0));
    spec.shape("place", "100", "Springfield", rect(0.5, 0.5, 1.0, 1.0));
    spec.shape("place", "200", "Lineville", rect(1.5, 0.5, 2.5, 1.0));
    spec.shape("place", "300", "Edgeton", rect(2.0, 1.2, 2.4, 1.6));
    for (code, point, county) in [
        ("00001", (0.7, 0.7), "001"),
        ("00002", (1.8, 0.8), "001"),
        ("00003", (2.2, 1.4), "002"),
        ("00004", (3.5, 1.5), "002"),
    ] {
        spec.area("zip", code, code).centroid = Some(point);
        spec.code("zip", code, "zip", code);
        spec.asserted.push(AssertedRelation {
            parent_area_key: format!("census:county:{county}"),
            child_area_key: format!("census:zip:{code}"),
            relation_type: RelationType::Contains,
        });
    }
    spec.name("place", "100", "Old Springfield", NameKind::Alias);
    spec.name("state", "AA", "AL", NameKind::Abbreviation);
    spec.code("state", "AA", "fips", "01");
    spec.code("county", "001", "fips", "01001");
    spec.code("county", "002", "fips", "01002");
    spec
}

/// A catalog that serves the spec as collection `demo`.
pub fn serving(spec: &Spec) -> (tempfile::TempDir, Catalog) {
    let (dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", spec, true);
    (dir, catalog)
}

/// The area keys of the rows, without the authority.
pub fn keys(rows: &[geogenius::read::AreaMatch]) -> Vec<&str> {
    rows.iter()
        .map(|row| row.area_key.split_once(':').unwrap().1)
        .collect()
}

/// `seed>area` for each row, both without the authority.
pub fn seeds(rows: &[geogenius::read::SeededMatch]) -> Vec<String> {
    let short = |key: &str| key.trim_start_matches("census:").to_string();
    rows.iter()
        .map(|row| format!("{}>{}", short(&row.seed_key), short(&row.area.area_key)))
        .collect()
}

/// A candidate for the spec's sources. Its manifest follows from its other fields.
pub fn candidate(collection: &str, release: &str, spec: &Spec) -> Candidate {
    with_note(
        Candidate {
            collection_key: collection.into(),
            collection_name: None,
            description: None,
            release_key: release.into(),
            manifest_json: String::new(),
            manifest_sha256: String::new(),
            source_date: None,
            sources: spec.sources.clone(),
        },
        "",
    )
}

/// The same candidate with a manifest that differs when the note does.
pub fn with_note(mut candidate: Candidate, note: &str) -> Candidate {
    candidate.manifest_json = json!({
        "collection": candidate.collection_key,
        "release": candidate.release_key,
        "sources": format!("{:?}", candidate.sources),
        "note": note,
    })
    .to_string();
    candidate.manifest_sha256 = Sha256::digest(&candidate.manifest_json)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    candidate
}

/// Advance through every phase up to and including `to`.
pub fn advance_to(catalog: &Catalog, guard: &RunGuard, to: RunStatus) -> Result<()> {
    let mut status = catalog.run(guard.run_id())?.unwrap().status;
    while status != to {
        status = PHASES[PHASES.iter().position(|p| *p == status).unwrap() + 1];
        catalog.advance_run(guard, status, json!({}))?;
    }
    Ok(())
}

const PHASES: [RunStatus; 9] = [
    RunStatus::Pending,
    RunStatus::Downloading,
    RunStatus::Validating,
    RunStatus::Staging,
    RunStatus::Normalizing,
    RunStatus::Relating,
    RunStatus::Indexing,
    RunStatus::Verifying,
    RunStatus::Publishing,
];

/// Record what the manifest expects of every artifact.
pub fn observe(catalog: &Catalog, guard: &RunGuard, spec: &Spec) -> Result<()> {
    for artifact in spec.sources.iter().flat_map(|source| &source.artifacts) {
        catalog.record_artifact(
            guard,
            &ArtifactObservation {
                logical_name: artifact.logical_name.clone(),
                sha256: artifact.sha256.clone(),
                bytes: artifact.bytes,
                origin: ArtifactOrigin::OperatorSupplied,
            },
        )?;
    }
    Ok(())
}

/// Write and finalize the run's release file.
pub fn write(guard: &RunGuard, spec: &Spec) -> Result<FinalizedRelease> {
    let mut writer = ReleaseWriter::create(&guard.release_path(), &guard.meta())?;
    writer.declare(&spec.authorities, &spec.types, spec.requires_geometry)?;
    writer.put_sources(&spec.sources)?;
    writer.upsert_areas(&spec.areas)?;
    writer.put_names(&spec.names)?;
    writer.put_codes(&spec.codes)?;
    let prepared = spec
        .boundaries
        .iter()
        .map(geogenius::writer::prepare_boundary)
        .collect::<Result<Vec<_>>>()?;
    writer.put_boundaries(&prepared)?;
    if spec.measure_relations {
        let shapes: Vec<(String, MultiPolygon<f64>)> = spec
            .boundaries
            .iter()
            .map(|b| {
                (
                    b.area_key.clone(),
                    super::fixtures::accept_geom(&b.geometry),
                )
            })
            .collect();
        let rank = |key: &str| {
            let area_type = key.split(':').nth(1).unwrap();
            spec.types.iter().find(|t| t.key == area_type).unwrap().rank
        };
        super::fixtures::measure_pairs(&mut writer, &shapes, rank);
    }
    writer.put_asserted_relations(&spec.asserted)?;
    for (key, at, successor) in &spec.retired {
        writer.retire_area(key, at, successor.as_deref())?;
    }
    writer.finalize()
}

/// Do all of a run's work and leave it verifying.
pub fn build(catalog: &Catalog, guard: &RunGuard, spec: &Spec) -> Result<FinalizedRelease> {
    advance_to(catalog, guard, RunStatus::Downloading)?;
    observe(catalog, guard, spec)?;
    let finalized = write(guard, spec)?;
    advance_to(catalog, guard, RunStatus::Verifying)?;
    Ok(finalized)
}

pub fn finish(catalog: &Catalog, guard: &RunGuard, spec: &Spec, publish: bool) -> Finished {
    try_finish(catalog, guard, spec, publish).unwrap()
}

pub fn try_finish(
    catalog: &Catalog,
    guard: &RunGuard,
    spec: &Spec,
    publish: bool,
) -> Result<Finished> {
    let finalized = build(catalog, guard, spec)?;
    if publish {
        advance_to(catalog, guard, RunStatus::Publishing)?;
    }
    catalog.finish_run(guard, finalized, json!({}), publish)
}

/// A completed release.
pub fn complete(
    catalog: &Catalog,
    collection: &str,
    release: &str,
    spec: &Spec,
    publish: bool,
) -> Finished {
    let guard = catalog
        .begin_run(&candidate(collection, release, spec))
        .unwrap();
    finish(catalog, &guard, spec, publish)
}
