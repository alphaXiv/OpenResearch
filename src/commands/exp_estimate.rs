use crate::error::Result;

pub async fn run(args: crate::ExpRunArgs) -> Result<()> {
    use crate::commands::up::cmd::experiments::{Estimate, EstimateReply};
    let id = args.exp_id.clone();
    let estimate: EstimateReply =
        crate::plane::local_plane::invoke::<Estimate>(&[&id], &args).await?;
    print!("{}", estimate.text);
    Ok(())
}
