mod env;
mod projects;
mod schema;

pub use env::{project_env, ProjectEnvVar};
pub use projects::*;

#[derive(Clone, Copy)]
pub struct ProjectsDb<'a>(pub &'a store::Store);

impl std::ops::Deref for ProjectsDb<'_> {
    type Target = store::Store;

    fn deref(&self) -> &store::Store {
        self.0
    }
}
