//! GeoJSON, as one `FeatureCollection` or as a sequence of features.

use super::capped::{Capped, Watched};
use super::geometry;
use super::mapped::Vocabulary;
use super::{ArtifactRead, Emit, Normalized, Provider, ProviderError, StageContext, StagedRow};
use crate::manifest::{Artifact, Manifest};
use crate::writer::AssertedRelation;
use serde::Deserialize;
use serde::de::value::MapAccessDeserializer;
use serde::de::{DeserializeSeed, Deserializer, Error as _, IgnoredAny, MapAccess, SeqAccess};
use serde_json::{Map, Value};
use std::cell::Cell;
use std::fmt;
use std::io::{BufRead, BufReader};

const VOCABULARY: Vocabulary = Vocabulary {
    code: "code_property",
    name: "name_property",
    aliases: "alias_properties",
    attributes: "attribute_properties",
    codes: "code_properties",
    code_field: "property",
};

/// The provider `geojson`: each feature with a code is an area. Reads artifacts of the formats
/// `geojson` and `geojsonseq`.
pub struct GeoJsonProvider;

impl Provider for GeoJsonProvider {
    fn required_options(&self) -> &'static [&'static str] {
        &["area_type", "code_property"]
    }

    fn validate_options(&self, options: &Map<String, Value>) -> Result<(), String> {
        VOCABULARY.validate(options)
    }

    fn stage(
        &self,
        _: &Manifest,
        artifact: &Artifact,
        source: &mut dyn ArtifactRead,
        emit: &mut dyn Emit,
        ctx: &StageContext<'_>,
    ) -> Result<(), ProviderError> {
        match artifact.format.as_str() {
            "geojson" => stage_geojson(artifact, source, emit, ctx),
            "geojsonseq" => stage_geojson_seq(artifact, source, emit, ctx),
            other => Err(ProviderError(format!(
                "artifact {} has the format {other:?}; this provider reads \"geojson\" and \
                 \"geojsonseq\"",
                artifact.logical_name
            ))),
        }
    }

    fn normalize(&self, manifest: &Manifest, row: &StagedRow) -> Result<Normalized, ProviderError> {
        VOCABULARY.normalize(manifest, row, row.geometry.clone(), None)
    }

    fn asserted_relations(&self, manifest: &Manifest, row: &StagedRow) -> Vec<AssertedRelation> {
        VOCABULARY.asserted_relations(manifest, row)
    }
}

/// The parts of a feature that matter here.
#[derive(Deserialize)]
struct Feature {
    #[serde(rename = "type")]
    kind: Option<String>,
    properties: Option<Map<String, Value>>,
    #[serde(default, deserialize_with = "geometry::optional")]
    geometry: Option<geo_types::Geometry<f64>>,
}

impl Feature {
    fn row(self, artifact: &Artifact) -> StagedRow {
        StagedRow {
            artifact: artifact.logical_name.clone(),
            payload: self.properties.unwrap_or_default(),
            geometry: self.geometry,
        }
    }
}

/// Emit the features of a `FeatureCollection` one by one, without ever holding the document.
pub fn stage_geojson(
    artifact: &Artifact,
    source: &mut dyn ArtifactRead,
    emit: &mut dyn Emit,
    ctx: &StageContext<'_>,
) -> Result<(), ProviderError> {
    let left = Cell::new(usize::MAX);
    let mut collection = Collection {
        artifact,
        emit,
        left: &left,
        limit: ctx.max_feature_bytes,
        feature: None,
        failed: None,
    };
    // serde_json asks for one byte at a time, so nothing is counted that it does not use.
    let mut deserializer = serde_json::Deserializer::from_reader(Capped {
        source: BufReader::with_capacity(
            256 * 1024,
            Watched {
                source,
                cancelled: ctx.cancelled,
            },
        ),
        left: &left,
    });
    let result = deserializer
        .deserialize_any(&mut collection)
        .and_then(|()| deserializer.end());
    if let Some(error) = collection.failed {
        return Err(error);
    }
    result.map_err(|error| {
        let feature = collection
            .feature
            .map_or(String::new(), |n| format!(" feature {n}"));
        ProviderError(format!(
            "artifact {}{feature}: {error}",
            artifact.logical_name
        ))
    })
}

struct Collection<'a> {
    artifact: &'a Artifact,
    emit: &'a mut dyn Emit,
    left: &'a Cell<usize>,
    limit: usize,
    /// The feature being read, counted from 1.
    feature: Option<u64>,
    /// What `emit` answered.
    failed: Option<ProviderError>,
}

impl<'de> serde::de::Visitor<'de> for &mut Collection<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a GeoJSON FeatureCollection document")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut typed = false;
        loop {
            // Names and the type are held in memory. The features have limits of their own.
            self.left.set(self.limit);
            let Some(key) = map.next_key::<String>()? else {
                break;
            };
            match key.as_str() {
                "type" => {
                    let kind: Value = map.next_value()?;
                    if kind != "FeatureCollection" {
                        let kind = kind.as_str().map_or(kind.to_string(), str::to_string);
                        return Err(A::Error::custom(format!(
                            "expected a GeoJSON FeatureCollection, got type {kind}"
                        )));
                    }
                    typed = true;
                }
                "features" => map.next_value_seed(Features(self))?,
                _ => {
                    self.left.set(usize::MAX);
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        if !typed {
            return Err(A::Error::custom(
                "expected a GeoJSON FeatureCollection document, got one without a type",
            ));
        }
        Ok(())
    }
}

struct Features<'a, 'b>(&'a mut Collection<'b>);

impl<'de> DeserializeSeed<'de> for Features<'_, '_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Features<'_, '_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("\"features\" to be a list")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut features: A) -> Result<(), A::Error> {
        let collection = self.0;
        for n in 1.. {
            collection.feature = Some(n);
            // Not for what stands between two features.
            collection.left.set(usize::MAX);
            let seed = OneFeature(Some((collection.left, collection.limit)));
            let Some(feature) = features.next_element_seed(seed)? else {
                break;
            };
            if let Err(error) = collection.emit.emit(vec![feature.row(collection.artifact)]) {
                collection.failed = Some(error);
                return Err(A::Error::custom("not emitted"));
            }
        }
        collection.feature = None;
        collection.left.set(usize::MAX);
        Ok(())
    }
}

/// With how many bytes it may have, if that is still to be checked.
struct OneFeature<'a>(Option<(&'a Cell<usize>, usize)>);

impl<'de> DeserializeSeed<'de> for OneFeature<'_> {
    type Value = Feature;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Feature, D::Error> {
        // Not `deserialize_any`: with `arbitrary_precision` a number would pass for an object.
        deserializer.deserialize_map(self)
    }
}

impl<'de> serde::de::Visitor<'de> for OneFeature<'_> {
    type Value = Feature;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("every feature to be a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Feature, A::Error> {
        if let Some((left, limit)) = self.0 {
            // The opening brace is read already.
            left.set(limit.saturating_sub(1));
        }
        Feature::deserialize(MapAccessDeserializer::new(map))
    }
}

/// Emit features that each stand on a line of their own, with or without the record separator
/// of RFC 8142 before them.
pub fn stage_geojson_seq(
    artifact: &Artifact,
    source: &mut dyn ArtifactRead,
    emit: &mut dyn Emit,
    ctx: &StageContext<'_>,
) -> Result<(), ProviderError> {
    let watched = Watched {
        source,
        cancelled: ctx.cancelled,
    };
    let mut source = BufReader::with_capacity(256 * 1024, watched);
    let mut record = Vec::new();
    let mut line = 1;
    loop {
        let failed = |reason: String| {
            ProviderError(format!(
                "artifact {} line {line}: {reason}",
                artifact.logical_name
            ))
        };
        record.clear();
        let end = read_record(&mut source, &mut record, ctx.max_feature_bytes).map_err(failed)?;
        if !record.trim_ascii().is_empty() {
            let mut deserializer = serde_json::Deserializer::from_slice(&record);
            let feature = OneFeature(None)
                .deserialize(&mut deserializer)
                .and_then(|feature| deserializer.end().map(|()| feature))
                .map_err(|error| failed(without_line(&error)))?;
            match feature.kind.as_deref() {
                Some("Feature") => emit.emit(vec![feature.row(artifact)])?,
                Some(other) => {
                    return Err(failed(format!(
                        "expected a GeoJSON Feature, got type {other}"
                    )));
                }
                None => return Err(failed("expected a GeoJSON Feature object".into())),
            }
        }
        match end {
            Some(b'\n') => line += 1,
            Some(_) => {}
            None => return Ok(()),
        }
    }
}

/// Read up to a line end or record separator, neither of which JSON text on one line can
/// contain, and say which it was. `None` at the end of the file.
fn read_record(
    source: &mut impl BufRead,
    record: &mut Vec<u8>,
    limit: usize,
) -> Result<Option<u8>, String> {
    loop {
        let buffer = source.fill_buf().map_err(|error| error.to_string())?;
        if buffer.is_empty() {
            return Ok(None);
        }
        let end = buffer.iter().position(|byte| matches!(byte, b'\n' | 0x1e));
        let text = &buffer[..end.unwrap_or(buffer.len())];
        if record.len() + text.len() > limit {
            return Err(format!("the feature is over the {limit} byte limit"));
        }
        record.extend_from_slice(text);
        let taken = text.len() + usize::from(end.is_some());
        let separator = end.map(|end| buffer[end]);
        source.consume(taken);
        if separator.is_some() {
            return Ok(separator);
        }
    }
}

/// serde_json counts lines within the record, where there is only one.
fn without_line(error: &serde_json::Error) -> String {
    let place = format!(" at line {} column {}", error.line(), error.column());
    let text = error.to_string();
    match text.strip_suffix(&place) {
        Some(reason) => format!("{reason} at column {}", error.column()),
        None => text,
    }
}
