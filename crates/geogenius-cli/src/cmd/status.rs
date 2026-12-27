use crate::Context;
use crate::output::{Failure, retry_hint};
use clap::Args;
use geogenius::catalog::{ReleaseInfo, RunInfo, RunStatus};
use geogenius::ids::RunId;
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};

#[derive(Args)]
pub struct Status {
    /// Only this collection
    #[arg(long, value_name = "KEY", conflicts_with = "run")]
    collection: Option<String>,
    /// Only this run
    #[arg(long, value_name = "ID")]
    run: Option<RunId>,
}

#[derive(Serialize)]
struct Collection {
    collection_key: String,
    published_release: Option<ReleaseInfo>,
    /// Newest first.
    runs: Vec<RunInfo>,
}

impl Status {
    pub fn run(self, ctx: &Context) -> Result<(), Failure> {
        let catalog = ctx.inspect()?;
        if let Some(id) = self.run {
            let run = catalog.run(&id)?;
            let run = run.ok_or_else(|| Failure::failed(format!("there is no import run {id}")))?;
            return ctx.output.show(&run, |run| run_text(run, true));
        }
        let (all, published) = catalog.runs_and_published(self.collection.as_deref())?;
        let published = published.into_iter();
        let mut published: BTreeMap<_, _> = published
            .map(|release| (release.collection_key.clone(), release))
            .collect();
        let mut runs: BTreeMap<String, Vec<RunInfo>> = BTreeMap::new();
        for run in all {
            runs.entry(run.collection_key.clone())
                .or_default()
                .push(run);
        }
        if let Some(key) = self.collection
            && runs.is_empty()
        {
            return Err(Failure::failed(format!("collection {key} has no imports")));
        }
        let collections: Vec<_> = runs
            .into_iter()
            .map(|(collection_key, runs)| Collection {
                published_release: published.remove(&collection_key),
                collection_key,
                runs,
            })
            .collect();
        ctx.output.show(&collections, |collections| {
            if collections.is_empty() {
                return "nothing was imported yet".into();
            }
            let texts: Vec<_> = collections.iter().map(collection_text).collect();
            texts.join("\n")
        })
    }
}

fn collection_text(collection: &Collection) -> String {
    let published = match &collection.published_release {
        Some(release) => format!("publishes {} ({})", release.release_key, release.id),
        None => "publishes nothing".into(),
    };
    let mut text = format!("{}: {published}", collection.collection_key);
    let mut seen = HashSet::new();
    for run in &collection.runs {
        text.push('\n');
        // Newest first, and only the last attempt at a release can be tried again.
        text.push_str(&run_text(run, seen.insert(&run.release_key)));
    }
    text
}

fn run_text(run: &RunInfo, last_attempt: bool) -> String {
    let state = match run.status {
        RunStatus::Completed => {
            let found = &run.stage_metrics["verifying"];
            format!(
                "completed: {} areas, {} boundaries, release id {}",
                found["area_count"], found["boundary_count"], run.release_id
            )
        }
        RunStatus::Failed => format!(
            "failed: {}",
            run.error.as_deref().unwrap_or("no reason was recorded")
        ),
        phase if run.abandoned => format!("abandoned while {phase}"),
        _ => progress_text(run),
    };
    let hint = if last_attempt && (run.abandoned || run.status == RunStatus::Failed) {
        retry_hint(&run.id).replace('\n', "\n    ")
    } else {
        String::new()
    };
    let (collection, release) = (&run.collection_key, &run.release_key);
    format!(
        "  run {} of {collection}/{release}, attempt {}, started {}\n    {state}{hint}",
        run.id, run.attempt, run.started_at
    )
}

/// The phase of a run and how much of it is done, for a run that is being worked on.
pub fn progress_text(run: &RunInfo) -> String {
    let phase = run.status;
    match (
        run.progress["done"].as_u64(),
        run.progress["total"].as_u64(),
    ) {
        (Some(done), Some(total)) => format!("{phase}: {done} of {total}"),
        (Some(done), None) if done > 0 => format!("{phase}: {done}"),
        _ => phase.to_string(),
    }
}
