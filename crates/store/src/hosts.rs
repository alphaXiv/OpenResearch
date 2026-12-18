use diesel::prelude::*;
use diesel::upsert::excluded;
use serde::{Deserialize, Serialize};

use super::{schema, Store};
use system::error::{Context, Result};
use system::now_ms;

pub const SOURCE_IDLE_MINUTES: i64 = 60;

const SOURCE_SWEEP_DELAY_MS: i64 = (SOURCE_IDLE_MINUTES + 1) * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostClass {
    Key,
    Interactive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Idle,
    Connecting,
    Live,
    Backoff,
    NeedsAuth,
}

impl Status {
    pub fn severity(&self) -> u8 {
        match self {
            Status::Idle => 0,
            Status::Live => 1,
            Status::Connecting => 2,
            Status::Backoff => 3,
            Status::NeedsAuth => 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostState {
    pub status: Status,
    pub failures: usize,
    pub next_retry_ms: Option<i64>,
    pub since_ms: i64,
    pub last_live_ms: Option<i64>,
    pub cause: Option<String>,
}

impl Default for HostState {
    fn default() -> Self {
        Self {
            status: Status::Idle,
            failures: 0,
            next_retry_ms: None,
            since_ms: 0,
            last_live_ms: None,
            cause: None,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthState {
    pub blocked: Option<(i64, String)>,
    pub class: Option<HostClass>,
    pub route: Option<String>,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshHostTest {
    #[serde(skip_serializing)]
    #[schemars(skip)]
    pub host: String,
    pub reachable: bool,
    pub tools_found: bool,
    pub missing_tools: Vec<String>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub error: Option<String>,
    pub tested_at: i64,
}

impl Store {
    pub fn schedule_source_sweep(&self, host: &str, root: Option<&str>) -> Result<()> {
        use schema::host_roots;
        let due_at = now_ms() + SOURCE_SWEEP_DELAY_MS;
        let tx = self.begin_immediate()?;
        self.ensure_host(host)?;
        diesel::insert_into(host_roots::table)
            .values((
                host_roots::alias.eq(host),
                host_roots::root.eq(root.unwrap_or_default()),
                host_roots::sweep_due_at.eq(due_at),
            ))
            .on_conflict((host_roots::alias, host_roots::root))
            .do_update()
            .set(host_roots::sweep_due_at.eq(excluded(host_roots::sweep_due_at)))
            .execute(&mut *self.conn())?;
        tx.commit()
    }

    pub fn due_source_sweeps(&self) -> Result<Vec<(String, Option<String>)>> {
        use schema::host_roots;
        Ok(host_roots::table
            .filter(host_roots::sweep_due_at.le(now_ms()))
            .select((host_roots::alias, host_roots::root))
            .load::<(String, String)>(&mut *self.conn())?
            .into_iter()
            .map(|(host, root)| (host, Some(root).filter(|root| !root.is_empty())))
            .collect())
    }

    pub fn finish_source_sweep(&self, host: &str, root: Option<&str>) -> Result<()> {
        use schema::host_roots;
        let tx = self.begin_immediate()?;
        diesel::update(host_roots::table.find((host, root.unwrap_or_default())))
            .set(host_roots::sweep_due_at.eq(None::<i64>))
            .execute(&mut *self.conn())?;
        self.prune_host(host)?;
        tx.commit()
    }

    pub fn save_host_test(&self, t: &SshHostTest) -> Result<()> {
        use schema::hosts as h;
        diesel::insert_into(h::table)
            .values((
                h::alias.eq(&t.host),
                h::reachable.eq(t.reachable),
                h::tools_found.eq(t.tools_found),
                h::missing_tools.eq(serde_json::to_value(&t.missing_tools)?),
                h::test_error.eq(t.error.as_deref()),
                h::tested_at.eq(t.tested_at),
            ))
            .on_conflict(h::alias)
            .do_update()
            .set((
                h::reachable.eq(excluded(h::reachable)),
                h::tools_found.eq(excluded(h::tools_found)),
                h::missing_tools.eq(excluded(h::missing_tools)),
                h::test_error.eq(excluded(h::test_error)),
                h::tested_at.eq(excluded(h::tested_at)),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn host_tests(&self) -> Result<Vec<SshHostTest>> {
        use schema::hosts as h;
        let rows: Vec<(String, bool, bool, serde_json::Value, Option<String>, i64)> = h::table
            .filter(h::tested_at.is_not_null())
            .select((
                h::alias,
                h::reachable.assume_not_null(),
                h::tools_found.assume_not_null(),
                h::missing_tools.assume_not_null(),
                h::test_error,
                h::tested_at.assume_not_null(),
            ))
            .load(&mut *self.conn())?;
        rows.into_iter()
            .map(
                |(host, reachable, tools_found, missing_tools, error, tested_at)| {
                    Ok(SshHostTest {
                        missing_tools: serde_json::from_value(missing_tools).with_context(
                            || format!("read the missing tools of the SSH test of {host}"),
                        )?,
                        host,
                        reachable,
                        tools_found,
                        error,
                        tested_at,
                    })
                },
            )
            .collect()
    }

    pub fn host_auth(&self, alias: &str) -> Result<AuthState> {
        use schema::hosts as h;
        let auth: Option<Option<serde_json::Value>> = h::table
            .find(alias)
            .select(h::auth)
            .first(&mut *self.conn())
            .optional()?;
        Ok(auth
            .flatten()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default())
    }

    pub fn save_host_auth(&self, alias: &str, state: &AuthState) -> Result<()> {
        use schema::hosts as h;
        diesel::insert_into(h::table)
            .values((h::alias.eq(alias), h::auth.eq(serde_json::to_value(state)?)))
            .on_conflict(h::alias)
            .do_update()
            .set(h::auth.eq(excluded(h::auth)))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    fn ensure_host(&self, alias: &str) -> Result<()> {
        use schema::hosts as h;
        diesel::insert_into(h::table)
            .values(h::alias.eq(alias))
            .on_conflict_do_nothing()
            .execute(&mut *self.conn())?;
        Ok(())
    }

    fn prune_host(&self, alias: &str) -> Result<()> {
        use schema::{host_roots as r, hosts as h};
        let roots = r::table.filter(r::alias.eq(alias));
        diesel::delete(
            roots
                .filter(r::state.is_null())
                .filter(r::sweep_due_at.is_null()),
        )
        .execute(&mut *self.conn())?;
        diesel::delete(
            h::table
                .find(alias)
                .filter(h::auth.is_null())
                .filter(h::tested_at.is_null())
                .filter(diesel::dsl::not(diesel::dsl::exists(roots))),
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn host_roots(&self) -> Result<Vec<(String, String, HostState)>> {
        use schema::{host_roots as r, hosts as h};
        let rows: Vec<(String, String, serde_json::Value, Option<serde_json::Value>)> = r::table
            .inner_join(h::table)
            .filter(r::state.is_not_null())
            .order((r::alias, r::root))
            .select((r::alias, r::root, r::state.assume_not_null(), h::auth))
            .load(&mut *self.conn())?;
        rows.into_iter()
            .map(|(alias, root, state, auth)| {
                let mut state: HostState = serde_json::from_value(state)?;
                let auth: Option<AuthState> = auth.map(serde_json::from_value).transpose()?;
                if let Some((since, cause)) = auth.and_then(|auth| auth.blocked) {
                    state.status = Status::NeedsAuth;
                    state.since_ms = since;
                    state.cause = Some(cause);
                    state.next_retry_ms = None;
                }
                Ok((alias, root, state))
            })
            .collect()
    }

    pub fn host_root(&self, alias: &str, root: &str) -> Result<Option<HostState>> {
        use schema::host_roots as r;
        let state: Option<Option<serde_json::Value>> = r::table
            .find((alias, root))
            .select(r::state)
            .first(&mut *self.conn())
            .optional()?;
        Ok(state.flatten().map(serde_json::from_value).transpose()?)
    }

    pub fn save_host_root(&self, alias: &str, root: &str, state: &HostState) -> Result<()> {
        use schema::host_roots as r;
        let mut state = state.clone();
        if state.status == Status::NeedsAuth {
            state.status = Status::Idle;
            state.cause = None;
        }
        let state = serde_json::to_value(state)?;
        let tx = self.begin_immediate()?;
        self.ensure_host(alias)?;
        diesel::insert_into(r::table)
            .values((r::alias.eq(alias), r::root.eq(root), r::state.eq(state)))
            .on_conflict((r::alias, r::root))
            .do_update()
            .set(r::state.eq(excluded(r::state)))
            .execute(&mut *self.conn())?;
        tx.commit()
    }

    pub fn forget_host_state(&self, alias: &str) -> Result<()> {
        use schema::{host_roots as r, hosts as h};
        let tx = self.begin_immediate()?;
        diesel::update(r::table.filter(r::alias.eq(alias)))
            .set(r::state.eq(None::<serde_json::Value>))
            .execute(&mut *self.conn())?;
        diesel::update(h::table.find(alias))
            .set(h::auth.eq(None::<serde_json::Value>))
            .execute(&mut *self.conn())?;
        self.prune_host(alias)?;
        tx.commit()
    }
}
