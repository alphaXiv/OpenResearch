use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::Chats;
use agents::contract::PermissionDecision;
use agents::transcript::{EnvRequestVar, EnvScope, PromptAnswer, WirePrompt};
use store::{Store, StoredChatSession};
use system::error::{anyhow, bail, Context, Result};

pub const MAX_VARIABLES: usize = 10;

impl Chats {
    pub(crate) async fn request_env(
        self: &Arc<Self>,
        session_id: &str,
        reason: Option<String>,
        variables: Vec<EnvRequestVar>,
        timeout: Duration,
    ) -> Result<String> {
        if !self.turns.permissions().in_turn(session_id).await? {
            bail!("This chat's turn has ended, so there is no one to show the request to.");
        }
        let prompt_id = format!("env_{}", uuid::Uuid::new_v4());
        let names = names(&variables);
        let prompt = WirePrompt {
            kind: "env".into(),
            question: reason,
            variables,
            native_id: Some(prompt_id.clone()),
            ..Default::default()
        };
        match self
            .turns
            .permissions()
            .ask(session_id, prompt_id, prompt, timeout)
            .await?
        {
            Some(PermissionDecision::Allow { updated_input }) => Ok(updated_input
                .and_then(|told| told["text"].as_str().map(str::to_string))
                .unwrap_or_default()),
            Some(PermissionDecision::Deny { message }) => bail!("{message}"),
            None => Ok(format!(
                "The user did not answer within {} minutes, so the request for {names} was withdrawn and nothing was saved. Ask again when you need them, or go on without.",
                timeout.as_secs() / 60
            )),
        }
    }

    pub(super) async fn answer_env_request(
        self: &Arc<Self>,
        session: StoredChatSession,
        prompt: WirePrompt,
        mut req: PromptAnswer,
    ) -> Result<()> {
        if req.from.is_some() {
            bail!("Only the user can set variables.");
        }
        if !req.approve {
            req.env.clear();
        }
        req.env.retain(|answer| !answer.value.trim().is_empty());
        if let Some(stray) = req
            .env
            .iter()
            .find(|answer| !prompt.variables.iter().any(|var| var.name == answer.name))
        {
            bail!("{} was not requested.", stray.name);
        }

        let permissions = self.turns.permissions();
        if !permissions.asked_again(&session.id, &req.prompt_id).await? {
            permissions.resolve_zombie_prompt(&session.id, &req.prompt_id);
            bail!("This request has ended. The agent can ask again.");
        }
        let host = self.clone();
        tokio::task::spawn_blocking(move || {
            host.turns
                .permissions()
                .settle_request(
                    &session.id,
                    &req,
                    || save(&session, &prompt, &req),
                    |result| match result {
                        Ok(told) => PermissionDecision::Allow {
                            updated_input: Some(json!({ "text": told })),
                        },
                        Err(error) => PermissionDecision::deny(format!(
                            "Couldn't finish saving the requested variables. Check Environment settings before asking again. {error:#}"
                        )),
                    },
                )?
                .map(|_| ())
        })
        .await
        .context("Couldn't finish the environment request")?
    }
}

fn save(session: &StoredChatSession, prompt: &WirePrompt, req: &PromptAnswer) -> Result<String> {
    if !req.approve {
        return Ok(format!(
            "The user declined to set {}.",
            names(&prompt.variables)
        ));
    }
    let store = Store::open()?;
    let project_vars = ::projects::project_env(&store, &session.project_id)?;
    let mut lines = Vec::new();
    let mut exported = Vec::new();
    for var in &prompt.variables {
        let Some(answer) = req.env.iter().find(|answer| answer.name == var.name) else {
            lines.push(format!("The user left `{}` unset.", var.name));
            continue;
        };
        let value = answer.value.trim();
        let project = (answer.scope == EnvScope::Project).then_some(session.project_id.as_str());
        projects::env::save(&store, project, &var.name, value)?;
        if let Some(description) = &var.description {
            projects::env::describe(&store, project, &var.name, description, true)?;
        }

        let shown = if var.secret {
            format!("`{}`", var.name)
        } else {
            format!("`{}={value}`", var.name)
        };
        let mut line = match answer.scope {
            EnvScope::Global => format!("Saved {shown} for every project."),
            EnvScope::Project => format!("Saved {shown} for this project."),
        };
        if answer.mismatched {
            line.push_str(" It does not match the pattern you gave; the user saved it anyway.");
        }
        let shadowed_by_project = answer.scope == EnvScope::Global
            && project_vars.iter().any(|saved| saved.key == var.name);
        if system::shell_env::var(&var.name).is_some() {
            line.push_str(&format!(
                " The shell that started OpenResearch also sets `{}`, and agents get that value.",
                var.name
            ));
        } else if shadowed_by_project {
            line.push_str(" This project's own value still applies here.");
        } else {
            exported.push((var.name.as_str(), value));
        }
        lines.push(line);
    }
    if !exported.is_empty() {
        let live = turns::export_to_chat_shell(&session.id, &exported).unwrap_or_else(|error| {
            eprintln!(
                "orx up: chat {} keeps its old environment until its agent restarts: {error:#}",
                session.id
            );
            false
        });
        lines.push(if live && !cfg!(windows) {
            "Your next shell command can use the saved values.".into()
        } else {
            "Your shell can use the saved values when this chat's agent next starts.".into()
        });
        lines.push("Most compute backends get the saved values. Hugging Face Jobs receives only its token and Trackio settings from the saved environment.".into());
    }
    Ok(lines.join("\n"))
}

fn names(variables: &[EnvRequestVar]) -> String {
    variables
        .iter()
        .map(|var| format!("`{}`", var.name))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn parse_variables(args: &Value) -> Result<Vec<EnvRequestVar>> {
    let variables: Vec<EnvRequestVar> = serde_json::from_value(
        args.get("variables").cloned().unwrap_or(Value::Null),
    )
    .map_err(|error| anyhow!("`variables` is a list of {{name, description, …}}: {error}"))?;
    if variables.is_empty() {
        bail!("`variables` needs at least one variable.");
    }
    if variables.len() > MAX_VARIABLES {
        bail!("Ask for at most {MAX_VARIABLES} variables at a time.");
    }
    for (index, var) in variables.iter().enumerate() {
        if variables[..index].iter().any(|seen| seen.name == var.name) {
            bail!("`{}` is listed twice.", var.name);
        }
        if var.saved_to.is_some() {
            bail!("`savedTo` is the user's answer; leave it out.");
        }
    }
    Ok(variables)
}
