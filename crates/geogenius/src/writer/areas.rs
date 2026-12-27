//! Area, name and code writes.

use super::ReleaseWriter;
use crate::error::{Error, Result};
use crate::keys::{compose_area_key, require_non_blank, validate_key};
use crate::store::cached::cached_sql;
use crate::trigram::{normalize, trigrams};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Double, Integer, Nullable, Text};
use std::collections::BTreeMap;

/// One area write. A later write of the same area replaces its centroid and its attributes, but
/// one that has none leaves those already there, because its source says nothing about them.
#[derive(Clone, Debug)]
pub struct AreaInput {
    pub authority_key: String,
    pub area_type_key: String,
    pub code: String,
    pub centroid: Option<(f64, f64)>,
    pub attributes: serde_json::Map<String, serde_json::Value>,
}

/// Name kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameKind {
    Official,
    Alias,
    Mailing,
    Abbreviation,
}

impl NameKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Official => "official",
            Self::Alias => "alias",
            Self::Mailing => "mailing",
            Self::Abbreviation => "abbreviation",
        }
    }
}

/// One name write.
#[derive(Clone, Debug)]
pub struct NameInput {
    pub area_key: String,
    pub name: String,
    pub kind: NameKind,
    pub locale: Option<String>,
}

/// One code write.
#[derive(Clone, Debug)]
pub struct CodeInput {
    pub area_key: String,
    pub code_type: String,
    pub code_value: String,
}

struct ReducedArea {
    authority_key: String,
    area_type_key: String,
    code: String,
    centroid: Option<(f64, f64)>,
    attributes: serde_json::Map<String, serde_json::Value>,
}

pub(crate) fn upsert_areas(writer: &mut ReleaseWriter, areas: &[AreaInput]) -> Result<()> {
    let mut reduced: BTreeMap<String, ReducedArea> = BTreeMap::new();
    for area in areas {
        validate_key(&area.authority_key, "authority")?;
        validate_key(&area.area_type_key, "area type")?;
        require_non_blank(&area.code, "code")?;
        if lookup_id(
            writer,
            "SELECT id AS v FROM authority WHERE key = ?",
            &area.authority_key,
        )?
        .is_none()
        {
            return Err(Error::NotFound(format!(
                "query returned no rows for authority key {}",
                area.authority_key
            )));
        }
        if lookup_id(
            writer,
            "SELECT id AS v FROM area_type WHERE key = ?",
            &area.area_type_key,
        )?
        .is_none()
        {
            return Err(Error::NotFound(format!(
                "query returned no rows for area type key {}",
                area.area_type_key
            )));
        }
        let key = compose_area_key(&area.authority_key, &area.area_type_key, &area.code);
        if let Some((lon, lat)) = area.centroid
            && !((-180.0..=180.0).contains(&lon) && (-90.0..=90.0).contains(&lat))
        {
            return Err(Error::InvalidArgument(format!(
                "centroid ({lon}, {lat}) of {key} is not a longitude and latitude"
            )));
        }
        let entry = reduced.entry(key).or_insert_with(|| ReducedArea {
            authority_key: area.authority_key.clone(),
            area_type_key: area.area_type_key.clone(),
            code: area.code.clone(),
            centroid: None,
            attributes: serde_json::Map::new(),
        });
        if area.centroid.is_some() {
            entry.centroid = area.centroid;
        }
        if !area.attributes.is_empty() {
            entry.attributes = area.attributes.clone();
        }
    }

    for (area_key, area) in reduced {
        let authority_id = lookup_id(
            writer,
            "SELECT id AS v FROM authority WHERE key = ?",
            &area.authority_key,
        )?
        .unwrap();
        let area_type_id = lookup_id(
            writer,
            "SELECT id AS v FROM area_type WHERE key = ?",
            &area.area_type_key,
        )?
        .unwrap();
        let attributes = super::canonical_json(area.attributes);
        let existing = lookup_area(writer, &area_key)?;
        match existing {
            None => {
                let (lon, lat, given) = match area.centroid {
                    Some((lon, lat)) => (Some(lon), Some(lat), 1),
                    None => (None, None, 0),
                };
                cached_sql(
                    "INSERT INTO area (
                        area_key, authority_id, area_type_id, code, official_name,
                        centroid_lon, centroid_lat, centroid_given, attributes
                     ) VALUES (?, ?, ?, ?, NULL, ?, ?, ?, ?)",
                )
                .bind::<Text, _>(&area_key)
                .bind::<BigInt, _>(authority_id)
                .bind::<BigInt, _>(area_type_id)
                .bind::<Text, _>(&area.code)
                .bind::<Nullable<Double>, _>(lon)
                .bind::<Nullable<Double>, _>(lat)
                .bind::<Integer, _>(given)
                .bind::<Text, _>(&attributes)
                .execute(writer.connection())?;
            }
            Some(current) => {
                let (lon, lat, given) = if let Some((lon, lat)) = area.centroid {
                    (Some(lon), Some(lat), 1)
                } else {
                    (current.lon, current.lat, current.given)
                };
                let given_attributes = (attributes != "{}").then_some(attributes);
                cached_sql(
                    "UPDATE area SET centroid_lon = ?, centroid_lat = ?, centroid_given = ?,
                        attributes = coalesce(?, attributes)
                     WHERE area_key = ?",
                )
                .bind::<Nullable<Double>, _>(lon)
                .bind::<Nullable<Double>, _>(lat)
                .bind::<Integer, _>(given)
                .bind::<Nullable<Text>, _>(given_attributes)
                .bind::<Text, _>(&area_key)
                .execute(writer.connection())?;
            }
        }
        let area_id = lookup_id(
            writer,
            "SELECT id AS v FROM area WHERE area_key = ?",
            &area_key,
        )?
        .unwrap();
        crate::writer::boundaries::sync_centroid_rtree(writer, area_id)?;
    }
    Ok(())
}

pub(crate) fn put_names(writer: &mut ReleaseWriter, names: &[NameInput]) -> Result<()> {
    let mut touched = Vec::new();
    for name in names {
        require_non_blank(&name.name, "name")?;
        let Some(area_id) = lookup_id(
            writer,
            "SELECT id AS v FROM area WHERE area_key = ?",
            &name.area_key,
        )?
        else {
            return Err(Error::NotFound(format!(
                "query returned no rows for area key {}",
                name.area_key
            )));
        };
        if existing_name(writer, area_id, name)? {
            touched.push(area_id);
            continue;
        }
        let grams = trigrams(&name.name);
        let name_norm = normalize(&name.name);
        cached_sql(
            "INSERT INTO area_name (area_id, name, kind, locale, name_norm, trigram_count)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind::<BigInt, _>(area_id)
        .bind::<Text, _>(&name.name)
        .bind::<Text, _>(name.kind.as_str())
        .bind::<Nullable<Text>, _>(name.locale.as_deref())
        .bind::<Text, _>(&name_norm)
        .bind::<Integer, _>(grams.len() as i32)
        .execute(writer.connection())?;
        let name_id = last_id(writer)?;
        for gram in grams {
            cached_sql("INSERT INTO name_trigram (trigram, name_id) VALUES (?, ?)")
                .bind::<Text, _>(&gram)
                .bind::<BigInt, _>(name_id)
                .execute(writer.connection())?;
        }
        touched.push(area_id);
    }
    touched.sort_unstable();
    touched.dedup();
    for area_id in touched {
        refresh_official_name(writer, area_id)?;
    }
    Ok(())
}

pub(crate) fn put_codes(writer: &mut ReleaseWriter, codes: &[CodeInput]) -> Result<()> {
    for code in codes {
        validate_key(&code.code_type, "code type")?;
        require_non_blank(&code.code_value, "code value")?;
        let Some(area_id) = lookup_id(
            writer,
            "SELECT id AS v FROM area WHERE area_key = ?",
            &code.area_key,
        )?
        else {
            return Err(Error::NotFound(format!(
                "query returned no rows for area key {}",
                code.area_key
            )));
        };
        cached_sql(
            "INSERT INTO area_code (area_id, code_type, code_value) VALUES (?, ?, ?)
             ON CONFLICT(area_id, code_type, code_value) DO NOTHING",
        )
        .bind::<BigInt, _>(area_id)
        .bind::<Text, _>(&code.code_type)
        .bind::<Text, _>(&code.code_value)
        .execute(writer.connection())?;
    }
    Ok(())
}

/// Asks for names with and without a locale separately, because each has an index of its own
/// and SQLite can use neither for a query that covers both.
const OFFICIAL_NAME: &str = "
    SELECT name AS v FROM (
        SELECT locale, name FROM area_name
        WHERE area_id = ? AND kind = 'official' AND locale IS NULL
        UNION ALL
        SELECT locale, name FROM area_name
        WHERE area_id = ? AND kind = 'official' AND locale IS NOT NULL
    )
    ORDER BY locale IS NOT NULL, locale, name LIMIT 1";

fn refresh_official_name(writer: &mut ReleaseWriter, area_id: i64) -> Result<()> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        v: String,
    }
    let selected = cached_sql(OFFICIAL_NAME)
        .bind::<BigInt, _>(area_id)
        .bind::<BigInt, _>(area_id)
        .load::<Row>(writer.connection())?
        .into_iter()
        .next()
        .map(|row| row.v);
    cached_sql("UPDATE area SET official_name = ? WHERE id = ?")
        .bind::<Nullable<Text>, _>(selected.as_deref())
        .bind::<BigInt, _>(area_id)
        .execute(writer.connection())?;
    Ok(())
}

fn existing_name(writer: &mut ReleaseWriter, area_id: i64, name: &NameInput) -> Result<bool> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }
    let rows = if let Some(locale) = name.locale.as_deref() {
        cached_sql(
            "SELECT count(*) AS v FROM area_name
             WHERE area_id = ? AND kind = ? AND name = ? AND locale = ?",
        )
        .bind::<BigInt, _>(area_id)
        .bind::<Text, _>(name.kind.as_str())
        .bind::<Text, _>(&name.name)
        .bind::<Text, _>(locale)
        .load::<Row>(writer.connection())?
    } else {
        cached_sql(
            "SELECT count(*) AS v FROM area_name
             WHERE area_id = ? AND kind = ? AND name = ? AND locale IS NULL",
        )
        .bind::<BigInt, _>(area_id)
        .bind::<Text, _>(name.kind.as_str())
        .bind::<Text, _>(&name.name)
        .load::<Row>(writer.connection())?
    };
    Ok(rows.into_iter().next().is_some_and(|row| row.v > 0))
}

struct StoredArea {
    lon: Option<f64>,
    lat: Option<f64>,
    given: i32,
}

fn lookup_area(writer: &mut ReleaseWriter, area_key: &str) -> Result<Option<StoredArea>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Nullable<Double>)]
        lon: Option<f64>,
        #[diesel(sql_type = Nullable<Double>)]
        lat: Option<f64>,
        #[diesel(sql_type = Integer)]
        given: i32,
    }
    Ok(cached_sql(
        "SELECT centroid_lon AS lon, centroid_lat AS lat, centroid_given AS given
         FROM area WHERE area_key = ?",
    )
    .bind::<Text, _>(area_key)
    .load::<Row>(writer.connection())?
    .into_iter()
    .next()
    .map(|row| StoredArea {
        lon: row.lon,
        lat: row.lat,
        given: row.given,
    }))
}

fn lookup_id(writer: &mut ReleaseWriter, sql: &'static str, key: &str) -> Result<Option<i64>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }
    Ok(cached_sql(sql)
        .bind::<Text, _>(key)
        .load::<Row>(writer.connection())?
        .into_iter()
        .next()
        .map(|row| row.v))
}

fn last_id(writer: &mut ReleaseWriter) -> Result<i64> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }
    Ok(cached_sql("SELECT last_insert_rowid() AS v")
        .load::<Row>(writer.connection())?
        .into_iter()
        .next()
        .unwrap()
        .v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::schema_release::DDL;
    use diesel::connection::SimpleConnection;

    #[test]
    fn choosing_an_official_name_never_scans_every_name() {
        #[derive(QueryableByName)]
        struct Row {
            #[diesel(sql_type = Text)]
            detail: String,
        }
        let mut conn = SqliteConnection::establish(":memory:").unwrap();
        conn.batch_execute(DDL).unwrap();
        let sql = format!("EXPLAIN QUERY PLAN {}", OFFICIAL_NAME.replace('?', "1"));
        let plan: Vec<Row> = diesel::sql_query(sql).load(&mut conn).unwrap();
        let steps: Vec<_> = plan.iter().map(|row| row.detail.as_str()).collect();
        let searches = steps
            .iter()
            .filter(|step| step.starts_with("SEARCH area_name USING"))
            .count();
        assert_eq!(searches, 2, "{steps:?}");
        assert!(
            !steps.iter().any(|step| step.starts_with("SCAN area_name")),
            "{steps:?}"
        );
    }
}
