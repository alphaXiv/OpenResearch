# Who watches a run

The OpenResearch server watches every run and catches up when reopened; jobs
keep running while it is closed. No waiting command or live agent session is
needed to keep runs monitored.

A run launched by orx 0.2 that had not finished when this version first started
is marked lost: nothing watches it any more, how it ended is unknown, and its
process may still be running on its machine. Before running the experiment
again, ask the user to look on that machine and stop the run there if it is
still going.

Use `orx exp wake <expId>` to subscribe this chat to a run launched elsewhere.
`orx exp wait` remains available for humans, never to keep an agent waiting.

## Interim results

A run can post an interim result by appending a line to `$ORX_NOTIFY_FILE`
(`>>`) when set; it arrives at most once per run per 10 minutes, with later
lines coalesced.
