use geogenius::Error;
use geogenius::artifact::{Cache, DirCache, Observed};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tempfile::TempDir;

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn observed(bytes: &[u8]) -> Observed {
    Observed {
        bytes: bytes.len() as i64,
        sha256: digest(bytes),
    }
}

fn file(dir: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, bytes).unwrap();
    path
}

fn cache(dir: &TempDir) -> DirCache {
    DirCache::new(dir.path().join("cache"))
}

fn copy(
    cache: &DirCache,
    sha256: &str,
    to: &Path,
    max: i64,
) -> geogenius::Result<Option<Observed>> {
    cache.copy_to(sha256, to, max, &|| false)
}

fn objects(dir: &TempDir) -> Vec<String> {
    let entries = fs::read_dir(dir.path().join("cache/sha256")).unwrap();
    entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[test]
fn add_then_copy_to_returns_the_bytes_and_their_digest() {
    let dir = TempDir::new().unwrap();
    let cache = cache(&dir);
    // Longer than one read, and empty.
    for bytes in [vec![7; 700_001], Vec::new()] {
        let expected = observed(&bytes);
        assert_eq!(
            cache.add(&file(&dir, "in", &bytes), &|| false).unwrap(),
            expected
        );
        let out = dir.path().join("out");
        let copied = copy(&cache, &expected.sha256, &out, expected.bytes).unwrap();
        assert_eq!(copied, Some(expected));
        assert_eq!(fs::read(&out).unwrap(), bytes);
    }
}

#[test]
fn copy_to_of_a_missing_object_is_none_and_writes_nothing() {
    let dir = TempDir::new().unwrap();
    let out = dir.path().join("out");
    assert_eq!(copy(&cache(&dir), &digest(b"x"), &out, 9).unwrap(), None);
    assert!(!out.exists());
}

#[test]
fn copy_to_stops_at_the_byte_cap() {
    let dir = TempDir::new().unwrap();
    let cache = cache(&dir);
    let added = cache.add(&file(&dir, "in", b"12345"), &|| false).unwrap();
    let out = dir.path().join("out");
    let error = copy(&cache, &added.sha256, &out, 4).unwrap_err();
    assert!(matches!(error, Error::Constraint(_)), "{error:?}");
    assert!(!out.exists());
}

#[test]
fn copy_to_stops_when_cancelled() {
    let dir = TempDir::new().unwrap();
    let cache = cache(&dir);
    let added = cache
        .add(&file(&dir, "in", &[1; 1_000_000]), &|| false)
        .unwrap();
    let out = dir.path().join("out");
    let asked = AtomicUsize::new(0);
    let cancelled = || asked.fetch_add(1, Ordering::SeqCst) > 0;
    let result = cache.copy_to(&added.sha256, &out, i64::MAX, &cancelled);
    assert!(matches!(result, Err(Error::Cancelled)));
    assert!(!out.exists());
}

#[test]
fn copy_to_reports_what_it_wrote_not_the_objects_name() {
    let dir = TempDir::new().unwrap();
    let cache = cache(&dir);
    let added = cache.add(&file(&dir, "in", b"12345"), &|| false).unwrap();
    fs::write(cache.path(&added.sha256).unwrap(), b"54321").unwrap();
    let copied = copy(&cache, &added.sha256, &dir.path().join("out"), 5).unwrap();
    assert_eq!(copied, Some(observed(b"54321")));
}

#[test]
fn add_never_replaces_an_existing_object() {
    let dir = TempDir::new().unwrap();
    let cache = cache(&dir);
    let input = file(&dir, "in", b"12345");
    let added = cache.add(&input, &|| false).unwrap();
    let object = cache.path(&added.sha256).unwrap();
    fs::write(&object, b"edited").unwrap();
    let modified = fs::metadata(&object).unwrap().modified().unwrap();
    assert_eq!(cache.add(&input, &|| false).unwrap(), added);
    assert_eq!(fs::read(&object).unwrap(), b"edited");
    assert_eq!(fs::metadata(&object).unwrap().modified().unwrap(), modified);
    // Nor does it leave its temporary file.
    assert_eq!(fs::read_dir(dir.path().join("cache")).unwrap().count(), 1);
}

#[test]
fn concurrent_adds_of_one_digest_leave_one_whole_object() {
    let dir = TempDir::new().unwrap();
    let cache = cache(&dir);
    let bytes = vec![3; 2_000_000];
    let input = file(&dir, "in", &bytes);
    let object = cache.path(&digest(&bytes)).unwrap();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                if let Ok(seen) = fs::read(&object) {
                    assert!(seen == bytes);
                }
            }
        });
        let adders: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| cache.add(&input, &|| false)))
            .collect();
        let results: Vec<_> = adders.into_iter().map(|adder| adder.join()).collect();
        done.store(true, Ordering::SeqCst);
        reader.join().unwrap();
        for result in results {
            assert_eq!(result.unwrap().unwrap(), observed(&bytes));
        }
    });
    assert_eq!(objects(&dir), [digest(&bytes)]);
    assert!(fs::read(&object).unwrap() == bytes);
}

#[test]
fn two_artifacts_with_identical_bytes_share_one_object_named_by_digest() {
    let dir = TempDir::new().unwrap();
    let cache = cache(&dir);
    cache
        .add(&file(&dir, "Some File.zip", b"same"), &|| false)
        .unwrap();
    cache.add(&file(&dir, "other", b"same"), &|| false).unwrap();
    assert_eq!(objects(&dir), [digest(b"same")]);
}

#[test]
fn bad_digest_string_is_invalid_argument() {
    let dir = TempDir::new().unwrap();
    let cache = cache(&dir);
    let out = dir.path().join("out");
    let upper = digest(b"x").to_uppercase();
    for wrong in ["../x", "", "abc", &upper, &format!("{}/", "a".repeat(63))] {
        assert!(matches!(cache.path(wrong), Err(Error::InvalidArgument(_))));
        assert!(matches!(
            copy(&cache, wrong, &out, 9),
            Err(Error::InvalidArgument(_))
        ));
    }
    assert!(!out.exists());
}

#[cfg(unix)]
#[test]
fn objects_are_as_readable_as_any_new_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().unwrap();
    let cache = cache(&dir);
    let input = file(&dir, "in", b"12345");
    let added = cache.add(&input, &|| false).unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode();
    assert_eq!(mode(&cache.path(&added.sha256).unwrap()), mode(&input));
}

#[test]
fn only_regular_files_can_be_added() {
    let dir = TempDir::new().unwrap();
    #[cfg(unix)]
    let special = [dir.path().to_path_buf(), PathBuf::from("/dev/zero")];
    #[cfg(not(unix))]
    let special = [dir.path().to_path_buf()];
    for path in special {
        let error = cache(&dir).add(&path, &|| false).unwrap_err();
        assert_eq!(error.to_string(), "it is not a regular file");
    }
}
