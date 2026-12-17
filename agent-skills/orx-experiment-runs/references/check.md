# Diagnosing missing measurements

`orx exp view check <runId>` names missing reports, unmatched patterns and
disagreements with the plan. With patterns, given or saved, it folds the real
log; without, it reads what collection last saved, which can trail the log for
a run's first seconds.

`orx exp view show <runId>` describes the collected stage and plan, watcher and
flag, time left, charts and parent ghosts, stats, and names or patterns not
reported yet. It reads the card's stored data, not the user's screen.

OpenResearch also checks reporting as the run starts and sends at most one
warning about missing patterns, headline or chart data, or stage totals. An
unknown install or download total can be expected. If an important measure
is missing, check when it should appear and inspect `orx logs <runId>`.
For a live run, the collected data may still be catching up.

## When a code change is needed

If the log contains the measurement, a pattern can recover it while the run
continues. If the run can still answer the question, save changes to the
reporting code for the next experiment. Only consider stopping for missing
data when the run can no longer answer the question. Check the cost of
restarting and the remaining budget first.
