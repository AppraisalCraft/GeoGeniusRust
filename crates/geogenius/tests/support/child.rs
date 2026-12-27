use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Longer than any job takes, also on a slow machine.
const LIFETIME: Duration = Duration::from_secs(300);

pub fn job() -> Option<String> {
    let job = std::env::var("GG_CHILD")
        .ok()
        .filter(|value| !value.is_empty())?;
    // A test that fails tells its child nothing, and the child must not wait for ever.
    std::thread::spawn(|| {
        std::thread::sleep(LIFETIME);
        std::process::exit(101);
    });
    Some(job)
}

pub fn ready() {
    if let Ok(path) = std::env::var("GG_CHILD_READY") {
        std::fs::write(path, b"ready").expect("write ready file");
    }
}

fn command(job: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "child_entry", "--nocapture"])
        .env("GG_CHILD", job)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// Run a job that must end by aborting at a crash point.
pub fn run_until_crash(job: &str) {
    // An aborted process has no exit code on Unix, and 0xC0000409 on Windows. A failed test
    // exits with 101 everywhere.
    let status = command(job).status().expect("run child test process");
    assert!(
        !status.success() && status.code() != Some(101),
        "{job} ended with {status} instead of crashing"
    );
}

// The caller owns the child and kills or waits it; spawn only waits for readiness.
#[allow(clippy::zombie_processes)]
pub fn spawn(job: &str) -> Child {
    // A name made of the time would not do: two children can start in the same microsecond.
    let dir = tempfile::tempdir().unwrap();
    let ready_path = dir.path().join("ready");
    let mut child = command(job)
        .env("GG_CHILD_READY", &ready_path)
        .spawn()
        .expect("spawn child test process");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(60) {
        // In this order, because a child can be ready and end between the two.
        let ended = child.try_wait().unwrap();
        if ready_path.exists() {
            return child;
        }
        if let Some(status) = ended {
            panic!("child exited before signalling ready: {status}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    panic!("child did not become ready: {}", ready_path.display());
}

pub fn ready_path_hint() -> PathBuf {
    std::env::temp_dir()
}
