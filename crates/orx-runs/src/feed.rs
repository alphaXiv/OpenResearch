use std::collections::{HashMap, HashSet};

use base64::Engine as _;
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use crate::commands::ApiRun;
use crate::engine::bus::RunEvent;
use crate::error::Result;
use crate::server::{follow_log, host_view};
use crate::store::{is_terminal_status, HostStore, Store};

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(tag = "event", content = "data")]
pub enum PageEvent {
    #[serde(rename = "update.status")]
    UpdateStatus(orx_account::updates::UpdateStatus),
    #[serde(rename = "project.updated")]
    ProjectUpdated {
        project: orx_projects::commands::projects::Project,
    },
    #[serde(rename = "files.updated", rename_all = "camelCase")]
    FilesUpdated { project_id: String },
    #[serde(rename = "experiment.updated")]
    ExperimentUpdated {
        experiment: crate::store::model::LocalExperiment,
    },
    #[serde(rename = "run.updated")]
    RunUpdated { run: Box<ApiRun> },
    #[serde(rename = "run.log", rename_all = "camelCase")]
    RunLog {
        run_id: String,
        data_base64: String,
        offset: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        generation: Option<String>,
    },
    #[serde(rename = "run.monitor")]
    RunMonitor(Value),
    #[serde(rename = "host.updated")]
    HostUpdated(crate::server::EngineHost),
}

#[derive(Default)]
pub struct RunFeed {
    runs: HashMap<String, String>,
    tailed: HashSet<String>,
    followed: HashMap<String, Box<dyn Send>>,
    log_offsets: HashMap<String, u64>,
    log_generations: HashMap<String, String>,
}

impl RunFeed {
    pub fn tail(&mut self, out: &mut Vec<PageEvent>) {
        let mut log_budget: u64 = 2_000_000;
        let tailed: Vec<String> = self.tailed.iter().cloned().collect();
        for run_id in tailed {
            let delta = self.push_log_delta(&run_id, out, &mut log_budget);
            let live = self
                .runs
                .get(&run_id)
                .is_some_and(|status| !is_terminal_status(status));
            if !live && !delta {
                self.tailed.remove(&run_id);
            }
        }
    }

    pub fn changed(
        &mut self,
        store: &Store,
        event: Option<RunEvent>,
    ) -> Result<(Vec<PageEvent>, bool)> {
        let first = event.is_none() && self.runs.is_empty();
        let runs = match &event {
            None => store.list_runs(200)?,
            Some(RunEvent::Changed { run_id, .. } | RunEvent::LogCollection { run_id }) => {
                store.get_run(run_id)?.into_iter().collect()
            }
            Some(RunEvent::Host { alias, root, state }) => {
                return Ok((
                    vec![PageEvent::HostUpdated(host_view(
                        store, alias, root, state,
                    )?)],
                    false,
                ))
            }
            Some(RunEvent::Monitor { run_id, .. }) => {
                let Some(run) = store.get_run(run_id)? else {
                    return Ok((Vec::new(), false));
                };
                return Ok((
                    vec![PageEvent::RunUpdated {
                        run: Box::new(ApiRun::new(store, &run)?),
                    }],
                    false,
                ));
            }
            Some(
                RunEvent::Grew { .. } | RunEvent::Notices { .. } | RunEvent::FlagReview { .. },
            ) => return Ok((Vec::new(), false)),
        };
        let mut out = Vec::new();
        if event.is_none() {
            for (alias, root, state) in store.host_roots()? {
                out.push(PageEvent::HostUpdated(host_view(
                    store, &alias, &root, &state,
                )?));
            }
        }
        for run in runs {
            if !self.runs.contains_key(&run.id) {
                let start = if first && is_terminal_status(&run.status) {
                    log_size(&run.id)
                } else {
                    0
                };
                self.log_offsets.insert(run.id.clone(), start);
            }
            self.runs.insert(run.id.clone(), run.status.clone());
            self.tailed.insert(run.id.clone());
            if crate::engine::is_engine_row(&run) && !is_terminal_status(&run.status) {
                if !self.followed.contains_key(&run.id) {
                    if let Ok(follow) = follow_log(&run.id) {
                        self.followed.insert(run.id.clone(), follow);
                    }
                }
            } else {
                self.followed.remove(&run.id);
            }
            out.push(PageEvent::RunUpdated {
                run: Box::new(ApiRun::new(store, &run)?),
            });
        }
        Ok((out, true))
    }

    fn push_log_delta(&mut self, run_id: &str, out: &mut Vec<PageEvent>, budget: &mut u64) -> bool {
        let offset = *self.log_offsets.entry(run_id.to_owned()).or_insert(0);
        let expected = self.log_generations.get(run_id).map(String::as_str);
        let Ok(snapshot) = crate::jobs::ssh::service::logs::read(run_id, offset, *budget, expected)
        else {
            return false;
        };
        let reset = expected.is_some_and(|generation| generation != snapshot.generation)
            || snapshot.offset != offset;
        if snapshot.bytes.is_empty() && !reset {
            return false;
        }
        *budget -= snapshot.bytes.len() as u64;
        self.log_offsets.insert(
            run_id.to_owned(),
            snapshot.offset + snapshot.bytes.len() as u64,
        );
        self.log_generations
            .insert(run_id.to_owned(), snapshot.generation.clone());
        out.push(PageEvent::RunLog {
            run_id: run_id.to_owned(),
            data_base64: base64::engine::general_purpose::STANDARD.encode(&snapshot.bytes),
            offset: snapshot.offset,
            generation: Some(snapshot.generation),
        });
        true
    }
}

fn log_size(run_id: &str) -> u64 {
    crate::jobs::ssh::service::logs::read(run_id, 0, 0, None).map_or(0, |snapshot| snapshot.size)
}
