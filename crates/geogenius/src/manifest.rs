//! The reviewed document that describes one release.

use crate::catalog::Candidate;
use crate::error::{Error, Result};
use crate::hex::{hex, is_sha256};
use crate::keys::{is_windows_device_name, validate_file_name, validate_key};
use crate::provider::{Provider, ProviderRegistry};
use crate::writer::{AreaTypeDecl, ArtifactInput, AuthorityDecl, SourceInput, canonical_json};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Where some of a release's data comes from, how it is licensed, and the files that carry it.
pub type Source = SourceInput;
/// One file of a source. It has a URL, or an operator puts it into the cache by hand.
pub type Artifact = ArtifactInput;

type Checked<T> = std::result::Result<T, String>;

/// A validated manifest. Every way to make one validates it.
#[derive(Clone, Debug)]
pub struct Manifest {
    collection: String,
    collection_name: Option<String>,
    description: Option<String>,
    release: String,
    provider: String,
    requires_geometry: bool,
    source_date: Option<String>,
    authorities: Vec<AuthorityDecl>,
    area_types: Vec<AreaTypeDecl>,
    sources: Vec<Source>,
    options: Map<String, Value>,
}

impl Manifest {
    pub fn from_json(text: &str, providers: &ProviderRegistry) -> Result<Manifest> {
        let value = serde_json::from_str(text)
            .map_err(|error| refused(None, format!("invalid JSON: {error}")))?;
        Manifest::from_value(value, providers)
    }

    pub fn from_value(value: Value, providers: &ProviderRegistry) -> Result<Manifest> {
        build(value, providers).map_err(|reason| refused(None, reason))
    }

    /// Read `<dir>/<collection>/<release>.json` from the first directory that has it.
    pub fn load(
        collection: &str,
        release: &str,
        dirs: &[PathBuf],
        providers: &ProviderRegistry,
    ) -> Result<Manifest> {
        for (value, field) in [(collection, "collection"), (release, "release")] {
            safe_name(value, field).map_err(|reason| refused(None, reason))?;
            // Refused everywhere, so that a manifest can move between platforms.
            if is_windows_device_name(value) {
                let reason = format!("{field} {value:?} is a reserved device name on Windows");
                return Err(refused(None, reason));
            }
        }
        let candidates: Vec<PathBuf> = dirs
            .iter()
            .map(|dir| dir.join(collection).join(format!("{release}.json")))
            .collect();
        let Some(path) = candidates.iter().find(|path| path.is_file()) else {
            let searched: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
            let reason = format!(
                "no manifest for collection {collection:?} release {release:?} on the search path [{}]",
                searched.join(", ")
            );
            return Err(refused(candidates.first().map(PathBuf::as_path), reason));
        };
        let text = std::fs::read_to_string(path)
            .map_err(|error| refused(Some(path), format!("cannot be read: {error}")))?;
        let manifest = Manifest::from_json(&text, providers).map_err(|error| match error {
            Error::Manifest { reason, .. } => refused(Some(path), reason),
            other => other,
        })?;
        let (found, wanted) = (
            (manifest.collection(), manifest.release()),
            (collection, release),
        );
        if found != wanted {
            let reason = format!(
                "it describes {}/{}, not {collection}/{release}",
                found.0, found.1
            );
            return Err(refused(Some(path), reason));
        }
        Ok(manifest)
    }

    pub fn collection(&self) -> &str {
        &self.collection
    }

    pub fn collection_name(&self) -> Option<&str> {
        self.collection_name.as_deref()
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    pub fn release(&self) -> &str {
        &self.release
    }

    /// The provider of every source that names none.
    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn requires_geometry(&self) -> bool {
        self.requires_geometry
    }

    pub fn source_date(&self) -> Option<&str> {
        self.source_date.as_deref()
    }

    pub fn authorities(&self) -> &[AuthorityDecl] {
        &self.authorities
    }

    pub fn area_types(&self) -> &[AreaTypeDecl] {
        &self.area_types
    }

    pub fn sources(&self) -> &[Source] {
        &self.sources
    }

    pub fn options(&self) -> &Map<String, Value> {
        &self.options
    }

    pub fn artifact(&self, logical_name: &str) -> Option<(&Source, &Artifact)> {
        self.artifacts()
            .find(|(_, artifact)| artifact.logical_name == logical_name)
    }

    /// Every artifact of the release, by logical name.
    pub fn artifacts_in_order(&self) -> Vec<(&Source, &Artifact)> {
        let mut artifacts: Vec<_> = self.artifacts().collect();
        artifacts.sort_by(|(_, a), (_, b)| a.logical_name.cmp(&b.logical_name));
        artifacts
    }

    fn artifacts(&self) -> impl Iterator<Item = (&Source, &Artifact)> {
        self.sources.iter().flat_map(|source| {
            source
                .artifacts
                .iter()
                .map(move |artifact| (source, artifact))
        })
    }

    /// The same manifest with only this one of its sources. Several can have the same key.
    pub fn narrowed_to(&self, source: &Source) -> Manifest {
        Manifest {
            sources: vec![source.clone()],
            ..self.clone()
        }
    }

    /// The document with every default filled in and its keys sorted. Two manifests are the
    /// same when this text is.
    pub fn to_json(&self) -> String {
        let area_types: Vec<Value> = self.area_types.iter().map(area_type_value).collect();
        let authorities: Vec<Value> = self
            .authorities
            .iter()
            .map(|authority| json!({"key": authority.key, "name": authority.name}))
            .collect();
        let sources: Vec<Value> = self.sources.iter().map(source_value).collect();
        canonical_json(object([
            ("collection", json!(self.collection)),
            ("collection_name", json!(self.collection_name)),
            ("description", json!(self.description)),
            ("release", json!(self.release)),
            ("provider", json!(self.provider)),
            ("requires_geometry", json!(self.requires_geometry)),
            ("source_date", json!(self.source_date)),
            ("authorities", Value::Array(authorities)),
            ("area_types", Value::Array(area_types)),
            ("sources", Value::Array(sources)),
            ("options", Value::Object(self.options.clone())),
        ]))
    }

    /// The digest of `to_json`, in lowercase hex.
    pub fn sha256(&self) -> String {
        hex(&Sha256::digest(self.to_json()))
    }

    /// What `Catalog::begin_run` needs to know of this manifest.
    pub fn candidate(&self) -> Candidate {
        Candidate {
            collection_key: self.collection.clone(),
            collection_name: self.collection_name.clone(),
            description: self.description.clone(),
            release_key: self.release.clone(),
            manifest_json: self.to_json(),
            manifest_sha256: self.sha256(),
            source_date: self.source_date.clone(),
            sources: self.sources.clone(),
        }
    }
}

fn refused(path: Option<&Path>, reason: String) -> Error {
    Error::Manifest {
        path: path.map(Path::to_path_buf),
        reason,
    }
}

fn object<const N: usize>(fields: [(&str, Value); N]) -> Map<String, Value> {
    fields
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect()
}

fn area_type_value(area_type: &AreaTypeDecl) -> Value {
    let mut value = object([
        ("key", json!(area_type.key)),
        ("rank", json!(area_type.rank)),
    ]);
    if let Some(requires_geometry) = area_type.requires_geometry {
        value.insert("requires_geometry".into(), json!(requires_geometry));
    }
    Value::Object(value)
}

fn source_value(source: &Source) -> Value {
    let artifacts: Vec<Value> = source.artifacts.iter().map(artifact_value).collect();
    json!({
        "source_key": source.source_key,
        "provider": source.provider,
        "license": source.license,
        "attribution": source.attribution,
        "release_key": source.release_key,
        "source_date": source.source_date,
        "artifacts": artifacts,
    })
}

fn artifact_value(artifact: &Artifact) -> Value {
    let mut value = object([
        ("logical_name", json!(artifact.logical_name)),
        ("url", json!(artifact.url)),
        ("operator_supplied", json!(artifact.operator_supplied)),
        ("format", json!(artifact.format)),
        ("required", json!(artifact.required)),
        ("sha256", json!(artifact.sha256)),
        ("bytes", json!(artifact.bytes)),
        ("members", json!(artifact.members)),
    ]);
    if let Some(cache_key) = &artifact.cache_key {
        value.insert("cache_key".into(), json!(cache_key));
    }
    Value::Object(value)
}

// Validation reads the document by hand, in the order of the Elixir version, so that every
// error names its field.

fn build(value: Value, providers: &ProviderRegistry) -> Checked<Manifest> {
    let Value::Object(map) = value else {
        return Err(format!(
            "manifest must decode to a JSON object, got: {value}"
        ));
    };
    let collection = name(&map, "collection")?;
    let release = name(&map, "release")?;
    let provider = string(&map, "provider")?;
    let mut named = vec![(provider.clone(), providers.known(&provider)?)];
    let sources = list(&map, "sources")?
        .iter()
        .map(|entry| build_source(entry, &provider, providers))
        .collect::<Checked<Vec<Source>>>()?;
    unique_logical_names(&sources)?;
    let source_date = date(&map, "source_date")?;
    let authorities = list(&map, "authorities")?
        .iter()
        .map(|entry| build_authority(entry).map_err(|r| format!("authorities entry {r}")))
        .collect::<Checked<Vec<_>>>()?;
    let area_types = match map.get("area_types") {
        None => Vec::new(),
        Some(Value::Array(entries)) => entries
            .iter()
            .map(|entry| build_area_type(entry).map_err(|r| format!("area_types entry {r}")))
            .collect::<Checked<Vec<_>>>()?,
        Some(other) => return Err(format!("area_types must be a list, got: {other}")),
    };
    let options = match map.get("options") {
        None => Map::new(),
        Some(Value::Object(options)) => options.clone(),
        Some(other) => return Err(format!("options must be a map, got: {other}")),
    };
    for source in &sources {
        if !named.iter().any(|(name, _)| *name == source.provider) {
            named.push((source.provider.clone(), providers.known(&source.provider)?));
        }
    }
    for (name, provider) in &named {
        check_options(name, provider, &options)?;
    }
    let manifest = Manifest {
        collection,
        collection_name: optional_string(&map, "collection_name")?,
        description: optional_string(&map, "description")?,
        release,
        provider,
        requires_geometry: boolean(&map, "requires_geometry")?.unwrap_or(false),
        source_date,
        authorities,
        area_types,
        sources,
        options,
    };
    for (_, provider) in &named {
        provider.validate_manifest(&manifest)?;
    }
    Ok(manifest)
}

/// The missing keys come first, so that nobody is sent to fix an option that is not the
/// reason the manifest cannot be used.
fn check_options(
    name: &str,
    provider: &Arc<dyn Provider>,
    options: &Map<String, Value>,
) -> Checked<()> {
    for key in provider.required_options() {
        if !options.contains_key(*key) {
            return Err(format!(
                "options is missing required key {key:?} for provider {name:?}"
            ));
        }
    }
    provider.validate_options(options)
}

fn build_source(entry: &Value, default: &str, providers: &ProviderRegistry) -> Checked<Source> {
    let map = as_object(entry).map_err(|reason| format!("sources entry {reason}"))?;
    let source_key = string(map, "source_key")?;
    let provider = optional_string(map, "provider")?.unwrap_or_else(|| default.to_string());
    if provider.trim().is_empty() {
        return Err("provider must not be blank".into());
    }
    // Named here and not when staging begins, several phases into a run.
    providers.known(&provider)?;
    Ok(Source {
        source_key,
        provider,
        license: string(map, "license")?,
        release_key: string(map, "release_key")?,
        artifacts: list(map, "artifacts")?
            .iter()
            .map(build_artifact)
            .collect::<Checked<_>>()?,
        source_date: date(map, "source_date")?,
        attribution: optional_string(map, "attribution")?,
    })
}

fn build_artifact(entry: &Value) -> Checked<Artifact> {
    let map = as_object(entry).map_err(|reason| format!("artifacts entry {reason}"))?;
    let logical_name = name(map, "logical_name")?;
    let format = string(map, "format")?;
    let sha256 = string(map, "sha256")?;
    if !is_sha256(&sha256) {
        return Err(format!(
            "sha256 {sha256:?} does not match the expected digest format: 64 lowercase hex digits"
        ));
    }
    let bytes = positive_integer(map, "bytes")?;
    let (url, operator_supplied) = location(map)?;
    Ok(Artifact {
        logical_name,
        format,
        url,
        operator_supplied,
        sha256,
        bytes,
        members: members(map)?,
        cache_key: cache_key(map)?,
        required: boolean(map, "required")?.unwrap_or(true),
    })
}

fn location(map: &Map<String, Value>) -> Checked<(Option<String>, bool)> {
    let url = optional_string(map, "url")?;
    let operator_supplied = boolean(map, "operator_supplied")?.unwrap_or(false);
    // It would be stored in the registry and in every release file, and printed in errors.
    if url.as_deref().is_some_and(has_credentials) {
        return Err("url must not contain a user name or password".into());
    }
    if url.is_some() == operator_supplied {
        return Err(format!(
            "operator_supplied must be true with no url, or false with a url present; \
             got url: {}, operator_supplied: {operator_supplied}",
            json!(url)
        ));
    }
    Ok((url, operator_supplied))
}

/// As lenient as URL parsers are, which take any slashes, or none, before the host.
fn has_credentials(url: &str) -> bool {
    let rest = url.split_once(':').map_or(url, |(_, rest)| rest);
    let rest = rest.trim_start_matches(|c: char| "/\\".contains(c) || c.is_whitespace());
    let host = rest.split(['/', '\\', '?', '#']).next();
    host.is_some_and(|host| host.contains('@'))
}

fn members(map: &Map<String, Value>) -> Checked<Vec<String>> {
    let value = map.get("members").unwrap_or(&Value::Null);
    let wrong = || format!("members must be a list of non-empty strings, got: {value}");
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(members) => members
            .iter()
            .map(|member| match member.as_str() {
                Some(member) if !member.is_empty() => Ok(member.to_string()),
                _ => Err(wrong()),
            })
            .collect(),
        _ => Err(wrong()),
    }
}

/// A path of segments that cannot leave the directory it is joined to.
fn cache_key(map: &Map<String, Value>) -> Checked<Option<String>> {
    let Some(key) = optional_string(map, "cache_key")? else {
        return Ok(None);
    };
    for segment in key.split('/') {
        let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | ':');
        if !segment.starts_with(word) || !segment.chars().all(|c| word(c) || matches!(c, '.' | '-'))
        {
            return Err(format!(
                "cache_key {key:?} is invalid: segment {segment:?} must be letters, digits, \
                 and _ : . -, and must not start with . or -"
            ));
        }
    }
    Ok(Some(key))
}

fn unique_logical_names(sources: &[Source]) -> Checked<()> {
    let mut seen = HashSet::new();
    for artifact in sources.iter().flat_map(|source| &source.artifacts) {
        if !seen.insert(&artifact.logical_name) {
            return Err(format!(
                "logical_name {} is used by more than one artifact in this release",
                artifact.logical_name
            ));
        }
    }
    Ok(())
}

fn build_authority(entry: &Value) -> Checked<AuthorityDecl> {
    let map = as_object(entry)?;
    Ok(AuthorityDecl {
        key: key(map)?,
        name: string(map, "name")?,
    })
}

fn build_area_type(entry: &Value) -> Checked<AreaTypeDecl> {
    let map = as_object(entry)?;
    let key = key(map)?;
    let rank = positive_integer(map, "rank")?;
    let requires_geometry = match map.get("requires_geometry") {
        None => None,
        // Unlike elsewhere, null is not the same as leaving it out.
        Some(Value::Bool(value)) => Some(*value),
        Some(other) => {
            return Err(format!("requires_geometry must be a boolean, got: {other}"));
        }
    };
    Ok(AreaTypeDecl {
        key,
        rank: i32::try_from(rank).map_err(|_| format!("rank {rank} is too large"))?,
        requires_geometry,
    })
}

/// A key that the release file will accept, so that a bad one is found before any download.
fn key(map: &Map<String, Value>) -> Checked<String> {
    let key = string(map, "key")?;
    validate_key(&key, "key").map_err(|error| error.to_string())?;
    Ok(key)
}

fn as_object(value: &Value) -> Checked<&Map<String, Value>> {
    value
        .as_object()
        .ok_or_else(|| format!("must be an object, got: {value}"))
}

fn name(map: &Map<String, Value>, field: &'static str) -> Checked<String> {
    let value = string(map, field)?;
    safe_name(&value, field)?;
    Ok(value)
}

fn safe_name(value: &str, field: &'static str) -> Checked<()> {
    validate_file_name(value, field).map_err(|_| {
        format!(
            "{field} {value:?} is not a valid name: expected lowercase letters, digits, \
             and _ . -, starting with a letter or digit"
        )
    })
}

fn string(map: &Map<String, Value>, field: &str) -> Checked<String> {
    let value = optional_string(map, field)?.ok_or_else(|| format!("{field} is required"))?;
    if value.trim().is_empty() {
        return Err(format!("{field} must not be blank"));
    }
    Ok(value)
}

/// Null is the same as leaving the field out.
fn optional_string(map: &Map<String, Value>, field: &str) -> Checked<Option<String>> {
    match map.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(other) => Err(format!("{field} must be a string, got: {other}")),
    }
}

fn boolean(map: &Map<String, Value>, field: &str) -> Checked<Option<bool>> {
    match map.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(other) => Err(format!("{field} must be a boolean, got: {other}")),
    }
}

fn positive_integer(map: &Map<String, Value>, field: &str) -> Checked<i64> {
    match map.get(field) {
        None | Some(Value::Null) => Err(format!("{field} is required")),
        Some(value) => value
            .as_i64()
            .filter(|number| *number > 0)
            .ok_or_else(|| format!("{field} must be a positive integer, got: {value}")),
    }
}

fn list<'a>(map: &'a Map<String, Value>, field: &str) -> Checked<&'a [Value]> {
    match map.get(field) {
        None | Some(Value::Null) => Err(format!("{field} is required")),
        Some(Value::Array(items)) if items.is_empty() => {
            Err(format!("{field} must be a non-empty list"))
        }
        Some(Value::Array(items)) => Ok(items),
        Some(other) => Err(format!("{field} must be a list, got: {other}")),
    }
}

fn date(map: &Map<String, Value>, field: &str) -> Checked<Option<String>> {
    let Some(value) = optional_string(map, field)? else {
        return Ok(None);
    };
    let format = time::macros::format_description!("[year]-[month]-[day]");
    match time::Date::parse(&value, format) {
        // The parser also takes a sign and more digits.
        Ok(_) if value.len() == 10 && !value.starts_with(['+', '-']) => Ok(Some(value)),
        _ => Err(format!(
            "{field} {value:?} is not a valid date: expected YYYY-MM-DD"
        )),
    }
}
