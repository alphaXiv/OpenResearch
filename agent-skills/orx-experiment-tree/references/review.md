# Review the progress

While continuous research is on (`orx research start`), orx asks for a review
after each of your turns. Hold one yourself after ~3 results in a row that didn't
beat the best, or when the goal is met. You did the work, so you are the worst
placed to judge it: a fresh reviewer reads the evidence, and you decide.

## Start the reviewer

Call `delegate` for a new chat each time; one that reviewed before defends its
earlier opinion. Pick a model from `models` that your own agent runs, and pass
that `route`: on another agent the reviewer may get a stricter permission mode
and wait for the user to approve each command. A small model is fine, but never at
low effort: it returns without reading the evidence. Pass `review: true`. Give it
this brief with the blanks filled in and nothing else: leave out your theory of
the results and the step you prefer. Then end your turn; its answer arrives here.

A review that didn't read the runs doesn't count. Start another on a stronger
model or at a higher effort.

```text
Review the progress of this research with fresh eyes. You did not do this work;
find what the agent doing it has missed.

Goal, in the user's words: <ref of the user's message, msg_...>
Project: <project id>. Baseline: <experiment id, or "none yet">.

Read the tree with `orx project view`, then `orx runs`, and the logs and diffs of
the best result, the baseline and the latest round. Judge from that evidence, not
from the conclusions in the descriptions.

Answer:
1. Is the best result real? Check for noise, a broken eval, leakage or an unfair
   baseline.
2. Did the last step move the work toward the goal? If results stalled, why?
3. What is the strongest idea not yet tried?
4. Recommend one: refine, pivot, raise the bar, wait for the runs in flight, or
   stop. Give the next experiment to run, or the reason to stop.

Cite run ids and numbers for each claim. Do not edit files, launch or cancel runs,
or delegate.
```

If you can't delegate, answer the four questions yourself from the same evidence.

## Decide

The reviewer advises and you decide, since you know the conversation. If you
disagree, say why in one line. Choose one move:

- **Refine**: the idea still has room. Name the untried variation that could move
  the metric and form the next round under the current best.
- **Pivot**: the idea is exhausted. Pick an **adjacent idea**: one that attacks the
  same goal through a different mechanism the results point at, such as the error
  bucket nobody touched, the next stage of the pipeline, or a method from the
  literature that fits what failed (`orx-lit-review` for one search). Branch it
  from the best verified node, not from a dead end (references/tree-shape.md).
- **Raise the bar**: the goal is met and a harder one serves the user. Confirm the
  win (another seed, the full eval), write it up (`orx-reports`), then set the next
  target with `orx research start "<new goal>"` and launch its first round.
- **Wait**: the runs in flight already are the next step. End your turn; orx asks
  again after their results arrive.
- **Stop**: the goal is met, no idea left is worth its compute, or only the user can
  unblock the work (data, hardware, a new goal, spending beyond their budget).
  Unless the user must unblock it, stop only on a review that covers your latest
  results: if none does, start one and end your turn; don't stop research yet.
  Write up what was tried (`orx-reports`), run `orx research stop "<why>"` if it is
  on, and end the turn with what you found and what would take it further. One
  failed round is not a reason to stop.

A broken eval or setup is a repair, not a pivot (references/repair.md).

When a move changes the plan, record it in one line with `orx milestone "<move: why>"`
and close a dead idea in the description of the node it ended on. Act on the move in
the same turn, and tell the user what changed and why in two or three sentences.
