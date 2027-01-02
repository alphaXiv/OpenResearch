use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlurmDefaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qos: Option<String>,
}

impl SlurmDefaults {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ComputeTargetId {
    Local,
    Tinker,
    Hf,
    Modal,
    K8s,
    Ssh,
    Slurm,
    Ray,
    Vercel,
    Kaggle,
    OpenResearch,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ComputeDefault {
    #[schemars(with = "ComputeTargetId")]
    pub backend: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flavor: Option<String>,
}
