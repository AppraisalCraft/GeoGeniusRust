//! Reading the fields of a row, with errors that name the row's kind and the field.

use geogenius::provider::fields::presence;
use geogenius::provider::{Area, Code, Name, StagedRow};
use geogenius::writer::NameKind;

pub struct Fields<'a> {
    /// What errors call the row.
    pub kind: &'a str,
    pub row: &'a StagedRow,
}

impl Fields<'_> {
    pub fn optional(&self, field: &str) -> Option<String> {
        presence(self.row.payload.get(field))
    }

    pub fn required(&self, field: &str) -> Result<String, String> {
        self.optional(field)
            .ok_or_else(|| format!("{} row is missing {field}", self.kind))
    }

    /// Digits, and exactly this many when `width` is given.
    pub fn digits(&self, field: &str, width: Option<usize>) -> Result<String, String> {
        let value = self.required(field)?;
        let digits = value.bytes().all(|byte| byte.is_ascii_digit());
        match width {
            Some(width) if !digits || value.len() != width => Err(format!(
                "{} {field} must be exactly {width} digits",
                self.kind
            )),
            None if !digits => Err(format!("{} {field} must be digits", self.kind)),
            _ => Ok(value),
        }
    }

    pub fn usps_state(&self, field: &str) -> Result<String, String> {
        let value = self.required(field)?;
        if value.len() == 2 && value.bytes().all(|byte| byte.is_ascii_uppercase()) {
            return Ok(value);
        }
        Err(format!(
            "{} {field} must be exactly 2 uppercase ASCII letters",
            self.kind
        ))
    }

    /// `label` and `expected` are the fields, and their value, that `value` has to be equal to.
    pub fn equal(
        &self,
        field: &str,
        value: &str,
        label: &str,
        expected: &str,
    ) -> Result<(), String> {
        if value == expected {
            return Ok(());
        }
        Err(format!(
            "{} {field} {value:?} does not equal {label} {expected:?}",
            self.kind
        ))
    }

    /// The area of this row, with its geometry and its whole payload. Codes without a value are
    /// left out.
    pub fn area<const N: usize>(
        &self,
        authority: &str,
        area_type: &str,
        code: String,
        name: String,
        codes: [(&str, Option<String>); N],
    ) -> Area {
        let codes = codes.into_iter().filter_map(|(code_type, value)| {
            Some(Code {
                code_type: code_type.into(),
                code_value: value?,
            })
        });
        Area {
            authority_key: authority.into(),
            area_type_key: area_type.into(),
            code,
            centroid: None,
            geometry: self.row.geometry.clone(),
            names: vec![Name {
                name,
                kind: NameKind::Official,
                locale: Some("en-US".into()),
            }],
            codes: codes.collect(),
            attributes: self.row.payload.clone(),
        }
    }
}
