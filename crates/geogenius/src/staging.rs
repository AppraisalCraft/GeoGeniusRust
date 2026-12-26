//! Where a run keeps the rows it has read until they are normalized. The file lives only as
//! long as the run, and a retry reads its artifacts again.

use crate::error::{Error, Result};
use crate::geom::wkb::{decode_any, encode_any, encoded_len};
use crate::provider::{Emit, ProviderError, StagedRow};
use crate::store::cached::cached_sql;
use crate::store::conn::create_unsynced;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Nullable, Text};
use std::path::Path;

/// `size` comes before the values, so that reading it does not read them.
const DDL: &str = "CREATE TABLE staged (
    id INTEGER PRIMARY KEY,
    size INTEGER NOT NULL,
    artifact TEXT NOT NULL,
    payload TEXT NOT NULL,
    geometry BLOB
) STRICT;";

/// How much a sink holds before it writes, and the largest record it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmitLimits {
    pub rows: usize,
    pub bytes: usize,
    pub max_feature_bytes: usize,
}

impl Default for EmitLimits {
    fn default() -> Self {
        EmitLimits {
            rows: 500,
            bytes: 16 << 20,
            max_feature_bytes: 256 << 20,
        }
    }
}

impl EmitLimits {
    pub fn validate(&self) -> Result<()> {
        positive(self.rows, "emit rows")?;
        positive(self.bytes, "emit bytes")?;
        positive(self.max_feature_bytes, "max feature bytes")
    }
}

fn positive(limit: usize, name: &str) -> Result<()> {
    if limit == 0 {
        return Err(Error::InvalidArgument(format!("{name} must be positive")));
    }
    Ok(())
}

/// The staged rows of one run.
pub struct Staging {
    conn: SqliteConnection,
}

impl Staging {
    /// The file must not exist yet.
    pub fn create(path: &Path) -> Result<Staging> {
        let mut conn = create_unsynced(path)?;
        conn.batch_execute(DDL)?;
        Ok(Staging { conn })
    }

    /// Something for a provider to emit into. Call `finish` on it afterwards.
    pub fn sink<'a>(
        &'a mut self,
        limits: EmitLimits,
        cancelled: &'a (dyn Fn() -> bool + Sync),
    ) -> Result<StagingSink<'a>> {
        limits.validate()?;
        Ok(StagingSink {
            conn: &mut self.conn,
            limits,
            cancelled,
            buffer: Vec::new(),
            buffered_bytes: 0,
            peak_buffered_bytes: 0,
            records: 0,
            failed: None,
        })
    }

    pub fn count(&mut self) -> Result<u64> {
        #[derive(QueryableByName)]
        struct Row {
            #[diesel(sql_type = BigInt)]
            v: i64,
        }
        let rows: Vec<Row> = cached_sql("SELECT count(*) AS v FROM staged").load(&mut self.conn)?;
        Ok(rows.first().map_or(0, |row| row.v as u64))
    }

    /// The rows in the order they were staged, in pages of at most this many rows and bytes.
    /// A row that is larger than a page on its own gets one to itself.
    pub fn pages(
        &mut self,
        max_rows: usize,
        max_bytes: usize,
    ) -> Result<impl Iterator<Item = Result<Vec<StagedRow>>> + '_> {
        positive(max_rows, "page rows")?;
        positive(max_bytes, "page bytes")?;
        let mut after = 0;
        let mut done = false;
        Ok(std::iter::from_fn(move || {
            if done {
                return None;
            }
            match next_page(&mut self.conn, &mut after, max_rows, max_bytes) {
                Ok(rows) if rows.is_empty() => {
                    done = true;
                    None
                }
                Ok(rows) => Some(Ok(rows)),
                Err(error) => {
                    done = true;
                    Some(Err(error))
                }
            }
        }))
    }
}

#[derive(QueryableByName)]
struct Size {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = BigInt)]
    size: i64,
}

#[derive(QueryableByName)]
struct Stored {
    #[diesel(sql_type = Text)]
    artifact: String,
    #[diesel(sql_type = Text)]
    payload: String,
    #[diesel(sql_type = Nullable<Binary>)]
    geometry: Option<Vec<u8>>,
}

fn next_page(
    conn: &mut SqliteConnection,
    after: &mut i64,
    max_rows: usize,
    max_bytes: usize,
) -> Result<Vec<StagedRow>> {
    let sizes: Vec<Size> =
        cached_sql("SELECT id, size FROM staged WHERE id > ? ORDER BY id LIMIT ?")
            .bind::<BigInt, _>(*after)
            .bind::<BigInt, _>(i64::try_from(max_rows).unwrap_or(i64::MAX))
            .load(conn)?;
    let mut last = *after;
    let mut bytes = 0;
    for row in sizes {
        bytes += row.size as usize;
        if bytes > max_bytes && last != *after {
            break;
        }
        last = row.id;
    }
    let rows: Vec<Stored> = cached_sql(
        "SELECT artifact, payload, geometry FROM staged WHERE id > ? AND id <= ? ORDER BY id",
    )
    .bind::<BigInt, _>(*after)
    .bind::<BigInt, _>(last)
    .load(conn)?;
    *after = last;
    rows.into_iter()
        .map(|row| {
            let payload = serde_json::from_str(&row.payload).map_err(|error| {
                Error::Constraint(format!("staged row of {}: {error}", row.artifact))
            })?;
            Ok(StagedRow {
                artifact: row.artifact,
                payload,
                geometry: row.geometry.as_deref().map(decode_any).transpose()?,
            })
        })
        .collect()
}

struct Encoded {
    artifact: String,
    payload: String,
    geometry: Option<Vec<u8>>,
    size: usize,
}

/// Collects emitted rows and writes them in groups, one transaction each.
pub struct StagingSink<'a> {
    conn: &'a mut SqliteConnection,
    limits: EmitLimits,
    cancelled: &'a (dyn Fn() -> bool + Sync),
    buffer: Vec<Encoded>,
    buffered_bytes: usize,
    peak_buffered_bytes: usize,
    records: u64,
    /// The first failure. Kept, because a provider might ignore the error it gets.
    failed: Option<Error>,
}

impl StagingSink<'_> {
    /// Write what is left, and give the number of rows emitted.
    pub fn finish(mut self) -> Result<u64> {
        if let Some(error) = self.failed.take() {
            return Err(error);
        }
        if (self.cancelled)() {
            return Err(Error::Cancelled);
        }
        self.flush()?;
        Ok(self.records)
    }

    /// The most bytes held at any time.
    pub fn peak_buffered_bytes(&self) -> usize {
        self.peak_buffered_bytes
    }

    fn take(&mut self, row: StagedRow) -> Result<()> {
        if (self.cancelled)() {
            return Err(Error::Cancelled);
        }
        self.records += 1;
        let payload = serde_json::Value::Object(row.payload).to_string();
        // Known before the geometry is encoded.
        let size = payload.len() + row.geometry.as_ref().map_or(0, encoded_len);
        if size > self.limits.max_feature_bytes {
            return Err(Error::Constraint(format!(
                "artifact {} record {} is {size} bytes, over the {} byte limit",
                row.artifact, self.records, self.limits.max_feature_bytes
            )));
        }
        // Every row holds its own copy of the name.
        let size = size + row.artifact.len();
        if self.buffered_bytes + size > self.limits.bytes {
            self.flush()?;
        }
        self.buffer.push(Encoded {
            geometry: row.geometry.as_ref().map(encode_any),
            artifact: row.artifact,
            payload,
            size,
        });
        self.buffered_bytes += size;
        self.peak_buffered_bytes = self.peak_buffered_bytes.max(self.buffered_bytes);
        if self.buffer.len() >= self.limits.rows {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        let rows = std::mem::take(&mut self.buffer);
        self.buffered_bytes = 0;
        if rows.is_empty() {
            return Ok(());
        }
        self.conn.transaction(|conn| {
            for row in &rows {
                cached_sql(
                    "INSERT INTO staged (size, artifact, payload, geometry) VALUES (?, ?, ?, ?)",
                )
                .bind::<BigInt, _>(row.size as i64)
                .bind::<Text, _>(&row.artifact)
                .bind::<Text, _>(&row.payload)
                .bind::<Nullable<Binary>, _>(row.geometry.as_deref())
                .execute(conn)?;
            }
            Ok(())
        })
    }
}

impl Emit for StagingSink<'_> {
    fn emit(&mut self, rows: Vec<StagedRow>) -> std::result::Result<(), ProviderError> {
        for row in rows {
            if self.failed.is_none()
                && let Err(error) = self.take(row)
            {
                self.failed = Some(error);
            }
            if let Some(error) = &self.failed {
                return Err(ProviderError(error.to_string()));
            }
        }
        Ok(())
    }
}
