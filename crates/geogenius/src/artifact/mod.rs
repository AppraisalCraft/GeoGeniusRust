//! Getting a release's files, and making sure they are the ones its manifest names.

#[cfg(any(feature = "download", feature = "download-native-tls"))]
pub mod http;

use crate::error::{Error, Result};
use crate::hex::{hex, is_sha256};
use crate::manifest::{Artifact, Manifest};
use crate::store::layout::cache_object;
use crate::writer::{ArtifactObservation, ArtifactOrigin, SourceRef};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::File;
use std::future::Future;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use tokio::runtime::Runtime;
use tokio::task::JoinSet;
pub use tokio_util::sync::CancellationToken;

/// Size and digest of bytes that were written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observed {
    pub bytes: i64,
    /// Lowercase hex.
    pub sha256: String,
}

/// Files kept between imports, by the digest of their bytes.
pub trait Cache: Send + Sync {
    /// Where the object is, or would be. For messages; imports read copies.
    fn path(&self, sha256: &str) -> Result<PathBuf>;

    /// Copy an object and report what was written, which need not be what the digest promised.
    /// `None` when there is no such object. Fails, without a file left at the destination, as
    /// soon as the copy is larger than `max_bytes`.
    fn copy_to(
        &self,
        sha256: &str,
        destination: &Path,
        max_bytes: i64,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<Observed>>;

    /// Keep a copy of a file. An object that is already there stays as it is.
    fn add(&self, file: &Path, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Observed>;
}

/// A cache in a directory, with each object at `sha256/<digest>`.
#[derive(Clone, Debug)]
pub struct DirCache {
    dir: PathBuf,
}

impl DirCache {
    pub fn new(dir: PathBuf) -> DirCache {
        DirCache { dir }
    }
}

impl Cache for DirCache {
    fn path(&self, sha256: &str) -> Result<PathBuf> {
        if !is_sha256(sha256) {
            return Err(Error::InvalidArgument(format!(
                "{sha256:?} is not a sha256 digest in lowercase hex"
            )));
        }
        Ok(cache_object(&self.dir, sha256))
    }

    fn copy_to(
        &self,
        sha256: &str,
        destination: &Path,
        max_bytes: i64,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<Observed>> {
        let path = self.path(sha256)?;
        let mut object = match File::open(&path) {
            Ok(object) => object,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let (partial, mut file) = Partial::create(destination)?;
        let copied = copy_hashed(&mut object, &mut file, max_bytes, cancelled)?;
        partial.keep();
        Ok(Some(copied))
    }

    fn add(&self, file: &Path, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Observed> {
        // A pipe or a device might never end.
        if !std::fs::metadata(file)?.is_file() {
            return Err(Error::InvalidArgument("it is not a regular file".into()));
        }
        let mut source = File::open(file)?;
        std::fs::create_dir_all(self.dir.join("sha256"))?;
        let mut builder = tempfile::Builder::new();
        builder.prefix(".adding-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // As for any new file, so that another user's import can read what this one added.
            builder.permissions(std::fs::Permissions::from_mode(0o666));
        }
        let mut copy = builder.tempfile_in(&self.dir)?;
        let observed = copy_hashed(&mut source, copy.as_file_mut(), i64::MAX, cancelled)?;
        // An object is never replaced, so half of one must not survive a power cut.
        copy.as_file().sync_all()?;
        match copy.persist_noclobber(self.path(&observed.sha256)?) {
            Ok(_) => Ok(observed),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => Ok(observed),
            Err(error) => Err(error.error.into()),
        }
    }
}

/// A file that is removed again unless it is finished. Declare it before the file, which has to
/// be closed first on Windows.
struct Partial<'a>(Option<&'a Path>);

impl<'a> Partial<'a> {
    fn create(path: &'a Path) -> std::io::Result<(Partial<'a>, File)> {
        let file = File::create(path)?;
        Ok((Partial(Some(path)), file))
    }

    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Partial<'_> {
    fn drop(&mut self) {
        if let Some(path) = self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn copy_hashed(
    from: &mut impl Read,
    to: &mut impl Write,
    max_bytes: i64,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Observed> {
    let mut buffer = vec![0; 256 * 1024];
    let mut hasher = Sha256::new();
    let mut bytes = 0;
    loop {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let read = match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        bytes += read as i64;
        if bytes > max_bytes {
            return Err(Error::Constraint(format!(
                "it has more than the {max_bytes} bytes expected"
            )));
        }
        hasher.update(&buffer[..read]);
        to.write_all(&buffer[..read])?;
    }
    Ok(Observed {
        bytes,
        sha256: hex(&hasher.finalize()),
    })
}

/// Fetches a URL into a file.
pub trait Downloader: Send + Sync {
    /// Write the body to `destination` and report the size and digest of what was written.
    /// Fails as soon as there are more than `max_bytes`.
    fn download<'a>(
        &'a self,
        url: &'a str,
        destination: &'a Path,
        max_bytes: i64,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Observed>> + Send + 'a>>;
}

/// An artifact that is there and is what the manifest says.
#[derive(Clone, Debug)]
pub struct Resolved {
    pub logical_name: String,
    pub source: SourceRef,
    /// The run's own copy, which nothing else writes to.
    pub path: PathBuf,
    pub observation: ArtifactObservation,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResolveMetrics {
    /// All that the manifest names.
    pub artifacts: u64,
    pub downloaded: u64,
    pub cached: u64,
    pub bytes: u64,
    pub required: u64,
    pub optional_missing: u64,
}

pub struct ResolveRequest<'a> {
    pub manifest: &'a Manifest,
    pub cache: &'a dyn Cache,
    pub downloader: Option<Arc<dyn Downloader>>,
    /// Where to put the copy of the artifact at a position in logical-name order.
    pub destination: &'a dyn Fn(usize) -> PathBuf,
    pub max_concurrent: usize,
    pub cancel: &'a CancellationToken,
}

/// One artifact and where its copy goes.
struct Wanted<'a> {
    position: usize,
    source: SourceRef,
    artifact: &'a Artifact,
    path: PathBuf,
}

impl Wanted<'_> {
    fn error(&self, reason: impl Into<String>) -> Error {
        Error::Artifact {
            logical_name: self.artifact.logical_name.clone(),
            reason: reason.into(),
        }
    }

    /// `what` is where the bytes came from.
    fn verified(&self, observed: Observed, origin: ArtifactOrigin, what: &str) -> Result<Resolved> {
        let (sha256, bytes) = (&self.artifact.sha256, self.artifact.bytes);
        if observed.sha256 != *sha256 || observed.bytes != bytes {
            let _ = std::fs::remove_file(&self.path);
            return Err(self.error(format!(
                "{what}: expected {bytes} bytes with sha256 {sha256}, \
                 found {} bytes with sha256 {}",
                observed.bytes, observed.sha256
            )));
        }
        Ok(Resolved {
            logical_name: self.artifact.logical_name.clone(),
            source: self.source.clone(),
            path: self.path.clone(),
            observation: ArtifactObservation {
                logical_name: self.artifact.logical_name.clone(),
                sha256: observed.sha256,
                bytes: observed.bytes,
                origin,
            },
        })
    }
}

/// Give the run its own verified copy of every artifact: from the cache, or else downloaded
/// and then cached. Nothing after this reads the cache.
///
/// `on_verified` is called on this thread as soon as each copy is verified. The results are in
/// logical-name order. An optional artifact that an operator has not supplied is left out.
pub fn resolve_all(
    request: &ResolveRequest<'_>,
    runtime: &Runtime,
    on_verified: &mut dyn FnMut(&Resolved) -> Result<()>,
) -> Result<(Vec<Resolved>, ResolveMetrics)> {
    if request.max_concurrent == 0 {
        return Err(Error::InvalidArgument(
            "max concurrent downloads must be positive".into(),
        ));
    }
    let mut metrics = ResolveMetrics::default();
    let mut found = Vec::new();
    let mut missing = Vec::new();
    let mut paths = HashSet::new();
    let cancelled = || request.cancel.is_cancelled();
    for (position, (source, artifact)) in request
        .manifest
        .artifacts_in_order()
        .into_iter()
        .enumerate()
    {
        let wanted = Wanted {
            position,
            source: SourceRef {
                source_key: source.source_key.clone(),
                release_key: source.release_key.clone(),
            },
            artifact,
            path: (request.destination)(position),
        };
        if cancelled() {
            return Err(Error::Cancelled);
        }
        if !paths.insert(wanted.path.clone()) {
            return Err(Error::InvalidArgument(format!(
                "two artifacts have the same destination {}",
                wanted.path.display()
            )));
        }
        metrics.artifacts += 1;
        metrics.required += u64::from(artifact.required);
        if let Some(resolved) = from_cache(request, &wanted)? {
            on_verified(&resolved)?;
            metrics.cached += 1;
            found.push((position, resolved));
        } else if artifact.url.is_some() {
            missing.push(wanted);
        } else if artifact.required {
            return Err(wanted.error(format!(
                "the operator-supplied file with sha256 {} is not in the cache; add it with \
                 `geogenius cache add <file>` and import again",
                artifact.sha256
            )));
        } else {
            metrics.optional_missing += 1;
        }
    }
    if !missing.is_empty() {
        let (downloaded, result) = runtime.block_on(download_all(request, missing, on_verified));
        // Outside the runtime, where it would hold up the other downloads. And before a failure
        // is reported, so that another attempt has what this one got.
        let added = add_all(request, &downloaded);
        if result.is_err() {
            for (_, resolved) in &downloaded {
                let _ = std::fs::remove_file(&resolved.path);
            }
        }
        result?;
        added?;
        metrics.downloaded = downloaded.len() as u64;
        found.extend(downloaded);
    }
    found.sort_by_key(|(position, _)| *position);
    let found: Vec<Resolved> = found.into_iter().map(|(_, resolved)| resolved).collect();
    metrics.bytes = found.iter().map(|r| r.observation.bytes as u64).sum();
    Ok((found, metrics))
}

fn add_all(request: &ResolveRequest<'_>, downloaded: &[(usize, Resolved)]) -> Result<()> {
    for (_, resolved) in downloaded {
        // Not cancelled either: it takes a copy, and saves a download.
        let added = request.cache.add(&resolved.path, &|| false)?;
        if added.sha256 != resolved.observation.sha256 {
            return Err(Error::Artifact {
                logical_name: resolved.logical_name.clone(),
                reason: "its file changed while it was added to the cache".into(),
            });
        }
    }
    Ok(())
}

fn from_cache(request: &ResolveRequest<'_>, wanted: &Wanted<'_>) -> Result<Option<Resolved>> {
    let artifact = wanted.artifact;
    if let Some(parent) = wanted.path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let cancelled = || request.cancel.is_cancelled();
    let object = request.cache.path(&artifact.sha256)?;
    let corrupt = format!("the cache object {} is corrupt", object.display());
    let copied = request
        .cache
        .copy_to(&artifact.sha256, &wanted.path, artifact.bytes, &cancelled);
    let observed = match copied {
        Ok(Some(observed)) => observed,
        Ok(None) => return Ok(None),
        Err(Error::Constraint(reason)) => return Err(wanted.error(format!("{corrupt}: {reason}"))),
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(error) => {
            let reason = format!("cannot copy {}: {error}", object.display());
            return Err(wanted.error(reason));
        }
    };
    let origin = if artifact.operator_supplied {
        ArtifactOrigin::OperatorSupplied
    } else {
        ArtifactOrigin::Cached
    };
    wanted.verified(observed, origin, &corrupt).map(Some)
}

/// Download at most `max_concurrent` at a time. The first failure stops the others. Returns what
/// was downloaded and verified in either case.
async fn download_all(
    request: &ResolveRequest<'_>,
    missing: Vec<Wanted<'_>>,
    on_verified: &mut dyn FnMut(&Resolved) -> Result<()>,
) -> (Vec<(usize, Resolved)>, Result<()>) {
    let Some(downloader) = &request.downloader else {
        let error = missing[0].error(
            "it is not in the cache and there is nothing to download it with: turn on the \
             `download` or `download-native-tls` feature, or supply a downloader",
        );
        return (Vec::new(), Err(error));
    };
    let cancel = request.cancel.child_token();
    let mut running = JoinSet::new();
    let mut done: Vec<(usize, Resolved)> = Vec::new();
    let mut next = 0;
    let result = loop {
        while next < missing.len() && running.len() < request.max_concurrent {
            let (index, downloader, cancel) = (next, downloader.clone(), cancel.clone());
            let url = missing[index].artifact.url.clone().unwrap_or_default();
            let (path, bytes) = (missing[index].path.clone(), missing[index].artifact.bytes);
            running.spawn(async move {
                (
                    index,
                    downloader.download(&url, &path, bytes, &cancel).await,
                )
            });
            next += 1;
        }
        // A downloader might not notice the cancellation itself.
        let finished = match cancel.run_until_cancelled(running.join_next()).await {
            None => break Err(Error::Cancelled),
            Some(None) => break Ok(()),
            Some(Some(finished)) => finished,
        };
        let verified = match finished {
            Ok((index, downloaded)) => {
                let wanted = &missing[index];
                let url = wanted.artifact.url.as_deref().unwrap_or_default();
                match downloaded {
                    Ok(observed) => wanted
                        .verified(
                            observed,
                            ArtifactOrigin::Downloaded,
                            &format!("the download from {url} is not the file expected"),
                        )
                        .map(|resolved| (wanted.position, resolved)),
                    Err(Error::Cancelled) => Err(Error::Cancelled),
                    Err(Error::Download { reason, .. }) => {
                        Err(wanted.error(format!("could not download {url}: {reason}")))
                    }
                    Err(error) => Err(wanted.error(format!("could not download {url}: {error}"))),
                }
            }
            Err(error) => Err(Error::Constraint(format!("a download stopped: {error}"))),
        };
        match verified.and_then(|(position, resolved)| {
            on_verified(&resolved)?;
            Ok((position, resolved))
        }) {
            Ok(resolved) => done.push(resolved),
            Err(error) => break Err(error),
        }
    };
    if result.is_err() {
        cancel.cancel();
        running.shutdown().await;
        for wanted in &missing[..next] {
            if !done
                .iter()
                .any(|(position, _)| *position == wanted.position)
            {
                let _ = std::fs::remove_file(&wanted.path);
            }
        }
    }
    (done, result)
}
