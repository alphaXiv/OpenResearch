use agents_contract::Report;
use agents_shared::Turn;

pub(super) enum TurnEnd {
    Done { interrupted: bool },
    Failed(String),
}

pub(super) fn mark_native_retry_exhausted(ctx: &mut Turn<'_>) {
    ctx.sink.report(Report::NativeRetryExhausted);
}
