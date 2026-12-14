use super::*;
use command::{Command, Cx};
use schemars::JsonSchema;

type Answer<T> = std::result::Result<T, ApiError>;

pub(super) struct ComputeBackends;

#[derive(Serialize, JsonSchema)]
pub(super) struct BackendList {
    backends: Vec<compute::api::Capabilities>,
}

impl Command for ComputeBackends {
    const NAME: &'static str = "compute.backends";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/compute/backends";
    type Path = ();
    type Input = ();
    type Output = BackendList;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(_: Cx, (): (), (): ()) -> Answer<BackendList> {
        Ok(BackendList {
            backends: compute::capabilities(),
        })
    }
}
