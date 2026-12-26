//! Named points where a test can stop or interleave an operation. Without the feature
//! `test-hooks` they do nothing. Everything here belongs to the thread that armed it.

#[cfg(feature = "test-hooks")]
mod armed {
    use std::cell::RefCell;
    use std::collections::HashMap;

    type Callback = Box<dyn Fn() + Send + Sync>;

    thread_local! {
        static CRASH: RefCell<Option<String>> = const { RefCell::new(None) };
        static CALLBACKS: RefCell<HashMap<String, Callback>> = RefCell::new(HashMap::new());
    }

    /// Abort the process when this thread reaches the named crash point.
    pub fn set_crash_point(name: &str) {
        CRASH.with(|crash| *crash.borrow_mut() = Some(name.to_string()));
    }

    /// Run `f` the next time this thread reaches the named point, once.
    pub fn on(name: &str, f: Callback) {
        CALLBACKS.with(|callbacks| callbacks.borrow_mut().insert(name.to_string(), f));
    }

    pub fn crash_point(name: &'static str) {
        if CRASH.with(|crash| crash.borrow().as_deref() == Some(name)) {
            std::process::abort();
        }
    }

    pub fn point(name: &'static str) {
        // Taken out first, so that the callback may pass the same point.
        let callback = CALLBACKS.with(|callbacks| callbacks.borrow_mut().remove(name));
        if let Some(callback) = callback {
            callback();
        }
    }
}

#[cfg(feature = "test-hooks")]
pub use armed::{crash_point, on, point, set_crash_point};

#[cfg(not(feature = "test-hooks"))]
pub(crate) fn crash_point(_name: &'static str) {}

#[cfg(not(feature = "test-hooks"))]
pub(crate) fn point(_name: &'static str) {}
