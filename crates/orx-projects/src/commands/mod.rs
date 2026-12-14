pub mod files;
pub mod gate;
pub mod git;
pub mod projects;

#[derive(Clone)]
pub struct Cx {
    pub gates: gate::Gates,
}
