use super::schema;
use super::AccountDb;
use diesel::prelude::*;
use system::error::Result;

impl AccountDb<'_> {
    pub fn dismiss_announcement(self, id: &str) -> Result<()> {
        use schema::dismissed_announcements;
        diesel::insert_or_ignore_into(dismissed_announcements::table)
            .values(dismissed_announcements::id.eq(id))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn announcement_dismissed(self, id: &str) -> Result<bool> {
        use schema::dismissed_announcements;
        Ok(
            diesel::select(diesel::dsl::exists(dismissed_announcements::table.find(id)))
                .get_result(&mut *self.conn())?,
        )
    }
}
