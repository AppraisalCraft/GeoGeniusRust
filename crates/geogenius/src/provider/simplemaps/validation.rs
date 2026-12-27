//! Whether the county columns of a row agree with each other.
//!
//! Only what a single row can show is checked. That the two files agree is not.

use super::rows::{File, Payload, capped, field, label, list};
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) fn check(file: File, payload: &Payload) -> Result<(), String> {
    let (column, names_column) = file.counties(payload);
    let counties = list(payload, column);
    let checked = primary(payload, column, &counties)
        .and_then(|()| names(payload, column, names_column, &counties))
        .and_then(|()| match file {
            // Every city is in a county. A military ZIP is in none.
            File::Cities if counties.is_empty() => Err(format!("{column} names no county")),
            File::Cities => Ok(()),
            File::Zips => weights(payload, column, &counties),
        });
    checked.map_err(|reason| format!("{reason} ({})", label(payload)))
}

fn primary(payload: &Payload, column: &str, counties: &[&str]) -> Result<(), String> {
    match field(payload, "county_fips") {
        Some(primary) if !counties.contains(&primary.as_str()) => Err(format!(
            "county_fips {} is not among {column} {}",
            capped(&primary),
            shown(counties.iter().copied())
        )),
        _ => Ok(()),
    }
}

fn names(
    payload: &Payload,
    column: &str,
    names_column: &str,
    counties: &[&str],
) -> Result<(), String> {
    let names = list(payload, names_column).len();
    if names == counties.len() {
        return Ok(());
    }
    Err(format!(
        "{column} lists {} county FIPS but {names_column} lists {names} county name{}",
        counties.len(),
        if names == 1 { "" } else { "s" }
    ))
}

fn weights(payload: &Payload, column: &str, counties: &[&str]) -> Result<(), String> {
    let Some(text) = field(payload, "county_weights") else {
        if counties.is_empty() {
            return Ok(());
        }
        return Err(format!(
            "county_weights is blank but {column} names {}",
            shown(counties.iter().copied())
        ));
    };
    let weights = match serde_json::from_str(&text) {
        Ok(Value::Object(weights)) => weights,
        Ok(other) => {
            return Err(format!(
                "county_weights did not decode to an object, got: {}",
                capped(&other.to_string())
            ));
        }
        Err(error) => return Err(format!("county_weights could not be parsed: {error}")),
    };
    let weighted: BTreeSet<_> = weights.keys().map(String::as_str).collect();
    let named: BTreeSet<_> = counties.iter().copied().collect();
    if weighted == named {
        return Ok(());
    }
    Err(format!(
        "county_weights keys {} do not match {column} {}",
        shown(weighted),
        shown(named)
    ))
}

fn shown<'a>(values: impl IntoIterator<Item = &'a str>) -> String {
    let values: Vec<_> = values.into_iter().collect();
    capped(&format!("[{}]", values.join(", ")))
}
