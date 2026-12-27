//! What one row says. The names of the columns are known only here and in `validation`.

use super::fips::{is_usps_only, state_of_county};
use super::validation;
use crate::geom::overlay::RelationType;
use crate::provider::fields::presence;
use crate::provider::{Area, Code, Name, StagedRow};
use crate::writer::{AssertedRelation, NameKind};
use serde_json::{Map, Value};
use std::collections::HashSet;

pub(super) type Payload = Map<String, Value>;

const COUNTIES: &str = "county_fips_all";
const CITY_COUNTY_NAMES: &str = "county_name_all";

/// The two files. Their county names are in columns that differ by one letter.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum File {
    Cities,
    Zips,
}

impl File {
    fn of(row: &StagedRow) -> Option<File> {
        match row.artifact.as_str() {
            "uscities" => Some(File::Cities),
            "uszips" => Some(File::Zips),
            _ => None,
        }
    }

    /// The columns with the codes and the names of a row's counties.
    pub(super) fn counties(self, payload: &Payload) -> (&'static str, &'static str) {
        match self {
            File::Cities if main_county_only(payload) => ("county_fips", "county_name"),
            File::Cities => (COUNTIES, CITY_COUNTY_NAMES),
            File::Zips => (COUNTIES, "county_names_all"),
        }
    }

    fn code(self) -> &'static str {
        match self {
            File::Cities => "id",
            File::Zips => "zip",
        }
    }
}

/// The free edition of the cities file has neither column. A file that has them and leaves them
/// blank is damaged, which is not the same.
fn main_county_only(payload: &Payload) -> bool {
    !payload.contains_key(COUNTIES) && !payload.contains_key(CITY_COUNTY_NAMES)
}

/// The city or ZIP of a row, its counties, its state, and any other states its counties are in.
///
/// Every row of both files has a code and a state. A blank one is a sign of a damaged file, so
/// it is an error and the row is not skipped.
pub(super) fn areas(row: &StagedRow, usps_state_type: &str) -> Result<Vec<Area>, String> {
    let file = File::of(row).ok_or_else(|| format!("unknown artifact {}", row.artifact))?;
    let payload = &row.payload;
    validation::check(file, payload)?;
    let code = required(payload, file.code())?;
    let state_code = required(payload, "state_id")?;

    let mut areas = vec![own(file, code, payload)];
    let mut states = vec![state(
        &state_code,
        field(payload, "state_name"),
        usps_state_type,
    )];
    for county in counties(file, payload) {
        // The row's state name is the name of the row's own state, so this one has none.
        if let Some(code) = state_of_county(&county.code)
            && !states.iter().any(|state| state.code == code)
        {
            states.push(state(code, None, usps_state_type));
        }
        areas.push(county);
    }
    areas.append(&mut states);
    Ok(areas)
}

/// The relations of a row, which are only between areas that `areas` gives for it.
///
/// A county is in the state that its own code names, or in none that is known. Its relation to a
/// row that names several counties is `overlaps`, because none of them contains it. Where a file
/// names only the main county it is `mostly_contains`, because there may be others. A ZIP without
/// a county is directly in its state. A ZIP's city is a mailing name and gives no relation.
pub(super) fn relations(row: &StagedRow, usps_state_type: &str) -> Vec<AssertedRelation> {
    let payload = &row.payload;
    let Some(file) = File::of(row) else {
        return Vec::new();
    };
    let Some(code) = field(payload, file.code()) else {
        return Vec::new();
    };
    let own = own(file, code, payload).key();
    let relation = |parent: &str, child: &str, relation_type| AssertedRelation {
        parent_area_key: parent.into(),
        child_area_key: child.into(),
        relation_type,
    };
    let counties = counties(file, payload);
    let state_key = |code: &str| state(code, None, usps_state_type).key();
    if counties.is_empty() {
        return field(payload, "state_id")
            .map(|code| relation(&state_key(&code), &own, RelationType::Contains))
            .into_iter()
            .collect();
    }
    let to_own = match counties.len() {
        1 if file == File::Cities && main_county_only(payload) => RelationType::MostlyContains,
        1 => RelationType::Contains,
        _ => RelationType::Overlaps,
    };
    let mut relations = Vec::new();
    for county in counties {
        let key = county.key();
        if let Some(code) = state_of_county(&county.code) {
            relations.push(relation(&state_key(code), &key, RelationType::Contains));
        }
        relations.push(relation(&key, &own, to_own));
    }
    relations
}

fn own(file: File, code: String, payload: &Payload) -> Area {
    let city = field(payload, "city");
    let (authority, area_type, names, codes) = match file {
        File::Cities => ("simplemaps", "city", city_names(city, payload), Vec::new()),
        File::Zips => {
            let mailing = city.map(|city| name(city, NameKind::Mailing));
            let codes = vec![code_of("usps_zip", &code)];
            ("usps", "zip", mailing.into_iter().collect(), codes)
        }
    };
    Area {
        centroid: centroid(payload),
        attributes: payload.clone(),
        ..area(authority, area_type, code, names, codes)
    }
}

/// Counties and states have no centroid and no attributes: those columns describe the city or
/// ZIP, and the last row imported would decide what a county has.
fn area(
    authority: &str,
    area_type: &str,
    code: String,
    names: Vec<Name>,
    codes: Vec<Code>,
) -> Area {
    Area {
        authority_key: authority.into(),
        area_type_key: area_type.into(),
        code,
        centroid: None,
        geometry: None,
        names,
        codes,
        attributes: Map::new(),
    }
}

/// The nth code has the nth name. A code that is there twice keeps its first name.
fn counties(file: File, payload: &Payload) -> Vec<Area> {
    let mut seen = HashSet::new();
    let (codes, names) = file.counties(payload);
    list(payload, codes)
        .into_iter()
        .zip(list(payload, names))
        .filter(|(fips, _)| seen.insert(*fips))
        .map(|(fips, county)| {
            let names = vec![name(county.into(), NameKind::Official)];
            let codes = vec![code_of("county_fips", fips)];
            area("census", "county", fips.into(), names, codes)
        })
        .collect()
}

fn state(state: &str, official: Option<String>, usps_state_type: &str) -> Area {
    let (authority, area_type, code_type) = if is_usps_only(state) {
        ("usps", usps_state_type, "usps_state")
    } else {
        ("census", "state", "ansi_state")
    };
    let names = official.map(|official| name(official, NameKind::Official));
    let codes = vec![code_of(code_type, state)];
    let names = names.into_iter().collect();
    area(authority, area_type, state.into(), names, codes)
}

fn city_names(official: Option<String>, payload: &Payload) -> Vec<Name> {
    let mut names: Vec<_> = official
        .map(|official| name(official, NameKind::Official))
        .into_iter()
        .collect();
    for column in ["city_ascii", "city_alt"] {
        if let Some(alias) = field(payload, column)
            && !names.iter().any(|known| known.name == alias)
        {
            names.push(name(alias, NameKind::Alias));
        }
    }
    names
}

fn name(name: String, kind: NameKind) -> Name {
    Name {
        name,
        kind,
        locale: None,
    }
}

fn code_of(code_type: &str, value: &str) -> Code {
    Code {
        code_type: code_type.into(),
        code_value: value.into(),
    }
}

fn centroid(payload: &Payload) -> Option<(f64, f64)> {
    let number = |column| {
        let number: f64 = field(payload, column)?.parse().ok()?;
        number.is_finite().then_some(number)
    };
    Some((number("lng")?, number("lat")?))
}

fn required(payload: &Payload, column: &str) -> Result<String, String> {
    field(payload, column).ok_or_else(|| {
        format!(
            "row carries no value in the {column:?} column ({})",
            label(payload)
        )
    })
}

pub(super) fn field(payload: &Payload, column: &str) -> Option<String> {
    presence(payload.get(column))
}

/// The values of a column that `|` separates, without blank ones.
pub(super) fn list<'a>(payload: &'a Payload, column: &str) -> Vec<&'a str> {
    payload
        .get(column)
        .and_then(Value::as_str)
        .unwrap_or("")
        .split('|')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .collect()
}

/// What tells a row from the others in an error. An error is kept with the run, so it has
/// only these three columns of the row.
pub(super) fn label(payload: &Payload) -> String {
    let known: Vec<_> = ["zip", "city", "state_id"]
        .into_iter()
        .filter_map(|column| Some(format!("{column}={}", capped(&field(payload, column)?))))
        .collect();
    match known.is_empty() {
        true => "no other column identifies it".into(),
        false => known.join(", "),
    }
}

/// The start of a value. In a damaged file one value can be a whole line.
pub(super) fn capped(value: &str) -> String {
    match value.char_indices().nth(64) {
        None => value.into(),
        Some((end, _)) => format!("{}...", &value[..end]),
    }
}
