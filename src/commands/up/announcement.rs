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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use axum::routing::get;
    use axum::Router;
    use serde_json::Value;

    use super::*;

    fn cache_path() -> std::path::PathBuf {
        FEED.cache_path()
    }

    async fn refresh() -> crate::error::Result<()> {
        FEED.refresh::<Feed>().await
    }

    fn read(feed: Value) -> Value {
        serde_json::to_value(serde_json::from_value::<Feed>(feed).unwrap().announcement).unwrap()
    }

    #[test]
    fn reads_every_feed_openresearch_serves() {
        let served: Vec<Value> =
            serde_json::from_str(include_str!("../../../tests/contracts/announcement.json"))
                .unwrap();
        for feed in served {
            assert_eq!(read(feed.clone()), feed["announcement"]);
        }
    }

    #[test]
    fn a_value_this_orx_does_not_know_drops_only_the_item_holding_it() {
        let announcement = |extra: Value| {
            let mut announcement = json!({ "id": "a", "message": "Hello" });
            announcement
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            json!({ "announcement": announcement, "addedLater": true })
        };
        assert_eq!(
            read(announcement(json!({ "tone": "urgent" }))),
            json!({ "id": "a", "message": "Hello" })
        );
        assert_eq!(
            read(announcement(
                json!({ "link": { "label": "Open", "url": "http://example.com" } })
            )),
            json!({ "id": "a", "message": "Hello" }),
            "a link that isn't https drops only the link"
        );
        assert_eq!(
            read(announcement(json!({ "until": "next week" }))),
            json!({ "id": "a", "message": "Hello" })
        );
        assert_eq!(
            read(json!({ "announcement": { "id": "", "message": "Hello" } })),
            Value::Null
        );
        assert_eq!(
            read(json!({ "announcement": { "id": "a", "message": "  " } })),
            Value::Null
        );
        assert_eq!(read(json!({})), Value::Null);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_dismissed_announcement_never_shows_again_and_a_new_one_does() {
        if !crate::config::in_test_child(&["OPENRESEARCH_API_URL"]) {
            return;
        }

        let answer: Arc<Mutex<Option<(StatusCode, String)>>> = Arc::default();
        let served = answer.clone();
        let api = Router::new().route(
            "/announcement",
            get(move || {
                let reply = served.lock().unwrap().clone();
                async move {
                    reply.map_or(StatusCode::SERVICE_UNAVAILABLE.into_response(), |reply| {
                        reply.into_response()
                    })
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        std::env::set_var("OPENRESEARCH_API_URL", format!("http://{address}"));
        let shown = || async { announcement().await.unwrap().0["announcement"].clone() };
        let serve = |id: &str| {
            let body =
                json!({ "announcement": { "id": id, "message": "Book a call" }, "addedLater": 1 })
                    .to_string();
            *answer.lock().unwrap() = Some((StatusCode::OK, body.clone()));
            body
        };

        assert_eq!(shown().await, Value::Null);

        let body = serve("first");
        refresh().await.unwrap();
        assert_eq!(std::fs::read_to_string(cache_path()).unwrap(), body);
        assert_eq!(shown().await["id"], "first");

        for _ in 0..2 {
            let saved = dismiss_announcement(Json(DismissReq { id: "first".into() }))
                .await
                .unwrap();
            assert_eq!(saved.0, json!({ "ok": true }));
        }
        assert_eq!(shown().await, Value::Null);
        refresh().await.unwrap();
        assert_eq!(shown().await, Value::Null, "a refetch keeps it dismissed");

        serve("second");
        refresh().await.unwrap();
        assert_eq!(shown().await["id"], "second");

        *answer.lock().unwrap() = None;
        let error = format!("{:#}", refresh().await.unwrap_err());
        assert!(
            error.contains("/announcement") && error.contains("503"),
            "{error}"
        );
        assert_eq!(
            shown().await["id"],
            "second",
            "a failed fetch keeps the cached one"
        );

        *answer.lock().unwrap() = Some((StatusCode::NOT_FOUND, String::new()));
        refresh().await.unwrap();
        assert_eq!(
            shown().await,
            Value::Null,
            "a server without announcements has none"
        );

        let error = dismiss_announcement(Json(DismissReq { id: " ".into() }))
            .await
            .unwrap_err();
        assert_eq!(error.0, StatusCode::BAD_REQUEST);

        std::fs::write(cache_path(), "{").unwrap();
        let error = announcement().await.unwrap_err();
        assert_eq!(error.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(error.1.contains("announcement.json"), "{}", error.1);
    }
}
