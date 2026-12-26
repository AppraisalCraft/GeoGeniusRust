//! What stands between a file and a parser.

use std::cell::Cell;
use std::io::Read;

/// Gives no more than `left` bytes, which whoever holds the cell sets anew for each record.
pub(super) struct Capped<'a, R> {
    pub source: R,
    pub left: &'a Cell<usize>,
}

impl<R: Read> Read for Capped<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let left = self.left.get();
        if left == 0 {
            return Err(std::io::Error::other("it is over the size limit"));
        }
        let most = buffer.len().min(left);
        let read = self.source.read(&mut buffer[..most])?;
        self.left.set(left - read);
        Ok(read)
    }
}

/// Fails as soon as the import is cancelled, even while there is nothing to emit.
pub(super) struct Watched<'a, R> {
    pub source: R,
    pub cancelled: &'a (dyn Fn() -> bool + Sync),
}

impl<R: Read> Read for Watched<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if (self.cancelled)() {
            return Err(std::io::Error::other("the import was cancelled"));
        }
        self.source.read(buffer)
    }
}
