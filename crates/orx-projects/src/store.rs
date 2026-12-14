use crate::error::Result;
pub use orx_store::*;

pub trait ProjectStoreExt: Sized {
    fn open() -> Result<Self>;
}

impl ProjectStoreExt for Store {
    fn open() -> Result<Self> {
        Store::open_with(require_imported)
    }
}
