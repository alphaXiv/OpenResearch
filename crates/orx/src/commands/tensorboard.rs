use runs::commands::{RunDir, RunPath, RunTensorboard};
use system::error::Result;
use system::process::sh_quote;

const PORT: u16 = 6006;

pub async fn run(args: crate::TensorboardArgs) -> Result<()> {
    let found =
        crate::plane::local_plane::invoke::<RunTensorboard>(&RunPath { id: args.run_id }, &())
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
        compute::jobs::ssh::shell_path(&dir)
    );
    format!(
        "ssh -L {PORT}:localhost:{PORT} {} {}\nThen open http://localhost:{PORT}",
        sh_quote(&host),
        sh_quote(&remote)
    )
}
