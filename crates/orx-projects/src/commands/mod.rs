pub mod files;
pub mod gate;

#[derive(Clone)]
pub struct Cx {
    pub gates: gate::Gates,
}
