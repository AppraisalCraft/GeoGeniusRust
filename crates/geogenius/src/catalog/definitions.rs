//! Source, source release and artifact definitions. The first run that names one fixes it.

use super::runs::CandidateError;
use crate::error::Result;
use crate::writer::{ArtifactInput, SourceInput, canonical_json};
use diesel::prelude::*;
use diesel::sql_types::{Nullable, Text};

/// Add the definitions a candidate names and refuse any that differs from the stored one.
/// Runs inside the caller's transaction, whose rollback undoes a partial registration.
pub(super) fn register(
    conn: &mut SqliteConnection,
    collection_key: &str,
    sources: &[SourceInput],
) -> Result<()> {
    for source in sources {
        register_source(conn, collection_key, source)?;
        for artifact in &source.artifacts {
            register_artifact(conn, collection_key, source, artifact)?;
        }
    }
    Ok(())
}

fn register_source(
    conn: &mut SqliteConnection,
    collection_key: &str,
    source: &SourceInput,
) -> Result<()> {
    #[derive(QueryableByName)]
    struct SourceRow {
        #[diesel(sql_type = Text)]
        provider: String,
        #[diesel(sql_type = Text)]
        license: String,
    }
    #[derive(QueryableByName)]
    struct ReleaseRow {
        #[diesel(sql_type = Nullable<Text>)]
        source_date: Option<String>,
    }
    let key = &source.source_key;
    diesel::sql_query("INSERT OR IGNORE INTO source_def VALUES (?, ?, ?, ?)")
        .bind::<Text, _>(collection_key)
        .bind::<Text, _>(key)
        .bind::<Text, _>(&source.provider)
        .bind::<Text, _>(&source.license)
        .execute(conn)?;
    let stored: SourceRow = diesel::sql_query(
        "SELECT provider, license FROM source_def WHERE collection_key = ? AND source_key = ?",
    )
    .bind::<Text, _>(collection_key)
    .bind::<Text, _>(key)
    .get_result(conn)?;
    if stored.provider != source.provider {
        return changed(format!("provider of source {key}"));
    }
    if stored.license != source.license {
        return changed(format!("license of source {key}"));
    }

    diesel::sql_query("INSERT OR IGNORE INTO source_release_def VALUES (?, ?, ?, ?)")
        .bind::<Text, _>(collection_key)
        .bind::<Text, _>(key)
        .bind::<Text, _>(&source.release_key)
        .bind::<Nullable<Text>, _>(source.source_date.as_deref())
        .execute(conn)?;
    let stored: ReleaseRow = diesel::sql_query(
        "SELECT source_date FROM source_release_def
         WHERE collection_key = ? AND source_key = ? AND release_key = ?",
    )
    .bind::<Text, _>(collection_key)
    .bind::<Text, _>(key)
    .bind::<Text, _>(&source.release_key)
    .get_result(conn)?;
    if stored.source_date != source.source_date {
        return changed(format!(
            "source_date of source {key} release {}",
            source.release_key
        ));
    }
    Ok(())
}

fn register_artifact(
    conn: &mut SqliteConnection,
    collection_key: &str,
    source: &SourceInput,
    artifact: &ArtifactInput,
) -> Result<()> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        definition: String,
    }
    let given = definition(artifact);
    diesel::sql_query("INSERT OR IGNORE INTO artifact_def VALUES (?, ?, ?, ?, ?)")
        .bind::<Text, _>(collection_key)
        .bind::<Text, _>(&source.source_key)
        .bind::<Text, _>(&source.release_key)
        .bind::<Text, _>(&artifact.logical_name)
        .bind::<Text, _>(canonical_json(given.clone()))
        .execute(conn)?;
    let stored: Row = diesel::sql_query(
        "SELECT definition FROM artifact_def
         WHERE collection_key = ? AND source_key = ? AND release_key = ? AND logical_name = ?",
    )
    .bind::<Text, _>(collection_key)
    .bind::<Text, _>(&source.source_key)
    .bind::<Text, _>(&source.release_key)
    .bind::<Text, _>(&artifact.logical_name)
    .get_result(conn)?;
    let stored = super::runs::json_object(Some(&stored.definition))?;
    match given
        .iter()
        .find(|(field, value)| stored.get(*field) != Some(*value))
    {
        Some((field, _)) => changed(format!(
            "{field} of artifact {} in source {} release {}",
            artifact.logical_name, source.source_key, source.release_key
        )),
        None => Ok(()),
    }
}

fn definition(artifact: &ArtifactInput) -> serde_json::Map<String, serde_json::Value> {
    let ArtifactInput {
        logical_name: _,
        format,
        url,
        operator_supplied,
        sha256,
        bytes,
        required,
        members,
        cache_key,
    } = artifact;
    [
        ("format", format.as_str().into()),
        ("url", url.as_deref().into()),
        ("operator_supplied", (*operator_supplied).into()),
        ("sha256", sha256.to_ascii_lowercase().into()),
        ("bytes", (*bytes).into()),
        ("required", (*required).into()),
        ("members", members.clone().into()),
        ("cache_key", cache_key.as_deref().into()),
    ]
    .into_iter()
    .map(|(field, value)| (field.to_string(), value))
    .collect()
}

fn changed(what: String) -> Result<()> {
    Err(CandidateError::SourceDefinitionChanged { what }.into())
}
