use geogenius::artifact::{
    Cache, CancellationToken, DirCache, Downloader, Observed, ResolveMetrics, ResolveRequest,
    Resolved, resolve_all,
};
use geogenius::manifest::{Artifact, Manifest};
use geogenius::provider::{
    ArtifactRead, Emit, Normalized, Provider, ProviderError, ProviderRegistry, StageContext,
    StagedRow,
};
use geogenius::writer::ArtifactOrigin;
use geogenius::{Error, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::TempDir;

struct Nothing;

impl Provider for Nothing {
    fn stage(
        &self,
        _: &Manifest,
        _: &Artifact,
        _: &mut dyn ArtifactRead,
        _: &mut dyn Emit,
        _: &StageContext<'_>,
    ) -> std::result::Result<(), ProviderError> {
        Ok(())
    }

    fn normalize(
        &self,
        _: &Manifest,
        _: &StagedRow,
    ) -> std::result::Result<Normalized, ProviderError> {
        Ok(Normalized::Skip)
    }
}

fn digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn url(name: &str) -> String {
    format!("https://example.invalid/{name}")
}

/// An artifact with these bytes and a URL.
fn linked(name: &str, bytes: &[u8]) -> Value {
    json!({
        "logical_name": name, "format": "x", "sha256": digest(bytes), "bytes": bytes.len(),
        "url": url(name),
    })
}

fn supplied(name: &str, bytes: &[u8], required: bool) -> Value {
    json!({
        "logical_name": name, "format": "x", "sha256": digest(bytes), "bytes": bytes.len(),
        "operator_supplied": true, "required": required,
    })
}

fn manifest(artifacts: Vec<Value>) -> Manifest {
    let mut registry = ProviderRegistry::new();
    registry.register("p", Arc::new(Nothing));
    let document = json!({
        "collection": "demo", "release": "r1", "provider": "p",
        "authorities": [{"key": "a", "name": "A"}],
        "sources": [{
            "source_key": "s", "license": "CC0-1.0", "release_key": "sr", "artifacts": artifacts,
        }],
    });
    Manifest::from_value(document, &registry).unwrap()
}

/// Serves bytes by URL, after a delay that it takes from the URL's own entry.
#[derive(Default)]
struct Fake {
    files: HashMap<String, (Vec<u8>, u64)>,
    asked: Mutex<Vec<String>>,
    running: AtomicUsize,
    most: AtomicUsize,
}

impl Fake {
    fn with(files: &[(&str, &[u8], u64)]) -> Arc<Fake> {
        let files = files
            .iter()
            .map(|(name, bytes, delay)| (url(name), (bytes.to_vec(), *delay)));
        Arc::new(Fake {
            files: files.collect(),
            ..Fake::default()
        })
    }
}

impl Downloader for Fake {
    fn download<'a>(
        &'a self,
        url: &'a str,
        destination: &'a Path,
        _max_bytes: i64,
        _cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Observed>> + Send + 'a>> {
        Box::pin(async move {
            self.asked.lock().unwrap().push(url.into());
            let running = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(running, Ordering::SeqCst);
            fs::write(destination, b"partial")?;
            let file = self.files.get(url);
            tokio::time::sleep(Duration::from_millis(file.map_or(0, |file| file.1))).await;
            self.running.fetch_sub(1, Ordering::SeqCst);
            let Some((bytes, _)) = file else {
                return Err(Error::Constraint("status 404".into()));
            };
            fs::write(destination, bytes)?;
            Ok(Observed {
                bytes: bytes.len() as i64,
                sha256: digest(bytes),
            })
        })
    }
}

struct Setup {
    dir: TempDir,
    cache: DirCache,
    downloader: Option<Arc<Fake>>,
    max_concurrent: usize,
    cancel: CancellationToken,
}

type Outcome = Result<(Vec<Resolved>, ResolveMetrics)>;

impl Setup {
    fn new(downloader: Option<Arc<Fake>>) -> Setup {
        let dir = TempDir::new().unwrap();
        Setup {
            cache: DirCache::new(dir.path().join("cache")),
            dir,
            downloader,
            max_concurrent: 4,
            cancel: CancellationToken::new(),
        }
    }

    fn add(&self, bytes: &[u8]) -> PathBuf {
        let file = self.dir.path().join("incoming");
        fs::write(&file, bytes).unwrap();
        let added = self.cache.add(&file, &|| false).unwrap();
        self.cache.path(&added.sha256).unwrap()
    }

    fn cached(&self, bytes: &[u8]) -> bool {
        self.cache.path(&digest(bytes)).unwrap().exists()
    }

    fn copy(&self, position: usize) -> PathBuf {
        self.dir.path().join("work").join(position.to_string())
    }

    fn copies(&self) -> usize {
        fs::read_dir(self.dir.path().join("work")).map_or(0, |entries| entries.count())
    }

    fn resolve(&self, artifacts: Vec<Value>) -> Outcome {
        self.resolve_with(artifacts, &mut |_| Ok(()))
    }

    fn resolve_with(
        &self,
        artifacts: Vec<Value>,
        on_verified: &mut dyn FnMut(&Resolved) -> Result<()>,
    ) -> Outcome {
        let manifest = manifest(artifacts);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let request = ResolveRequest {
            manifest: &manifest,
            cache: &self.cache,
            downloader: self.downloader.clone().map(|d| d as Arc<dyn Downloader>),
            destination: &|position| self.copy(position),
            max_concurrent: self.max_concurrent,
            cancel: &self.cancel,
        };
        resolve_all(&request, &runtime, on_verified)
    }
}

/// The reason, once it is sure that the error names this artifact.
fn reason(outcome: Outcome, artifact: &str) -> String {
    match outcome {
        Err(Error::Artifact {
            logical_name,
            reason,
        }) => {
            assert_eq!(logical_name, artifact);
            reason
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn cache_hit_is_copied_hashed_and_counted_cached() {
    let fake = Fake::with(&[]);
    let setup = Setup::new(Some(fake.clone()));
    setup.add(b"hello");
    let (found, metrics) = setup.resolve(vec![linked("a", b"hello")]).unwrap();
    assert_eq!(found[0].path, setup.copy(0));
    assert_eq!(fs::read(&found[0].path).unwrap(), b"hello");
    assert_eq!(found[0].logical_name, "a");
    assert_eq!(found[0].source.source_key, "s");
    assert_eq!(found[0].source.release_key, "sr");
    let observation = &found[0].observation;
    assert_eq!(observation.logical_name, "a");
    assert_eq!(observation.origin, ArtifactOrigin::Cached);
    assert_eq!(
        (observation.bytes, &observation.sha256),
        (5, &digest(b"hello"))
    );
    let expected = ResolveMetrics {
        artifacts: 1,
        cached: 1,
        bytes: 5,
        required: 1,
        ..ResolveMetrics::default()
    };
    assert_eq!(metrics, expected);
    assert!(fake.asked.lock().unwrap().is_empty());
}

#[test]
fn miss_is_downloaded_into_the_private_copy_verified_then_cached() {
    let setup = Setup::new(Some(Fake::with(&[("a", b"hello", 0)])));
    let (found, metrics) = setup.resolve(vec![linked("a", b"hello")]).unwrap();
    assert_eq!(fs::read(setup.copy(0)).unwrap(), b"hello");
    assert_eq!(found[0].observation.origin, ArtifactOrigin::Downloaded);
    assert_eq!(
        (metrics.downloaded, metrics.cached, metrics.bytes),
        (1, 0, 5)
    );
    assert!(setup.cached(b"hello"));
    // The next import does not need the network.
    let (found, _) = setup.resolve(vec![linked("a", b"hello")]).unwrap();
    assert_eq!(found[0].observation.origin, ArtifactOrigin::Cached);
}

#[test]
fn operator_supplied_hit_has_origin_operator_supplied() {
    let setup = Setup::new(None);
    setup.add(b"mine");
    let (found, metrics) = setup.resolve(vec![supplied("a", b"mine", true)]).unwrap();
    assert_eq!(
        found[0].observation.origin,
        ArtifactOrigin::OperatorSupplied
    );
    assert_eq!((metrics.cached, metrics.downloaded), (1, 0));
}

#[test]
fn a_download_that_is_not_the_expected_file_is_an_error_and_is_not_cached() {
    // The same size, and another one.
    for sent in [b"jello".as_slice(), b"hello!"] {
        let setup = Setup::new(Some(Fake::with(&[("a", sent, 0)])));
        let reason = reason(setup.resolve(vec![linked("a", b"hello")]), "a");
        for part in [
            &url("a"),
            &digest(b"hello"),
            &digest(sent),
            "expected 5 bytes",
        ] {
            assert!(reason.contains(part), "{reason}");
        }
        assert!(
            reason.contains(&format!("found {} bytes", sent.len())),
            "{reason}"
        );
        assert!(!setup.cached(b"hello") && !setup.cached(sent));
        assert_eq!(setup.copies(), 0);
    }
    // The right digest for the wrong size is a mistake in the manifest.
    let mut wrong = linked("a", b"hello");
    wrong["bytes"] = json!(6);
    let setup = Setup::new(Some(Fake::with(&[("a", b"hello", 0)])));
    assert!(reason(setup.resolve(vec![wrong]), "a").contains("expected 6 bytes"));
    assert!(!setup.cached(b"hello"));
}

#[test]
fn corrupt_cache_object_is_an_error_naming_the_object_and_is_not_replaced() {
    // The same size, and larger than expected.
    for corrupt in [b"jello".as_slice(), b"hello and more"] {
        let fake = Fake::with(&[("a", b"hello", 0)]);
        let setup = Setup::new(Some(fake.clone()));
        let object = setup.add(b"hello");
        fs::write(&object, corrupt).unwrap();
        let reason = reason(setup.resolve(vec![linked("a", b"hello")]), "a");
        let expected = format!("the cache object {} is corrupt: ", object.display());
        assert!(reason.starts_with(&expected), "{reason}");
        assert_eq!(fs::read(&object).unwrap(), corrupt);
        assert!(fake.asked.lock().unwrap().is_empty());
        assert_eq!(setup.copies(), 0);
    }
}

#[test]
fn parsers_read_only_the_private_copy() {
    let setup = Setup::new(None);
    let object = setup.add(b"hello");
    let (found, _) = setup.resolve(vec![linked("a", b"hello")]).unwrap();
    fs::write(&object, b"jello").unwrap();
    assert_eq!(fs::read(&found[0].path).unwrap(), b"hello");
    fs::remove_file(&object).unwrap();
    assert_eq!(
        digest(&fs::read(&found[0].path).unwrap()),
        found[0].observation.sha256
    );
}

#[test]
fn on_verified_is_called_per_artifact_as_each_is_verified() {
    let files: [(&str, &[u8], u64); 2] = [("b", b"bb", 0), ("c", b"wrong", 60)];
    let setup = Setup::new(Some(Fake::with(&files)));
    setup.add(b"aa");
    let artifacts = vec![linked("a", b"aa"), linked("b", b"bb"), linked("c", b"cc")];
    let thread = std::thread::current().id();
    let mut seen = Vec::new();
    let outcome = setup.resolve_with(artifacts, &mut |resolved| {
        assert_eq!(std::thread::current().id(), thread);
        assert!(resolved.path.exists());
        seen.push(resolved.logical_name.clone());
        Ok(())
    });
    reason(outcome, "c");
    assert_eq!(seen, ["a", "b"]);
}

#[test]
fn error_from_on_verified_stops_resolution() {
    let fake = Fake::with(&[("b", b"bb", 0), ("c", b"cc", 0)]);
    let mut setup = Setup::new(Some(fake.clone()));
    setup.max_concurrent = 1;
    setup.add(b"aa");
    let artifacts = || vec![linked("a", b"aa"), linked("b", b"bb"), linked("c", b"cc")];
    for (stop_at, asked) in [("a", 0), ("b", 1)] {
        let outcome = setup.resolve_with(artifacts(), &mut |resolved| {
            if resolved.logical_name == stop_at {
                return Err(Error::ReadOnly);
            }
            Ok(())
        });
        assert!(matches!(outcome, Err(Error::ReadOnly)));
        assert_eq!(fake.asked.lock().unwrap().len(), asked);
    }
}

#[test]
fn missing_required_operator_file_explains_how_to_add_it() {
    let setup = Setup::new(None);
    let reason = reason(
        setup.resolve(vec![supplied("cities", b"x", true)]),
        "cities",
    );
    assert!(reason.contains(&digest(b"x")), "{reason}");
    assert!(reason.contains("geogenius cache add"), "{reason}");
}

#[test]
fn missing_optional_operator_file_is_skipped_and_counted() {
    let setup = Setup::new(None);
    setup.add(b"bb");
    let artifacts = vec![supplied("a", b"aa", false), supplied("b", b"bb", true)];
    let (found, metrics) = setup.resolve(artifacts).unwrap();
    assert_eq!(found.len(), 1);
    // It keeps its place, so "b" is still the second.
    assert_eq!(found[0].path, setup.copy(1));
    let expected = ResolveMetrics {
        artifacts: 2,
        cached: 1,
        bytes: 2,
        required: 1,
        optional_missing: 1,
        ..ResolveMetrics::default()
    };
    assert_eq!(metrics, expected);
}

#[test]
fn failed_download_is_an_error_even_when_optional() {
    let setup = Setup::new(Some(Fake::with(&[])));
    let mut optional = linked("a", b"aa");
    optional["required"] = json!(false);
    let reason = reason(setup.resolve(vec![optional]), "a");
    assert_eq!(
        reason,
        format!("could not download {}: status 404", url("a"))
    );
}

#[test]
fn no_downloader_and_a_cache_miss_is_an_error_naming_the_features() {
    let setup = Setup::new(None);
    let reason = reason(setup.resolve(vec![linked("a", b"aa")]), "a");
    assert!(
        reason.contains("`download` or `download-native-tls`"),
        "{reason}"
    );
}

#[test]
fn at_most_max_concurrent_downloads_run() {
    let names = ["a", "b", "c", "d", "e", "f"];
    let files: Vec<_> = names
        .iter()
        .map(|name| (*name, name.as_bytes(), 20))
        .collect();
    let fake = Fake::with(&files);
    let mut setup = Setup::new(Some(fake.clone()));
    setup.max_concurrent = 2;
    let artifacts = names
        .iter()
        .map(|name| linked(name, name.as_bytes()))
        .collect();
    let (_, metrics) = setup.resolve(artifacts).unwrap();
    assert_eq!(metrics.downloaded, 6);
    assert_eq!(fake.most.load(Ordering::SeqCst), 2);
}

#[test]
fn max_concurrent_zero_is_refused() {
    let mut setup = Setup::new(None);
    setup.max_concurrent = 0;
    let outcome = setup.resolve(vec![linked("a", b"aa")]);
    assert!(matches!(outcome, Err(Error::InvalidArgument(_))));
}

#[test]
fn results_are_in_logical_name_order_and_destination_gets_that_position() {
    // Declared out of order, and "a" arrives last.
    let setup = Setup::new(Some(Fake::with(&[("a", b"aa", 60), ("c", b"cc", 0)])));
    setup.add(b"bb");
    let artifacts = vec![linked("c", b"cc"), linked("b", b"bb"), linked("a", b"aa")];
    let (found, _) = setup.resolve(artifacts).unwrap();
    let names: Vec<_> = found.iter().map(|r| r.logical_name.as_str()).collect();
    assert_eq!(names, ["a", "b", "c"]);
    for (position, bytes) in [b"aa", b"bb", b"cc"].iter().enumerate() {
        assert_eq!(found[position].path, setup.copy(position));
        assert_eq!(fs::read(setup.copy(position)).unwrap(), *bytes);
    }
}

#[test]
fn cancellation_stops_and_leaves_no_partial_files() {
    // Neither download would end by itself.
    let forever = 3_600_000;
    let fake = Fake::with(&[("a", b"aa", forever), ("b", b"bb", forever)]);
    let setup = Setup::new(Some(fake.clone()));
    let outcome = std::thread::scope(|scope| {
        scope.spawn(|| {
            while fake.running.load(Ordering::SeqCst) < 2 {
                std::thread::sleep(Duration::from_millis(1));
            }
            setup.cancel.cancel();
        });
        setup.resolve(vec![linked("a", b"aa"), linked("b", b"bb")])
    });
    assert!(matches!(outcome, Err(Error::Cancelled)));
    assert_eq!(setup.copies(), 0);
    // Cancelled before it starts.
    setup.add(b"aa");
    let outcome = setup.resolve(vec![linked("a", b"aa")]);
    assert!(matches!(outcome, Err(Error::Cancelled)));
    assert_eq!(setup.copies(), 0);
}

#[test]
fn cancellation_is_noticed_without_anything_to_copy() {
    let setup = Setup::new(None);
    setup.cancel.cancel();
    let outcome = setup.resolve(vec![supplied("a", b"aa", false)]);
    assert!(matches!(outcome, Err(Error::Cancelled)));
}

#[test]
fn a_cancelled_add_leaves_nothing_in_the_cache() {
    let setup = Setup::new(None);
    let file = setup.dir.path().join("incoming");
    fs::write(&file, b"aa").unwrap();
    assert!(matches!(
        setup.cache.add(&file, &|| true),
        Err(Error::Cancelled)
    ));
    assert!(!setup.cached(b"aa"));
}

#[test]
fn two_artifacts_cannot_share_a_destination() {
    let setup = Setup::new(None);
    setup.add(b"aa");
    setup.add(b"bb");
    let manifest = manifest(vec![linked("a", b"aa"), linked("b", b"bb")]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let request = ResolveRequest {
        manifest: &manifest,
        cache: &setup.cache,
        downloader: None,
        destination: &|_| setup.copy(0),
        max_concurrent: 1,
        cancel: &setup.cancel,
    };
    let error = resolve_all(&request, &runtime, &mut |_| Ok(())).unwrap_err();
    assert!(error.to_string().contains("same destination"), "{error}");
}

#[test]
fn what_was_downloaded_stays_in_the_cache_when_a_later_download_fails() {
    let mut setup = Setup::new(Some(Fake::with(&[("a", b"aa", 0)])));
    setup.max_concurrent = 1;
    let error = reason(
        setup.resolve(vec![linked("a", b"aa"), linked("b", b"bb")]),
        "b",
    );
    assert!(error.starts_with("could not download"), "{error}");
    assert!(setup.cached(b"aa") && !setup.cached(b"bb"));
    assert_eq!(setup.copies(), 0);
}
