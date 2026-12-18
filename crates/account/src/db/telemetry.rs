use super::schema::telemetry_pending_events;
use super::AccountDb;
use diesel::prelude::*;
use serde_json::Value;
use system::error::Result;

pub fn stage(store: &store::Store, event_id: &str, payload: &Value) -> Result<()> {
    diesel::insert_into(telemetry_pending_events::table)
        .values((
            telemetry_pending_events::event_id.eq(event_id),
            telemetry_pending_events::payload_json.eq(payload),
        ))
        .on_conflict_do_nothing()
        .execute(&mut *store.conn())?;
    Ok(())
}

impl AccountDb<'_> {
    pub fn pending_telemetry(self) -> Result<Vec<(String, Value)>> {
        Ok(telemetry_pending_events::table
            .order(store_sql::rowid(telemetry_pending_events::table))
            .limit(100)
            .select((
                telemetry_pending_events::event_id,
                telemetry_pending_events::payload_json,
            ))
            .load(&mut *self.conn())?)
    }

    pub fn acknowledge_pending_telemetry(self, event_id: &str) -> Result<()> {
        diesel::delete(telemetry_pending_events::table.find(event_id))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn purge_pending_telemetry(self) -> Result<()> {
        let owners = store::owners()?;
        let tx = self.begin_immediate()?;
        diesel::delete(telemetry_pending_events::table).execute(&mut *self.conn())?;
        owners.runs.drop_telemetry_reports(self.0)?;
        owners.turns.suppress_unreported_usage(self.0)?;
        tx.commit()?;
        Ok(())
    }
}
