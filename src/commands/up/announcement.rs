use std::time::Duration;

use axum::http::Method;
use serde::{Deserialize, Serialize};

use super::public_feed::PublicFeed;
use super::{bad_request, command, Acknowledged, ApiError};
use account::telemetry::{bounded_label, LABEL_CHARS};
use agents::commands::model_feed::{known_item, Day};
use store::Store;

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
pub(super) struct Announcement {
    id: String,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    link: Option<Link>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    until: Option<Day>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct AnnouncementWire {
    id: String,
    message: String,
    #[serde(default, deserialize_with = "known_item")]
    link: Option<Link>,
    #[serde(default, deserialize_with = "known_item")]
    #[schemars(with = "Option<String>")]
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

pub(super) struct GetAnnouncement;

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct AnnouncementView {
    announcement: Option<Announcement>,
}

impl command::Command for GetAnnouncement {
    const NAME: &'static str = "announcement.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/announcement";
    type Path = ();
    type Input = ();
    type Output = AnnouncementView;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<AnnouncementView, ApiError> {
        let shown = match FEED.read::<Feed>()?.announcement {
            Some(live) if !Store::open()?.announcement_dismissed(&live.id)? => Some(live),
            _ => None,
        };
        Ok(AnnouncementView {
            announcement: shown,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct DismissReq {
    id: String,
}

pub(super) struct DismissAnnouncement;

impl command::Command for DismissAnnouncement {
    const NAME: &'static str = "announcement.dismiss";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/announcement/dismiss";
    type Path = ();
    type Input = DismissReq;
    type Output = Acknowledged;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: DismissReq,
    ) -> std::result::Result<Acknowledged, ApiError> {
        let id = bounded_label(&req.id).ok_or_else(|| {
            bad_request(format!(
                "{:?} is not an announcement id: use 1 to {LABEL_CHARS} characters.",
                req.id
            ))
        })?;
        Store::open()?.dismiss_announcement(id)?;
        Ok(Acknowledged { ok: true })
    }
}
