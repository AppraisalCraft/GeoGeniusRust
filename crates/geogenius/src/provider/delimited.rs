//! Text with a header row and a delimiter between columns.

use super::capped::Watched;
use super::fields::option_str;
use super::mapped::Vocabulary;
use super::quoted::Checked;
use super::{ArtifactRead, Emit, Normalized, Provider, ProviderError, StageContext, StagedRow};
use crate::manifest::{Artifact, Manifest};
use crate::writer::AssertedRelation;
use csv::{ByteRecord, Reader, ReaderBuilder};
use geo_types::{Geometry, Point};
use serde_json::{Map, Value};
use std::io::Read;

const VOCABULARY: Vocabulary = Vocabulary {
    code: "code_column",
    name: "name_column",
    aliases: "alias_columns",
    attributes: "attribute_columns",
    codes: "code_columns",
    code_field: "column",
};

/// The provider `csv`: each row with a code is an area. Such an area has no boundary, but it
/// has a centroid when the options name columns for one.
pub struct CsvProvider;

impl Provider for CsvProvider {
    fn required_options(&self) -> &'static [&'static str] {
        &["area_type", "code_column"]
    }

    fn validate_options(&self, options: &Map<String, Value>) -> Result<(), String> {
        VOCABULARY.validate(options)
    }

    fn stage(
        &self,
        manifest: &Manifest,
        artifact: &Artifact,
        source: &mut dyn ArtifactRead,
        emit: &mut dyn Emit,
        ctx: &StageContext<'_>,
    ) -> Result<(), ProviderError> {
        let delimiter = delimiter(manifest.options())?;
        let columns = coordinate_columns(manifest.options())?;
        let point = |payload: &Map<String, Value>| match columns {
            Some(columns) => point(payload, columns),
            None => Ok(None),
        };
        stage_delimited(artifact, source, delimiter, &point, emit, ctx)
    }

    fn normalize(&self, manifest: &Manifest, row: &StagedRow) -> Result<Normalized, ProviderError> {
        let centroid = match row.geometry {
            Some(Geometry::Point(point)) => Some(point.x_y()),
            _ => None,
        };
        VOCABULARY.normalize(manifest, row, None, centroid)
    }

    fn asserted_relations(&self, manifest: &Manifest, row: &StagedRow) -> Vec<AssertedRelation> {
        VOCABULARY.asserted_relations(manifest, row)
    }
}

fn delimiter(options: &Map<String, Value>) -> Result<u8, String> {
    match options.get("delimiter") {
        None => Ok(b','),
        Some(value) => match value.as_str() {
            Some("," | "\t" | ";" | "|") => Ok(value.as_str().unwrap_or_default().as_bytes()[0]),
            _ => Err(format!(
                "unsupported delimiter {value}; supported delimiters are \",\", \"\\t\", \";\", \
                 \"|\""
            )),
        },
    }
}

fn coordinate_columns(options: &Map<String, Value>) -> Result<Option<(&str, &str)>, String> {
    let longitude = option_str(options, "lon_column")?;
    let latitude = option_str(options, "lat_column")?;
    match (longitude, latitude) {
        (None, None) => Ok(None),
        (Some(longitude), Some(latitude)) => Ok(Some((longitude, latitude))),
        _ => Err("options must set both \"lon_column\" and \"lat_column\", or neither".into()),
    }
}

/// The point that two columns give. None when either is blank.
pub(super) fn point(
    payload: &Map<String, Value>,
    (longitude, latitude): (&str, &str),
) -> Result<Option<Geometry<f64>>, String> {
    let coordinate = |column: &str| {
        let text = payload.get(column).and_then(Value::as_str).unwrap_or("");
        if text.trim().is_empty() {
            return Ok(None);
        }
        match text.trim().parse::<f64>() {
            Ok(number) if number.is_finite() => Ok(Some(number)),
            _ => Err(format!(
                "expected a numeric coordinate in column {column:?}, got {text:?}"
            )),
        }
    };
    let (x, y) = (coordinate(longitude)?, coordinate(latitude)?);
    Ok(x.zip(y).map(|(x, y)| Point::new(x, y).into()))
}

/// Gives a row its geometry, from its payload.
pub type RowGeometry<'a> =
    dyn Fn(&Map<String, Value>) -> Result<Option<Geometry<f64>>, String> + 'a;

/// Reads delimited text strictly: a quote that is out of place is an error, and so is a record
/// over `limit` bytes. The header is a record like the others.
#[doc(hidden)]
pub fn reader<R: Read>(
    source: R,
    delimiter: u8,
    limit: usize,
) -> std::io::Result<Reader<impl Read + use<R>>> {
    let checked = Checked::new(source, delimiter, limit)?;
    Ok(ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .buffer_capacity(64 * 1024)
        .from_reader(checked))
}

/// Emit one row for each line after the header, keyed by the names in it. Every value is text.
/// A line that is too short lacks its last columns, and what is beyond the header is dropped.
pub fn stage_delimited(
    artifact: &Artifact,
    source: &mut dyn ArtifactRead,
    delimiter: u8,
    geometry: &RowGeometry<'_>,
    emit: &mut dyn Emit,
    ctx: &StageContext<'_>,
) -> Result<(), ProviderError> {
    let name = &artifact.logical_name;
    let watched = Watched {
        source,
        cancelled: ctx.cancelled,
    };
    let mut reader = reader(watched, delimiter, ctx.max_feature_bytes)
        .map_err(|error| ProviderError(format!("artifact {name}: {error}")))?;
    let mut header: Option<Vec<String>> = None;
    let mut record = ByteRecord::new();
    while reader
        .read_byte_record(&mut record)
        .map_err(|error| ProviderError(format!("artifact {name} {error}")))?
    {
        let line = record.position().map_or(0, |position| position.line());
        let failed =
            |reason: String| ProviderError(format!("artifact {name} line {line}: {reason}"));
        let values = record.iter().map(|value| {
            std::str::from_utf8(value)
                .map(str::to_string)
                .map_err(|_| failed("it is not UTF-8 text".into()))
        });
        let Some(header) = &header else {
            header = Some(values.collect::<Result<_, _>>()?);
            continue;
        };
        let payload = header
            .iter()
            .zip(values)
            .map(|(column, value)| Ok((column.clone(), Value::String(value?))))
            .collect::<Result<Map<_, _>, ProviderError>>()?;
        let geometry = geometry(&payload).map_err(failed)?;
        emit.emit(vec![StagedRow {
            artifact: name.clone(),
            payload,
            geometry,
        }])?;
    }
    Ok(())
}
