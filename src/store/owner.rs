use system::error::{anyhow, Result};

static OWNERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub(crate) struct OwnerClaim(());

impl Drop for OwnerClaim {
    fn drop(&mut self) {
        OWNERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[must_use = "the process owns the store only while the claim is held"]
pub(crate) fn claim_owner() -> OwnerClaim {
    OWNERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    OwnerClaim(())
}

pub(crate) fn is_owner() -> bool {
    OWNERS.load(std::sync::atomic::Ordering::SeqCst) > 0
}

pub(super) fn require_owner() -> Result<()> {
    if is_owner() {
        return Ok(());
    }
    Err(anyhow!(
        "internal: only `orx up` opens the store; this command must ask it through the API"
    ))
}
