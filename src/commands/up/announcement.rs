//! The banner openresearch.sh's admins publish to every orx: one message, an optional link and a last
//! day. `orx up` keeps the feed current and the dashboard reads it from `/api/announcement`, which
//! leaves out a banner the user dismissed on this machine.

use std::time::Duration;

use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::model_feed::{known_item, Day};
use super::public_feed::PublicFeed;
use super::{bad_request, ApiResult};
use crate::store::Store;
use crate::telemetry::{bounded_label, LABEL_CHARS};

pub(super) static FEED: PublicFeed = PublicFeed {
    path: "/announcement",
    file: "announcement.json",
    what: "an announcement",
    every: Duration::from_secs(60 * 60),
    absent: Some(r#"{"announcement":null}"#),
};

/// What orx reads of the feed. Its fields only grow: unknown ones are ignored, and an announcement
/// this orx can't read is dropped rather than failing the feed.
#[derive(Debug, Default, Deserialize)]
struct Feed {
    #[serde(default, deserialize_with = "known_item")]
    announcement: Option<Announcement>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(try_from = "AnnouncementWire")]
struct Announcement {
    id: String,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    link: Option<Link>,
    /// The last day to show it; the dashboard compares it with the user's own day.
    #[serde(skip_serializing_if = "Option::is_none")]
    until: Option<Day>,
}

#[derive(Deserialize)]
struct AnnouncementWire {
    id: String,
    message: String,
    #[serde(default, deserialize_with = "known_item")]
    link: Option<Link>,
    #[serde(default, deserialize_with = "known_item")]
    until: Option<Day>,
}

impl TryFrom<AnnouncementWire> for Announcement {
    type Error = String;

    fn try_from(wire: AnnouncementWire) -> std::result::Result<Self, String> {
        let id = bounded_label(&wire.id)
            .ok_or_else(|| format!("{:?} is not an announcement id", wire.id))?;
        let message = wire.message.trim();
        if message.is_empty() {
            return Err("the announcement has no message".into());
        }
        Ok(Self {
            id: id.into(),
            message: message.into(),
            link: wire.link,
            until: wire.until,
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(try_from = "LinkWire")]
struct Link {
    label: String,
    url: String,
}

#[derive(Deserialize)]
struct LinkWire {
    label: String,
    url: String,
}

impl TryFrom<LinkWire> for Link {
    type Error = String;

    fn try_from(wire: LinkWire) -> std::result::Result<Self, String> {
        let url = reqwest::Url::parse(&wire.url)
            .ok()
            .filter(|url| url.scheme() == "https")
            .ok_or_else(|| format!("{:?} is not an https URL", wire.url))?;
        let label = wire.label.trim();
        if label.is_empty() {
            return Err("the link has no label".into());
        }
        Ok(Self {
            label: label.into(),
            url: url.into(),
        })
    }
}

pub(super) fn spawn_refresh() {
    FEED.spawn_refresh::<Feed, _, _>(|| async {});
}

/// The live announcement unless the user dismissed it here.
pub(super) async fn announcement() -> ApiResult {
    let shown = match FEED.read::<Feed>()?.announcement {
        Some(live) if !Store::open()?.announcement_dismissed(&live.id)? => Some(live),
        _ => None,
    };
    Ok(Json(json!({ "announcement": shown })))
}

#[derive(Deserialize)]
pub(super) struct DismissReq {
    id: String,
}

/// Hides announcement `id` on this machine for good.
pub(super) async fn dismiss_announcement(Json(req): Json<DismissReq>) -> ApiResult {
    let id = bounded_label(&req.id).ok_or_else(|| {
        bad_request(format!(
            "{:?} is not an announcement id: use 1 to {LABEL_CHARS} characters.",
            req.id
        ))
    })?;
    Store::open()?.dismiss_announcement(id)?;
    Ok(Json(json!({ "ok": true })))
}
