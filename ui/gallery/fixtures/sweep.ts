import type { RunMonitor } from "../../src/runMonitor/types";

export const sweep: RunMonitor = {
  "runId": "r-sweep",
  "rev": 12,
  "generation": "g1",
  "asOf": 1794391832944.406,
  "availability": {
    "state": "live",
    "reason": null
  },
  "view": {
    "signals": {
      "lr": {
        "label": "Learning rate"
      },
      "batch": {
        "label": "Batch"
      },
      "val_loss": {
        "label": "Val loss",
        "digits": 3,
        "better": "lower",
        "pick": "best"
      },
      "tokens_per_s": {
        "label": "Throughput",
        "unit": "tok/s",
        "as": "compact"
      }
    },
    "headline": [
      "val_loss"
    ],
    "blocks": [
      {
        "chart": [
          "val_loss"
        ],
        "from": "configs",
        "x": "lr",
        "by": "batch",
        "xScale": "log"
      },
      {
        "stats": [
          "val_loss",
          "tokens_per_s"
        ]
      },
      {
        "table": "configs",
        "columns": [
          "lr",
          "batch",
          "val_loss",
          "tokens_per_s"
        ]
      }
    ]
  },
  "viewFrom": {
    "experimentId": "e-r-sweep",
    "markup": "<signal name=\"lr\" label=\"Learning rate\" />\n<signal name=\"batch\" label=\"Batch\" />\n<signal name=\"val_loss\" label=\"Val loss\" digits=\"3\" better=\"lower\" pick=\"best\" />\n<signal name=\"tokens_per_s\" label=\"Throughput\" unit=\"tok/s\" as=\"compact\" />\n\n<view headline=\"val_loss\">\n  <chart from=\"configs\" x=\"lr\" y=\"val_loss\" by=\"batch\" x-scale=\"log\" />\n  <stats of=\"val_loss tokens_per_s\" />\n  <table name=\"configs\" columns=\"lr batch val_loss tokens_per_s\" />\n</view>",
    "isDefault": false
  },
  "source": "declared",
  "phases": [
    {
      "name": "sweep",
      "of": 15,
      "unit": "configs",
      "priorMs": null,
      "startedAt": 1794388832944.406,
      "endedAt": null
    }
  ],
  "progress": {
    "phase": 0,
    "done": 14,
    "segments": [
      {
        "weight": 1,
        "fill": 0.9333333333333333
      }
    ],
    "whole": 0.9333333333333333,
    "lastAt": 1794391812944.406,
    "stallMs": null
  },
  "x": {
    "name": "step",
    "max": null
  },
  "latest": {
    "lr": 0.001,
    "batch": 128,
    "val_loss": 2.573,
    "tokens_per_s": 124289
  },
  "series": {},
  "seriesRev": 3,
  "rows": {
    "configs": [
      {
        "lr": 0.0001,
        "batch": 32,
        "val_loss": 2.738,
        "tokens_per_s": 41000
      },
      {
        "lr": 0.0003,
        "batch": 32,
        "val_loss": 2.636,
        "tokens_per_s": 41000
      },
      {
        "lr": 0.001,
        "batch": 32,
        "val_loss": 2.633,
        "tokens_per_s": 41000
      },
      {
        "lr": 0.003,
        "batch": 32,
        "val_loss": 2.731,
        "tokens_per_s": 41000
      },
      {
        "lr": 0.01,
        "batch": 32,
        "val_loss": 2.948,
        "tokens_per_s": 41000
      },
      {
        "lr": 0.0001,
        "batch": 64,
        "val_loss": 2.8,
        "tokens_per_s": 71385
      },
      {
        "lr": 0.0003,
        "batch": 64,
        "val_loss": 2.647,
        "tokens_per_s": 71385
      },
      {
        "lr": 0.001,
        "batch": 64,
        "val_loss": 2.59,
        "tokens_per_s": 71385
      },
      {
        "lr": 0.003,
        "batch": 64,
        "val_loss": 2.638,
        "tokens_per_s": 71385
      },
      {
        "lr": 0.01,
        "batch": 64,
        "val_loss": 2.8,
        "tokens_per_s": 71385
      },
      {
        "lr": 0.0001,
        "batch": 128,
        "val_loss": 2.888,
        "tokens_per_s": 124289
      },
      {
        "lr": 0.0003,
        "batch": 128,
        "val_loss": 2.685,
        "tokens_per_s": 124289
      },
      {
        "lr": 0.01,
        "batch": 128,
        "val_loss": "NaN",
        "tokens_per_s": 124289
      },
      {
        "lr": 0.001,
        "batch": 128,
        "val_loss": 2.573,
        "tokens_per_s": 124289
      }
    ]
  },
  "groups": {},
  "media": {},
  "parent": null,
  "headline": "val_loss",
  "versus": {
    "step": {},
    "final": {}
  },
  "counts": {},
  "estimate": {
    "loMs": 3787949,
    "midMs": 4128920,
    "hiMs": 4469892,
    "at": 1794391832944.406,
    "pending": false,
    "pastLimitMs": null,
    "floor": false
  },
  "limit": null,
  "cost": {
    "soFar": 1.89,
    "projected": 4.07,
    "spend": null,
    "budget": null
  },
  "watch": {
    "state": "off",
    "model": null,
    "looks": [],
    "spentUsd": null,
    "error": null
  },
  "sentence": null,
  "flagId": null,
  "flags": [],
  "revising": false,
  "rules": [],
  "statusText": "lr-batch-sweep  running  93%  14 of 15 configs",
  "best": {
    "val_loss": 2.573
  },
  "stageOrder": {"index": 0, "count": 1, "first": 0},
  "brief": [],
  "logError": null,
  "setup": null
};
