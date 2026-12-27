use crate::Context;
use crate::output::Failure;
use clap::Args;
use geogenius::catalog::{ReleaseArtifact, ReleaseSelector};

#[derive(Args)]
pub struct Artifacts {
    #[arg(long, value_name = "KEY")]
    collection: String,
    /// Instead of the published release
    #[arg(long, value_name = "KEY")]
    release: Option<String>,
}

impl Artifacts {
    pub fn run(self, ctx: &Context) -> Result<(), Failure> {
        let catalog = ctx.inspect()?;
        let selector = match self.release {
            None => ReleaseSelector::Published(self.collection),
            Some(key) => {
                ReleaseSelector::Release(ctx.release_id(&catalog, &self.collection, &key)?)
            }
        };
        let artifacts = catalog.release_artifacts(&selector)?;
        ctx.output.show(&artifacts, |artifacts| {
            let texts: Vec<_> = artifacts.iter().map(text).collect();
            texts.join("\n")
        })
    }
}

fn text(artifact: &ReleaseArtifact) -> String {
    let from = match &artifact.url {
        Some(url) => url,
        None => "supplied by an operator",
    };
    let state = if artifact.present { "" } else { " (not there)" };
    format!(
        "{}\n  source: {} {}\n  from: {from}\n  sha256: {}\n  bytes: {}\n  cached at: {}{state}",
        artifact.logical_name,
        artifact.source_key,
        artifact.source_release_key,
        artifact.expected_sha256,
        artifact.expected_bytes,
        artifact.path.display(),
    )
}
