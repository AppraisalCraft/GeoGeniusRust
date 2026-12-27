//! Joining a release with the tables of a host's own Diesel connection.

use crate::catalog::{Catalog, ReleaseInfo, ReleasePin, ReleaseSelector};
use crate::error::{Error, Result};
use crate::geom::covers::covers_point;
use crate::geom::geodesic::distance_to_m;
use crate::geom::wkb::decode;
use crate::ids::ReleaseId;
use crate::uri::file_uri;
use diesel::backend::Backend;
use diesel::deserialize::{FromSql, FromSqlRow};
use diesel::prelude::*;
use diesel::sql_types::{Binary, Nullable, Text};
use diesel::sqlite::Sqlite;
use geo_types::MultiPolygon;

mod functions {
    use diesel::sql_types::{Binary, Double, Nullable};

    diesel::define_sql_function! {
        /// Whether a stored boundary contains a point, edges included.
        fn gg_covers(
            geom: Nullable<Binary>, lon: Nullable<Double>, lat: Nullable<Double>
        ) -> Nullable<Bool>;
    }
    diesel::define_sql_function! {
        /// Metres from a point to a stored boundary, 0 when it contains the point.
        fn gg_distance_m(
            geom: Nullable<Binary>, lon: Nullable<Double>, lat: Nullable<Double>
        ) -> Nullable<Double>;
    }
}
pub use functions::{gg_covers, gg_distance_m};

/// A geometry argument. Bytes that are not WKB fail the statement.
#[derive(Debug, FromSqlRow)]
#[diesel(sql_type = Binary)]
struct Shape(MultiPolygon<f64>);

impl FromSql<Binary, Sqlite> for Shape {
    fn from_sql(value: <Sqlite as Backend>::RawValue<'_>) -> diesel::deserialize::Result<Self> {
        let bytes = <*const [u8] as FromSql<Binary, Sqlite>>::from_sql(value)?;
        // SAFETY: SQLite keeps an argument's bytes until the function returns.
        Ok(Shape(decode(unsafe { &*bytes })?))
    }
}

/// Add `gg_covers(geom, lon, lat)` and `gg_distance_m(geom, lon, lat)` to a connection.
/// They answer exactly as the Rust API does. A NULL argument gives NULL.
pub fn register_functions(conn: &mut SqliteConnection) -> Result<()> {
    functions::gg_covers_utils::register_impl(
        conn,
        |geom: Option<Shape>, lon: Option<f64>, lat: Option<f64>| {
            Some(covers_point(&geom?.0, lon?, lat?))
        },
    )?;
    functions::gg_distance_m_utils::register_impl(
        conn,
        |geom: Option<Shape>, lon: Option<f64>, lat: Option<f64>| {
            Some(distance_to_m(&geom?.0, lon?, lat?))
        },
    )?;
    Ok(())
}

/// A release to attach, and the schema name to attach it as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attach {
    pub release: ReleaseSelector,
    /// Letters, digits and underscores.
    pub alias: String,
}

impl Attach {
    /// The published release of a collection.
    pub fn published(collection: &str, alias: &str) -> Attach {
        Attach {
            release: ReleaseSelector::Published(collection.into()),
            alias: alias.into(),
        }
    }

    pub fn release(release_id: &ReleaseId, alias: &str) -> Attach {
        Attach {
            release: ReleaseSelector::Release(*release_id),
            alias: alias.into(),
        }
    }
}

/// Run `f` with releases attached to a connection, read-only. `f` also gets the releases, in
/// the order they were asked for. The functions of `register_functions` are available.
///
/// Which areas contain each row of a host table:
///
/// ```sql
/// SELECT p.id, a.area_key
/// FROM property p
/// CROSS JOIN geo.boundary_rtree r
///     ON r.min_x <= p.lon AND r.max_x >= p.lon AND r.min_y <= p.lat AND r.max_y >= p.lat
/// CROSS JOIN geo.boundary b
///     ON b.area_id = r.id AND b.display_tier = 0 AND gg_covers(b.geom, p.lon, p.lat)
/// CROSS JOIN geo.area a ON a.id = b.area_id
/// WHERE a.retired_at IS NULL
/// ```
///
/// Write `CROSS JOIN`: it makes SQLite keep this order. With a plain `JOIN` it may test every
/// boundary against every row, which gives the same answer hundreds of times slower.
///
/// Every release is detached afterwards, also when `f` fails or panics. Do not leave a
/// transaction open that has read an attached release, and do not put another connection in
/// the place of this one: then a release cannot be detached, this returns an error, and the
/// file stays protected from deletion until the process ends.
pub fn with_attached<T>(
    conn: &mut SqliteConnection,
    catalog: &Catalog,
    attach: &[Attach],
    f: impl FnOnce(&mut SqliteConnection, &[ReleaseInfo]) -> Result<T>,
) -> Result<T> {
    check_aliases(attach)?;
    register_functions(conn)?;
    let mut attached = Attached {
        conn,
        held: Vec::new(),
    };
    for request in attach {
        attached.add(catalog, request)?;
    }
    let releases: Vec<ReleaseInfo> = attached
        .held
        .iter()
        .map(|held| held.pin.info().clone())
        .collect();
    let result = f(attached.conn, &releases);
    let detached = attached.detach();
    let value = result?;
    detached?;
    Ok(value)
}

fn check_aliases(attach: &[Attach]) -> Result<()> {
    let mut seen: Vec<String> = Vec::new();
    for Attach { alias, .. } in attach {
        // SQLite compares schema names without case.
        let name = alias.to_ascii_lowercase();
        let word = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !word || name == "main" || name == "temp" {
            return Err(Error::InvalidArgument(format!(
                "{alias:?} cannot be used as an alias"
            )));
        }
        if seen.contains(&name) {
            return Err(Error::InvalidArgument(format!(
                "alias {alias:?} is used twice"
            )));
        }
        seen.push(name);
    }
    Ok(())
}

struct Held {
    alias: String,
    /// The file as SQLite names it.
    file: String,
    pin: ReleasePin,
}

/// What is attached. Dropping it detaches everything, which is how a panic is handled.
struct Attached<'c> {
    conn: &'c mut SqliteConnection,
    held: Vec<Held>,
}

impl Attached<'_> {
    fn add(&mut self, catalog: &Catalog, request: &Attach) -> Result<()> {
        let pin = match &request.release {
            ReleaseSelector::Release(id) => catalog.pin_release(id)?,
            ReleaseSelector::Published(collection) => {
                catalog.pin_published(collection)?.ok_or_else(|| {
                    Error::NotFound(format!("collection {collection} has no published release"))
                })?
            }
        };
        catalog.open_pinned(&pin)?;
        let uri = file_uri(pin.path(), "mode=ro&immutable=1")?;
        self.conn.attach_database(&uri, &request.alias)?;
        // Held from here on, so that an error below detaches it too.
        self.held.push(Held {
            alias: request.alias.clone(),
            file: String::new(),
            pin,
        });
        let file = attached_file(self.conn, &request.alias)?;
        if let (Some(held), Some(file)) = (self.held.last_mut(), file) {
            held.file = file;
        }
        Ok(())
    }

    /// Detach everything, last first. A pin is let go only when its file is certainly no
    /// longer attached.
    fn detach(&mut self) -> Result<()> {
        let mut outcome = Ok(());
        while let Some(held) = self.held.pop() {
            let detached = match attached_file(self.conn, &held.alias) {
                Ok(Some(file)) if file == held.file => {
                    self.conn.detach_database(&held.alias).map_err(Error::from)
                }
                Ok(_) => Err(Error::Constraint(format!(
                    "{} is no longer the release that was attached",
                    held.alias
                ))),
                Err(error) => Err(error),
            };
            if let Err(error) = detached {
                std::mem::forget(held.pin);
                outcome = Err(error);
            }
        }
        outcome
    }
}

impl Drop for Attached<'_> {
    fn drop(&mut self) {
        // Nothing is left to detach unless something else has already failed.
        let _ = self.detach();
    }
}

fn attached_file(conn: &mut SqliteConnection, alias: &str) -> Result<Option<String>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Nullable<Text>)]
        file: Option<String>,
    }
    let rows: Vec<Row> = diesel::sql_query("SELECT file FROM pragma_database_list WHERE name = ?")
        .bind::<Text, _>(alias)
        .load(conn)?;
    Ok(rows.into_iter().next().and_then(|row| row.file))
}

/// Define a module of Diesel tables for a release attached under the same name:
///
/// ```
/// geogenius::attached_tables!(geo);
/// # fn main() {}
/// ```
///
/// Call it once per alias, in a crate that depends on Diesel. To use a table together with
/// one of your own, also call
/// `diesel::allow_tables_to_appear_in_same_query!(property, geo::area)`.
#[macro_export]
macro_rules! attached_tables {
    ($alias:ident) => {
        pub mod $alias {
            ::diesel::table! {
                $alias.authority (id) {
                    id -> BigInt,
                    key -> Text,
                    name -> Text,
                }
            }
            ::diesel::table! {
                $alias.area_type (id) {
                    id -> BigInt,
                    key -> Text,
                    rank -> Integer,
                    requires_geometry -> Nullable<Bool>,
                }
            }
            ::diesel::table! {
                $alias.area (id) {
                    id -> BigInt,
                    area_key -> Text,
                    authority_id -> BigInt,
                    area_type_id -> BigInt,
                    code -> Text,
                    official_name -> Nullable<Text>,
                    centroid_lon -> Nullable<Double>,
                    centroid_lat -> Nullable<Double>,
                    centroid_given -> Bool,
                    attributes -> Text,
                    retired_at -> Nullable<Text>,
                    successor_area_key -> Nullable<Text>,
                }
            }
            ::diesel::table! {
                $alias.area_name (id) {
                    id -> BigInt,
                    area_id -> BigInt,
                    name -> Text,
                    kind -> Text,
                    locale -> Nullable<Text>,
                    name_norm -> Text,
                    trigram_count -> BigInt,
                }
            }
            ::diesel::table! {
                $alias.area_code (area_id, code_type, code_value) {
                    area_id -> BigInt,
                    code_type -> Text,
                    code_value -> Text,
                }
            }
            ::diesel::table! {
                $alias.boundary (area_id, display_tier) {
                    area_id -> BigInt,
                    display_tier -> Integer,
                    source_release_id -> BigInt,
                    geom -> Binary,
                    display_geom -> Binary,
                    repaired -> Bool,
                    area_m2 -> Double,
                    valid_from -> Nullable<Text>,
                    valid_to -> Nullable<Text>,
                    source_properties -> Text,
                }
            }
            ::diesel::table! {
                $alias.relation (parent_area_id, child_area_id) {
                    parent_area_id -> BigInt,
                    child_area_id -> BigInt,
                    relation_type -> Text,
                    intersection_area_m2 -> Nullable<Double>,
                    parent_coverage -> Nullable<Double>,
                    child_coverage -> Nullable<Double>,
                }
            }
            ::diesel::joinable!(area -> authority (authority_id));
            ::diesel::joinable!(area -> area_type (area_type_id));
            ::diesel::joinable!(area_name -> area (area_id));
            ::diesel::joinable!(area_code -> area (area_id));
            ::diesel::joinable!(boundary -> area (area_id));
            ::diesel::allow_tables_to_appear_in_same_query!(
                authority, area_type, area, area_name, area_code, boundary, relation,
            );
        }
    };
}
