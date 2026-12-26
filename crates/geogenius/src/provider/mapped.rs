//! Areas from records whose fields a manifest's options name.

use super::fields::{code, option_code_fields, option_str, option_str_list, presence};
use super::implied::{self, ImpliedSpec};
use super::{Area, Code, Name, Normalized, ProviderError, StagedRow};
use crate::keys::compose_area_key;
use crate::manifest::Manifest;
use crate::writer::{AssertedRelation, NameKind};
use geo_types::Geometry;
use serde_json::{Map, Value};

/// What a provider calls its options.
pub(super) struct Vocabulary {
    pub code: &'static str,
    pub name: &'static str,
    pub aliases: &'static str,
    pub attributes: &'static str,
    pub codes: &'static str,
    /// Within an entry of `codes`.
    pub code_field: &'static str,
}

/// The options that say how a record becomes an area.
struct Mapping<'a> {
    code_field: &'a str,
    area_type_key: &'a str,
    name_field: &'a str,
    alias_fields: Vec<String>,
    attribute_fields: Vec<String>,
    code_fields: Vec<(String, String)>,
    implied: Vec<ImpliedSpec<'a>>,
}

impl Vocabulary {
    pub fn validate(&self, options: &Map<String, Value>) -> Result<(), String> {
        self.mapping(options)?;
        option_str(options, "authority").map(|_| ())
    }

    fn mapping<'a>(&self, options: &'a Map<String, Value>) -> Result<Mapping<'a>, String> {
        let required = |key: &str| {
            option_str(options, key)?
                .ok_or_else(|| format!("manifest options is missing required key {key:?}"))
        };
        Ok(Mapping {
            code_field: required(self.code)?,
            area_type_key: required("area_type")?,
            name_field: option_str(options, self.name)?.unwrap_or("name"),
            alias_fields: option_str_list(options, self.aliases)?,
            attribute_fields: option_str_list(options, self.attributes)?,
            code_fields: option_code_fields(options, self.codes, self.code_field)?,
            implied: implied::parse(options, self.code)?,
        })
    }

    /// The row's own area, then those it implies. A row without a code is skipped.
    pub fn normalize(
        &self,
        manifest: &Manifest,
        row: &StagedRow,
        geometry: Option<Geometry<f64>>,
        centroid: Option<(f64, f64)>,
    ) -> Result<Normalized, ProviderError> {
        let mapping = self.mapping(manifest.options())?;
        let authority = authority_key(manifest)?;
        let payload = &row.payload;
        let field = |name: &str| presence(payload.get(name));
        let Some(code) = code(payload, mapping.code_field)? else {
            return Ok(Normalized::Skip);
        };
        let named = |kind| {
            move |name| Name {
                name,
                kind,
                locale: None,
            }
        };
        let official = field(mapping.name_field).map(named(NameKind::Official));
        let aliases = mapping.alias_fields.iter().filter_map(|name| field(name));
        let area = Area {
            authority_key: authority.into(),
            area_type_key: mapping.area_type_key.into(),
            code,
            centroid,
            geometry,
            names: official
                .into_iter()
                .chain(aliases.map(named(NameKind::Alias)))
                .collect(),
            codes: mapping
                .code_fields
                .iter()
                .filter_map(|(code_type, name)| {
                    Some(Code {
                        code_type: code_type.clone(),
                        code_value: field(name)?,
                    })
                })
                .collect(),
            attributes: mapping
                .attribute_fields
                .iter()
                .filter_map(|name| Some((name.clone(), payload.get(name)?.clone())))
                .collect(),
        };
        if mapping.implied.is_empty() {
            return Ok(Normalized::One(Box::new(area)));
        }
        let mut areas = vec![area];
        areas.extend(implied::areas(&mapping.implied, payload, authority)?);
        Ok(Normalized::Many(areas))
    }

    /// The relations between the areas that `normalize` gives. It has already reported options
    /// that are wrong.
    pub fn asserted_relations(
        &self,
        manifest: &Manifest,
        row: &StagedRow,
    ) -> Vec<AssertedRelation> {
        let (Ok(mapping), Ok(authority)) =
            (self.mapping(manifest.options()), authority_key(manifest))
        else {
            return Vec::new();
        };
        let Some(code) = presence(row.payload.get(mapping.code_field)) else {
            return Vec::new();
        };
        let child = compose_area_key(authority, mapping.area_type_key, &code);
        implied::relations(&mapping.implied, &row.payload, &child, authority)
    }
}

/// The option `authority`, or else the only authority there is.
fn authority_key(manifest: &Manifest) -> Result<&str, String> {
    if let Some(authority) = option_str(manifest.options(), "authority")? {
        return Ok(authority);
    }
    match manifest.authorities() {
        [only] => Ok(&only.key),
        several => {
            let keys: Vec<_> = several.iter().map(|one| one.key.as_str()).collect();
            Err(format!(
                "manifest declares several authorities ({}), so options must name the one this \
                 source is keyed under, as \"authority\"",
                keys.join(", ")
            ))
        }
    }
}
