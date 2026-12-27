use crate::Context;
use crate::output::{Failure, note};
use clap::Subcommand;
use geogenius::artifact::{Cache as _, DirCache};
use serde::Serialize;
use std::path::PathBuf;

#[derive(Subcommand)]
pub enum Cache {
    /// Keep copies of files, for the artifacts that a manifest says an operator supplies
    Add {
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
}

#[derive(Serialize)]
struct Added {
    sha256: String,
    bytes: i64,
    file: String,
}

impl Cache {
    pub fn run(self, ctx: &Context) -> Result<(), Failure> {
        let Cache::Add { files } = self;
        let cache = DirCache::new(ctx.layout.cache.clone());
        // So that half a copy is not left behind.
        let cancel = crate::cancelled_by_ctrl_c()?;
        let mut added = Vec::new();
        let mut failed = 0;
        let mut cancelled = None;
        for file in &files {
            let name = file.display().to_string();
            match cache.add(file, &|| cancel.is_cancelled()) {
                Ok(observed) => added.push(Added {
                    sha256: observed.sha256,
                    bytes: observed.bytes,
                    file: name,
                }),
                Err(error @ geogenius::Error::Cancelled) => {
                    cancelled = Some(error);
                    break;
                }
                Err(error) => {
                    failed += 1;
                    note(&format!("{name}: {error}"));
                }
            }
        }
        if ctx.output.json || !added.is_empty() {
            ctx.output.show(&added, |added| {
                let lines: Vec<_> = added
                    .iter()
                    .map(|one| format!("{}  {}  {}", one.sha256, one.bytes, one.file))
                    .collect();
                lines.join("\n")
            })?;
        }
        if let Some(error) = cancelled {
            return Err(error.into());
        }
        match failed {
            0 => Ok(()),
            _ => Err(Failure::failed(format!("files not added: {failed}"))),
        }
    }
}
