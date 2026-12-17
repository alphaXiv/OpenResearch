# Did the run answer the question?

A missing dependency or a broken evaluation usually leaves a new node
unanswered. Confirm the cause in the log. Fix the branch, check the fix and
relaunch the same experiment. If several runs hit the same problem, resolve
the shared cause before spending more compute. Ask for help when the fix
requires access or a decision you lack.

A valid regression is evidence. Even a failure can answer the question.
Running out of memory matters if you're testing whether a model fits on a
device. Record the measured limit and the conditions under which it failed.

Once any run has answered a node, preserve its code even if a later attempt
crashes. Put further changes on a child. If an earlier comparison proves
invalid, explain why in the description so it won't be reused as evidence.
