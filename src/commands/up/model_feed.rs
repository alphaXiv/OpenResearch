use super::public_feed::Refresh;
use super::ApiError;
pub(super) use orx_turns::model_feed::{known_item, Day, ModelFeed, FEED};

pub(super) fn spawn_refresh(state: super::AppState) {
    FEED.spawn_refresh::<ModelFeed, _, _>(move || {
        let state = state.clone();
        async move { super::recheck_opencode(&state.catalog).await }
    });
}

pub(super) async fn model_feed() -> std::result::Result<ModelFeed, ApiError> {
    Ok(FEED.read::<ModelFeed>()?)
}
