use super::LocalExperiment;
use super::{schema, Store};
use diesel::prelude::*;
use system::error::Result;

impl Store {
    pub fn list_experiments_by_project(&self, project_id: &str) -> Result<Vec<LocalExperiment>> {
        use schema::local_experiments;
        Ok(local_experiments::table
            .filter(local_experiments::project_id.eq(project_id))
            .order(local_experiments::created_at.asc())
            .select(LocalExperiment::as_select())
            .load(&mut *self.conn())?)
    }
}
