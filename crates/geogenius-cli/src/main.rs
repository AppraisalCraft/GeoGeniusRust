//! The `geogenius` command: a thin layer over the library. It reads arguments, makes one call
//! and prints the result. Every rule, and every default, is the library's.

// The help text writes placeholders as <root>.
#![allow(rustdoc::invalid_html_tags)]

mod cmd {
    pub mod artifacts;
    pub mod cache;
    pub mod check;
    pub mod import;
    pub mod lifecycle;
    pub mod query;
    pub mod status;
}
mod output;

use clap::error::ErrorKind;
use clap::{CommandFactory, Parser, Subcommand};
use geogenius::Result;
use geogenius::catalog::Catalog;
use geogenius::ids::ReleaseId;
use geogenius::import::CancellationToken;
use geogenius::provider::ProviderRegistry;
use geogenius::store::layout::Layout;
use output::{Failure, Output};
use std::path::PathBuf;
use std::process::ExitCode;

/// A versioned catalog of named geographic areas, in a directory.
#[derive(Parser)]
#[command(name = "geogenius", version, arg_required_else_help = true)]
struct Cli {
    /// The catalog's directory
    #[arg(long, global = true, value_name = "DIR", env = "GEOGENIUS_ROOT")]
    root: Option<PathBuf>,
    /// For import and retry: a directory with manifests, as <collection>/<release>.json. Can be
    /// repeated; the first that has the manifest wins. Without it, the list of paths in
    /// GEOGENIUS_MANIFESTS
    // Not global: clap would drop those before the command when there are some after it.
    #[arg(long, value_name = "DIR")]
    manifests: Vec<PathBuf>,
    /// The artifact cache [default: <root>/cache]
    #[arg(long, global = true, value_name = "DIR", env = "GEOGENIUS_CACHE")]
    cache: Option<PathBuf>,
    /// Print the result as JSON
    #[arg(long, global = true)]
    json: bool,
    /// Print what the library logs, on stderr
    #[arg(short, long, global = true)]
    verbose: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Import a release from its manifest
    Import(cmd::import::Import),
    /// Try a failed or abandoned import again
    Retry(cmd::import::Retry),
    /// Show import runs and what each collection publishes
    Status(cmd::status::Status),
    /// Publish a completed release
    Publish(cmd::lifecycle::Publish),
    /// Publish the previous release of a collection again
    Rollback(cmd::lifecycle::Rollback),
    /// Retire old releases of a collection and delete their files
    Retire(cmd::lifecycle::Retire),
    /// Delete what failed, abandoned and retired imports left behind
    Gc(cmd::lifecycle::Gc),
    /// Manage the artifact cache
    #[command(subcommand)]
    Cache(cmd::cache::Cache),
    /// List the source files of a release
    Artifacts(cmd::artifacts::Artifacts),
    /// Check that the catalog can be used, creating it if there is none
    Check,
    /// Read areas, as JSON
    #[command(subcommand)]
    Query(cmd::query::Query),
}

/// What every command starts from.
struct Context {
    layout: Layout,
    manifest_dirs: Vec<PathBuf>,
    output: Output,
}

impl Context {
    /// The catalog to look at. Nothing is created or changed.
    fn inspect(&self) -> Result<Catalog> {
        Catalog::inspect_with(self.layout.clone())
    }

    /// The catalog to change. Unlike an import, this does not create one.
    fn open_existing(&self) -> Result<Catalog> {
        if self.layout.registry_path().exists() {
            Catalog::open_with(self.layout.clone())
        } else {
            self.inspect()
        }
    }

    /// The id of a release given by its keys.
    fn release_id(&self, catalog: &Catalog, collection: &str, release: &str) -> Result<ReleaseId> {
        let found = catalog.release(collection, release)?;
        found.map(|release| release.id).ok_or_else(|| {
            geogenius::Error::NotFound(format!("release {collection}/{release} does not exist"))
        })
    }

    fn providers(&self) -> ProviderRegistry {
        let mut providers = ProviderRegistry::with_builtins();
        geogenius_us_providers::register(&mut providers);
        providers
    }
}

/// A token that Ctrl-C cancels from now on.
fn cancelled_by_ctrl_c() -> std::result::Result<CancellationToken, Failure> {
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    ctrlc::set_handler(move || {
        // First, because nobody may be reading what is said.
        token.cancel();
        output::note("cancelling; this can take a moment");
    })
    .map_err(Failure::failed)?;
    Ok(cancel)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if cli.verbose {
        tracing_subscriber::fmt()
            .with_max_level(tracing_subscriber::filter::LevelFilter::DEBUG)
            .with_writer(std::io::stderr)
            .init();
    }
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            output::note(&format!("error: {}", failure.message));
            ExitCode::from(failure.code)
        }
    }
}

fn run(cli: Cli) -> std::result::Result<(), Failure> {
    let Some(root) = cli.root else {
        let message = "the catalog's directory is required: --root <DIR> or GEOGENIUS_ROOT";
        Cli::command()
            .error(ErrorKind::MissingRequiredArgument, message)
            .exit()
    };
    let absolute = |path: PathBuf| {
        std::path::absolute(&path)
            .map_err(|error| Failure::usage(format!("{}: {error}", path.display())))
    };
    let mut layout = Layout::new(absolute(root)?)?;
    if let Some(cache) = cli.cache {
        layout = layout.with_cache(absolute(cache)?);
    }
    let mut manifest_dirs = cli.manifests;
    if let Command::Import(cmd::import::Import { settings, .. })
    | Command::Retry(cmd::import::Retry { settings, .. }) = &cli.command
    {
        manifest_dirs.extend_from_slice(&settings.more_manifests);
    }
    if manifest_dirs.is_empty()
        && let Some(paths) = std::env::var_os("GEOGENIUS_MANIFESTS")
    {
        manifest_dirs = std::env::split_paths(&paths)
            .filter(|path| !path.as_os_str().is_empty())
            .collect();
    }
    let ctx = Context {
        layout,
        manifest_dirs,
        output: Output { json: cli.json },
    };
    match cli.command {
        Command::Import(command) => command.run(&ctx),
        Command::Retry(command) => command.run(&ctx),
        Command::Status(command) => command.run(&ctx),
        Command::Publish(command) => command.run(&ctx),
        Command::Rollback(command) => command.run(&ctx),
        Command::Retire(command) => command.run(&ctx),
        Command::Gc(command) => command.run(&ctx),
        Command::Cache(command) => command.run(&ctx),
        Command::Artifacts(command) => command.run(&ctx),
        Command::Check => cmd::check::run(&ctx),
        Command::Query(command) => command.run(&ctx),
    }
}
