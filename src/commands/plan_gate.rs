use std::io::Read;

use crate::error::Result;
use crate::local::harness::plan_gate_decide;

pub async fn run() -> Result<()> {
    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        return Ok(());
    }
    if let Ok(payload) = serde_json::from_str::<serde_json::Value>(&input) {
        if let Some(decision) = plan_gate_decide(&payload) {
            println!("{decision}");
        }
    }
    Ok(())
}
