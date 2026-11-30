//! Typed readers over the JSON the monitor publishes and the view compiles. Each key is spelled
//! once, here; an absent key still reads as `Null`, as indexing did.

use serde_json::Value;

pub(in crate::engine) static NULL: Value = Value::Null;

macro_rules! fields {
    ($name:ident { $($field:ident: $key:literal $(=> $child:ident)?),* $(,)? }) => {
        #[derive(Clone, Copy)]
        pub(in crate::engine) struct $name<'a>(pub(in crate::engine) &'a serde_json::Value);
        impl<'a> $name<'a> {
            $($crate::engine::view::doc::fields!(@field $field $key $($child)?);)*
        }
    };
    (@field $field:ident $key:literal) => {
        pub(in crate::engine) fn $field(self) -> &'a serde_json::Value {
            self.0.get($key).unwrap_or(&$crate::engine::view::doc::NULL)
        }
    };
    (@field $field:ident $key:literal $child:ident) => {
        pub(in crate::engine) fn $field(self) -> $child<'a> {
            $child(self.0.get($key).unwrap_or(&$crate::engine::view::doc::NULL))
        }
    };
}
pub(in crate::engine) use fields;

fields!(Monitor { view: "view" => Tree, best: "best", latest: "latest", availability: "availability" => Availability, as_of: "asOf", stage_order: "stageOrder" => StageOrder, setup: "setup", versus: "versus" => Versus, flags: "flags", progress: "progress" => Progress, phases: "phases", x: "x" => Axis, rows: "rows", headline: "headline", media: "media", groups: "groups", parent: "parent" => Monitor, series: "series", generation: "generation", pace: "pace" => Pace, counts: "counts", estimate: "estimate" => Estimate, log_error: "logError", run_id: "runId" });
fields!(Availability {
    state: "state",
    reason: "reason"
});
fields!(StageOrder {
    first: "first",
    index: "index",
    count: "count"
});
fields!(Versus { step: "step" });
fields!(Progress {
    phase: "phase",
    done: "done",
    stall_ms: "stallMs"
});
fields!(Axis {
    name: "name",
    max: "max"
});
fields!(Pace {
    times: "times",
    than: "than"
});
fields!(Estimate {
    mid_ms: "midMs",
    lo_ms: "loMs",
    hi_ms: "hiMs",
    pending: "pending",
    floor: "floor",
    at: "at",
    untimed: "untimed"
});
fields!(Summary { stage: "stage" => Stage, estimate: "estimate" => Estimate, limit_ends_at: "limitEndsAt", bindings: "bindings", sentence: "sentence" => Sentence, whole: "whole", flag: "flag" => Flag, signals: "signals", tone: "tone" });
fields!(Stage {
    name: "name",
    done: "done",
    of: "of",
    unit: "unit",
    started_at: "startedAt",
    ended_at: "endedAt",
    planned: "planned"
});
fields!(Sentence {
    template: "template",
    t: "t"
});
fields!(Flag {
    state: "state",
    text: "text",
    id: "id",
    template: "template"
});
fields!(Tree {
    signals: "signals",
    headline: "headline",
    blocks: "blocks"
});
fields!(Block {
    series: "series",
    media: "media",
    from: "from",
    x: "x",
    chart: "chart",
    mark: "mark",
    phase: "phase",
    by: "by",
    x_scale: "xScale",
    y_scale: "yScale",
    ghost: "ghost",
    last: "last",
    table: "table",
    text: "text",
    cells: "cells",
    bars: "bars",
    x_range: "xRange",
    stats: "stats",
    vs: "vs"
});
fields!(Series {
    x: "x",
    y: "y",
    ghost: "ghost"
});
fields!(Spec {
    unit: "unit",
    label: "label",
    vs: "vs",
    smooth: "smooth",
    better: "better",
    pick: "pick",
    labels: "labels",
    digits: "digits"
});
fields!(Vs {
    parent: "parent",
    step: "step",
    d: "d",
    flat: "flat",
    mag: "mag",
    good: "good"
});
fields!(Kept {
    x: "x",
    d: "d",
    far: "far"
});
fields!(Group {
    key: "key",
    ok: "ok",
    n: "n"
});
fields!(Settings {
    view: "view",
    watch: "watch",
    brief: "brief",
    patterns: "patterns"
});
fields!(Row { outcome: "outcome" });
