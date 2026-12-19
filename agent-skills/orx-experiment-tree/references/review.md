# Review the direction

Research doesn't end when a run finishes or an idea fails. A review decides
which way the next round goes; it almost never ends the work. orx asks for one after
a few results or a few hours, and you hold one yourself after ~3 results in a
row that didn't beat the best so far, or when no child in the current round
looks worth launching.

1. Read the tree (`orx project view`) and the descriptions of the nodes the last
   rounds answered (references/notes.md). Find the best verified result and
   compare it with the goal and the baseline.
2. Name why the recent rounds stalled: noise-floor differences, one knob tuned
   past its useful range, a bottleneck the ideas don't touch, a broken eval.
   A broken eval or setup is a repair, not a pivot (references/repair.md).
3. Choose one move:
   - **Refine**: the idea still has room. Name the untried variation that
     could move the metric and form the next round under the current best.
   - **Pivot**: the idea is exhausted. Pick an **adjacent idea**: one that
     attacks the same goal through a different mechanism the results point at,
     such as the error bucket nobody touched, the next stage of the pipeline,
     or a method from the literature that fits what failed (`orx-lit-review`
     for one search). Branch it from the best verified node, not from a
     dead end (references/tree-shape.md).
   - **Raise the bar**: the goal is met. Confirm the win (another seed, the
     full eval), write it up (`orx-reports`), then set the next target: a
     stronger metric, a harder setting, or a cheaper way to the same result.
   - **Stop** (rare): only when every one of these holds. You have pivoted at
     least twice to genuinely different mechanisms, each with verified
     results; they all stall at the same roadblock; and no adjacent idea is
     left that isn't a re-run of one already tried, or the only way past
     needs something the user alone can give (data, hardware, a new goal).
     Write up what was tried (`orx-reports`), then run
     `orx milestone --stop "<roadblock: what was tried>"` and end the turn
     with each direction tried, why it stalled, and what would unblock it.
     orx refuses until it has asked this chat for 3 direction reviews since
     the user last wrote or resumed it (reviews you hold yourself don't
     count); when it does, pivot instead. Never stop because a round
     failed, an idea is exhausted, or you'd rather ask.
4. Unless you stopped, record the move and why in one line with `orx milestone "<move: why>"`,
   and close the dead idea in the description of the node it ended on.
5. Act on it in the same turn: create and launch the next round. Tell the user
   what you changed and why in two or three sentences; never ask whether to
   go on.

When a choice is the user's alone (a new goal, a dataset or hardware the
project doesn't have, spending beyond a budget they gave you), ask it with the
question tool and name the move you're taking meanwhile, then take it.
