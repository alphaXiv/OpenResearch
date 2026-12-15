use super::*;

fn sidebar_change(event: &UiEvent) -> Option<String> {
    match event {
        UiEvent::ChatSession { session } => Some(session.id.clone()),
        UiEvent::ChatSessionDeleted { session_id }
        | UiEvent::ChatBusy { session_id, .. }
        | UiEvent::ChatBackground { session_id }
        | UiEvent::ChatBranch { session_id, .. } => Some(session_id.clone()),
        UiEvent::ChatMessage {
            session_id,
            message,
        } if message.parts.iter().any(|part| part.kind == "prompt") => Some(session_id.clone()),
        _ => None,
    }
}

#[derive(Default)]
struct SidebarChanges {
    chats: HashSet<String>,
    runs: HashSet<String>,
    lagged: bool,
}

impl SidebarChanges {
    fn is_empty(&self) -> bool {
        self.chats.is_empty() && self.runs.is_empty() && !self.lagged
    }

    fn chat_event(
        &mut self,
        event: std::result::Result<UiEvent, broadcast::error::RecvError>,
    ) -> bool {
        match event {
            Ok(event) => self.chats.extend(sidebar_change(&event)),
            Err(broadcast::error::RecvError::Lagged(_)) => self.lagged = true,
            Err(broadcast::error::RecvError::Closed) => return false,
        }
        true
    }

    fn run_event(
        &mut self,
        event: std::result::Result<::runs::bus::RunEvent, broadcast::error::RecvError>,
    ) {
        match event {
            Ok(::runs::bus::RunEvent::Changed { run_id, .. }) => {
                self.runs.insert(run_id);
            }
            Err(broadcast::error::RecvError::Lagged(_)) => self.lagged = true,
            _ => {}
        }
    }
}

pub(super) async fn publish_sidebar_rows(
    state: AppState,
    mut events: broadcast::Receiver<UiEvent>,
    mut runs: broadcast::Receiver<::runs::bus::RunEvent>,
) {
    loop {
        let mut changes = SidebarChanges::default();
        while changes.is_empty() {
            tokio::select! {
                event = events.recv() => if !changes.chat_event(event) { return },
                event = runs.recv() => changes.run_event(event),
            }
        }
        let window = tokio::time::sleep(system::config::paced(Duration::from_millis(50)));
        tokio::pin!(window);
        loop {
            tokio::select! {
                _ = &mut window => break,
                event = events.recv() => if !changes.chat_event(event) { return },
                event = runs.recv() => changes.run_event(event),
            }
        }
        let _data_dir_guard = state.data_dir_gate.lock().await;
        if changes.lagged {
            state.events.emit(UiEvent::ResyncRequired {});
            continue;
        }
        let busy = state.chat.turns.busy_sessions().await;
        let background = match state.chat.waiting_on().await {
            Ok(background) => background,
            Err(error) => {
                eprintln!(
                    "orx up: could not read chats' background work for the sidebar: {error:#}"
                );
                state.events.emit(UiEvent::ResyncRequired {});
                continue;
            }
        };
        let catalog = state
            .harnesses
            .lock()
            .await
            .as_ref()
            .map(|(_, catalog)| catalog.clone())
            .unwrap_or(Value::Null);
        let batch = tokio::task::spawn_blocking(move || -> Result<UiEvent> {
            let store = Store::open()?;
            let mut chats = changes.chats;
            for run_id in &changes.runs {
                chats.extend(store.run_followers(run_id)?);
            }
            let mut climbing: Vec<String> = chats.iter().cloned().collect();
            while let Some(id) = climbing.pop() {
                if let Some(parent) = store.delegation(&id)?.parent {
                    if chats.insert(parent.clone()) {
                        climbing.push(parent);
                    }
                }
            }
            let totals = sidebar_totals(&store)?;
            let live: Vec<&str> = busy
                .iter()
                .chain(background.keys())
                .map(String::as_str)
                .collect();
            let at_work: HashSet<String> = store
                .sidebar_chat_sessions_at_work(None, &live)?
                .into_iter()
                .map(|session| session.id)
                .collect();
            let cards = chats
                .into_iter()
                .map(|id| {
                    let row = store
                        .get_sidebar_chat_session(&id)?
                        .map(|session| {
                            sidebar_row_json(
                                &store,
                                &session,
                                busy.contains(&session.id),
                                background.get(&session.id),
                                &catalog,
                            )
                        })
                        .transpose()?;
                    Ok(crate::ui_event::SidebarCard {
                        at_work: at_work.contains(&id),
                        session_id: id,
                        session: row,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(UiEvent::ChatSidebar { cards, totals })
        })
        .await
        .map_err(anyhow::Error::from)
        .and_then(|batch| batch);
        match batch {
            Ok(batch) => state.events.emit(batch),
            Err(error) => {
                eprintln!("orx up: could not read changed sidebar rows: {error:#}");
                state.events.emit(UiEvent::ResyncRequired {});
            }
        }
    }
}
