# Progress lines: fields, several processes, shell scripts, resumed runs

## Fields of an `::orx::` line

`phase` starts a stage with no step, total or unit until a report gives them;
within a stage, omitted fields keep their last value. `step` is completed work
out of `of`; `t` is seconds on any monotonic clock (only differences count);
measures go in `m`; `row` adds a row to that table; `spend` is cumulative
paid-service USD; `plan` is the stage list, as in `plan.json`.

## The Python helper

Vendor the stdlib-only helper and commit it with the code:

```sh
orx skill compute/assets/orx_run.py > orx_run.py
```

Import it so a missing or broken helper never stops the run:

```python
try:
    import orx_run as orx
except Exception:  # no helper: the run goes on and reports nothing
    import sys
    sys.stderr.write("orx_run.py is missing, so this run reports no progress\n")
    class _Off:
        def __getattr__(self, name): return self
        def __call__(self, *args, **kwargs): return self
        def __enter__(self): return self
        def __exit__(self, *exc): return False
    sys.modules["orx_run"] = _Off()
    import orx_run as orx
```

It has two functions, `plan` and `progress`. Everything else is a method of the
reporter `progress()` returns:

```python
orx.plan(["install", {"phase": "train", "of": iterations, "unit": "steps"}, "eval"])
run = orx.progress(total=5000, unit="steps", phase="train")   # names its stage when no shell does
run.step(step, loss=loss, val_loss=val)         # every step; one report a second goes out
with run.phase("eval", total=22, unit="tasks") as p:          # starts the next stage
    for done, task in enumerate(tasks, 1):
        p.row("tasks", task=task, accuracy=score(task))   # one row per finished unit
        p.step(done)                                      # a row alone moves no bar
run.spend(cumulative_usd)                       # cumulative paid-service USD
```

Read the vendored `orx_run.py` before you call it: that short file is the whole API.

Only rank zero reports. The helper takes the rank from `rank=`, else `RANK` or
`SLURM_PROCID`; under a launcher that sets neither, pass `rank=`, or every
process reports and each row counts once per process.

`orx_run.py` flushes a non-finite measure at once, says on stderr when orx will
ignore something it printed (a boolean, a list, a name like `val/loss`), and
never marks a run finished. It never raises into the training: a call it can't
honour (a bad plan, a measure JSON can't hold, a name it doesn't have) is said
once on stderr and dropped. Resume from a checkpoint with
`progress(total=5000, start=3000)`.

## Stages run by a shell script

A shell script names the stages and relays the progress of tools it can't
change; the Python it starts then calls `progress(total=…)` without `phase`:

```sh
report() { printf '::orx:: %s\n' "$1"; }
report '{"phase":"download","step":0,"of":9,"unit":"shards"}'
python download.py | while IFS= read -r line; do
    printf '%s\n' "$line"
    case $line in "Saved shard"*) n=$((n + 1)); report "{\"step\":$n}" ;; esac
done
report '{"phase":"train"}'
PYTHONUNBUFFERED=1 python train.py
```

Without `PYTHONUNBUFFERED=1`, piped output arrives late and in bursts.
