mod support;

use geogenius::store::lock::{is_free, is_live, lock_shared, try_lock_exclusive};
use std::time::{Duration, Instant};

#[test]
fn child_entry() {
    let Some(job) = support::child::job() else {
        return;
    };
    let (kind, path) = job.split_once(':').expect("job is kind:path");
    match kind {
        "shared" => {
            let _guard = lock_shared(std::path::Path::new(path)).expect("shared lock");
            support::child::ready();
            std::thread::sleep(Duration::from_secs(30));
        }
        "exclusive" => {
            let guard = try_lock_exclusive(std::path::Path::new(path)).expect("exclusive lock");
            assert!(guard.is_some(), "child expected to take the exclusive lock");
            support::child::ready();
            std::thread::sleep(Duration::from_secs(30));
        }
        other => panic!("unknown child job {other}"),
    }
}

fn lock_path() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("run.lock");
    (dir, path)
}

/// A sibling test may be between `fork` and `exec`, and that child still holds
/// a copy of a lock descriptor until `exec` closes it. Wait until the lock is free.
fn wait_until_free(path: &std::path::Path) {
    let start = Instant::now();
    loop {
        if is_free(path).unwrap() {
            return;
        }
        if start.elapsed() > Duration::from_secs(2) {
            panic!("lock was not free within 2 s after release");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn exclusive_refused_while_shared_held_in_process() {
    let (_dir, path) = lock_path();
    let _shared = lock_shared(&path).unwrap();
    assert!(try_lock_exclusive(&path).unwrap().is_none());
}

#[test]
fn exclusive_refused_while_other_process_holds_shared() {
    let (_dir, path) = lock_path();
    let mut child = support::child::spawn(&format!("shared:{}", path.display()));
    assert!(try_lock_exclusive(&path).unwrap().is_none());
    child.kill().unwrap();
    let _ = child.wait();
    let start = Instant::now();
    loop {
        if try_lock_exclusive(&path).unwrap().is_some() {
            break;
        }
        if start.elapsed() > Duration::from_secs(2) {
            panic!("exclusive lock was not available within 2 s after the child died");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn killed_process_releases_its_lock() {
    let (_dir, path) = lock_path();
    let mut child = support::child::spawn(&format!("exclusive:{}", path.display()));
    assert!(is_live(&path).unwrap());
    child.kill().unwrap();
    let _ = child.wait();
    let start = Instant::now();
    loop {
        if !is_live(&path).unwrap() {
            break;
        }
        if start.elapsed() > Duration::from_secs(2) {
            panic!("lock stayed live for more than 2 s after the holder was killed");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn two_shared_locks_coexist() {
    let (_dir, path) = lock_path();
    let _a = lock_shared(&path).unwrap();
    let _b = lock_shared(&path).unwrap();
}

#[test]
fn is_live_is_true_only_for_an_exclusive_holder() {
    let (_dir, path) = lock_path();
    assert!(!is_live(&path).unwrap());
    {
        let _shared = lock_shared(&path).unwrap();
        assert!(!is_live(&path).unwrap());
    }
    let mut child = support::child::spawn(&format!("exclusive:{}", path.display()));
    assert!(is_live(&path).unwrap());
    child.kill().unwrap();
    let _ = child.wait();
}

#[test]
fn is_live_and_is_free_do_not_create_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing.lock");
    assert!(!is_live(&path).unwrap());
    assert!(is_free(&path).unwrap());
    assert!(!path.exists());
}

#[test]
fn is_free_is_false_while_anyone_holds_a_lock() {
    let (_dir, path) = lock_path();
    assert!(is_free(&path).unwrap());
    {
        let _shared = lock_shared(&path).unwrap();
        assert!(!is_free(&path).unwrap());
    }
    wait_until_free(&path);
    {
        let _exclusive = try_lock_exclusive(&path).unwrap().expect("exclusive");
        assert!(!is_free(&path).unwrap());
    }
    wait_until_free(&path);
}

#[test]
fn lock_file_survives_release() {
    let (_dir, path) = lock_path();
    {
        let _guard = lock_shared(&path).unwrap();
        assert!(path.exists());
    }
    assert!(path.exists());
}

#[test]
fn deleting_a_file_another_connection_has_open() {
    use diesel::connection::SimpleConnection;
    use diesel::prelude::*;
    use geogenius::store::conn::create_release_file;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("open.ggr");
    let mut conn = create_release_file(&path).unwrap();
    conn.batch_execute("CREATE TABLE t (id INTEGER); INSERT INTO t VALUES (1);")
        .unwrap();
    let removed = std::fs::remove_file(&path);
    #[cfg(windows)]
    assert!(
        removed.is_err(),
        "Windows must refuse to delete an open file"
    );
    #[cfg(unix)]
    {
        removed.expect("Unix allows deleting an open file");
        #[derive(diesel::QueryableByName)]
        struct Row {
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            v: i64,
        }
        let n = diesel::sql_query("SELECT count(*) AS v FROM t")
            .load::<Row>(&mut conn)
            .unwrap()
            .into_iter()
            .next()
            .unwrap()
            .v;
        assert_eq!(n, 1);
    }
}
