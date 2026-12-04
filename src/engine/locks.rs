use std::collections::HashSet;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

static HELD: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

fn runs() -> MutexGuard<'static, HashSet<String>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn hold(run_id: &str) {
    runs().insert(run_id.to_string());
}

pub(crate) fn release(run_id: &str) {
    runs().remove(run_id);
}

pub(crate) fn held(run_id: &str) -> bool {
    runs().contains(run_id)
}
