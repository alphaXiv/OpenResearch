# Who watches a run

The OpenResearch server watches every run and catches up when reopened; jobs
keep running while it is closed. No waiting command or live agent session is
needed to keep runs monitored.

A run launched by orx 0.2 that had not finished when this version first started
is marked lost: nothing watches it any more, and its process may still be
running on its machine. Check there, and run the experiment again if its result
is needed.

For a run launched elsewhere, `orx exp wake <expId>` subscribes this chat
to the result and returns immediately.

## Attention and cancellation

If monitoring or cancellation needs attention, check `orx exp status <expId>`
and tell the researcher what needs fixing. **Cancellation pending** means
the request hasn't reached the machine. **Cancelling…** means the machine
is stopping the run. Both can still incur charges.

`orx exp abandon <runId>` stops tracking an unreachable run. Cancellation
stays pending. Verify separately that the compute has shut down.

## Interim results

A run can post an interim result by appending a line to `$ORX_NOTIFY_FILE`
(`>>`) when set; it arrives at most once per run per 10 minutes, with later
lines coalesced.
