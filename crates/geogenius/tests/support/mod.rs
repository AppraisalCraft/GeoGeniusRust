#![allow(dead_code)]

pub mod child;
pub mod fixture;
pub mod fixtures;
pub mod golden;
pub mod registry;
pub mod vector_fixtures;

use geogenius::store::lock::is_free;
use std::time::{Duration, Instant};

/// Whether nothing is left of a run's scratch files and its lock can be taken.
pub fn is_let_go(
    layout: &geogenius::store::layout::Layout,
    run_id: &geogenius::ids::RunId,
) -> bool {
    !layout.work_dir(run_id).exists() && is_free(&layout.lock_path(run_id)).unwrap()
}

/// A sibling test may be between `fork` and `exec`, and that child still holds
/// a copy of a lock descriptor until `exec` closes it. Wait until the lock is free.
pub fn wait_until_free(path: &std::path::Path) {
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
