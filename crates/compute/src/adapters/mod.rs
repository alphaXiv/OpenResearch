pub mod hosted;
pub mod local;
pub mod openresearch;
pub mod slurm;
pub mod ssh;

macro_rules! providers {
    ($($module:ident => ($kind:literal, |$account:ident, $ledger:ident| $build:expr)),* $(,)?) => {
        $(pub mod $module;)*
        pub const PROVIDERS: &[hosted::Provider] = &[
            $(hosted::Provider {
                kind: $kind,
                build: |$account, clock, spools, $ledger| {
                    Ok(std::sync::Arc::new(hosted::Adapter::new($build, clock, spools)))
                },
            }),*
        ];
    };
}

providers! {
    hf => ("hf_job", |account, _ledger| hf::HfAccount::new(account.target()?.into())),
    modal => ("modal_job", |_account, _ledger| modal::ModalAccount),
    k8s => ("k8s_job", |account, ledger| k8s::K8sAccount::new(
        account.context.clone(), account.target()?.into(), ledger
    )),
    ray => ("ray_job", |account, _ledger| ray::RayAccount { address: account.target()?.into() }),
    kaggle => ("kaggle_job", |account, _ledger| kaggle::KaggleAccount(account.target()?.into())),
    vercel => ("vercel_job", |_account, _ledger| vercel::VercelAccount),
}
