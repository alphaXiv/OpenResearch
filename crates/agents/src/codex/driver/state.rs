use crate::contract::Report;
use crate::shared::Turn;

pub(super) enum TurnEnd {
    Done { interrupted: bool },
    Failed(String),
}

impl Turn<'_> {
    pub(super) fn mark_native_retry_exhausted(&mut self) {
        self.sink.report(Report::NativeRetryExhausted);
    }
}
