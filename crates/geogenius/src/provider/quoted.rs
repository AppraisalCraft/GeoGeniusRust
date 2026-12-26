//! Checks on delimited text that the `csv` crate does not make.

use std::io::{Error, Read, Result};

#[derive(Clone, Copy, PartialEq)]
enum At {
    /// Before the first byte of a field.
    Start,
    Plain,
    Quoted,
    /// After a quote within quotes: the end of the field, or the first half of a doubled one.
    Closed,
}

/// Passes text on while it checks the size of each record and where quotes stand. The `csv`
/// crate reads a misplaced quote as it can, which merges rows without a word.
///
/// Line ends outside quotes become `\n`, so that the crate counts lines correctly.
pub(super) struct Checked<R> {
    source: R,
    delimiter: u8,
    limit: usize,
    at: At,
    /// Of the current record.
    bytes: usize,
    line: u64,
    after_return: bool,
}

impl<R: Read> Checked<R> {
    /// A byte order mark is dropped here: the crate only sees one that arrives with other text.
    pub fn new(mut source: R, delimiter: u8, limit: usize) -> Result<Checked<impl Read>> {
        let mut start = Vec::new();
        source.by_ref().take(3).read_to_end(&mut start)?;
        if start == b"\xef\xbb\xbf" {
            start.clear();
        }
        Ok(Checked {
            source: std::io::Cursor::new(start).chain(source),
            delimiter,
            limit,
            at: At::Start,
            bytes: 0,
            line: 1,
            after_return: false,
        })
    }

    fn wrong(&self, reason: &str) -> Error {
        Error::other(format!("line {}: {reason}", self.line))
    }

    /// The byte to pass on, if any.
    fn check(&mut self, byte: u8) -> Result<Option<u8>> {
        let after_return = std::mem::take(&mut self.after_return);
        if self.at != At::Quoted && matches!(byte, b'\r' | b'\n') {
            if byte == b'\n' && after_return {
                return Ok(None);
            }
            self.after_return = byte == b'\r';
            self.at = At::Start;
            self.bytes = 0;
            self.line += 1;
            return Ok(Some(b'\n'));
        }
        self.bytes += 1;
        if self.bytes > self.limit {
            return Err(self.wrong(&format!("the record is over the {} byte limit", self.limit)));
        }
        self.at = match (self.at, byte) {
            (At::Quoted, b'"') => At::Closed,
            (At::Quoted, _) => {
                self.line += u64::from(byte == b'\n');
                At::Quoted
            }
            (At::Start | At::Closed, b'"') => At::Quoted,
            (_, byte) if byte == self.delimiter => At::Start,
            (At::Plain, b'"') => {
                return Err(self.wrong("a quote (\") stands within a value that is not quoted"));
            }
            (At::Closed, _) => return Err(self.wrong("text follows a closing quote (\")")),
            _ => At::Plain,
        };
        Ok(Some(byte))
    }
}

impl<R: Read> Read for Checked<R> {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        loop {
            let read = self.source.read(buffer)?;
            if read == 0 {
                return match self.at {
                    At::Quoted if !buffer.is_empty() => {
                        Err(self.wrong("a quote (\") is not closed"))
                    }
                    _ => Ok(0),
                };
            }
            let mut kept = 0;
            for n in 0..read {
                if let Some(byte) = self.check(buffer[n])? {
                    buffer[kept] = byte;
                    kept += 1;
                }
            }
            // Nothing at all would mean the end.
            if kept > 0 {
                return Ok(kept);
            }
        }
    }
}
