//! Whether the county columns of a row agree with each other.
//!
//! Only what a single row can show is checked. That the two files agree is not.

use super::rows::{COUNTIES, File, Payload, capped, field, label, list};
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) fn check(file: File, payload: &Payload) -> Result<(), String> {
    let counties = list(payload, COUNTIES);
    let checked = primary(payload, &counties)
        .and_then(|()| names(file, payload, &counties))
        .and_then(|()| match file {
            // Every city is in a county. A military ZIP is in none.
            File::Cities if counties.is_empty() => Err(format!("{COUNTIES} names no county")),
            File::Cities => Ok(()),
            File::Zips => weights(payload, &counties),
        });
    checked.map_err(|reason| format!("{reason} ({})", label(payload)))
}

fn primary(payload: &Payload, counties: &[&str]) -> Result<(), String> {
    match field(payload, "county_fips") {
        Some(primary) if !counties.contains(&primary.as_str()) => Err(format!(
            "county_fips {} is not among {COUNTIES} {}",
            capped(&primary),
            shown(counties.iter().copied())
        )),
        _ => Ok(()),
    }
}

fn names(file: File, payload: &Payload, counties: &[&str]) -> Result<(), String> {
    let column = file.county_names();
    let names = list(payload, column).len();
    if names == counties.len() {
        return Ok(());
    }
    Err(format!(
        "{COUNTIES} lists {} county FIPS but {column} lists {names} county name{}",
        counties.len(),
        if names == 1 { "" } else { "s" }
    ))
}

fn weights(payload: &Payload, counties: &[&str]) -> Result<(), String> {
    let Some(text) = field(payload, "county_weights") else {
        if counties.is_empty() {
            return Ok(());
        }
        return Err(format!(
            "county_weights is blank but {COUNTIES} names {}",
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
        "county_weights keys {} do not match {COUNTIES} {}",
        shown(weighted),
        shown(named)
    ))
}

fn shown<'a>(values: impl IntoIterator<Item = &'a str>) -> String {
    let values: Vec<_> = values.into_iter().collect();
    capped(&format!("[{}]", values.join(", ")))
}
