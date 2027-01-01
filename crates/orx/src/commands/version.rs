use crate::updates;
use system::error::Result;

pub async fn run(args: crate::VersionArgs) -> Result<()> {
    if args.identity {
        println!("ORX_VERSION={}", env!("CARGO_PKG_VERSION"));
        println!("ORX_BUILD_ID={}", account::updates::current_build_id());
    }
    if args.build_id {
        println!("{}", account::updates::current_build_id());
        return Ok(());
    }
    if args.dashboard_protocol || args.identity {
        println!(
            "ORX_DASHBOARD_PROTOCOL={}",
            remote_app::gateway::DASHBOARD_PROTOCOL
        );
        return Ok(());
    }
    if args.build_channel {
        println!("{}", account::telemetry::build_channel());
        return Ok(());
    }

    let current = account::updates::current_version();
    let current_display = if updates::current_channel()
        .is_ok_and(super::super::updates::InstallChannel::has_release_channels)
    {
        account::updates::current_build_id().to_string()
    } else {
        current.to_string()
    };

    println!("orx {current_display}");
    Ok(())
}
