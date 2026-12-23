---
name: orx-swarm
description: "Plan, configure, and propose a multi-agent Research Swarm. Use whenever the user asks for a swarm, runs /swarm, or wants parallel experimentation."
---

# Research Swarm

A Research Swarm launches a coordinated team of agents, each in its own Git
worktree, sharing a live board where they claim distinct hypotheses, run
experiments in parallel, and review each other's finished runs across labs. Once
the user launches the swarm, this chat compacts its planning context and boots a
fresh **Director** session loaded with `orx-swarm-director` to run the live
swarm autonomously.

## Ask before you prepare

Preparing a swarm reads the tree, may build and commit a baseline harness, and
checks models and compute. Unless the user asked for a swarm or ran `/swarm`,
first ask whether they want one, and do none of the preparation below until
they say yes. Ask with your question tool, which shows the user a card (if you
have none, ask in one message and end your turn). Say what makes a swarm worth
it for this work, say that nothing starts until they click **Start swarm**, and
offer **Set up a swarm** and **Keep going here**.

On **Keep going here**, carry on with the tree yourself and do not offer again
unless the user raises it or the work changes materially.

## Before calling `propose_swarm`

1. **Ground in the project.** Read the experiment tree (`orx project view`),
   current baseline metrics, recent runs, and known dead ends so the swarm does
   not repeat wasted work.
2. **Make the baseline runnable.** If a fast evaluation harness, smoke test, or
   guardrail check is missing or broken, build, verify, and commit it first so
   every swarm worktree inherits a clean starting point.
3. **Check models and compute.**
   - Call the `models` MCP tool to see the exact versioned models ready on this
     machine. Never invent or guess a model ID.
   - Run `orx compute status --json` to see configured compute backends and
     defaults. If compute is missing or the user asks for help linking a cluster
     or cloud provider, load `orx-compute` and help set it up first.
   - If the user has not given a clear research goal or metric yet, ask one
     concise clarifying question before proposing, or propose a crisp draft they
     can refine.

## Choosing the agent roster

Design the roster for the user's goal, budget, and available providers:

- **Mix model labs whenever available.** Cross-lab peer review catches
  blindspots, confounds, and eval bugs that homogeneous teams miss.
- **Play to each model family's strengths** (using only models `models` lists):
  - **Gemini / Neon**: strong at creative exploration, paradigm swings, and
    non-obvious hypotheses.
  - **Claude frontier** (Opus, Fable, Sonnet): strong at disciplined execution,
    deep diagnostics, and structured ablations.
  - **Codex / GPT frontier** (GPT, Sol): strong at cross-lab audits,
    verification, and rigorous code/evaluation review.
  - **DeepSeek** (when ready): strong cost-effective experimenter and coding
    explorer.
  - **Small / fast models** (Haiku, Luna, Flash, Mini): strong at rapid screens,
    high-throughput checks, peer reviews, and keeping GPUs saturated at low
    token spend. If the user wants low token spend while saturating GPUs, anchor
    the swarm with 1–2 frontier models and fill the remaining slots with small
    models.
- **Prefer native subscriptions over aggregators.** Always omit `route` unless
  you intentionally need a specific provider — OpenResearch automatically ranks
  native subscriptions (`claude-code`, `codex`, `antigravity`, `cursor`) ahead
  of proxy aggregators such as `openrouter`. Never pick `openrouter` for a lab
  the user already has natively.
- **Size the roster to keep compute saturated.** For `N` concurrent compute
  slots (`maxConcurrentRuns`), target roughly
  `min(24, N + clamp(round(0.5 * N), 2, 6))` total agents (`1× → 3`, `2× → 4`,
  `4× → 6`, `8× → 12`, `12× → 18`) so jobs stay queued while peers analyze logs,
  review runs, and prepare commits. Scale up or down when the user asks.
- **Explain each model's role.** Give every entry in `agents` a short `role`
  phrased as `"Tends to be good at …"` (for example,
  `"Tends to be good at creative swings & new hypotheses"`,
  `"Tends to be good at deep execution & ablations"`,
  `"Tends to be good at cross-lab review & audits"`, or
  `"Tends to be good at fast screens & GPU saturation"`).

## Proposing and editing the card

Call `propose_swarm` with the complete configuration: `title`, `goal` (clear
primary metric, baseline, and guardrails), `kickoffNotes` (baseline commit,
evaluation command/protocol, suggested disjoint starting lanes, and ruled-out
dead ends), `agents`, `computeBackend`, `maxConcurrentRuns`, `timeLimitMinutes`,
`spendLimitUsd`, `computeSpendLimitUsd`, `autoPostRuns`, and `assignReviewers`.
`spendLimitUsd` caps what agents spend on tokens; agents signed in with a
subscription don't count toward it. `computeSpendLimitUsd` caps runs on
metered backends (Modal, Hugging Face Jobs, OpenResearch Cloud). Pass `null` for
no limit.

- **Editing an open card:** Calling `propose_swarm` again while a card is open
  in this chat **edits and replaces that same card in place** — it never creates
  a second card. You can update **every** field on the card this way (title,
  goal, kickoff notes, agent roster, counts, efforts, roles, compute backend,
  concurrency, time limit, spend limits, and reviewer/auto-post flags). Any
  omitted field keeps its current value on the open card; pass the full `agents`
  array whenever changing the roster.
- After calling `propose_swarm`, briefly summarize why you chose this roster and
  settings, and let the user know they can click **Start swarm** or ask you to
  adjust anything on the card.
