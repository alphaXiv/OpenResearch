use std::time::Duration;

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

    if !args.check && !args.json {
        println!("orx {current_display}");
        return Ok(());
    }

    let latest = updates::fetch_latest_for_channel(Duration::from_secs(10)).await?;
    if let Some(latest) = &latest {
        updates::record_checked_release(latest);
    }
    let update_available = latest.as_ref().is_some_and(|latest| {
        latest.compatible && updates::release_available(&current, &latest.version, &latest.tag)
    });

    if args.json {
        let status = updates::status();
        println!(
            "{}",
            serde_json::json!({
                "current": current_display,
                "latest": latest.as_ref().map(|release| if release.tag.starts_with("canary-") { release.tag.clone() } else { release.version.to_string() }),
                "updateAvailable": update_available,
                "channel": status.channel,
                "autoUpdate": status.self_updates && status.auto_update,
            })
        );
        return Ok(());
    }

    println!("orx {current_display}");
    match latest.as_ref() {
        Some(latest) if update_available => println!(
            "A new release is available: {} → {}. Run `{} update` to upgrade. Release notes: {}/releases/tag/{}",
            current_display,
            if latest.tag.starts_with("canary-") { latest.tag.clone() } else { latest.version.to_string() },
            system::shell_env::orx(),
            account::updates::REPO_URL,
            if latest.tag.starts_with("canary-") { "canary" } else { &latest.tag },
        ),
        Some(latest) if !latest.compatible => {
            println!("{}", account::updates::compatibility_wait_message(&latest.tag));
        }
        _ => println!("orx is up to date."),
    }
    Ok(())
}
