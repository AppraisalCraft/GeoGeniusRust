//! The commands that change what a catalog serves or keeps. Without `--yes` they say what they
//! would do.

use crate::Context;
use crate::output::{Failure, note};
use clap::Args;
use geogenius::Result;
use geogenius::catalog::{Catalog, GcPlan, ReleaseInfo};
use serde_json::json;
use std::fmt::Display;

#[derive(Args)]
pub struct Publish {
    #[arg(long, value_name = "KEY")]
    collection: String,
    #[arg(long, value_name = "KEY")]
    release: String,
    #[command(flatten)]
    confirm: Confirm,
}

#[derive(Args)]
pub struct Rollback {
    #[arg(long, value_name = "KEY")]
    collection: String,
    #[command(flatten)]
    confirm: Confirm,
}

#[derive(Args)]
pub struct Retire {
    #[arg(long, value_name = "KEY")]
    collection: String,
    /// How many releases to keep: the published one, if there is one, and the newest others
    #[arg(long, value_name = "N")]
    keep: u32,
    #[command(flatten)]
    confirm: Confirm,
}

#[derive(Args)]
pub struct Gc {
    #[command(flatten)]
    confirm: Confirm,
}

#[derive(Args)]
struct Confirm {
    /// Do it. Without this, only say what would be done
    #[arg(long)]
    yes: bool,
}

impl Confirm {
    /// Show the result of `act`, or else of `plan`, which gets a catalog it cannot change.
    /// The texts continue a sentence that begins with "Would".
    fn run<P: serde::Serialize, D: serde::Serialize>(
        &self,
        ctx: &Context,
        plan: impl FnOnce(&Catalog) -> Result<P>,
        would: impl FnOnce(&P) -> String,
        act: impl FnOnce(&Catalog) -> Result<D>,
        did: impl FnOnce(&D) -> String,
    ) -> std::result::Result<(), Failure> {
        if self.yes {
            let done = act(&ctx.open_existing()?)?;
            let document = json!({"dry_run": false, "did": done});
            return ctx.output.show(&document, |_| did(&done));
        }
        let planned = plan(&ctx.inspect()?)?;
        let document = json!({"dry_run": true, "would": planned});
        ctx.output
            .show(&document, |_| format!("Would {}", would(&planned)))?;
        note("nothing was changed; add --yes to do it");
        Ok(())
    }
}

impl Publish {
    pub fn run(self, ctx: &Context) -> std::result::Result<(), Failure> {
        let id = |catalog: &Catalog| ctx.release_id(catalog, &self.collection, &self.release);
        let instead = |previous: &Option<ReleaseInfo>| match previous {
            Some(previous) => format!(" instead of {}", named(previous)),
            None => String::new(),
        };
        self.confirm.run(
            ctx,
            |catalog| catalog.plan_publish(&id(catalog)?),
            |plan| {
                let release = named(&plan.release);
                if plan.already_published {
                    format!("change nothing: {release} is already published")
                } else {
                    format!("publish {release}{}", instead(&plan.previous))
                }
            },
            |catalog| catalog.publish(&id(catalog)?),
            |done| {
                let release = named(&done.release);
                if done.already_published {
                    format!("{release} is already published")
                } else {
                    format!("published {release}{}", instead(&done.previous))
                }
            },
        )
    }
}

impl Rollback {
    pub fn run(self, ctx: &Context) -> std::result::Result<(), Failure> {
        let collection = &self.collection;
        self.confirm.run(
            ctx,
            |catalog| catalog.plan_rollback(collection),
            |plan| {
                format!(
                    "roll back to {} from {}",
                    named(&plan.now),
                    named(&plan.was)
                )
            },
            |catalog| catalog.rollback(collection),
            |done| format!("now: {}\nwas: {}", named(&done.now), named(&done.was)),
        )
    }
}

/// Has the shape of what `retire_releases` returns, without what cannot be known before.
#[derive(serde::Serialize)]
struct Planned {
    retired: Vec<ReleaseInfo>,
}

impl Retire {
    pub fn run(self, ctx: &Context) -> std::result::Result<(), Failure> {
        let collection = &self.collection;
        self.confirm.run(
            ctx,
            |catalog| {
                let retired = catalog.plan_retire(collection, self.keep)?;
                Ok(Planned { retired })
            },
            |plan| match plan.retired.as_slice() {
                [] => "retire nothing".into(),
                plan => format!("retire{}", list(plan.iter().map(named))),
            },
            |catalog| catalog.retire_releases(collection, self.keep),
            |done| {
                let mut text = match done.retired.as_slice() {
                    [] => "retired nothing".into(),
                    retired => format!("retired{}", list(retired.iter().map(named))),
                };
                text.push_str(&section(
                    "deleted",
                    done.files_deleted.iter().map(|path| path.display()),
                ));
                text.push_str(&section(
                    "could not be deleted yet, most likely because they are being read; \
                     `geogenius gc --yes` tries again",
                    done.files_deferred.iter().map(|path| path.display()),
                ));
                text
            },
        )
    }
}

impl Gc {
    pub fn run(self, ctx: &Context) -> std::result::Result<(), Failure> {
        self.confirm.run(
            ctx,
            Catalog::plan_gc,
            |plan| gc_text(plan, "delete", "record these abandoned runs as failed"),
            Catalog::gc,
            |done| gc_text(done, "deleted", "recorded these abandoned runs as failed"),
        )
    }
}

fn gc_text(plan: &GcPlan, delete: &str, mark: &str) -> String {
    let files = plan.release_files.iter().chain(&plan.work_dirs);
    let mut text = match files.clone().count() {
        0 => format!("{delete} nothing"),
        _ => format!("{delete}{}", list(files.map(|path| path.display()))),
    };
    text.push_str(&section(mark, &plan.abandoned_runs));
    text.push_str(&section("in use, so left alone", &plan.in_use));
    text
}

fn named(release: &ReleaseInfo) -> String {
    format!(
        "{}/{} ({})",
        release.collection_key, release.release_key, release.id
    )
}

fn list(items: impl IntoIterator<Item = impl Display>) -> String {
    let lines = items.into_iter().map(|item| format!("\n  {item}"));
    format!(":{}", lines.collect::<String>())
}

/// A list with a title on a line of its own, or nothing.
fn section(title: &str, items: impl IntoIterator<Item = impl Display>) -> String {
    let mut items = items.into_iter().peekable();
    match items.peek() {
        None => String::new(),
        Some(_) => format!("\n{title}{}", list(items)),
    }
}
