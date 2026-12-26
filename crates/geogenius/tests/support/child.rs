use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub fn job() -> Option<String> {
    std::env::var("GG_CHILD")
        .ok()
        .filter(|value| !value.is_empty())
}

pub fn ready() {
    if let Ok(path) = std::env::var("GG_CHILD_READY") {
        std::fs::write(path, b"ready").expect("write ready file");
    }
}

// The caller owns the child and kills or waits it; spawn only waits for readiness.
#[allow(clippy::zombie_processes)]
pub fn spawn(job: &str) -> Child {
    let ready_path = std::env::temp_dir().join(format!(
        "gg-child-ready-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_file(&ready_path);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_entry", "--nocapture"])
        .env("GG_CHILD", job)
        .env("GG_CHILD_READY", &ready_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn child test process");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if ready_path.exists() {
            let _ = std::fs::remove_file(&ready_path);
            return child;
        }
        if child.try_wait().unwrap().is_some() {
            panic!("child exited before signalling ready");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    panic!("child did not become ready: {}", ready_path.display());
}

pub fn ready_path_hint() -> PathBuf {
    std::env::temp_dir()
}
