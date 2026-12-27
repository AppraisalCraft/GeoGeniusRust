# Getting started

This guide imports a small demo collection, publishes it and asks which district a point is
in, first with the `geogenius` command and then from Rust. The demo's files are in
[`docs/guide/demo`](demo): three made-up districts in two regions.

## The command

The demo needs a checkout of this repository. [Download](../../README.md#the-command) the
command, or build it there:

```bash
cargo install --locked --path crates/geogenius-cli
```

`--root` names the catalog's directory, which is created when it does not exist. `check` says
whether the directory and SQLite can be used:

```bash
geogenius --root geo check
```

The demo's manifest says that an operator supplies its file, so put the file in the catalog's
cache first. A file with a URL would be downloaded instead.

```bash
geogenius --root geo cache add docs/guide/demo/districts.geojson
geogenius --root geo --manifests docs/guide/demo/manifests import --collection demo --release r1
```

The import ends with a checked release that nobody reads yet. Publishing is a separate step.
Without `--yes` it only says what it would do:

```bash
geogenius --root geo publish --collection demo --release r1
geogenius --root geo publish --collection demo --release r1 --yes
```

Now read it:

```bash
geogenius --root geo query point --lon -96.5 --lat 30.5
geogenius --root geo query search "harbour district"
geogenius --root geo query children demo:region:west
```

The first answers with Harbor District, whose key is `demo:district:d-2`. A key is made of
an authority, an area type and a code, and stays the same from release to release.

`GEOGENIUS_ROOT`, `GEOGENIUS_MANIFESTS` and `GEOGENIUS_CACHE` can stand in for the flags.

## The library

GeoGenius is not on crates.io yet, so depend on the repository:

```toml
[dependencies]
geogenius = { git = "https://github.com/AppraisalCraft/GeoGeniusRust" }
```

What each feature compiles:

| Feature | Default | What it brings |
|---|---|---|
| `bundled` | yes | SQLite, compiled from C. Without it the system's SQLite is linked, which must be 3.38 or later with R\*Tree and JSON |
| `import` | through `download` | Providers and the import pipeline. Compiles no C |
| `download` | yes | `import`, and downloads over `rustls`, whose `aws-lc-rs` compiles C |
| `download-native-tls` | no | `import`, and downloads over the TLS of the platform |

An application that only reads catalogs needs none of the import:

```toml
geogenius = { git = "https://github.com/AppraisalCraft/GeoGeniusRust", default-features = false, features = ["bundled"] }
```

Leave out `bundled` too to link the system's SQLite. With `import` but neither download
feature, files come from the cache or from a [downloader of your own](importing.md#your-own-downloader).

The same steps as above, in Rust:

```rust
use geogenius::artifact::{Cache, DirCache};
use geogenius::catalog::Catalog;
use geogenius::import::{CancellationToken, ImportRequest, Importer, ManifestSource};
use geogenius::read::Filter;
use geogenius::store::layout::Layout;
# fn main() -> Result<(), Box<dyn std::error::Error>> {
# let dir = tempfile::tempdir()?;
# let root = dir.path().join("geo");
# let demo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide/demo");

// `root` is an absolute path, `demo` is the directory docs/guide/demo.
let cache = DirCache::new(root.join("cache"));
cache.add(&demo.join("districts.geojson"), &|| false)?;

let importer = Importer::builder(Layout::new(&root)?)
    .manifest_dirs(vec![demo.join("manifests")])
    .build()?;
let request = ImportRequest {
    manifest: ManifestSource::Named {
        collection: "demo".into(),
        release: "r1".into(),
    },
    publish: false,
};
let run = importer.import_blocking(request, &CancellationToken::new())?;

let catalog = Catalog::open(&root)?;
catalog.publish(&run.release_id)?;

let snapshot = catalog.snapshot()?;
let found = snapshot.areas_for_point(-96.5, 30.5, &Filter::default())?;
assert_eq!(found[0].area_key, "demo:district:d-2");
# Ok(())
# }
```

## Next

- [Importing](importing.md): manifests, providers and what an import does
- [Querying](querying.md): every read
- [Joins with your own tables](diesel-joins.md)
- [Operations](operations.md): publishing, rolling back, cleaning up, and known limits
- [Differences from the Elixir version](differences-from-elixir.md)
