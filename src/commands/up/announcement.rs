use crate::store::StoreExt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::compute_settings::OkReply;
use super::model_feed::{known_item, Day};
use super::public_feed::{PublicFeed, Refresh};
use super::{bad_request, ApiError};
use crate::store::Store;
use crate::telemetry::{bounded_label, LABEL_CHARS};

pub(super) static FEED: PublicFeed = PublicFeed {
    path: "/announcement",
    file: "announcement.json",
    what: "an announcement",
    every: Duration::from_secs(60 * 60),
    absent: Some(r#"{"announcement":null}"#),
};

#[derive(Debug, Default, Deserialize)]
struct Feed {
    #[serde(default, deserialize_with = "known_item")]
    announcement: Option<Announcement>,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "AnnouncementWire")]
pub(crate) struct Announcement {
    id: String,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    link: Option<Link>,
    #[serde(skip_serializing_if = "Option::is_none")]
    until: Option<Day>,
}

#[derive(Deserialize, schemars::JsonSchema)]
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

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "LinkWire")]
#[schemars(rename = "AnnouncementLink")]
struct Link {
    label: String,
    url: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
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

#[derive(Serialize, schemars::JsonSchema)]
pub(crate) struct AnnouncementReply {
    announcement: Option<Announcement>,
}

pub(super) async fn announcement() -> Result<AnnouncementReply, ApiError> {
    let shown = match FEED.read::<Feed>()?.announcement {
        Some(live) if !Store::open()?.announcement_dismissed(&live.id)? => Some(live),
        _ => None,
    };
    Ok(AnnouncementReply {
        announcement: shown,
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct DismissReq {
    id: String,
}

pub(super) async fn dismiss_announcement(req: DismissReq) -> Result<OkReply, ApiError> {
    let id = bounded_label(&req.id).ok_or_else(|| {
        bad_request(format!(
            "{:?} is not an announcement id: use 1 to {LABEL_CHARS} characters.",
            req.id
        ))
    })?;
    Store::open()?.dismiss_announcement(id)?;
    Ok(OkReply { ok: true })
}
