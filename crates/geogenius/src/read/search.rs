//! Searching areas by name.

use super::{
    AreaMatch, Filter, Hit, Limit, MAX_BOUND_PARAMS, MatchMethod, Open, Snapshot, chunks,
    load_by_id, marks, required,
};
use crate::error::Result;
use crate::trigram::{SIMILARITY_THRESHOLD, normalize, similarity, trigrams};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use diesel::sqlite::Sqlite;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::collections::hash_map::Entry;

const NAME_COLUMNS: &str = "SELECT area_name.id AS name_id, area.id AS area_id, area.area_key,
    area_name.name, area_name.trigram_count
 FROM area_name CROSS JOIN area ON area.id = area_name.area_id WHERE";

#[derive(QueryableByName)]
struct NameRow {
    #[diesel(sql_type = BigInt)]
    name_id: i64,
    #[diesel(sql_type = BigInt)]
    area_id: i64,
    #[diesel(sql_type = Text)]
    area_key: String,
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = BigInt)]
    trigram_count: i64,
}

#[derive(QueryableByName)]
struct SharedRow {
    #[diesel(sql_type = BigInt)]
    name_id: i64,
    #[diesel(sql_type = BigInt)]
    shared: i64,
}

impl Snapshot {
    /// The areas with a name like the query, best first: similar to it, or starting with it.
    /// Upper and lower case are the same.
    pub fn search_areas(
        &self,
        query: &str,
        limit: Limit,
        filter: &Filter,
    ) -> Result<Vec<AreaMatch>> {
        let hits = self.ranked_names(query, limit, filter)?;
        self.rows(hits, MatchMethod::Name)
    }

    /// One hit per area, by score, matched name and area key.
    pub(super) fn ranked_names(
        &self,
        query: &str,
        limit: Limit,
        filter: &Filter,
    ) -> Result<Vec<Hit>> {
        required(query, "query is required")?;
        let grams: Vec<String> = trigrams(query).into_iter().collect();
        let mut hits = self.find(filter, |release, conditions| {
            release.named(query, &grams, conditions)
        })?;
        hits.sort_by(|a, b| best_first(a, b).then_with(|| a.area_key.cmp(&b.area_key)));
        limit.cut(&mut hits);
        Ok(hits)
    }
}

fn best_first(a: &Hit, b: &Hit) -> Ordering {
    let score = |hit: &Hit| hit.score.unwrap_or(0.0);
    score(b)
        .total_cmp(&score(a))
        .then_with(|| a.matched_name.cmp(&b.matched_name))
}

impl Open {
    /// The best matching name of every area that has one.
    fn named(&mut self, query: &str, grams: &[String], conditions: &str) -> Result<Vec<Hit>> {
        let shared = shared_trigrams(&mut self.conn, grams)?;
        // Even a name with no other trigrams scores no more than this.
        let possible: Vec<i64> = shared
            .iter()
            .filter(|(_, shared)| **shared as f64 / grams.len() as f64 >= SIMILARITY_THRESHOLD)
            .map(|(name_id, _)| *name_id)
            .collect();
        let similar = load_by_id::<NameRow>(
            &mut self.conn,
            &format!("{NAME_COLUMNS} area_name.id IN"),
            &possible,
            conditions,
        )?
        .into_iter()
        .filter_map(|row| {
            let shared = shared[&row.name_id];
            let total = grams.len() as i64 + row.trigram_count - shared;
            let score = shared as f64 / total as f64;
            (score >= SIMILARITY_THRESHOLD).then_some((row, score))
        });

        // Every string that starts with the prefix sorts between it and the prefix followed
        // by the last character there is.
        let prefix = normalize(query);
        let starting = diesel::sql_query(format!(
            "{NAME_COLUMNS} area_name.name_norm >= ? AND area_name.name_norm < ?{conditions}"
        ))
        .bind::<Text, _>(&prefix)
        .bind::<Text, _>(format!("{prefix}{}", char::MAX))
        .load::<NameRow>(&mut self.conn)?
        .into_iter()
        .map(|row| {
            let score = similarity(&row.name, query);
            (row, score)
        });

        let mut best: HashMap<i64, Hit> = HashMap::new();
        for (row, score) in similar.chain(starting) {
            let hit = Hit {
                area_id: row.area_id,
                area_key: row.area_key,
                matched_name: row.name,
                score: Some(score),
                ..Hit::default()
            };
            match best.entry(row.area_id) {
                Entry::Vacant(entry) => {
                    entry.insert(hit);
                }
                Entry::Occupied(mut entry) => {
                    if best_first(&hit, entry.get()).is_lt() {
                        entry.insert(hit);
                    }
                }
            }
        }
        Ok(best.into_values().collect())
    }
}

/// How many of the trigrams each name has, for names that have any.
fn shared_trigrams(conn: &mut SqliteConnection, grams: &[String]) -> Result<HashMap<i64, i64>> {
    let mut totals = HashMap::new();
    for grams in chunks(grams, MAX_BOUND_PARAMS) {
        let mut query = diesel::sql_query(shared_sql(grams.len())).into_boxed::<Sqlite>();
        for gram in grams {
            query = query.bind::<Text, _>(gram);
        }
        for row in query.load::<SharedRow>(conn)? {
            *totals.entry(row.name_id).or_insert(0) += row.shared;
        }
    }
    Ok(totals)
}

fn shared_sql(grams: usize) -> String {
    format!(
        "SELECT name_id, count(*) AS shared FROM name_trigram
         WHERE trigram IN ({}) GROUP BY name_id",
        marks(grams)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::schema_release::DDL;
    use diesel::connection::SimpleConnection;

    #[test]
    fn search_uses_the_trigram_table() {
        #[derive(QueryableByName)]
        struct Row {
            #[diesel(sql_type = Text)]
            detail: String,
        }
        let mut conn = SqliteConnection::establish(":memory:").unwrap();
        conn.batch_execute(DDL).unwrap();
        let plan: Vec<Row> = diesel::sql_query(format!(
            "EXPLAIN QUERY PLAN {}",
            shared_sql(2).replace('?', "'a'")
        ))
        .load(&mut conn)
        .unwrap();
        assert!(
            plan.iter()
                .any(|row| row.detail.starts_with("SEARCH name_trigram")),
            "{:?}",
            plan.iter().map(|row| &row.detail).collect::<Vec<_>>()
        );
    }
}
