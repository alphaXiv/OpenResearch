use std::path::Path;

pub(crate) fn provider_plan(provider: &str, plan: &str) -> String {
    if plan.starts_with(provider) {
        plan.to_string()
    } else {
        format!("{provider} {plan}")
    }
}

#[derive(Debug)]
pub enum Unanswered {
    Spawn(std::io::Error),
    Closed,
    TimedOut,
}

impl Unanswered {
    pub fn message(self, agent: &str, bin: &Path) -> String {
        match self {
            Unanswered::Spawn(error) if error.kind() == std::io::ErrorKind::NotFound => {
                format!("{agent} isn't installed at {} anymore.", bin.display())
            }
            Unanswered::Spawn(error) => {
                format!("{agent} at {} couldn't start: {error}.", bin.display())
            }
            Unanswered::Closed => format!("{agent} exited without answering."),
            Unanswered::TimedOut => format!("{agent} didn't answer within 15 seconds."),
        }
    }
}

pub fn remaining_percent(used: f64) -> f64 {
    (100.0 - used).clamp(0.0, 100.0)
}
