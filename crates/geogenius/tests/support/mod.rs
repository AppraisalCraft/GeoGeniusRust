#![allow(dead_code)]

pub mod child;
pub mod fixture;
pub mod fixtures;
pub mod golden;
pub mod registry;

use geogenius::store::lock::is_free;
use std::time::{Duration, Instant};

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
