use super::AccountDb;
use diesel::dsl::sql;
use diesel::prelude::*;
use diesel::sql_types::BigInt;
use serde_json::Value;
use store::schema::{chat_usage_executions, telemetry_pending_events};
use system::error::Result;

impl AccountDb<'_> {
    pub fn pending_telemetry(self) -> Result<Vec<(String, Value)>> {
        Ok(telemetry_pending_events::table
            .order(sql::<BigInt>("rowid"))
            .limit(100)
            .select((
                telemetry_pending_events::event_id,
                telemetry_pending_events::payload_json,
            ))
            .load(&mut *self.conn())?)
    }

    pub fn stage_telemetry(self, event_id: &str, payload: &Value) -> Result<()> {
        diesel::insert_into(telemetry_pending_events::table)
            .values((
                telemetry_pending_events::event_id.eq(event_id),
                telemetry_pending_events::payload_json.eq(payload),
            ))
            .on_conflict_do_nothing()
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn acknowledge_pending_telemetry(self, event_id: &str) -> Result<()> {
        diesel::delete(telemetry_pending_events::table.find(event_id))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn purge_pending_telemetry(self) -> Result<()> {
        use store::schema::runs;
        let tx = self.begin_immediate()?;
        diesel::delete(telemetry_pending_events::table).execute(&mut *self.conn())?;
        diesel::update(runs::table.filter(runs::telemetry_report.is_not_null()))
            .set(runs::telemetry_report.eq(None::<Value>))
            .execute(&mut *self.conn())?;
        diesel::update(
            chat_usage_executions::table.filter(chat_usage_executions::outcome.is_null()),
        )
        .set(chat_usage_executions::suppressed.eq(true))
        .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }
}
