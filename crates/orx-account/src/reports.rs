use serde_json::Value;

use crate::store::{Cost, TokenUsage, UsageReports};

pub struct Reports;

impl UsageReports for Reports {
    fn enabled(&self) -> bool {
        crate::telemetry::accounting_reports_enabled()
    }

    fn chat_ref(&self, chat_id: &str) -> Option<String> {
        crate::telemetry::chat_ref(chat_id)
    }

    fn event(&self, name: &str, properties: Value) -> Option<(String, Value)> {
        crate::telemetry::pending_event_payload(name, properties)
    }

    fn price(
        &self,
        harness: &str,
        model: &str,
        provider: Option<&str>,
        usage: &TokenUsage,
        one_request: bool,
    ) -> Option<Cost> {
        crate::prices::current()
            .and_then(|list| list.price(harness, model, provider, usage, one_request))
    }
}
