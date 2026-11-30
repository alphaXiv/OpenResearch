//! Typed readers over the JSON the watcher stores and exchanges with its model.

use super::super::view::doc::{fields, Sentence, Summary};

fields!(Gap {
    min_gap_s: "minGapS",
    max_gap_s: "maxGapS"
});
fields!(Catalog {
    harnesses: "harnesses"
});
fields!(Harness {
    id: "id",
    catalog_pending: "catalogPending",
    agent_ready: "agentReady",
    models: "models"
});
fields!(Model {
    id: "id",
    display_name: "displayName",
    resolved_model: "resolvedModel"
});
fields!(EventBody {
    flag_id: "flagId",
    c: "c",
    text: "text",
    evidence: "evidence",
    id: "id",
    look_id: "lookId",
    by: "by",
    reason: "reason",
    template: "template"
});
fields!(Evidence {
    byte_from: "byteFrom",
    byte_to: "byteTo",
    lines: "lines"
});
fields!(Noted { evidence: "evidence" => Evidence, said: "said" });
fields!(Cursor {
    ident: "ident",
    to: "to",
    families: "families",
    withheld: "withheld",
    head_shown: "headShown",
    omitted: "omitted"
});
fields!(Basis {
    signals: "signals",
    parent: "parent",
    counts: "counts",
    rows: "rows",
    ended: "ended",
    stage: "stage",
    pace: "pace",
    points: "points",
    setup: "setup",
    bindings: "bindings"
});
fields!(WatchStatus { model: "model", looks: "looks", sentence: "sentence" => Sentence, state: "state", why: "why", error: "error" => Failure, with: "with" => With });
fields!(With {
    others: "others",
    at: "at",
    summary: "summary",
    look: "look"
});
fields!(Failure { message: "message" });
fields!(Published { published: "published" => Publication });
fields!(Publication { summary: "summary" => Summary });
fields!(DigestRun {
    key: "key",
    signals: "signals"
});
fields!(DigestSignal {
    points: "points",
    better: "better"
});
fields!(RunAnswer {
    line: "line",
    status: "status"
});
fields!(Span {
    from: "from",
    to: "to"
});
fields!(Given {
    read: "read",
    condense: "condense"
});
fields!(Inputs {
    report: "report",
    runs: "runs"
});
fields!(Charted {
    run: "run",
    figure: "figure"
});
fields!(DigestBody { runs: "runs" });
