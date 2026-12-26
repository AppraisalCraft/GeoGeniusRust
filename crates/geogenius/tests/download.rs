#![cfg(any(feature = "download", feature = "download-native-tls"))]

use geogenius::artifact::http::{DownloadPolicy, HttpDownloader};
use geogenius::artifact::{CancellationToken, Downloader, Observed};
use geogenius::{Error, Result};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// What the server does with one connection, after it has read the request.
enum Step {
    Send(Vec<u8>),
    /// Send, and then nothing more until the client goes away.
    Stall(Vec<u8>),
    /// Send, and then chunks for as long as the client takes them.
    Endless(Vec<u8>),
}

struct Server {
    url: String,
    /// When each request came, and its text.
    requests: Arc<Mutex<Vec<(Instant, String)>>>,
}

impl Server {
    /// The last step is repeated.
    fn new(steps: Vec<Step>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                serve(stream.unwrap(), &steps[n.min(steps.len() - 1)], &seen);
            }
        });
        Server { url, requests }
    }

    fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    async fn wait_for_request(&self) {
        while self.count() == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}

fn serve(mut stream: TcpStream, step: &Step, seen: &Mutex<Vec<(Instant, String)>>) {
    let mut request = Vec::new();
    let mut byte = [0];
    while !request.ends_with(b"\r\n\r\n") {
        if !matches!(stream.read(&mut byte), Ok(1)) {
            break;
        }
        request.push(byte[0]);
        // A TLS greeting, after which the client waits for an answer.
        if request[0] != b'G' {
            return;
        }
    }
    let text = String::from_utf8_lossy(&request).into_owned();
    seen.lock().unwrap().push((Instant::now(), text));
    match step {
        Step::Send(bytes) => {
            let _ = stream.write_all(bytes);
        }
        Step::Stall(bytes) => {
            let _ = stream.write_all(bytes);
            let _ = stream.read(&mut byte);
        }
        Step::Endless(bytes) => {
            let _ = stream.write_all(bytes);
            let chunk = [b"10000\r\n".as_slice(), &[b'x'; 0x10000], b"\r\n"].concat();
            while stream.write_all(&chunk).is_ok() {}
        }
    }
}

fn response(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let length = body.len();
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n{headers}\r\n"
    );
    [head.as_bytes(), body].concat()
}

fn ok(body: &[u8]) -> Step {
    Step::Send(response("200 OK", "", body))
}

fn busy(headers: &str) -> Step {
    Step::Send(response("429 Too Many Requests", headers, &[b'e'; 4096]))
}

fn observed(bytes: &[u8]) -> Observed {
    let digest = Sha256::digest(bytes);
    Observed {
        bytes: bytes.len() as i64,
        sha256: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
    }
}

/// Quick, but otherwise as by default.
fn policy() -> DownloadPolicy {
    DownloadPolicy {
        base_backoff: Duration::from_millis(1),
        ..DownloadPolicy::default()
    }
}

struct Target {
    _dir: TempDir,
    path: PathBuf,
}

impl Target {
    fn new() -> Target {
        let dir = TempDir::new().unwrap();
        Target {
            path: dir.path().join("out"),
            _dir: dir,
        }
    }

    async fn get(&self, url: &str, max_bytes: i64) -> Result<Observed> {
        let cancel = CancellationToken::new();
        let downloader = HttpDownloader::new(policy()).unwrap();
        downloader
            .download(url, &self.path, max_bytes, &cancel)
            .await
    }

    async fn fails(&self, url: &str, max_bytes: i64) -> String {
        match self.get(url, max_bytes).await {
            Err(Error::Download { url: named, reason }) => {
                assert_eq!(named, url);
                assert!(!self.path.exists());
                reason
            }
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn streams_body_and_reports_bytes_and_sha256() {
    let body: Vec<u8> = (0..3_000_000u32).map(|n| (n % 251) as u8).collect();
    let server = Server::new(vec![ok(&body)]);
    let target = Target::new();
    // Exactly as many bytes as allowed.
    let got = target.get(&server.url, body.len() as i64).await.unwrap();
    assert_eq!(got, observed(&body));
    assert!(std::fs::read(&target.path).unwrap() == body);
    let request = server.requests.lock().unwrap()[0].1.to_lowercase();
    assert!(request.starts_with("get /file http/1.1\r\n"), "{request}");
    let agent = concat!("user-agent: geogenius/", env!("CARGO_PKG_VERSION"), "\r\n");
    assert!(request.contains(agent), "{request}");
}

#[tokio::test]
async fn body_over_the_cap_errors_and_leaves_nothing_behind() {
    let server = Server::new(vec![ok(b"123456")]);
    let reason = Target::new().fails(&server.url, 5).await;
    assert_eq!(reason, "it has more than the 5 bytes expected");
    assert_eq!(server.count(), 1);
}

#[tokio::test]
async fn over_cap_is_detected_while_streaming_without_content_length() {
    let head = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
    // It would never get to the end.
    let server = Server::new(vec![Step::Endless(head.to_vec())]);
    let reason = Target::new().fails(&server.url, 1_000_000).await;
    assert!(reason.contains("more than the 1000000 bytes"), "{reason}");
}

#[tokio::test]
async fn retries_429_and_503_from_the_top_and_body_is_intact() {
    let unavailable = Step::Send(response("503 Service Unavailable", "", &[b'e'; 4096]));
    let server = Server::new(vec![busy(""), unavailable, ok(b"the file")]);
    let target = Target::new();
    let got = target.get(&server.url, 8).await.unwrap();
    assert_eq!(got, observed(b"the file"));
    assert_eq!(std::fs::read(&target.path).unwrap(), b"the file");
    assert_eq!(server.count(), 3);
}

#[tokio::test]
async fn retry_after_seconds_sets_the_wait() {
    // A date is not read, so the second wait is the policy's.
    let date = "Retry-After: Fri, 31 Dec 2100 23:59:59 GMT\r\n";
    let server = Server::new(vec![busy("Retry-After: 1\r\n"), busy(date), ok(b"x")]);
    Target::new().get(&server.url, 1).await.unwrap();
    let requests = server.requests.lock().unwrap();
    let first = requests[1].0 - requests[0].0;
    assert!(first >= Duration::from_millis(990), "{first:?}");
    assert_eq!(requests.len(), 3);
}

#[tokio::test]
async fn gives_up_after_five_attempts_naming_status_and_attempts() {
    let server = Server::new(vec![busy("")]);
    let reason = Target::new().fails(&server.url, 9).await;
    assert!(
        reason.contains("429") && reason.contains("5 attempts"),
        "{reason}"
    );
    assert_eq!(server.count(), 5);
}

#[tokio::test]
async fn any_other_status_is_final() {
    for status in [
        "404 Not Found",
        "500 Internal Server Error",
        "206 Partial Content",
    ] {
        let server = Server::new(vec![Step::Send(response(status, "", b"text"))]);
        let reason = Target::new().fails(&server.url, 9).await;
        assert_eq!(reason, format!("the server answered {status}"));
        assert_eq!(server.count(), 1);
    }
}

#[tokio::test]
async fn a_302_is_not_followed() {
    let elsewhere = Server::new(vec![ok(b"x")]);
    let location = format!("Location: {}\r\n", elsewhere.url);
    let server = Server::new(vec![Step::Send(response("302 Found", &location, b""))]);
    let reason = Target::new().fails(&server.url, 9).await;
    assert!(reason.contains("302"), "{reason}");
    assert_eq!((server.count(), elsewhere.count()), (1, 0));
}

#[tokio::test]
async fn transport_failure_is_final_and_the_client_does_not_retry_it() {
    let mut half = response("200 OK", "", b"the file");
    half.truncate(half.len() - 4);
    // Closed half way through the body, and before any answer.
    for broken in [half, Vec::new()] {
        let server = Server::new(vec![Step::Send(broken), ok(b"the file")]);
        Target::new().fails(&server.url, 8).await;
        assert_eq!(server.count(), 1);
    }
    let unused = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
    let url = format!("http://{}/", unused.unwrap());
    let reason = Target::new().fails(&url, 8).await;
    // With the cause, and the URL only where we put it.
    assert!(reason.contains(": ") && !reason.contains(&url), "{reason}");
}

#[tokio::test]
async fn a_silent_server_runs_into_the_read_timeout() {
    let mut half = response("200 OK", "", b"the file");
    half.truncate(half.len() - 4);
    let server = Server::new(vec![Step::Stall(half)]);
    let policy = DownloadPolicy {
        read_timeout: Duration::from_millis(50),
        ..policy()
    };
    let downloader = HttpDownloader::new(policy).unwrap();
    let target = Target::new();
    let cancel = CancellationToken::new();
    let result = downloader
        .download(&server.url, &target.path, 8, &cancel)
        .await;
    assert!(matches!(result, Err(Error::Download { .. })), "{result:?}");
    assert!(!target.path.exists());
}

#[tokio::test]
async fn cancellation_stops_a_body_and_a_backoff_and_cleans_up() {
    let mut half = response("200 OK", "", b"the file");
    half.truncate(half.len() - 4);
    let hour = busy("Retry-After: 3600\r\n");
    for (step, starts_file) in [(Step::Stall(half), true), (hour, false)] {
        let server = Server::new(vec![step]);
        let downloader = HttpDownloader::new(policy()).unwrap();
        let target = Target::new();
        let cancel = CancellationToken::new();
        let stop = async {
            server.wait_for_request().await;
            while starts_file && !target.path.exists() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            cancel.cancel();
        };
        let started = Instant::now();
        let download = downloader.download(&server.url, &target.path, 8, &cancel);
        let (result, ()) = tokio::join!(download, stop);
        assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(30));
        assert!(!target.path.exists());
        assert_eq!(server.count(), 1);
    }
}

#[tokio::test]
async fn only_http_and_https_are_accepted() {
    let target = Target::new();
    for url in ["file:///etc/hosts", "ftp://example.invalid/x"] {
        let reason = target.fails(url, 9).await;
        assert!(reason.ends_with("is not http or https"), "{reason}");
    }
    target.fails("no url", 9).await;
    // This server does not speak TLS, which only a client that tries it finds out.
    let server = Server::new(vec![ok(b"x")]);
    target
        .fails(&server.url.replace("http:", "https:"), 9)
        .await;
}

#[test]
fn zero_attempts_are_refused() {
    let policy = DownloadPolicy {
        max_attempts: 0,
        ..DownloadPolicy::default()
    };
    assert!(matches!(
        HttpDownloader::new(policy),
        Err(Error::InvalidArgument(_))
    ));
}

/// Run by hand: `cargo test --test download -- --ignored`.
#[tokio::test]
#[ignore = "needs the internet"]
async fn https_works_against_real_servers() {
    for url in ["https://example.com/", "https://www.census.gov/robots.txt"] {
        let got = Target::new().get(url, 1 << 20).await;
        println!("{url}: {got:?}");
        assert!(got.unwrap().bytes > 0);
    }
}

#[tokio::test]
async fn a_file_it_did_not_write_is_left_alone() {
    let target = Target::new();
    std::fs::write(&target.path, b"mine").unwrap();
    assert!(target.get("ftp://example.invalid/file", 9).await.is_err());
    assert_eq!(std::fs::read(&target.path).unwrap(), b"mine");
}
