mod support;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Double, Text};
use geogenius::catalog::{Catalog, Finished};
use geogenius::read::{Filter, Limit};
use geogenius::sql::{Attach, register_functions, with_attached};
use geogenius::{Error, Result};
use std::panic::{AssertUnwindSafe, catch_unwind};
use support::fixture::{Spec, catalog, complete, demo, serving, small};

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

const HOST_TABLES: &str = "
    CREATE TABLE property (id INTEGER PRIMARY KEY, lon DOUBLE NOT NULL, lat DOUBLE NOT NULL, zip TEXT);
    CREATE TABLE area_projection (release_id TEXT NOT NULL, area_key TEXT NOT NULL, label TEXT,
                                  PRIMARY KEY (release_id, area_key));";

/// The join of spec 9.3.
const JOIN: &str = "
    SELECT p.id, a.area_key
    FROM   property p
    CROSS JOIN geo.boundary_rtree r
           ON r.min_x <= p.lon AND r.max_x >= p.lon AND r.min_y <= p.lat AND r.max_y >= p.lat
    CROSS JOIN geo.boundary b ON b.area_id = r.id AND b.display_tier = 0
                          AND gg_covers(b.geom, p.lon, p.lat)
    CROSS JOIN geo.area a ON a.id = b.area_id";
const IN_USE: &str = " WHERE a.retired_at IS NULL";
const ORDER: &str = " ORDER BY p.id, a.area_key";

#[derive(QueryableByName, Debug, PartialEq)]
struct Pair {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Text)]
    area_key: String,
}

fn memory() -> SqliteConnection {
    let mut conn = SqliteConnection::establish(":memory:").unwrap();
    conn.batch_execute(HOST_TABLES).unwrap();
    conn
}

fn geo() -> Vec<Attach> {
    vec![Attach::published("demo", "geo")]
}

fn pairs(conn: &mut SqliteConnection, sql: &str) -> Result<Vec<Pair>> {
    Ok(diesel::sql_query(sql).load(conn)?)
}

fn count(conn: &mut SqliteConnection, sql: &str) -> QueryResult<i64> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }
    Ok(diesel::sql_query(sql).load::<Row>(conn)?.remove(0).v)
}

fn schemas(conn: &mut SqliteConnection) -> Vec<String> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        name: String,
    }
    diesel::sql_query("SELECT name FROM pragma_database_list WHERE name <> 'temp' ORDER BY seq")
        .load::<Row>(conn)
        .unwrap()
        .into_iter()
        .map(|row| row.name)
        .collect()
}

/// Points over `demo`, a tenth of a degree apart, so that many are on shared edges.
fn add_properties(conn: &mut SqliteConnection, rows: i64) -> Vec<(i64, f64, f64)> {
    let points: Vec<(i64, f64, f64)> = (0..rows)
        .map(|i| {
            (
                i,
                (i % 43 - 1) as f64 / 10.0,
                (i / 43 % 23 - 1) as f64 / 10.0,
            )
        })
        .collect();
    conn.transaction(|conn| {
        for (id, lon, lat) in &points {
            diesel::insert_into(property::table)
                .values((
                    property::id.eq(id),
                    property::lon.eq(lon),
                    property::lat.eq(lat),
                ))
                .execute(conn)?;
        }
        QueryResult::Ok(())
    })
    .unwrap();
    points
}

/// What the Rust API answers for the same points.
fn by_api(catalog: &Catalog, points: &[(i64, f64, f64)], filter: &Filter) -> Vec<Pair> {
    let snapshot = catalog.snapshot().unwrap();
    points
        .iter()
        .flat_map(|(id, lon, lat)| {
            snapshot
                .areas_for_point(*lon, *lat, filter)
                .unwrap()
                .into_iter()
                .map(|row| Pair {
                    id: *id,
                    area_key: row.area_key,
                })
        })
        .collect()
}

/// Publish something else, retire `run`, and see whether its file can be deleted.
fn deletable(catalog: &Catalog, run: &Finished) -> bool {
    complete(catalog, "demo", "later", &small(), true);
    catalog.retire_releases("demo", 1).unwrap();
    catalog.gc().unwrap();
    !catalog.layout().data_path(&run.run_id).exists()
}

#[test]
fn rtree_join_equals_the_rust_api() {
    let (_dir, catalog) = serving(&demo());
    let mut conn = memory();
    let points = add_properties(&mut conn, 2_000);
    let joined = with_attached(&mut conn, &catalog, &geo(), |conn, _| {
        pairs(conn, &format!("{JOIN}{IN_USE}{ORDER}"))
    })
    .unwrap();
    assert!(joined.len() > 2_000);
    assert_eq!(joined, by_api(&catalog, &points, &Filter::default()));
}

#[test]
fn the_join_searches_the_rtree_once_per_row() {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        detail: String,
    }
    let (_dir, catalog) = serving(&demo());
    let plan: Vec<Row> = with_attached(&mut memory(), &catalog, &geo(), |conn, _| {
        Ok(diesel::sql_query(format!("EXPLAIN QUERY PLAN {JOIN}{IN_USE}")).load(conn)?)
    })
    .unwrap();
    let steps: Vec<&str> = plan.iter().map(|row| row.detail.as_str()).collect();
    assert!(steps[0].starts_with("SCAN p"), "{steps:?}");
    // The four letters and digits after "2:" are the four bounds.
    assert!(
        steps[1].starts_with("SCAN r VIRTUAL TABLE INDEX 2:B0D1B2D3"),
        "{steps:?}"
    );
    assert!(steps[2].starts_with("SEARCH b USING"), "{steps:?}");
}

#[test]
fn join_leaves_out_retired_areas_like_the_api() {
    let mut spec = demo();
    spec.retire("place:200");
    let (_dir, catalog) = serving(&spec);
    let mut conn = memory();
    let points = add_properties(&mut conn, 989);
    let (in_use, all) = with_attached(&mut conn, &catalog, &geo(), |conn, _| {
        Ok((
            pairs(conn, &format!("{JOIN}{IN_USE}{ORDER}"))?,
            pairs(conn, &format!("{JOIN}{ORDER}"))?,
        ))
    })
    .unwrap();
    assert!(in_use.len() < all.len());
    let including = Filter {
        include_retired: true,
        ..Filter::default()
    };
    assert_eq!(in_use, by_api(&catalog, &points, &Filter::default()));
    assert_eq!(all, by_api(&catalog, &points, &including));
}

#[test]
fn typed_joins_through_attached_tables() {
    let (_dir, catalog) = serving(&demo());
    let mut conn = memory();
    conn.batch_execute(
        "INSERT INTO property VALUES (1, 0, 0, '00003'), (2, 0, 0, NULL), (3, 0, 0, '99999');",
    )
    .unwrap();
    let rows: Vec<(i64, String, Option<String>)> =
        with_attached(&mut conn, &catalog, &geo(), |conn, _| {
            Ok(property::table
                .inner_join(
                    geo::area_code::table
                        .on(property::zip.eq(geo::area_code::code_value.nullable())),
                )
                .inner_join(geo::area::table.on(geo::area::id.eq(geo::area_code::area_id)))
                .filter(geo::area_code::code_type.eq("zip"))
                .select((property::id, geo::area::area_key, geo::area::official_name))
                .load(conn)?)
        })
        .unwrap();
    assert_eq!(rows, [(1, "census:zip:00003".into(), Some("00003".into()))]);
}

#[test]
fn every_attached_table_matches_the_file() {
    let (_dir, catalog) = serving(&demo());
    with_attached(&mut memory(), &catalog, &geo(), |conn, _| {
        // Loading every column fails if a name or a type is wrong.
        type Area = (
            i64,
            String,
            i64,
            i64,
            String,
            Option<String>,
            Option<f64>,
            Option<f64>,
            bool,
            String,
            Option<String>,
            Option<String>,
        );
        assert_eq!(geo::area::table.load::<Area>(conn)?.len(), 10);
        type Name = (i64, i64, String, String, Option<String>, String, i64);
        assert_eq!(geo::area_name::table.load::<Name>(conn)?.len(), 12);
        assert_eq!(
            geo::area_code::table
                .load::<(i64, String, String)>(conn)?
                .len(),
            7
        );
        assert_eq!(
            geo::area_type::table
                .load::<(i64, String, i32, Option<bool>)>(conn)?
                .len(),
            4
        );
        assert_eq!(
            geo::authority::table
                .load::<(i64, String, String)>(conn)?
                .len(),
            1
        );
        type Boundary = (
            i64,
            i32,
            i64,
            Vec<u8>,
            Vec<u8>,
            bool,
            f64,
            Option<String>,
            Option<String>,
            String,
        );
        assert_eq!(geo::boundary::table.load::<Boundary>(conn)?.len(), 6);
        type Relation = (i64, i64, String, Option<f64>, Option<f64>, Option<f64>);
        assert!(geo::relation::table.load::<Relation>(conn)?.len() > 4);
        // The declared joins.
        let shapes: i64 = geo::boundary::table
            .inner_join(geo::area::table.inner_join(geo::area_type::table))
            .filter(geo::area_type::key.eq("county"))
            .count()
            .get_result(conn)?;
        assert_eq!(shapes, 2);
        Ok(())
    })
    .unwrap();
}

#[test]
fn projection_join_on_release_id_and_area_key() {
    let (_dir, catalog) = serving(&demo());
    let labels = with_attached(&mut memory(), &catalog, &geo(), |conn, attached| {
        let current = attached[0].id.to_string();
        for (release_id, label) in [(current.as_str(), "mine"), ("another", "stale")] {
            diesel::insert_into(area_projection::table)
                .values((
                    area_projection::release_id.eq(release_id),
                    area_projection::area_key.eq("census:place:100"),
                    area_projection::label.eq(label),
                ))
                .execute(conn)?;
        }
        Ok(area_projection::table
            .inner_join(geo::area::table.on(geo::area::area_key.eq(area_projection::area_key)))
            .filter(area_projection::release_id.eq(current))
            .select((area_projection::label, geo::area::official_name))
            .load::<(Option<String>, Option<String>)>(conn)?)
    })
    .unwrap();
    assert_eq!(labels, [(Some("mine".into()), Some("Springfield".into()))]);
}

#[test]
fn two_aliases_at_once() {
    let (_dir, catalog) = catalog();
    complete(&catalog, "demo", "r1", &demo(), true);
    let unpublished = complete(&catalog, "hoods", "r1", &small(), false);
    let attach = [
        Attach::published("demo", "geo"),
        Attach::release(&unpublished.release_id, "hood"),
    ];
    let mut conn = memory();
    with_attached(&mut conn, &catalog, &attach, |conn, attached| {
        assert_eq!(attached[0].collection_key, "demo");
        assert_eq!(attached[1].id, unpublished.release_id);
        let both = "SELECT (SELECT count(*) FROM geo.area) * 100
                         + (SELECT count(*) FROM hood.area) AS v";
        assert_eq!(count(conn, both)?, 1001);
        Ok(())
    })
    .unwrap();
    assert_eq!(schemas(&mut conn), ["main"]);
}

#[test]
fn gg_distance_matches_the_rust_api() {
    let (_dir, catalog) = serving(&demo());
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        area_key: String,
        #[diesel(sql_type = Double)]
        distance: f64,
    }
    let rows: Vec<Row> = with_attached(&mut memory(), &catalog, &geo(), |conn, _| {
        Ok(diesel::sql_query(
            "SELECT area_key, gg_distance_m(geom, 0.7, 0.7) AS distance
             FROM geo.boundary JOIN geo.area ON area.id = area_id ORDER BY distance, area_key",
        )
        .load(conn)?)
    })
    .unwrap();
    let filter = Filter {
        types: ["state", "county", "place"].map(String::from).to_vec(),
        ..Filter::default()
    };
    let api = catalog
        .snapshot()
        .unwrap()
        .areas_near(0.7, 0.7, 1e7, Limit::None, &filter)
        .unwrap();
    let from_sql: Vec<_> = rows
        .into_iter()
        .map(|r| (r.area_key, Some(r.distance)))
        .collect();
    let from_api: Vec<_> = api
        .into_iter()
        .map(|r| (r.area_key, r.distance_m))
        .collect();
    assert_eq!(from_sql.len(), 6);
    assert_eq!(from_sql, from_api);
}

#[test]
fn null_arguments_give_null_and_junk_blob_fails_the_statement() {
    let (_dir, catalog) = serving(&demo());
    with_attached(&mut memory(), &catalog, &geo(), |conn, _| {
        for function in ["gg_covers", "gg_distance_m"] {
            for arguments in ["NULL, 1.0, 1.0", "geom, NULL, 1.0", "geom, 1.0, NULL"] {
                let sql = format!(
                    "SELECT count(*) AS v FROM geo.boundary WHERE {function}({arguments}) IS NULL"
                );
                assert_eq!(count(conn, &sql)?, 6, "{sql}");
            }
            let junk = format!("SELECT {function}(x'0102', 1.0, 1.0) AS v");
            assert!(count(conn, &junk).is_err(), "{junk}");
        }
        assert_eq!(count(conn, "SELECT 1 AS v")?, 1);
        Ok(())
    })
    .unwrap();
}

#[test]
fn functions_can_be_registered_on_their_own() {
    let mut conn = memory();
    register_functions(&mut conn).unwrap();
    register_functions(&mut conn).unwrap();
    assert_eq!(
        count(&mut conn, "SELECT gg_covers(NULL, 1, 1) IS NULL AS v").unwrap(),
        1
    );
}

#[test]
fn attached_database_is_read_only() {
    let (_dir, catalog) = serving(&demo());
    let mut conn = memory();
    with_attached(&mut conn, &catalog, &geo(), |conn, _| {
        assert!(conn.batch_execute("DELETE FROM geo.area_code").is_err());
        // The host's own tables are not.
        conn.batch_execute("INSERT INTO property VALUES (1, 0, 0, NULL)")?;
        Ok(())
    })
    .unwrap();
    // Nor are databases that the host attaches later.
    conn.batch_execute("ATTACH ':memory:' AS own; CREATE TABLE own.t (id INTEGER);")
        .unwrap();
}

#[test]
fn alias_is_validated() {
    let (_dir, catalog) = serving(&small());
    let mut conn = memory();
    let mut refused = |aliases: &[&str]| {
        let attach: Vec<_> = aliases
            .iter()
            .map(|a| Attach::published("demo", a))
            .collect();
        let result = with_attached(&mut conn, &catalog, &attach, |_, _| -> Result<()> {
            panic!("must not run")
        });
        assert!(
            matches!(result, Err(Error::InvalidArgument(_))),
            "{aliases:?}: {result:?}"
        );
        assert_eq!(schemas(&mut conn), ["main"]);
    };
    for alias in ["main", "TEMP", "", "a b", "a;b", "a'b", "1a", "é"] {
        refused(&["ok", alias]);
    }
    refused(&["geo", "geo"]);
    refused(&["geo", "GEO"]);
    let missing = with_attached(
        &mut conn,
        &catalog,
        &[
            Attach::published("demo", "geo"),
            Attach::published("nope", "x"),
        ],
        |_, _| Ok(()),
    );
    assert!(matches!(missing, Err(Error::NotFound(_))));
    assert_eq!(schemas(&mut conn), ["main"]);
    // An alias the host already uses stays the host's.
    conn.batch_execute("ATTACH ':memory:' AS mine; CREATE TABLE mine.t (id INTEGER);")
        .unwrap();
    let taken = with_attached(
        &mut conn,
        &catalog,
        &[Attach::published("demo", "mine")],
        |_, _| Ok(()),
    );
    assert!(taken.is_err());
    assert_eq!(
        count(&mut conn, "SELECT count(*) AS v FROM mine.t").unwrap(),
        0
    );
}

#[test]
fn a_release_file_that_is_another_ones_is_not_attached() {
    let (_dir, catalog) = catalog();
    let r1 = complete(&catalog, "demo", "r1", &small(), false);
    let r2 = complete(&catalog, "demo", "r2", &small(), true);
    let path = |run_id| catalog.layout().data_path(run_id);
    std::fs::copy(path(&r1.run_id), path(&r2.run_id)).unwrap();
    let mut conn = memory();
    let error = with_attached(&mut conn, &catalog, &geo(), |_, _| Ok(())).unwrap_err();
    assert!(
        error.to_string().contains("the release file names run"),
        "{error}"
    );
    assert_eq!(schemas(&mut conn), ["main"]);
}

#[test]
fn file_is_pinned_while_attached_and_released_after() {
    let (_dir, catalog) = catalog();
    let run = complete(&catalog, "demo", "r1", &small(), true);
    let mut conn = memory();
    with_attached(&mut conn, &catalog, &geo(), |conn, _| {
        assert!(!deletable(&catalog, &run));
        assert_eq!(count(conn, "SELECT count(*) AS v FROM geo.area")?, 1);
        Ok(())
    })
    .unwrap();
    assert_eq!(schemas(&mut conn), ["main"]);
    support::wait_until_free(&catalog.layout().lock_path(&run.run_id));
    catalog.gc().unwrap();
    assert!(!catalog.layout().data_path(&run.run_id).exists());
}

#[test]
fn closure_error_and_panic_still_detach_and_release() {
    for panics in [false, true] {
        let (_dir, catalog) = catalog();
        let run = complete(&catalog, "demo", "r1", &small(), true);
        let mut conn = memory();
        let result = catch_unwind(AssertUnwindSafe(|| {
            with_attached(&mut conn, &catalog, &geo(), |conn, _| -> Result<()> {
                count(conn, "SELECT count(*) AS v FROM geo.area")?;
                if panics {
                    panic!("on purpose")
                }
                Err(Error::Cancelled)
            })
        }));
        match result {
            Ok(result) => assert!(!panics && matches!(result, Err(Error::Cancelled))),
            Err(_) => assert!(panics),
        }
        assert_eq!(schemas(&mut conn), ["main"]);
        support::wait_until_free(&catalog.layout().lock_path(&run.run_id));
        assert!(deletable(&catalog, &run));
    }
}

#[test]
fn pin_is_kept_when_detach_fails() {
    let (_dir, catalog) = catalog();
    let run = complete(&catalog, "demo", "r1", &small(), true);
    let mut conn = memory();
    let result = with_attached(&mut conn, &catalog, &geo(), |conn, _| {
        conn.batch_execute("BEGIN")?;
        Ok(count(conn, "SELECT count(*) AS v FROM geo.area")?)
    });
    assert!(matches!(result, Err(Error::Sqlite(_))), "{result:?}");
    assert_eq!(schemas(&mut conn), ["main", "geo"]);
    assert!(!deletable(&catalog, &run));
    assert_eq!(
        count(&mut conn, "SELECT count(*) AS v FROM geo.area").unwrap(),
        1
    );
}

#[test]
fn swapped_connection_keeps_the_pin() {
    // The other connection may have something of its own under the same alias.
    for (setup, left) in [
        ("", &["main"][..]),
        ("ATTACH ':memory:' AS geo;", &["main", "geo"]),
    ] {
        let (_dir, catalog) = catalog();
        let run = complete(&catalog, "demo", "r1", &small(), true);
        let mut conn = memory();
        let mut original = None;
        let result = with_attached(&mut conn, &catalog, &geo(), |conn, _| {
            let mut other = memory();
            other.batch_execute(setup)?;
            original = Some(std::mem::replace(conn, other));
            Ok(())
        });
        assert!(matches!(result, Err(Error::Constraint(_))), "{result:?}");
        assert_eq!(schemas(&mut conn), left);
        assert!(!deletable(&catalog, &run));
        let mut original = original.unwrap();
        let areas = count(&mut original, "SELECT count(*) AS v FROM geo.area");
        assert_eq!(areas.unwrap(), 1);
    }
}

#[test]
fn eleventh_attach_reports_sqlites_limit() {
    let (_dir, catalog) = catalog();
    let run = complete(&catalog, "demo", "r1", &small(), true);
    let mut conn = memory();
    let attach: Vec<_> = (0..11)
        .map(|i| Attach::published("demo", &format!("a{i}")))
        .collect();
    let error = with_attached(&mut conn, &catalog, &attach, |_, _| Ok(())).unwrap_err();
    assert!(
        error.to_string().contains("too many attached databases"),
        "{error}"
    );
    assert_eq!(schemas(&mut conn), ["main"]);
    with_attached(&mut conn, &catalog, &attach[..10], |_, _| Ok(())).unwrap();
    support::wait_until_free(&catalog.layout().lock_path(&run.run_id));
    assert!(deletable(&catalog, &run));
}

#[test]
fn host_pragmas_do_not_matter() {
    let mut spec: Spec = demo();
    spec.measure_relations = false;
    let (dir, catalog) = serving(&spec);
    for (name, pragmas) in [
        ("a", "PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;"),
        (
            "b",
            "PRAGMA busy_timeout = 15000; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = OFF;",
        ),
    ] {
        let path = dir.path().join(format!("host-{name}.db"));
        let mut conn = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
        conn.batch_execute(pragmas).unwrap();
        conn.batch_execute("PRAGMA journal_mode = WAL;").unwrap();
        conn.batch_execute(HOST_TABLES).unwrap();
        let points = add_properties(&mut conn, 500);
        let joined = with_attached(&mut conn, &catalog, &geo(), |conn, _| {
            pairs(conn, &format!("{JOIN}{IN_USE}{ORDER}"))
        })
        .unwrap();
        assert_eq!(joined, by_api(&catalog, &points, &Filter::default()));
    }
}
