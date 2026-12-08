//! Catches a panic in the layer's part of a hook in the title's code, so it is logged and the hook's
//! fallback is used instead of unwinding into the title. Trimmed from the "cnf extras" package's
//! `hookguard.rs` (GPL-3.0-or-later) to what [`crate::recguard`] uses.

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

static CAUGHT: AtomicU64 = AtomicU64::new(0);

/// Runs `f`; a panic in it is logged (`name`) and `R::default()` returned.
#[inline(always)]
pub fn guard<R: Default>(name: &'static str, f: impl FnOnce() -> R) -> R {
    match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(p) => {
            let n = CAUGHT.fetch_add(1, Relaxed);
            if n < 16 {
                let text = p.downcast_ref::<&str>().map(|s| (*s).to_owned()).or_else(|| p.downcast_ref::<String>().cloned());
                tracing::error!("hook guard: a panic in {name} was caught: {}", text.as_deref().unwrap_or("(not a text)"));
            }
            R::default()
        }
    }
}
