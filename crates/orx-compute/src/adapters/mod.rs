pub mod api;
pub mod local;
pub mod openresearch;
pub mod signals;
pub mod slurm;
pub mod ssh;

macro_rules! providers {
    ($($module:ident => ($kind:literal, |$account:ident, $book:ident| $build:expr)),* $(,)?) => {
        $(pub mod $module;)*
        pub const PROVIDERS: &[api::Provider] = &[
            $(api::Provider {
                kind: $kind,
                build: |$account, clock, spools, $book| {
                    Ok(std::sync::Arc::new(api::Adapter::new($build, clock, spools)))
                },
            }),*
        ];
    };
}

providers! {
    hf => ("hf_job", |account, _book| hf::HfAccount::new(account.target()?.into())),
    modal => ("modal_job", |_account, _book| modal::ModalAccount),
    k8s => ("k8s_job", |account, book| k8s::K8sAccount::new(
        account.context.clone(), account.target()?.into(), book
    )),
    ray => ("ray_job", |account, _book| ray::RayAccount { address: account.target()?.into() }),
    vercel => ("vercel_job", |_account, _book| vercel::VercelAccount),
}
