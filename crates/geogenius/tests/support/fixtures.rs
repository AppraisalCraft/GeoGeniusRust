//! Synthetic release fixtures. No licensed data.

use geo_types::{Coord, Geometry, LineString, MultiPolygon, Polygon};
use geogenius::geom::overlay::measure_pair;
use geogenius::ids::{ReleaseId, RunId};
use geogenius::writer::{
    AreaInput, AreaTypeDecl, ArtifactInput, AuthorityDecl, BoundaryInput, MeasuredRelation,
    NameInput, NameKind, ReleaseMeta, ReleaseWriter, SourceInput, SourceRef,
};
use std::path::Path;
use std::str::FromStr;

pub fn meta(release_key: &str) -> ReleaseMeta {
    ReleaseMeta {
        release_id: ReleaseId::from_str("11111111-1111-4111-8111-111111111111").unwrap(),
        run_id: RunId::from_str("22222222-2222-4222-8222-222222222222").unwrap(),
        collection_key: "demo".into(),
        release_key: release_key.into(),
        manifest_sha256: "abc".into(),
    }
}

pub fn rect(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Geometry<f64> {
    Geometry::Polygon(Polygon::new(
        LineString(vec![
            Coord { x: min_x, y: min_y },
            Coord { x: max_x, y: min_y },
            Coord { x: max_x, y: max_y },
            Coord { x: min_x, y: max_y },
            Coord { x: min_x, y: min_y },
        ]),
        Vec::new(),
    ))
}

pub fn source() -> SourceInput {
    SourceInput {
        source_key: "src".into(),
        provider: "geojson".into(),
        license: "public".into(),
        attribution: None,
        release_key: "1".into(),
        source_date: None,
        artifacts: vec![ArtifactInput {
            logical_name: "shapes".into(),
            format: "geojson".into(),
            url: None,
            operator_supplied: true,
            sha256: "aa".into(),
            bytes: 1,
            required: true,
            members: vec![],
            cache_key: None,
        }],
    }
}

pub fn source_ref() -> SourceRef {
    SourceRef {
        source_key: "src".into(),
        release_key: "1".into(),
    }
}

/// About 40 synthetic areas with measured relations.
pub fn small_fixture(path: &Path) -> ReleaseWriter {
    let mut writer = ReleaseWriter::create(path, &meta("fixture")).unwrap();
    writer
        .declare(
            &[AuthorityDecl {
                key: "census".into(),
                name: "Census".into(),
            }],
            &[
                AreaTypeDecl {
                    key: "state".into(),
                    rank: 10,
                    requires_geometry: Some(true),
                },
                AreaTypeDecl {
                    key: "county".into(),
                    rank: 20,
                    requires_geometry: Some(true),
                },
            ],
            true,
        )
        .unwrap();
    writer.put_sources(&[source()]).unwrap();

    let mut areas = Vec::new();
    let mut boundaries = Vec::new();
    let mut names = Vec::new();
    let mut shapes: Vec<(String, MultiPolygon<f64>)> = Vec::new();

    // Nested state and counties, shared edges, one overlap.
    push_area(
        &mut areas,
        &mut names,
        "state",
        "AA",
        Some((1.0, 1.0)),
        "State AA",
    );
    let state = accept_geom(&rect(0.0, 0.0, 4.0, 4.0));
    shapes.push(("census:state:AA".into(), state.clone()));
    boundaries.push(boundary("state", "AA", rect(0.0, 0.0, 4.0, 4.0)));

    for (code, geom) in [
        ("001", rect(0.0, 0.0, 2.0, 2.0)),
        ("002", rect(2.0, 0.0, 4.0, 2.0)),
        ("003", rect(0.0, 2.0, 2.0, 4.0)),
        ("004", rect(2.0, 2.0, 4.0, 4.0)),
        ("005", rect(1.5, 1.5, 2.5, 2.5)),
    ] {
        push_area(
            &mut areas,
            &mut names,
            "county",
            code,
            None,
            &format!("County {code}"),
        );
        shapes.push((format!("census:county:{code}"), accept_geom(&geom)));
        boundaries.push(boundary("county", code, geom));
    }

    // Repaired bowtie, Broadmoor, square ending at 180, unsplit antimeridian band.
    let bowtie = Geometry::Polygon(Polygon::new(
        LineString(vec![
            Coord { x: 10.0, y: 0.0 },
            Coord { x: 11.0, y: 1.0 },
            Coord { x: 10.0, y: 1.0 },
            Coord { x: 11.0, y: 0.0 },
            Coord { x: 10.0, y: 0.0 },
        ]),
        Vec::new(),
    ));
    push_area(&mut areas, &mut names, "county", "bow", None, "Bowtie");
    shapes.push(("census:county:bow".into(), accept_geom(&bowtie)));
    boundaries.push(boundary("county", "bow", bowtie));

    let broadmoor = Geometry::Polygon(Polygon::new(
        LineString(vec![
            Coord {
                x: -122.2896171,
                y: 47.6280851,
            },
            Coord {
                x: -122.2896177,
                y: 47.6279214,
            },
            Coord {
                x: -122.2896177,
                y: 47.6279215,
            },
            Coord {
                x: -122.2868289,
                y: 47.6298175,
            },
            Coord {
                x: -122.2896171,
                y: 47.6280851,
            },
        ]),
        Vec::new(),
    ));
    push_area(&mut areas, &mut names, "county", "brd", None, "Broadmoor");
    shapes.push(("census:county:brd".into(), accept_geom(&broadmoor)));
    boundaries.push(boundary("county", "brd", broadmoor));

    let east = rect(179.0, 10.0, 180.0, 11.0);
    push_area(&mut areas, &mut names, "county", "east", None, "East");
    shapes.push(("census:county:east".into(), accept_geom(&east)));
    boundaries.push(boundary("county", "east", east));

    let band = Geometry::Polygon(Polygon::new(
        LineString(vec![
            Coord { x: 179.0, y: 0.0 },
            Coord { x: -179.0, y: 0.0 },
            Coord { x: -179.0, y: 1.0 },
            Coord { x: 179.0, y: 1.0 },
            Coord { x: 179.0, y: 0.0 },
        ]),
        Vec::new(),
    ));
    push_area(&mut areas, &mut names, "county", "band", None, "Band");
    shapes.push(("census:county:band".into(), accept_geom(&band)));
    boundaries.push(boundary("county", "band", band));

    // Fill to about 40 areas with disjoint squares well away from thresholds.
    for i in 0..28 {
        let code = format!("f{i:02}");
        let x = 20.0 + f64::from(i);
        let geom = rect(x, 20.0, x + 0.4, 20.4);
        push_area(
            &mut areas,
            &mut names,
            "county",
            &code,
            None,
            &format!("Fill {i}"),
        );
        shapes.push((format!("census:county:{code}"), accept_geom(&geom)));
        boundaries.push(boundary("county", &code, geom));
    }

    writer.upsert_areas(&areas).unwrap();
    writer.put_names(&names).unwrap();
    let prepared: Vec<_> = boundaries
        .iter()
        .map(|input| geogenius::writer::prepare_boundary(input).unwrap())
        .collect();
    writer.put_boundaries(&prepared).unwrap();

    measure_pairs(&mut writer, &shapes, rank_of);
    writer
}

/// Measure every pair whose parent ranks above its child, leaving out near-threshold ones.
pub fn measure_pairs(
    writer: &mut ReleaseWriter,
    shapes: &[(String, MultiPolygon<f64>)],
    rank_of: impl Fn(&str) -> i32,
) {
    let mut measured = Vec::new();
    for (parent_key, parent) in shapes {
        for (child_key, child) in shapes {
            if parent_key == child_key {
                continue;
            }
            let parent_rank = rank_of(parent_key);
            let child_rank = rank_of(child_key);
            if parent_rank >= child_rank {
                continue;
            }
            let parent_area = geogenius::geom::geodesic::area_m2(parent);
            let child_area = geogenius::geom::geodesic::area_m2(child);
            if let (Some(measurement), _) = measure_pair(parent, parent_area, child, child_area) {
                if (measurement.child_coverage - 0.999).abs() <= 1e-6
                    || (measurement.child_coverage - 0.50).abs() <= 1e-6
                {
                    continue;
                }
                let parent_id = area_id(writer.connection(), parent_key);
                let child_id = area_id(writer.connection(), child_key);
                measured.push(MeasuredRelation {
                    parent_area_id: parent_id,
                    child_area_id: child_id,
                    measurement,
                });
            }
        }
    }
    writer.put_measured_relations(&measured).unwrap();
}

fn rank_of(area_key: &str) -> i32 {
    if area_key.contains(":state:") { 10 } else { 20 }
}

pub fn accept_geom(geometry: &Geometry<f64>) -> MultiPolygon<f64> {
    geogenius::geom::prepare::accept(geometry).unwrap().geom
}

fn push_area(
    areas: &mut Vec<AreaInput>,
    names: &mut Vec<NameInput>,
    area_type: &str,
    code: &str,
    centroid: Option<(f64, f64)>,
    name: &str,
) {
    areas.push(AreaInput {
        authority_key: "census".into(),
        area_type_key: area_type.into(),
        code: code.into(),
        centroid,
        attributes: serde_json::Map::new(),
    });
    names.push(NameInput {
        area_key: format!("census:{area_type}:{code}"),
        name: name.into(),
        kind: NameKind::Official,
        locale: None,
    });
}

fn boundary(area_type: &str, code: &str, geometry: Geometry<f64>) -> BoundaryInput {
    BoundaryInput {
        area_key: format!("census:{area_type}:{code}"),
        geometry,
        source: source_ref(),
        valid_from: None,
        valid_to: None,
        source_properties: serde_json::Map::new(),
    }
}

fn area_id(conn: &mut diesel::SqliteConnection, key: &str) -> i64 {
    use diesel::prelude::*;
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        v: i64,
    }
    diesel::sql_query("SELECT id AS v FROM area WHERE area_key = ?")
        .bind::<diesel::sql_types::Text, _>(key)
        .load::<Row>(conn)
        .unwrap()
        .remove(0)
        .v
}
