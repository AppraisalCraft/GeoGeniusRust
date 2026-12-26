//! Downloads over HTTP and HTTPS.

use super::{CancellationToken, Downloader, Observed, Partial};
use crate::error::{Error, Result};
use crate::hex::hex;
use reqwest::header::RETRY_AFTER;
use reqwest::{Client, Response, StatusCode, Url};
use sha2::{Digest, Sha256};
use std::future::Future;
use std::io::Write;
use std::path::Path;
use std::pin::Pin;
use std::time::Duration;

/// How patient a downloader is, and what it calls itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadPolicy {
    /// How often a request is made while the server answers 429 or 503.
    pub max_attempts: u32,
    /// The wait after the first attempt, when the server does not name one. Doubles each time.
    pub base_backoff: Duration,
    pub max_backoff: Duration,
    pub user_agent: String,
    pub connect_timeout: Duration,
    /// The longest silence, not the longest download.
    pub read_timeout: Duration,
}

impl Default for DownloadPolicy {
    fn default() -> Self {
        DownloadPolicy {
            max_attempts: 5,
            base_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(60),
            user_agent: concat!("geogenius/", env!("CARGO_PKG_VERSION")).into(),
            connect_timeout: Duration::from_secs(30),
            read_timeout: Duration::from_secs(60),
        }
    }
}

impl DownloadPolicy {
    /// The wait after this attempt, counted from 1.
    fn backoff(&self, attempt: u32) -> Duration {
        let factor = 2u32.saturating_pow(attempt.saturating_sub(1));
        self.base_backoff
            .saturating_mul(factor)
            .min(self.max_backoff)
    }
}

/// Fetches with GET. Only a 200 is a success. A redirect is not followed, because it could lead
/// away from the address that was reviewed. Only 429 and 503 are tried again, from the start.
#[derive(Clone, Debug)]
pub struct HttpDownloader {
    client: Client,
    policy: DownloadPolicy,
}

impl HttpDownloader {
    pub fn new(policy: DownloadPolicy) -> Result<HttpDownloader> {
        if policy.max_attempts == 0 {
            return Err(Error::InvalidArgument(
                "max download attempts must be positive".into(),
            ));
        }
        let builder = Client::builder()
            .user_agent(&policy.user_agent)
            .connect_timeout(policy.connect_timeout)
            .read_timeout(policy.read_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never());
        // Another crate in the build can turn on the other backend too.
        #[cfg(feature = "download")]
        let builder = builder.tls_backend_rustls();
        #[cfg(not(feature = "download"))]
        let builder = builder.tls_backend_native();
        let client = builder.build().map_err(|error| {
            Error::InvalidArgument(format!("cannot set up downloads: {}", explain(error)))
        })?;
        Ok(HttpDownloader { client, policy })
    }

    async fn attempts(
        &self,
        url: &str,
        destination: &Path,
        max_bytes: i64,
    ) -> std::result::Result<Observed, String> {
        let url = Url::parse(url).map_err(|error| error.to_string())?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("{} is not http or https", url.scheme()));
        }
        let mut attempt = 1;
        loop {
            let response = self.client.get(url.clone()).send().await.map_err(explain)?;
            let status = response.status();
            if status == StatusCode::OK {
                return receive(response, destination, max_bytes).await;
            }
            if !matches!(
                status,
                StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
            ) {
                return Err(format!("the server answered {status}"));
            }
            if attempt == self.policy.max_attempts {
                return Err(format!(
                    "the server still answered {status} after {attempt} attempts"
                ));
            }
            let wait = retry_after(&response).unwrap_or_else(|| self.policy.backoff(attempt));
            drop(response);
            tokio::time::sleep(wait).await;
            attempt += 1;
        }
    }
}

impl Downloader for HttpDownloader {
    fn download<'a>(
        &'a self,
        url: &'a str,
        destination: &'a Path,
        max_bytes: i64,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Observed>> + Send + 'a>> {
        Box::pin(async move {
            let attempts = self.attempts(url, destination, max_bytes);
            let outcome = cancel.run_until_cancelled(attempts).await;
            match outcome {
                None => Err(Error::Cancelled),
                Some(result) => result.map_err(|reason| Error::Download {
                    url: url.into(),
                    reason,
                }),
            }
        })
    }
}

async fn receive(
    mut response: Response,
    destination: &Path,
    max_bytes: i64,
) -> std::result::Result<Observed, String> {
    let cannot_write = |error: std::io::Error| format!("{}: {error}", destination.display());
    let (partial, mut file) = Partial::create(destination).map_err(cannot_write)?;
    let mut hasher = Sha256::new();
    let mut bytes = 0;
    while let Some(chunk) = response.chunk().await.map_err(explain)? {
        bytes += chunk.len() as i64;
        if bytes > max_bytes {
            return Err(format!("it has more than the {max_bytes} bytes expected"));
        }
        hasher.update(&chunk);
        file.write_all(&chunk).map_err(cannot_write)?;
    }
    partial.keep();
    Ok(Observed {
        bytes,
        sha256: hex(&hasher.finalize()),
    })
}

/// Only the form in seconds. A date falls back to the policy's own wait.
fn retry_after(response: &Response) -> Option<Duration> {
    let value = response.headers().get(RETRY_AFTER)?.to_str().ok()?;
    value.trim().parse().ok().map(Duration::from_secs)
}

/// The error with its causes, which reqwest leaves out, and without the URL, which we add.
fn explain(error: reqwest::Error) -> String {
    let error = error.without_url();
    let mut text = error.to_string();
    let mut cause = std::error::Error::source(&error);
    while let Some(error) = cause {
        text = format!("{text}: {error}");
        cause = error.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_and_caps() {
        let waits = |base| {
            let policy = DownloadPolicy {
                base_backoff: Duration::from_secs(base),
                ..DownloadPolicy::default()
            };
            [1, 2, 3, 4].map(|attempt| policy.backoff(attempt).as_secs())
        };
        assert_eq!(waits(1), [1, 2, 4, 8]);
        assert_eq!(waits(40), [40, 60, 60, 60]);
        let policy = DownloadPolicy::default();
        assert_eq!(policy.backoff(u32::MAX), policy.max_backoff);
    }
}
