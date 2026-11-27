pub(crate) mod api;
pub mod local;
pub mod openresearch;
pub(crate) mod signals;
pub mod slurm;
pub mod ssh;

macro_rules! providers {
    ($($module:ident => ($kind:literal, |$account:ident| $build:expr)),* $(,)?) => {
        $(pub mod $module;)*
        pub(crate) const PROVIDERS: &[api::Provider] = &[
            $(api::Provider {
                kind: $kind,
                build: |$account, clock, spools| {
                    Ok(std::sync::Arc::new(api::Adapter::new($build, clock, spools)))
                },
            }),*
        ];
    };
}

providers! {
    hf => ("hf_job", |account| hf::HfAccount::new(account.target()?.into())),
    modal => ("modal_job", |_account| modal::ModalAccount),
    k8s => ("k8s_job", |account| k8s::K8sAccount::new(
        account.context.clone(), account.target()?.into()
    )),
    ray => ("ray_job", |account| ray::RayAccount { address: account.target()?.into() }),
    vercel => ("vercel_job", |_account| vercel::VercelAccount),
    boxd => ("boxd_job", |_account| boxd::BoxdAccount),
}
