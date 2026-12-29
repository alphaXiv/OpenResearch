import type { RunMonitor } from "../../src/runMonitor/types";

export const running: RunMonitor = {
  "runId": "r1",
  "rev": 42,
  "generation": "g1",
  "asOf": 1794446100000,
  "availability": {
    "state": "live",
    "reason": null
  },
  "view": {
    "signals": {
      "loss": {
        "label": "Loss",
        "digits": 2,
        "better": "lower"
      }
    },
    "headline": [
      "loss"
    ],
    "blocks": [
      {
        "chart": [
          "loss"
        ],
        "x": "step"
      }
    ]
  },
  "viewFrom": {
    "experimentId": "e1",
    "markup": "",
    "isDefault": true
  },
  "source": "declared",
  "phases": [
    {
      "name": "train",
      "of": 5000,
      "unit": "steps",
      "priorMs": null,
      "startedAt": 1794444300000,
      "endedAt": null
    }
  ],
  "progress": {
    "phase": 0,
    "done": 1240,
    "segments": [
      {
        "weight": 1,
        "fill": 0.248
      }
    ],
    "whole": 0.248,
    "lastAt": 1794446100000,
    "stallMs": 0
  },
  "x": {
    "name": "step",
    "max": 5000
  },
  "latest": {
    "loss": 2.31
  },
  "series": {
    "loss": [
      [
        1230,
        2.33
      ],
      [
        1240,
        2.31
      ]
    ]
  },
  "seriesRev": 42,
  "parent": null,
  "rows": {},
  "groups": {},
  "media": {},
  "counts": {},
  "estimate": {
    "loMs": 4800000,
    "midMs": 5400000,
    "hiMs": 6000000,
    "at": 1794446100000,
    "pending": false,
    "pastLimitMs": null,
    "floor": false
  },
  "limit": null,
  "cost": null,
  "watch": {
    "state": "on",
    "model": "haiku",
    "looks": [
      {
        "id": "l1",
        "at": 1794445500000,
        "whole": 0.16,
        "said": "new",
        "text": "Loss **2.60**, falling steadily.",
        "template": "Loss **{loss}**, falling steadily.",
        "kind": "ceiling",
        "bindings": { "loss": 2.6 },
        "with": [],
        "stage": null,
        "withheld": [],
        "why": "Loss: new output since the last look"
      }
    ],
    "spentUsd": null,
    "error": null
  },
  "sentence": {
    "template": "Loss **{loss}**, falling steadily.",
    "t": 1794445500000
  },
  "flagId": null,
  "flags": [],
  "revising": false,
  "brief": [],
  "rules": [],
  "statusText": "e1  running  25%  train \u00b7 step 1,240 of 5,000\neta      1h 30m left (1h 20m to 1h 40m)\nsignals  loss 2.31\nwatch    Loss 2.31, falling steadily. (10m ago)",
  "headline": "loss",
  "versus": {
    "step": {},
    "final": {}
  },
  "stageOrder": {"index": 0, "count": 1, "first": 0},
  "logError": null,
  "setup": null
};
