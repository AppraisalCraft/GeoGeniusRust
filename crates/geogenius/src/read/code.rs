//! Looking areas up by code.

use super::hierarchy::{Direction, require_depth};
use super::{AreaMatch, Filter, Hit, HitRow, MatchMethod, SeededMatch, Snapshot, required, seeded};
use crate::error::Result;
use diesel::prelude::*;
use diesel::sql_types::Text;

/// Where to look for a code. A code such as a slug can be unique only within a parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeOptions {
    /// Only areas below this one.
    pub parent_area_key: Option<String>,
    /// How many levels below. 1 is its direct children.
    pub parent_max_depth: u32,
}

impl Default for CodeOptions {
    fn default() -> Self {
        CodeOptions {
            parent_area_key: None,
            parent_max_depth: 1,
        }
    }
}

const REQUIRED: &str = "code type and code value are required";

impl Snapshot {
    /// The areas with this code, by area key.
    pub fn areas_by_code(
        &self,
        code_type: &str,
        code_value: &str,
        options: &CodeOptions,
        filter: &Filter,
    ) -> Result<Vec<AreaMatch>> {
        required(code_type, REQUIRED)?;
        required(code_value, REQUIRED)?;
        if let Some(parent) = &options.parent_area_key {
            required(parent, "area key is required")?;
            require_depth(options.parent_max_depth)?;
        }
        let hits = self.find(filter, |release, conditions| {
            let mut hits: Vec<Hit> = diesel::sql_query(format!(
                "SELECT area.id, area.area_key FROM area_code
                 CROSS JOIN area ON area.id = area_code.area_id
                 WHERE code_type = ? AND code_value = ?{conditions}"
            ))
            .bind::<Text, _>(code_type)
            .bind::<Text, _>(code_value)
            .load::<HitRow>(&mut release.conn)?
            .into_iter()
            .map(Hit::from)
            .collect();
            if let Some(parent) = &options.parent_area_key
                && !hits.is_empty()
            {
                let below = release.walk(parent, Direction::Down, &[], options.parent_max_depth)?;
                hits.retain(|hit| below.contains(&hit.area_id));
            }
            Ok(hits)
        })?;
        self.rows_by_key(hits, MatchMethod::Code)
    }

    /// `areas_by_code` for each value in turn.
    pub fn areas_by_code_many(
        &self,
        code_type: &str,
        code_values: &[String],
        options: &CodeOptions,
        filter: &Filter,
    ) -> Result<Vec<SeededMatch>> {
        required(code_type, REQUIRED)?;
        seeded(code_values, |value| {
            self.areas_by_code(code_type, value, options, filter)
        })
    }
}
