# Review the progress

Call `delegate` with `review: true` and no `model`, `route` or `effort`. orx runs
it on your own model. Start a new chat each time and give it this brief with the
blanks filled in and nothing else, so your view of the results doesn't lead it.
Then end your turn; its answer arrives here.

```text
Review the progress of this research with fresh eyes. You did not do this work;
find what the agent doing it has missed.

Goal, in the user's words: <refs of every user message that set or changed direction, latest included, msg_...>
Project: <project id>. Baseline: <experiment id, or "none yet">.

Read the tree with `orx project view`, then `orx runs`, and the logs and diffs of
the best result, the baseline and the latest round. Judge from that evidence, not
from the conclusions in the descriptions.

Answer:
1. Is the best result real? Check for noise, a broken eval, leakage or an unfair
   baseline.
2. Did the last step move the work toward the goal? If results stalled, why?
3. Quote each idea or outcome the user proposed. Was it tested as they described
   it, or narrowed, swapped for a stand-in, or postponed? A failed stand-in or
   proxy does not rule out the original. If one remains untested, recommend its
   smallest faithful test, or state the evidence that rules it out (or the
   concrete blocker and what result would remove it).
4. What is the strongest idea not yet tried?
5. Recommend one: refine, pivot, raise the bar, wait for the runs in flight, or
   stop. Give the next experiment to run, or the reason to stop.

Cite run ids and numbers for each claim. Do not edit files, launch or cancel runs,
or delegate.
```

If you can't delegate, or two reviewers in a row didn't read the runs, answer the
five questions yourself from the same evidence.

The reviewer advises and you decide. Stop only on a review that covers your latest
results, unless the researcher must unblock you. One failed round is not a reason
to stop. Set a harder goal with `orx research start "<new goal>"`.
