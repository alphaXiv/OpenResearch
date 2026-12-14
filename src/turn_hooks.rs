use system::error::Result;

pub(crate) struct Orx;

impl crate::local::turns::hooks::Hooks for Orx {
    fn ensure_offered(&self, model: &str) -> Result<()> {
        crate::commands::up::model_feed::ensure_offered(model)
    }
}
