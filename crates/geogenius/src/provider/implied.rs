//! Areas that a row implies through fields other than its own code.
//!
//! A record that carries the code of a group it belongs to says something about the group too.
//! The option `implied_areas` lists such fields, with the names the groups have. An implied
//! area has no boundary: the shape of one member is not the shape of the group.

use super::fields::{code, option_str, presence};
use super::{Area, Name, ProviderError};
use crate::geom::overlay::RelationType;
use crate::keys::compose_area_key;
use crate::writer::{AssertedRelation, NameKind};
use serde_json::{Map, Value};

/// One entry of `implied_areas`.
#[derive(Clone, Debug)]
pub struct ImpliedSpec<'a> {
    area_type_key: &'a str,
    code_field: &'a str,
    names: Option<&'a Map<String, Value>>,
    relation: RelationType,
    /// Instead of the authority of the row.
    authority_key: Option<&'a str>,
}

/// Read the option. `code_key` is what the provider calls a field that holds a code.
pub fn parse<'a>(
    options: &'a Map<String, Value>,
    code_key: &str,
) -> Result<Vec<ImpliedSpec<'a>>, String> {
    match options.get("implied_areas") {
        None => Ok(Vec::new()),
        Some(Value::Array(entries)) => entries
            .iter()
            .map(|entry| parse_entry(entry, code_key))
            .collect(),
        Some(other) => Err(format!("implied_areas must be a list, got: {other}")),
    }
}

fn parse_entry<'a>(entry: &'a Value, code_key: &str) -> Result<ImpliedSpec<'a>, String> {
    let Value::Object(entry) = entry else {
        return Err(format!(
            "implied_areas entry must be an object, got: {entry}"
        ));
    };
    let required = |key: &str| match entry.get(key) {
        Some(Value::String(value)) if !value.is_empty() => Ok(value.as_str()),
        _ => Err(format!("implied_areas entry requires {key:?}")),
    };
    Ok(ImpliedSpec {
        area_type_key: required("area_type")?,
        code_field: required(code_key)?,
        names: names(entry)?,
        relation: relation(entry)?,
        authority_key: match entry.get("authority") {
            Some(Value::Null) => None,
            _ => option_str(entry, "authority")
                .map_err(|reason| format!("implied_areas entry {reason}"))?,
        },
    })
}

fn names(entry: &Map<String, Value>) -> Result<Option<&Map<String, Value>>, String> {
    let names = match entry.get("names") {
        None => return Ok(None),
        Some(Value::Object(names)) => names,
        Some(other) => {
            return Err(format!(
                "implied_areas names must be an object, got: {other}"
            ));
        }
    };
    match names.iter().find(|(_, name)| !name.is_string()) {
        None => Ok(Some(names)),
        Some((code, name)) => Err(format!(
            "implied_areas names entry {code:?} must be a string, got: {name}"
        )),
    }
}

fn relation(entry: &Map<String, Value>) -> Result<RelationType, String> {
    match entry.get("relation") {
        None => Ok(RelationType::Contains),
        Some(value) => value
            .as_str()
            .and_then(|text| text.parse().ok())
            .ok_or_else(|| {
                format!(
                    "implied_areas relation must be one of contains, mostly_contains, overlaps, \
                     got: {value}"
                )
            }),
    }
}

impl ImpliedSpec<'_> {
    fn authority<'s>(&'s self, default: &'s str) -> &'s str {
        self.authority_key.unwrap_or(default)
    }
}

/// The areas that a row implies. A blank code implies none, but a code without a name is an
/// error, because it would publish an area nobody can recognize.
pub fn areas(
    specs: &[ImpliedSpec<'_>],
    payload: &Map<String, Value>,
    default_authority: &str,
) -> Result<Vec<Area>, ProviderError> {
    let mut areas = Vec::new();
    for spec in specs {
        let Some(code) = code(payload, spec.code_field)? else {
            continue;
        };
        let name = spec.names.and_then(|names| names.get(&code)?.as_str());
        let Some(name) = name else {
            return Err(ProviderError(format!(
                "implied_areas {} code {code:?} from {:?} has no entry in names",
                spec.area_type_key, spec.code_field
            )));
        };
        areas.push(Area {
            authority_key: spec.authority(default_authority).into(),
            area_type_key: spec.area_type_key.into(),
            code,
            centroid: None,
            geometry: None,
            names: vec![Name {
                name: name.into(),
                kind: NameKind::Official,
                locale: None,
            }],
            codes: Vec::new(),
            attributes: Map::new(),
        });
    }
    Ok(areas)
}

/// The relations from the areas that a row implies to the row's own.
pub fn relations(
    specs: &[ImpliedSpec<'_>],
    payload: &Map<String, Value>,
    child_key: &str,
    default_authority: &str,
) -> Vec<AssertedRelation> {
    let relation = |spec: &ImpliedSpec<'_>| {
        let code = presence(payload.get(spec.code_field))?;
        let authority = spec.authority(default_authority);
        Some(AssertedRelation {
            parent_area_key: compose_area_key(authority, spec.area_type_key, &code),
            child_area_key: child_key.into(),
            relation_type: spec.relation,
        })
    };
    specs.iter().filter_map(relation).collect()
}
