//! The attribute table (`.dbf`) of a layer.
//!
//! The `dbase` crate reads the records. It gives numbers of type F as `f32` and does not say how
//! many decimals a column has, so the header of our own copy of the file is changed to call
//! numbers and dates text, and their text is read here.

use serde_json::{Map, Number, Value};
use shapefile::dbase::encoding::{Ascii, DynEncoding, EncodingRs};
use shapefile::dbase::{
    CodePageMark, FieldError, FieldIterator, FieldValue, ReadableRecord, Reader, ReaderBuilder,
    Unicode, encoding_rs,
};
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

const HEADER: usize = 32;
const DESCRIPTOR: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Text,
    Integer,
    Decimal,
    Date,
    Logical,
}

pub(super) struct Table {
    reader: Reader<BufReader<File>>,
    columns: Vec<(String, Kind)>,
    encoding: String,
    /// What the header says, deleted records included.
    pub records: u32,
    pub deleted: u32,
}

impl Table {
    /// Open a table that nothing else reads, because its header is changed. `cpg` is the name of
    /// its encoding, if there is a file that says so.
    pub fn open(path: &Path, cpg: Option<&str>) -> Result<Table, String> {
        let text = |error: std::io::Error| error.to_string();
        let mut file = File::options()
            .read(true)
            .write(true)
            .open(path)
            .map_err(text)?;
        let size = file.metadata().map_err(text)?.len();
        let mut head = [0; HEADER];
        file.read_exact(&mut head).map_err(text)?;
        let records = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        let start = u16::from_le_bytes([head[8], head[9]]);
        let record_size = u16::from_le_bytes([head[10], head[11]]);

        let mut descriptors = vec![0; usize::from(start).saturating_sub(HEADER)];
        file.read_exact(&mut descriptors).map_err(text)?;
        let mut kinds = Vec::new();
        let mut width = 1;
        for descriptor in descriptors.chunks_exact_mut(DESCRIPTOR) {
            if descriptor[0] == b'\r' {
                break;
            }
            // Some programs leave old text after the end of the name.
            if let Some(end) = descriptor[..11].iter().position(|byte| *byte == 0) {
                descriptor[end..11].fill(0);
            }
            let decimals = descriptor[17];
            let kind = match descriptor[11] {
                b'C' => Kind::Text,
                b'N' | b'F' if decimals == 0 => Kind::Integer,
                b'N' | b'F' => Kind::Decimal,
                b'D' => Kind::Date,
                b'L' => Kind::Logical,
                other => {
                    let end = descriptor.iter().position(|byte| *byte == 0).unwrap_or(11);
                    return Err(format!(
                        "column {:?} has the type {:?}, which is not read",
                        String::from_utf8_lossy(&descriptor[..end.min(11)]),
                        char::from(other)
                    ));
                }
            };
            if kind != Kind::Logical {
                descriptor[11] = b'C';
            }
            width += u64::from(descriptor[16]);
            kinds.push(kind);
        }
        if width != u64::from(record_size) {
            return Err(format!(
                "its columns take {width} bytes, but its records {record_size}"
            ));
        }
        if u64::from(start) + u64::from(records) * width > size {
            return Err(format!("it ends before the last of its {records} records"));
        }
        file.seek(SeekFrom::Start(HEADER as u64)).map_err(text)?;
        file.write_all(&descriptors).map_err(text)?;

        let mut source = BufReader::new(file);
        let deleted = count_deleted(&mut source, start.into(), records, width).map_err(text)?;
        source.rewind().map_err(text)?;
        let (encoding, decoder) = match cpg.map(str::trim).filter(|name| !name.is_empty()) {
            Some(name) => (name.to_string(), named(name)),
            None => marked(head[29]),
        };
        let reader = ReaderBuilder::new()
            .with_encoding(decoder)
            .build(source)
            .map_err(|error| error.to_string())?;
        let names: Vec<String> = reader
            .fields()
            .iter()
            .map(|field| field.name().trim().to_string())
            .collect();
        if names.len() != kinds.len() {
            return Err("its header holds something other than columns".into());
        }
        let mut seen = HashSet::new();
        if let Some(twice) = names.iter().find(|name| !seen.insert(name.as_str())) {
            return Err(format!("it has two columns named {twice:?}"));
        }
        Ok(Table {
            reader,
            columns: names.into_iter().zip(kinds).collect(),
            encoding,
            records,
            deleted,
        })
    }

    /// The records that are not deleted.
    pub fn rows(&mut self) -> impl Iterator<Item = Result<Map<String, Value>, String>> {
        let (columns, encoding) = (&self.columns, &self.encoding);
        self.reader.iter_records_as::<Cells>().map(move |cells| {
            let cells = cells.map_err(|error| format!("{error} (its text is in {encoding})"))?;
            columns
                .iter()
                .zip(cells.0)
                .map(|((name, kind), cell)| {
                    let value = value(*kind, cell).map_err(|(text, what)| {
                        format!("column {name:?} holds {text:?}, which is not {what}")
                    })?;
                    Ok((name.clone(), value))
                })
                .collect()
        })
    }
}

struct Cells(Vec<FieldValue>);

impl ReadableRecord for Cells {
    fn read_using<S: Read + Seek, M: Read + Seek>(
        fields: &mut FieldIterator<'_, S, M>,
    ) -> Result<Self, FieldError> {
        fields
            .map(|field| field.map(|field| field.value))
            .collect::<Result<_, _>>()
            .map(Cells)
    }
}

fn count_deleted(
    source: &mut BufReader<File>,
    start: u64,
    records: u32,
    width: u64,
) -> std::io::Result<u32> {
    source.seek(SeekFrom::Start(start))?;
    let mut deleted = 0;
    for _ in 0..records {
        let mut flag = [0];
        source.read_exact(&mut flag)?;
        deleted += u32::from(flag[0] == b'*');
        source.seek_relative(width as i64 - 1)?;
    }
    Ok(deleted)
}

/// The encoding that a `.cpg` file names. Text in one we do not know is read as long as it is
/// ASCII, which nearly all of them share.
fn named(name: &str) -> DynEncoding {
    if matches!(
        name.to_ascii_uppercase().as_str(),
        "UTF-8" | "UTF8" | "65001"
    ) {
        // Unlike the others, this one does not replace what it cannot read.
        return Unicode.into();
    }
    DynEncoding::from_name(name)
        .or_else(|| {
            let encoding = encoding_rs::Encoding::for_label(name.as_bytes())?;
            Some(EncodingRs::from(encoding).into())
        })
        .unwrap_or_else(|| Ascii.into())
}

/// The encoding that the table's header names.
fn marked(byte: u8) -> (String, DynEncoding) {
    match CodePageMark::from(byte) {
        // Its superset, Windows-1252, to be exact.
        CodePageMark::Undefined | CodePageMark::Invalid => ("ISO-8859-1".into(), named("latin1")),
        CodePageMark::Utf8 => ("UTF-8".into(), Unicode.into()),
        mark => (
            format!("{mark:?}"),
            mark.to_encoding().unwrap_or_else(|| Ascii.into()),
        ),
    }
}

/// Blank is null in every type. An error has the text and what it should have been.
fn value(kind: Kind, cell: FieldValue) -> Result<Value, (String, &'static str)> {
    let text = match cell {
        FieldValue::Logical(value) => return Ok(value.map_or(Value::Null, Value::Bool)),
        FieldValue::Character(Some(text)) => text,
        _ => return Ok(Value::Null),
    };
    // What did not fit was written as asterisks.
    let overflown = || text.bytes().all(|byte| byte == b'*');
    let decimal = || {
        let number = text.parse().ok().and_then(Number::from_f64);
        number.map(Value::Number)
    };
    let (value, what) = match kind {
        Kind::Text | Kind::Logical => {
            let whole = !text.contains(char::REPLACEMENT_CHARACTER);
            (whole.then(|| text.trim().into()), "text in its encoding")
        }
        Kind::Integer | Kind::Decimal if overflown() => (Some(Value::Null), ""),
        Kind::Integer => (
            text.parse::<i64>()
                .map(Value::from)
                .or_else(|_| text.parse::<u64>().map(Value::from))
                .ok()
                .or_else(decimal),
            "a number",
        ),
        Kind::Decimal => (decimal(), "a number"),
        Kind::Date => (date(&text), "a date"),
    };
    value.ok_or((text, what))
}

/// `YYYYMMDD`, or zeros for none.
fn date(text: &str) -> Option<Value> {
    if text.bytes().all(|byte| byte == b'0') {
        return Some(Value::Null);
    }
    let format = time::macros::format_description!("[year][month][day]");
    let date = time::Date::parse(text, format).ok()?;
    Some(date.to_string().into())
}
