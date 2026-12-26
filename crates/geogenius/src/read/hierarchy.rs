//! Following relations between areas.

use super::{
    AreaMatch, Filter, MatchMethod, Open, SeededMatch, Snapshot, load_by_id, required, seeded,
};
use crate::error::{Error, Result};
use crate::geom::overlay::RelationType;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use std::collections::HashSet;

/// How to follow relations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraverseOptions {
    /// Follow only relations of these classes. Empty means all.
    pub classifications: Vec<RelationType>,
    /// How many levels to go. 1 is direct relations only.
    pub max_depth: u32,
}

impl Default for TraverseOptions {
    fn default() -> Self {
        TraverseOptions {
            classifications: Vec::new(),
            max_depth: 1,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Direction {
    Down,
    Up,
}

pub(super) fn require_depth(depth: u32) -> Result<()> {
    if depth < 1 {
        return Err(Error::InvalidArgument(
            "max depth must be at least 1".into(),
        ));
    }
    Ok(())
}

impl Snapshot {
    /// The areas below an area, by area key. The filter decides which of them are returned,
    /// not which are passed through on the way.
    pub fn children_of(
        &self,
        area_key: &str,
        options: &TraverseOptions,
        filter: &Filter,
    ) -> Result<Vec<AreaMatch>> {
        self.relatives(area_key, &[Direction::Down], options, filter)
    }

    /// The areas above an area, by area key.
    pub fn ancestors_of(
        &self,
        area_key: &str,
        options: &TraverseOptions,
        filter: &Filter,
    ) -> Result<Vec<AreaMatch>> {
        self.relatives(area_key, &[Direction::Up], options, filter)
    }

    /// The areas directly above or below an area, by area key.
    pub fn related_areas(
        &self,
        area_key: &str,
        classifications: &[RelationType],
        filter: &Filter,
    ) -> Result<Vec<AreaMatch>> {
        let options = TraverseOptions {
            classifications: classifications.to_vec(),
            max_depth: 1,
        };
        self.relatives(
            area_key,
            &[Direction::Down, Direction::Up],
            &options,
            filter,
        )
    }

    /// `children_of` for each area in turn.
    pub fn children_of_many(
        &self,
        area_keys: &[String],
        options: &TraverseOptions,
        filter: &Filter,
    ) -> Result<Vec<SeededMatch>> {
        seeded(area_keys, |key| self.children_of(key, options, filter))
    }

    /// `ancestors_of` for each area in turn.
    pub fn ancestors_of_many(
        &self,
        area_keys: &[String],
        options: &TraverseOptions,
        filter: &Filter,
    ) -> Result<Vec<SeededMatch>> {
        seeded(area_keys, |key| self.ancestors_of(key, options, filter))
    }

    /// `related_areas` for each area in turn.
    pub fn related_areas_many(
        &self,
        area_keys: &[String],
        classifications: &[RelationType],
        filter: &Filter,
    ) -> Result<Vec<SeededMatch>> {
        seeded(area_keys, |key| {
            self.related_areas(key, classifications, filter)
        })
    }

    fn relatives(
        &self,
        area_key: &str,
        directions: &[Direction],
        options: &TraverseOptions,
        filter: &Filter,
    ) -> Result<Vec<AreaMatch>> {
        required(area_key, "area key is required")?;
        require_depth(options.max_depth)?;
        let hits = self.find(filter, |release, conditions| {
            let mut ids = HashSet::new();
            for direction in directions {
                ids.extend(release.walk(
                    area_key,
                    *direction,
                    &options.classifications,
                    options.max_depth,
                )?);
            }
            release.hits(&ids.into_iter().collect::<Vec<_>>(), conditions)
        })?;
        self.rows_by_key(hits, MatchMethod::Relation)
    }
}

#[derive(QueryableByName)]
struct Id {
    #[diesel(sql_type = BigInt)]
    id: i64,
}

impl Open {
    /// Every area within `max_depth` steps of an area, itself left out. The shortest way to
    /// an area never visits one twice, so going level by level finds the same areas as
    /// following each path on its own.
    pub(super) fn walk(
        &mut self,
        area_key: &str,
        direction: Direction,
        classifications: &[RelationType],
        max_depth: u32,
    ) -> Result<HashSet<i64>> {
        let (from, to) = match direction {
            Direction::Down => ("parent_area_id", "child_area_id"),
            Direction::Up => ("child_area_id", "parent_area_id"),
        };
        let mut classes = String::new();
        if !classifications.is_empty() {
            let names: Vec<String> = classifications
                .iter()
                .map(|class| format!("'{}'", class.as_str()))
                .collect();
            classes = format!(" AND relation_type IN ({})", names.join(", "));
        }
        let mut level: Vec<i64> = diesel::sql_query("SELECT id FROM area WHERE area_key = ?")
            .bind::<Text, _>(area_key)
            .load::<Id>(&mut self.conn)?
            .into_iter()
            .map(|row| row.id)
            .collect();
        let start = level.first().copied();
        let mut seen: HashSet<i64> = level.iter().copied().collect();
        for _ in 0..max_depth {
            if level.is_empty() {
                break;
            }
            level = load_by_id::<Id>(
                &mut self.conn,
                &format!("SELECT {to} AS id FROM relation WHERE {from} IN"),
                &level,
                &classes,
            )?
            .into_iter()
            .map(|row| row.id)
            .filter(|id| seen.insert(*id))
            .collect();
        }
        if let Some(start) = start {
            seen.remove(&start);
        }
        Ok(seen)
    }
}
