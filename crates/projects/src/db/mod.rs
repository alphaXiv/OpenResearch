mod env;
mod projects;

pub use projects::*;

#[derive(Clone, Copy)]
pub struct ProjectsDb<'a>(pub &'a store::Store);

impl std::ops::Deref for ProjectsDb<'_> {
    type Target = store::Store;

    fn deref(&self) -> &store::Store {
        self.0
    }
}
