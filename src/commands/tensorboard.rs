use crate::error::Result;
use crate::jobs::ssh::sh_quote;
use orx_runs::tensorboard::RunDir;

const PORT: u16 = 6006;

pub async fn run(args: crate::TensorboardArgs) -> Result<()> {
    let found = crate::plane::local_plane::invoke::<crate::commands::up::cmd::runs::Tensorboard>(
        &[&args.run_id],
        &(),
    )
    .await?;
    println!("{}", viewer_command(found));
    Ok(())
}

fn viewer_command(RunDir { host, dir }: RunDir) -> String {
    let Some(host) = host else {
        let logdir = std::path::Path::new(&dir).join("tensorboard");
        return format!("tensorboard --logdir \"{}\"", logdir.display());
    };
    let remote = format!(
        "tensorboard --logdir {}/tensorboard --port {PORT}",
        crate::jobs::ssh::shell_path(&dir)
    );
    format!(
        "ssh -L {PORT}:localhost:{PORT} {} {}\nThen open http://localhost:{PORT}",
        sh_quote(&host),
        sh_quote(&remote)
    )
}
