# Result and attention messages

## A result arrives

Follow `orx-experiment-tree` for the experiments affected, including any
related runs that finished in the meantime. Check whether other planned
comparisons still make sense before reusing the freed capacity.

## Attention

Attention messages arrive when monitoring or cancellation needs action.
Inspect `orx exp status <expId>` and tell the user what needs fixing. Cancel
only a run that is broken or no longer wanted.

## Cancellation

**Cancellation pending** means the cancel has been accepted but has not reached
the machine. It will be sent when the machine is reachable again or the launch
is confirmed. **Cancelling…** means the machine is stopping the run.

To stop tracking an unreachable run, use `orx exp abandon <runId>`; double-check
that the actual compute is shut down. The cancel stays pending after Abandon.
