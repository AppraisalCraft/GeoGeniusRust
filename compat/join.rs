//! What a host does with a release, run under that host's exact dependencies and connection
//! settings: build and publish one, join it with the host's own tables in three ways, and
//! compare every answer with the Rust API.

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use geogenius::catalog::{Candidate, Catalog, RunStatus};
use geogenius::read::{CodeOptions, Filter};
use geogenius::sql::{Attach, with_attached};
use geogenius::writer::{
    AreaInput, AreaTypeDecl, ArtifactInput, ArtifactObservation, ArtifactOrigin, AuthorityDecl,
    BoundaryInput, CodeInput, NameInput, NameKind, ReleaseWriter, SourceInput, SourceRef,
    prepare_boundary,
};

geogenius::attached_tables!(geo);

diesel::table! {
    property (id) {
        id -> BigInt,
        lon -> Double,
        lat -> Double,
        zip -> Nullable<Text>,
    }
}
diesel::table! {
    area_projection (release_id, area_key) {
        release_id -> Text,
        area_key -> Text,
        label -> Nullable<Text>,
    }
}
diesel::allow_tables_to_appear_in_same_query!(property, geo::area);
diesel::allow_tables_to_appear_in_same_query!(property, geo::area_code);
diesel::allow_tables_to_appear_in_same_query!(area_projection, geo::area);

type Pair = (i64, String);

pub fn run(pragmas: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let catalog = Catalog::open(dir.path().join("catalog")).expect("open catalog");
    publish(&catalog);

    let path = dir.path().join("host.db");
    let mut conn = SqliteConnection::establish(path.to_str().unwrap()).expect("open host");
    println!("{}", geogenius::sqlite_version(&mut conn).expect("version"));
    conn.batch_execute(pragmas).expect("host settings");
    conn.batch_execute(
        "CREATE TABLE property (id INTEGER PRIMARY KEY, lon DOUBLE NOT NULL, lat DOUBLE NOT NULL, zip TEXT);
         CREATE TABLE area_projection (release_id TEXT NOT NULL, area_key TEXT NOT NULL, label TEXT,
                                       PRIMARY KEY (release_id, area_key));",
    )
    .expect("host tables");
    let points: Vec<(i64, f64, f64)> = (0..400)
        .map(|i| (i, (i % 20) as f64 / 8.0, (i / 20) as f64 / 8.0))
        .collect();
    for (id, lon, lat) in &points {
        diesel::insert_into(property::table)
            .values((
                property::id.eq(id),
                property::lon.eq(lon),
                property::lat.eq(lat),
                property::zip.eq(format!("0{}", id % 3)),
            ))
            .execute(&mut conn)
            .expect("insert property");
    }

    let (by_place, by_code, projected) = with_attached(
        &mut conn,
        &catalog,
        &[Attach::published("demo", "geo")],
        |conn, attached| {
            let release_id = attached[0].id.to_string();
            diesel::insert_into(area_projection::table)
                .values((
                    area_projection::release_id.eq(&release_id),
                    area_projection::area_key.eq("host:county:2"),
                    area_projection::label.eq("mine"),
                ))
                .execute(conn)?;
            Ok((
                rtree_join(conn)?,
                property::table
                    .inner_join(
                        geo::area_code::table
                            .on(property::zip.eq(geo::area_code::code_value.nullable())),
                    )
                    .inner_join(geo::area::table.on(geo::area::id.eq(geo::area_code::area_id)))
                    .filter(geo::area_code::code_type.eq("zip"))
                    .order((property::id, geo::area::area_key))
                    .select((property::id, geo::area::area_key))
                    .load::<Pair>(conn)?,
                area_projection::table
                    .inner_join(
                        geo::area::table.on(geo::area::area_key.eq(area_projection::area_key)),
                    )
                    .filter(area_projection::release_id.eq(release_id))
                    .select((area_projection::label, geo::area::official_name))
                    .load::<(Option<String>, Option<String>)>(conn)?,
            ))
        },
    )
    .expect("joins");

    let snapshot = catalog.snapshot().expect("snapshot");
    let all = Filter::default();
    let mut api_place: Vec<Pair> = Vec::new();
    let mut api_code: Vec<Pair> = Vec::new();
    for (id, lon, lat) in &points {
        let areas = snapshot.areas_for_point(*lon, *lat, &all).expect("point");
        api_place.extend(areas.into_iter().map(|area| (*id, area.area_key)));
        let areas = snapshot
            .areas_by_code(
                "zip",
                &format!("0{}", id % 3),
                &CodeOptions::default(),
                &all,
            )
            .expect("code");
        api_code.extend(areas.into_iter().map(|area| (*id, area.area_key)));
    }
    assert!(!api_place.is_empty() && !api_code.is_empty());
    assert_eq!(by_place, api_place);
    assert_eq!(by_code, api_code);
    assert_eq!(projected, [(Some("mine".into()), Some("County 2".into()))]);
    println!("{} and {} joined rows match", by_place.len(), by_code.len());
}

fn rtree_join(conn: &mut SqliteConnection) -> geogenius::Result<Vec<Pair>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        id: i64,
        #[diesel(sql_type = Text)]
        area_key: String,
    }
    let rows: Vec<Row> = diesel::sql_query(
        "SELECT p.id, a.area_key
         FROM   property p
         CROSS JOIN geo.boundary_rtree r
                ON r.min_x <= p.lon AND r.max_x >= p.lon AND r.min_y <= p.lat AND r.max_y >= p.lat
         CROSS JOIN geo.boundary b ON b.area_id = r.id AND b.display_tier = 0
                               AND gg_covers(b.geom, p.lon, p.lat)
         CROSS JOIN geo.area a ON a.id = b.area_id
         WHERE  a.retired_at IS NULL
         ORDER BY p.id, a.area_key",
    )
    .load(conn)?;
    Ok(rows.into_iter().map(|row| (row.id, row.area_key)).collect())
}

/// Two counties that share an edge, with a code each.
fn publish(catalog: &Catalog) {
    let source = SourceInput {
        source_key: "synthetic".into(),
        provider: "synthetic".into(),
        license: "synthetic".into(),
        attribution: None,
        release_key: "1".into(),
        source_date: None,
        artifacts: vec![ArtifactInput {
            logical_name: "counties".into(),
            format: "geojson".into(),
            url: None,
            operator_supplied: true,
            sha256: "aa".into(),
            bytes: 1,
            required: true,
            members: Vec::new(),
            cache_key: None,
        }],
    };
    let run = catalog
        .begin_run(&Candidate {
            collection_key: "demo".into(),
            collection_name: None,
            description: None,
            release_key: "r1".into(),
            manifest_json: "{}".into(),
            manifest_sha256: "synthetic".into(),
            source_date: None,
            sources: vec![source.clone()],
        })
        .expect("begin run");
    let advance = |phases: &[RunStatus]| {
        for phase in phases {
            let progress = "{}".parse().unwrap();
            catalog
                .advance_run(&run, *phase, progress)
                .expect("advance");
        }
    };
    advance(&[RunStatus::Downloading]);
    catalog
        .record_artifact(
            &run,
            &ArtifactObservation {
                logical_name: "counties".into(),
                sha256: "aa".into(),
                bytes: 1,
                origin: ArtifactOrigin::OperatorSupplied,
            },
        )
        .expect("record artifact");
    advance(&[
        RunStatus::Validating,
        RunStatus::Staging,
        RunStatus::Normalizing,
    ]);

    let mut writer = ReleaseWriter::create(&run.release_path(), &run.meta()).expect("create");
    let authority = AuthorityDecl {
        key: "host".into(),
        name: "Host".into(),
    };
    let county = AreaTypeDecl {
        key: "county".into(),
        rank: 10,
        requires_geometry: Some(true),
    };
    writer
        .declare(&[authority], &[county], true)
        .expect("declare");
    writer.put_sources(&[source]).expect("sources");
    for (code, west) in [("1", 0.0), ("2", 1.0)] {
        let area_key = format!("host:county:{code}");
        let area = AreaInput {
            authority_key: "host".into(),
            area_type_key: "county".into(),
            code: code.into(),
            centroid: None,
            attributes: Default::default(),
        };
        writer.upsert_areas(&[area]).expect("area");
        let name = NameInput {
            area_key: area_key.clone(),
            name: format!("County {code}"),
            kind: NameKind::Official,
            locale: None,
        };
        writer.put_names(&[name]).expect("name");
        let zip = CodeInput {
            area_key: area_key.clone(),
            code_type: "zip".into(),
            code_value: format!("0{code}"),
        };
        writer.put_codes(&[zip]).expect("code");
        let ring = vec![
            (west, 0.0),
            (west + 1.0, 0.0),
            (west + 1.0, 1.0),
            (west, 1.0),
            (west, 0.0),
        ];
        let boundary = BoundaryInput {
            area_key,
            geometry: geo_types::Polygon::new(ring.into(), Vec::new()).into(),
            source: SourceRef {
                source_key: "synthetic".into(),
                release_key: "1".into(),
            },
            valid_from: None,
            valid_to: None,
            source_properties: Default::default(),
        };
        let prepared = prepare_boundary(&boundary).expect("prepare");
        writer.put_boundaries(&[prepared]).expect("boundary");
    }
    let finalized = writer.finalize().expect("finalize");
    advance(&[
        RunStatus::Relating,
        RunStatus::Indexing,
        RunStatus::Verifying,
        RunStatus::Publishing,
    ]);
    catalog
        .finish_run(&run, finalized, "{}".parse().unwrap(), true)
        .expect("finish run");
}
