//! Trying one kind of read after another until one finds something.

use super::hierarchy::Direction;
use super::{AreaMatch, CodeOptions, Filter, Limit, MatchMethod, Snapshot, required};
use crate::error::{Error, Result};
use serde::Deserialize;
use std::collections::HashSet;

/// One way to find areas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Strategy {
    Containment,
    Code,
    Name,
    Proximity,
}

/// What is known about a place. A strategy whose fields are missing or blank is skipped.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ResolveInput {
    pub lon: Option<f64>,
    pub lat: Option<f64>,
    pub code_type: Option<String>,
    pub code_value: Option<String>,
    pub name: Option<String>,
    /// Look for the code or the name only among this area's direct children.
    pub parent_area_key: Option<String>,
    /// How far proximity looks. 25 km when absent.
    pub radius_m: Option<f64>,
    /// The strategies to try, in order. Containment, code, name and proximity when absent.
    pub strategies: Option<Vec<Strategy>>,
}

const DEFAULT_ORDER: [Strategy; 4] = [
    Strategy::Containment,
    Strategy::Code,
    Strategy::Name,
    Strategy::Proximity,
];
const ROWS: Limit = Limit::At(25);
/// How many of the best names are considered when only a parent's children count.
const NAMES_BEFORE_SCOPING: Limit = Limit::At(500);
const DEFAULT_RADIUS_M: f64 = 25_000.0;

impl Snapshot {
    /// The areas found by the first strategy that finds any.
    pub fn resolve(&self, input: &ResolveInput, filter: &Filter) -> Result<Vec<AreaMatch>> {
        let position = match (input.lon, input.lat) {
            (Some(lon), Some(lat)) => Some((lon, lat)),
            (None, None) => None,
            _ => {
                return Err(Error::InvalidArgument(
                    "lon and lat must be supplied together".into(),
                ));
            }
        };
        let code = given(&input.code_type).zip(given(&input.code_value));
        for strategy in input.strategies.as_deref().unwrap_or(&DEFAULT_ORDER) {
            let found = match strategy {
                Strategy::Containment => match position {
                    Some((lon, lat)) => self.areas_for_point(lon, lat, filter)?,
                    None => continue,
                },
                Strategy::Code => match code {
                    Some((code_type, code_value)) => {
                        let options = CodeOptions {
                            parent_area_key: input.parent_area_key.clone(),
                            ..CodeOptions::default()
                        };
                        self.areas_by_code(code_type, code_value, &options, filter)?
                    }
                    None => continue,
                },
                Strategy::Name => match (given(&input.name), &input.parent_area_key) {
                    (Some(name), Some(parent)) => self.names_below(name, parent, filter)?,
                    (Some(name), None) => self.search_areas(name, ROWS, filter)?,
                    (None, _) => continue,
                },
                Strategy::Proximity => match position {
                    Some((lon, lat)) => {
                        let radius_m = input.radius_m.unwrap_or(DEFAULT_RADIUS_M);
                        self.areas_near(lon, lat, radius_m, ROWS, filter)?
                    }
                    None => continue,
                },
            };
            if !found.is_empty() {
                return Ok(found);
            }
        }
        Ok(Vec::new())
    }

    /// The parent's direct children among the best names, by score and area key.
    fn names_below(&self, name: &str, parent: &str, filter: &Filter) -> Result<Vec<AreaMatch>> {
        required(parent, "area key is required")?;
        let mut hits = self.ranked_names(name, NAMES_BEFORE_SCOPING, filter)?;
        let children: HashSet<String> = self
            .find(filter, |release, conditions| {
                let ids = release.walk(parent, Direction::Down, &[], 1)?;
                release.hits(&ids.into_iter().collect::<Vec<_>>(), conditions)
            })?
            .into_iter()
            .map(|child| child.area_key)
            .collect();
        hits.retain(|hit| children.contains(&hit.area_key));
        hits.sort_by(|a, b| {
            let score = |hit: &super::Hit| hit.score.unwrap_or(0.0);
            score(b)
                .total_cmp(&score(a))
                .then_with(|| a.area_key.cmp(&b.area_key))
        });
        ROWS.cut(&mut hits);
        self.rows(hits, MatchMethod::Name)
    }
}

/// A field that says something.
fn given(field: &Option<String>) -> Option<&str> {
    field.as_deref().filter(|value| !value.trim().is_empty())
}
