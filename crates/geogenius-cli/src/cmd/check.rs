use crate::Context;
use crate::output::Failure;
use geogenius::catalog::{Catalog, CheckReport};
use serde::Serialize;

#[derive(Serialize)]
struct Checked {
    #[serde(flatten)]
    report: CheckReport,
    /// The library cannot know which ones a program adds.
    providers: Vec<String>,
}

pub fn run(ctx: &Context) -> Result<(), Failure> {
    let checked = Checked {
        report: Catalog::open_with(ctx.layout.clone())?.check()?,
        providers: ctx.providers().names(),
    };
    ctx.output.show(&checked, |checked| text(ctx, checked))?;
    match checked.report.problems.len() {
        0 => Ok(()),
        count => Err(Failure::failed(format!("problems found: {count}"))),
    }
}

fn text(ctx: &Context, Checked { report, providers }: &Checked) -> String {
    let yes = |yes: bool| if yes { "yes" } else { "no" };
    let mut lines = vec![
        format!("SQLite {}", report.sqlite_version),
        format!("registry format: {}", report.registry_format),
        format!(
            "root: {} (writable: {})",
            ctx.layout.root.display(),
            yes(report.root_writable)
        ),
        format!(
            "cache: {} (writable: {})",
            ctx.layout.cache.display(),
            yes(report.cache_writable)
        ),
        format!("providers: {}", providers.join(", ")),
        format!("releases that can be opened: {}", report.releases_ok.len()),
    ];
    lines.extend(
        report
            .problems
            .iter()
            .map(|text| format!("problem: {text}")),
    );
    lines.join("\n")
}
