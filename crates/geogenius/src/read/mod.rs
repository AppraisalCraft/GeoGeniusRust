//! Reading releases: by point, shape, distance, code, name and relation.

mod code;
mod hierarchy;
mod resolve;
mod search;
mod spatial;

pub use code::CodeOptions;
pub use hierarchy::TraverseOptions;
pub use resolve::{ResolveInput, Strategy};
pub use spatial::BoundaryGeometry;

use crate::catalog::{Catalog, ReleaseInfo, ReleasePin};
use crate::error::{Error, Result};
use crate::ids::ReleaseId;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Double, Integer, Nullable, Text};
use diesel::sqlite::Sqlite;
use serde::Serialize;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};

/// The most values bound in one statement.
pub(crate) const MAX_BOUND_PARAMS: usize = 500;

/// Values in groups small enough to bind.
pub(crate) fn chunks<T>(values: &[T], size: usize) -> std::slice::Chunks<'_, T> {
    values.chunks(size)
}

/// Which areas a read may return. The default is every area in use of every published release.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// Only these collections. Empty means all.
    pub collections: Vec<String>,
    /// Only these area types. Empty means all.
    pub types: Vec<String>,
    /// This completed release, published or not, in place of the published ones.
    pub release: Option<ReleaseId>,
    pub include_retired: bool,
}

/// How many rows a read returns at most.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Limit {
    /// 50.
    #[default]
    Default,
    None,
    At(u32),
}

impl Limit {
    fn cut<T>(self, rows: &mut Vec<T>) {
        match self {
            Limit::Default => rows.truncate(50),
            Limit::None => {}
            Limit::At(limit) => rows.truncate(limit as usize),
        }
    }
}

/// Which kind of read found an area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MatchMethod {
    Containment,
    Overlap,
    Proximity,
    Code,
    Name,
    Relation,
}

impl MatchMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            MatchMethod::Containment => "containment",
            MatchMethod::Overlap => "overlap",
            MatchMethod::Proximity => "proximity",
            MatchMethod::Code => "code",
            MatchMethod::Name => "name",
            MatchMethod::Relation => "relation",
        }
    }
}

impl Serialize for MatchMethod {
    fn serialize<S: serde::Serializer>(&self, to: S) -> std::result::Result<S::Ok, S::Error> {
        to.serialize_str(self.as_str())
    }
}

/// One area found by a read.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[non_exhaustive]
pub struct AreaMatch {
    pub collection_key: String,
    pub release_key: String,
    pub release_id: ReleaseId,
    pub area_key: String,
    pub authority: String,
    pub area_type: String,
    pub type_rank: i32,
    /// The official name.
    pub name: Option<String>,
    /// Code type to its values, sorted.
    pub codes: BTreeMap<String, Vec<String>>,
    /// Longitude, latitude.
    pub centroid: Option<(f64, f64)>,
    pub attributes: serde_json::Map<String, serde_json::Value>,
    pub match_method: MatchMethod,
    /// Set by proximity.
    pub distance_m: Option<f64>,
    /// Set by overlap, as are the two percentages.
    pub intersection_area_m2: Option<f64>,
    pub coverage_of_input: Option<f64>,
    pub coverage_of_area: Option<f64>,
    /// Name similarity, 0 to 1.
    pub score: Option<f64>,
}

/// An area found by a read of many inputs, with the input that found it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[non_exhaustive]
pub struct SeededMatch {
    pub seed_key: String,
    pub area: AreaMatch,
}

/// The releases that were published at one time. While it exists it keeps answering from
/// them, whatever is published or retired meanwhile. A release named by `Filter::release` is
/// opened when first asked for and then stays open too.
///
/// Reads block. Use one snapshot per thread; it can be moved between threads.
pub struct Snapshot {
    catalog: Catalog,
    open: RefCell<Vec<Open>>,
}

/// One open release file.
struct Open {
    // Closed before the pin that keeps the file from being deleted.
    conn: SqliteConnection,
    pin: ReleasePin,
    published: bool,
    /// Key and rank of each area type, by id.
    types: HashMap<i64, (String, i32)>,
}

/// An area found, before the rest of its row is read.
#[derive(Default)]
struct Hit {
    /// Position in `Snapshot::open`.
    release: usize,
    area_id: i64,
    area_key: String,
    matched_name: String,
    distance_m: Option<f64>,
    intersection_area_m2: Option<f64>,
    coverage_of_input: Option<f64>,
    coverage_of_area: Option<f64>,
    score: Option<f64>,
}

#[derive(QueryableByName)]
struct HitRow {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Text)]
    area_key: String,
}

impl From<HitRow> for Hit {
    fn from(row: HitRow) -> Hit {
        Hit {
            area_id: row.id,
            area_key: row.area_key,
            ..Hit::default()
        }
    }
}

impl Catalog {
    /// Pin and open the published release of every collection.
    pub fn snapshot(&self) -> Result<Snapshot> {
        let mut open = Vec::new();
        for collection in self.published_collections()? {
            if let Some(pin) = self.pin_published(&collection)? {
                open.push(Open::new(self, pin, true)?);
            }
        }
        Ok(Snapshot {
            catalog: self.clone(),
            open: RefCell::new(open),
        })
    }
}

impl Snapshot {
    /// The published releases this answers from, by collection.
    pub fn releases(&self) -> Vec<ReleaseInfo> {
        self.open
            .borrow()
            .iter()
            .filter(|release| release.published)
            .map(|release| release.pin.info().clone())
            .collect()
    }

    /// Run `find` on every release the filter selects. It gets the filter's conditions on
    /// the table `area`, ready to end a WHERE clause.
    fn find(
        &self,
        filter: &Filter,
        mut find: impl FnMut(&mut Open, &str) -> Result<Vec<Hit>>,
    ) -> Result<Vec<Hit>> {
        let mut open = self.open.borrow_mut();
        if let Some(id) = &filter.release
            && !open.iter().any(|release| release.pin.info().id == *id)
        {
            let pin = self.catalog.pin_release(id)?;
            open.push(Open::new(&self.catalog, pin, false)?);
        }
        let mut hits = Vec::new();
        for (position, release) in open.iter_mut().enumerate() {
            let info = release.pin.info();
            let selected = match &filter.release {
                Some(id) => info.id == *id,
                None => release.published,
            };
            let wanted =
                filter.collections.is_empty() || filter.collections.contains(&info.collection_key);
            if !selected || !wanted {
                continue;
            }
            let Some(conditions) = release.conditions(filter) else {
                continue;
            };
            for mut hit in find(release, &conditions)? {
                hit.release = position;
                hits.push(hit);
            }
        }
        Ok(hits)
    }

    /// Complete rows for the hits, in their order.
    fn rows(&self, hits: Vec<Hit>, method: MatchMethod) -> Result<Vec<AreaMatch>> {
        let mut ids: BTreeMap<usize, Vec<i64>> = BTreeMap::new();
        for hit in &hits {
            ids.entry(hit.release).or_default().push(hit.area_id);
        }
        let mut open = self.open.borrow_mut();
        let mut rows = HashMap::new();
        for (release, ids) in ids {
            for (id, row) in open[release].hydrate(&ids, method)? {
                rows.insert((release, id), row);
            }
        }
        hits.into_iter()
            .map(|hit| {
                let row = rows
                    .remove(&(hit.release, hit.area_id))
                    .ok_or_else(|| Error::Constraint(format!("{} disappeared", hit.area_key)))?;
                Ok(AreaMatch {
                    distance_m: hit.distance_m,
                    intersection_area_m2: hit.intersection_area_m2,
                    coverage_of_input: hit.coverage_of_input,
                    coverage_of_area: hit.coverage_of_area,
                    score: hit.score,
                    ..row
                })
            })
            .collect()
    }

    /// Complete rows ordered by area key.
    fn rows_by_key(&self, mut hits: Vec<Hit>, method: MatchMethod) -> Result<Vec<AreaMatch>> {
        hits.sort_by(|a, b| a.area_key.cmp(&b.area_key));
        self.rows(hits, method)
    }
}

/// The results of each seed in turn.
fn seeded(
    seeds: &[String],
    mut read: impl FnMut(&str) -> Result<Vec<AreaMatch>>,
) -> Result<Vec<SeededMatch>> {
    let mut found = Vec::new();
    for seed in seeds {
        found.extend(read(seed)?.into_iter().map(|area| SeededMatch {
            seed_key: seed.clone(),
            area,
        }));
    }
    Ok(found)
}

impl Open {
    fn new(catalog: &Catalog, pin: ReleasePin, published: bool) -> Result<Open> {
        #[derive(QueryableByName)]
        struct Row {
            #[diesel(sql_type = BigInt)]
            id: i64,
            #[diesel(sql_type = Text)]
            key: String,
            #[diesel(sql_type = Integer)]
            rank: i32,
        }
        let mut conn = catalog.open_pinned(&pin)?;
        let types = diesel::sql_query("SELECT id, key, rank FROM area_type")
            .load::<Row>(&mut conn)?
            .into_iter()
            .map(|row| (row.id, (row.key, row.rank)))
            .collect();
        Ok(Open {
            conn,
            pin,
            published,
            types,
        })
    }

    /// `None` when the release has none of the wanted types.
    fn conditions(&self, filter: &Filter) -> Option<String> {
        let mut sql = String::new();
        if !filter.include_retired {
            sql.push_str(" AND area.retired_at IS NULL");
        }
        if !filter.types.is_empty() {
            let ids: Vec<String> = self
                .types
                .iter()
                .filter(|(_, (key, _))| filter.types.contains(key))
                .map(|(id, _)| id.to_string())
                .collect();
            if ids.is_empty() {
                return None;
            }
            // The unary plus keeps SQLite from starting at an index on the type.
            sql.push_str(&format!(" AND +area.area_type_id IN ({})", ids.join(", ")));
        }
        Some(sql)
    }

    /// Those of the areas that meet the conditions.
    fn hits(&mut self, area_ids: &[i64], conditions: &str) -> Result<Vec<Hit>> {
        Ok(load_by_id::<HitRow>(
            &mut self.conn,
            "SELECT area.id, area.area_key FROM area WHERE area.id IN",
            area_ids,
            conditions,
        )?
        .into_iter()
        .map(Hit::from)
        .collect())
    }

    fn hydrate(&mut self, ids: &[i64], method: MatchMethod) -> Result<Vec<(i64, AreaMatch)>> {
        let mut codes: HashMap<i64, BTreeMap<String, Vec<String>>> = HashMap::new();
        for row in load_by_id::<CodeRow>(
            &mut self.conn,
            "SELECT area_id, code_type, code_value FROM area_code WHERE area_id IN",
            ids,
            " ORDER BY area_id, code_type, code_value",
        )? {
            codes
                .entry(row.area_id)
                .or_default()
                .entry(row.code_type)
                .or_default()
                .push(row.code_value);
        }
        let info = self.pin.info();
        load_by_id::<AreaRow>(
            &mut self.conn,
            "SELECT area.id, area.area_key, authority.key AS authority, area.area_type_id,
                area.official_name, area.centroid_lon, area.centroid_lat, area.attributes
             FROM area JOIN authority ON authority.id = area.authority_id WHERE area.id IN",
            ids,
            "",
        )?
        .into_iter()
        .map(|row| {
            let (area_type, type_rank) = self.types[&row.area_type_id].clone();
            let attributes = serde_json::from_str(&row.attributes).map_err(|error| {
                Error::Constraint(format!("attributes of {}: {error}", row.area_key))
            })?;
            Ok((
                row.id,
                AreaMatch {
                    collection_key: info.collection_key.clone(),
                    release_key: info.release_key.clone(),
                    release_id: info.id,
                    area_key: row.area_key,
                    authority: row.authority,
                    area_type,
                    type_rank,
                    name: row.official_name,
                    codes: codes.remove(&row.id).unwrap_or_default(),
                    centroid: row.centroid_lon.zip(row.centroid_lat),
                    attributes,
                    match_method: method,
                    distance_m: None,
                    intersection_area_m2: None,
                    coverage_of_input: None,
                    coverage_of_area: None,
                    score: None,
                },
            ))
        })
        .collect()
    }
}

/// Run `{before} (ids){after}` for as many ids at a time as can be bound.
fn load_by_id<T>(
    conn: &mut SqliteConnection,
    before: &str,
    ids: &[i64],
    after: &str,
) -> Result<Vec<T>>
where
    T: QueryableByName<Sqlite> + 'static,
{
    let mut rows = Vec::new();
    for ids in chunks(ids, MAX_BOUND_PARAMS) {
        let sql = format!("{before} ({}){after}", marks(ids.len()));
        let mut query = diesel::sql_query(sql).into_boxed::<Sqlite>();
        for id in ids {
            query = query.bind::<BigInt, _>(*id);
        }
        rows.extend(query.load::<T>(conn)?);
    }
    Ok(rows)
}

/// `?, ?, ?`
fn marks(count: usize) -> String {
    vec!["?"; count].join(", ")
}

fn required(value: &str, message: &str) -> Result<()> {
    if value.trim().is_empty() {
        Err(Error::InvalidArgument(message.into()))
    } else {
        Ok(())
    }
}

#[derive(QueryableByName)]
struct CodeRow {
    #[diesel(sql_type = BigInt)]
    area_id: i64,
    #[diesel(sql_type = Text)]
    code_type: String,
    #[diesel(sql_type = Text)]
    code_value: String,
}

#[derive(QueryableByName)]
struct AreaRow {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Text)]
    area_key: String,
    #[diesel(sql_type = Text)]
    authority: String,
    #[diesel(sql_type = BigInt)]
    area_type_id: i64,
    #[diesel(sql_type = Nullable<Text>)]
    official_name: Option<String>,
    #[diesel(sql_type = Nullable<Double>)]
    centroid_lon: Option<f64>,
    #[diesel(sql_type = Nullable<Double>)]
    centroid_lat: Option<f64>,
    #[diesel(sql_type = Text)]
    attributes: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_never_exceed_the_bind_budget() {
        let sizes = |count: usize| -> Vec<usize> {
            chunks(&vec![0; count], MAX_BOUND_PARAMS)
                .map(<[i32]>::len)
                .collect()
        };
        assert_eq!(sizes(2_000), [500; 4]);
        assert_eq!(sizes(501), [500, 1]);
        assert!(sizes(0).is_empty());
    }

    #[test]
    fn a_snapshot_can_move_between_threads() {
        fn send<T: Send>() {}
        send::<Snapshot>();
    }
}
