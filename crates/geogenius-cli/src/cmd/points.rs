use super::query::FilterArgs;
use crate::Context;
use crate::output::{Failure, json, note, raw};
use clap::Args;
use csv::StringRecord;
use geogenius::geom::covers::covers_point;
use geogenius::provider::delimited::reader;
use geogenius::read::{AreaMatch, Filter, Snapshot};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;

/// The most bytes that a row may have.
const MAX_ROW: usize = 16 * 1024 * 1024;

#[derive(Args)]
pub struct Points {
    /// A CSV file whose first line names the columns
    file: PathBuf,
    /// The column with the longitude
    #[arg(long, value_name = "NAME", default_value = "longitude")]
    lon_column: String,
    /// The column with the latitude
    #[arg(long, value_name = "NAME", default_value = "latitude")]
    lat_column: String,
    /// Only the rows inside this area
    #[arg(long, value_name = "AREA_KEY")]
    within: Option<String>,
    /// Write to this file, which must not exist yet
    #[arg(long, value_name = "FILE")]
    output: Option<PathBuf>,
    #[command(flatten)]
    filter: FilterArgs,
}

/// One row of the file and the areas it is in.
#[derive(Serialize)]
struct Tagged {
    line: u64,
    row: Map<String, Value>,
    #[serde(skip)]
    values: StringRecord,
    areas: Vec<AreaMatch>,
}

impl Points {
    pub fn run(self, ctx: &Context, snapshot: &Snapshot) -> Result<(), Failure> {
        let path = self.file.display().to_string();
        let wrong = |reason: String| Failure::usage(format!("{path}: {reason}"));
        let filter: Filter = self.filter.into();
        let inside = match &self.within {
            None => None,
            Some(key) => {
                // The types say what to tag with, not what to look in.
                let any = Filter {
                    types: Vec::new(),
                    ..filter.clone()
                };
                let boundary = snapshot.boundary(key, &any)?.ok_or_else(|| {
                    Failure::failed(format!("{key} has no boundary in what is published"))
                })?;
                Some(boundary.geom)
            }
        };

        let file =
            File::open(&self.file).map_err(|error| Failure::failed(format!("{path}: {error}")))?;
        let mut rows = reader(file, b',', MAX_ROW)
            .map_err(|error| wrong(error.to_string()))?
            .into_records();
        let mut next = || {
            rows.next().transpose().map_err(|error| {
                let line = error.position().map_or(0, |at| at.line());
                wrong(match error.kind() {
                    csv::ErrorKind::Utf8 { .. } => format!(
                        "line {line}: it is not UTF-8 text; in Excel, save it as \"CSV UTF-8\""
                    ),
                    _ => error.to_string(),
                })
            })
        };
        let header = next()?.ok_or_else(|| wrong("it is empty".into()))?;
        let longitude = column(&header, &self.lon_column).map_err(wrong)?;
        let latitude = column(&header, &self.lat_column).map_err(wrong)?;

        if ctx.output.json {
            let mut seen = BTreeSet::new();
            if let Some(name) = header.iter().find(|name| !seen.insert(*name)) {
                return Err(wrong(format!(
                    "there are several columns {name}, which --json cannot show"
                )));
            }
        }

        let mut tagged = Vec::new();
        let mut unusable = Vec::new();
        let mut count = 0;
        while let Some(mut values) = next()? {
            count += 1;
            let line = values.position().map_or(0, |at| at.line());
            // Most likely a comma in a value without quotes, so what follows is in the wrong
            // column.
            if values
                .iter()
                .skip(header.len())
                .any(|value| !value.trim().is_empty())
            {
                return Err(wrong(format!(
                    "line {line}: it has {} values for {} columns",
                    values.len(),
                    header.len()
                )));
            }
            values.truncate(header.len());
            while values.len() < header.len() {
                values.push_field("");
            }
            let point = degrees(&values[longitude], 180.0).zip(degrees(&values[latitude], 90.0));
            if point.is_none() {
                unusable.push(line);
            }
            if let Some(shape) = &inside
                && !point.is_some_and(|(lon, lat)| covers_point(shape, lon, lat))
            {
                continue;
            }
            let areas = match point {
                Some((lon, lat)) => snapshot.areas_for_point(lon, lat, &filter)?,
                None => Vec::new(),
            };
            let row = header.iter().zip(&values);
            tagged.push(Tagged {
                line,
                row: row
                    .map(|(name, value)| (name.into(), value.into()))
                    .collect(),
                values,
                areas,
            });
        }
        if count > 0 && unusable.len() == count {
            return Err(wrong(format!(
                "no row has usable coordinates in the columns {} and {}. Are they in degrees, and \
                 the right way round?",
                self.lon_column, self.lat_column
            )));
        }

        let text = if ctx.output.json {
            None
        } else {
            Some(table(&header, &tagged, &filter.types).map_err(wrong)?)
        };
        match (&self.output, text) {
            (None, None) => json(&tagged)?,
            (None, Some(text)) => raw(&text)?,
            (Some(output), text) => {
                let bytes = match text {
                    Some(text) => text,
                    None => serde_json::to_vec_pretty(&tagged).map_err(Failure::failed)?,
                };
                File::create_new(output)
                    .and_then(|mut file| file.write_all(&bytes))
                    .map_err(|error| Failure::failed(format!("{}: {error}", output.display())))?;
            }
        }
        report(count, &tagged, self.within.as_deref(), &unusable);
        Ok(())
    }
}

/// Which column has this name, in upper or lower case.
fn column(header: &StringRecord, name: &str) -> Result<usize, String> {
    let same = |value: &str| value.trim().eq_ignore_ascii_case(name);
    let mut found = header.iter().enumerate().filter(|(_, value)| same(value));
    match (found.next(), found.next()) {
        (Some((at, _)), None) => Ok(at),
        (Some(_), Some(_)) => Err(format!("there are several columns {name}")),
        (None, _) => {
            let names: Vec<_> = header.iter().collect();
            Err(format!(
                "there is no column {name}; the columns are: {}",
                names.join(", ")
            ))
        }
    }
}

fn degrees(text: &str, most: f64) -> Option<f64> {
    let number: f64 = text.trim().parse().ok()?;
    (-most..=most).contains(&number).then_some(number)
}

/// The file's own columns, then the names and the keys of the areas of each type.
fn table(header: &StringRecord, tagged: &[Tagged], types: &[String]) -> Result<Vec<u8>, String> {
    let types: Vec<String> = if types.is_empty() {
        let found = tagged.iter().flat_map(|row| &row.areas);
        let ranked: BTreeSet<_> = found
            .map(|area| (area.type_rank, &area.area_type))
            .collect();
        let mut seen = BTreeSet::new();
        let names = ranked.into_iter().map(|(_, name)| name.clone());
        names.filter(|name| seen.insert(name.clone())).collect()
    } else {
        types.to_vec()
    };
    let added: Vec<String> = types
        .iter()
        .flat_map(|name| [format!("geo_{name}"), format!("geo_{name}_key")])
        .collect();
    if let Some(taken) = added.iter().find(|name| column(header, name).is_ok()) {
        return Err(format!("there is a column {taken} already"));
    }
    let mut writer = csv::Writer::from_writer(Vec::new());
    let mut write = |values: &StringRecord, added: Vec<String>| {
        let row = values.iter().chain(added.iter().map(String::as_str));
        writer.write_record(row).map_err(|error| error.to_string())
    };
    write(header, added)?;
    for row in tagged {
        let mut by_type: BTreeMap<&str, (Vec<&str>, Vec<&str>)> = BTreeMap::new();
        for area in &row.areas {
            let (names, keys) = by_type.entry(&area.area_type).or_default();
            names.push(area.name.as_deref().unwrap_or(""));
            keys.push(&area.area_key);
        }
        let cells = types.iter().flat_map(|name| {
            let (names, keys) = by_type.remove(name.as_str()).unwrap_or_default();
            [names.join("; "), keys.join("; ")]
        });
        write(&row.values, cells.collect())?;
    }
    writer.into_inner().map_err(|error| error.to_string())
}

/// What was done, apart from the result.
fn report(count: usize, tagged: &[Tagged], within: Option<&str>, unusable: &[u64]) {
    let mut parts = vec![format!("rows: {count}")];
    if let Some(key) = within {
        parts.push(format!("inside {key}: {}", tagged.len()));
    }
    let in_area = tagged.iter().filter(|row| !row.areas.is_empty()).count();
    parts.push(format!("in an area: {in_area}"));
    let releases: BTreeSet<_> = tagged
        .iter()
        .flat_map(|row| &row.areas)
        .map(|area| format!("{}/{}", area.collection_key, area.release_key))
        .collect();
    if !releases.is_empty() {
        let releases: Vec<_> = releases.into_iter().collect();
        parts.push(format!("read from: {}", releases.join(", ")));
    }
    note(&parts.join(", "));
    if !unusable.is_empty() {
        let first: Vec<_> = unusable.iter().take(10).map(u64::to_string).collect();
        note(&format!(
            "without usable coordinates: {} ({} {}{})",
            unusable.len(),
            if unusable.len() == 1 { "line" } else { "lines" },
            first.join(", "),
            if unusable.len() > first.len() {
                ", ..."
            } else {
                ""
            }
        ));
    }
}
