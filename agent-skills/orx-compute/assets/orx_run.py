"""Advisory run signals. Vendor with `orx skill compute/assets/orx_run.py`.

Nothing here can stop the run it reports on: a wrong call or a failure inside the helper is said
once on stderr and the run goes on. ORX_RUN_STRICT=1 raises instead.
"""

import atexit
import functools
import json
import math
import numbers
import os
import sys
import threading
import time


_lock = threading.RLock()
# One clock per process, from its first progress(), so `t` restarts at zero only in a new process.
_origin = None
_warned = set()
_NAMED = "a name is letters, digits and _, at most 64, not starting with a digit"
_STRICT = os.environ.get("ORX_RUN_STRICT", "").strip() not in ("", "0")


def _say(message, key=None):
    """Says `message` once on stderr. It never raises: it runs inside the user's training."""
    try:
        key = message if key is None else key
        if key not in _warned:
            _warned.add(key)
            sys.stderr.write(f"orx_run: {message}\n")
            sys.stderr.flush()
    except Exception:
        pass


def _warn(problems):
    """Says once each thing the run prints that orx will ignore."""
    try:
        for problem in problems:
            _say(f"orx ignores {problem}")
    except Exception:
        pass


def _refuse(error):
    """Drops a call orx_run can't honour, saying why; under ORX_RUN_STRICT it raises `error`."""
    if _STRICT:
        raise error
    _say(f"{error}. The run goes on without it.")


class _Off:
    """What a call that could not run returns: every use of it does nothing."""

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        return self

    def __call__(self, *args, **kwargs):
        return self

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return False


_OFF = _Off()


def _guarded(function):
    """A public entry point: a failure inside it is said once, and the run goes on."""

    @functools.wraps(function)
    def call(*args, **kwargs):
        try:
            return function(*args, **kwargs)
        except Exception as error:
            if _STRICT:
                raise
            _say(f"{function.__qualname__}() failed, so it reported nothing: "
                 f"{type(error).__name__}: {error}",
                 key=(function.__qualname__, type(error).__name__))
            return None if function.__name__ == "__init__" else _OFF

    return call


def _missing(owner, name, hint):
    if name.startswith("__"):
        raise AttributeError(name)
    message = f"{owner}.{name} does not exist; {hint}"
    if _STRICT:
        raise AttributeError(message)
    _say(f"{message}. This call does nothing.")
    return _OFF


def __getattr__(name):
    if name == "phase":
        hint = "start a stage with orx_run.progress(phase=...), or run.phase(...) on a reporter"
    elif name in _METHODS:
        hint = f"it is a reporter's: run = orx_run.progress(...), then run.{name}(...)"
    else:
        hint = "orx_run has plan(...) and progress(...)"
    return _missing("orx_run", name, hint)


def _shown(value):
    text = repr(value)
    return text if len(text) <= 40 else text[:39] + "…"


def _identifier(name):
    return (isinstance(name, str) and 0 < len(name) <= 64 and name.isascii()
            and (name[0].isalpha() or name[0] == "_")
            and all(c.isalnum() or c == "_" for c in name))


def _stage_problems(name, total, unit):
    """What a stage report or plan entry holds that the reader drops, each as (what, rule)."""
    if name is not None and not (isinstance(name, str) and 0 < len(name.encode()) <= 128):
        yield f"the stage name {_shown(name)}", "a stage name is 1 to 128 bytes"
    if total is not None and not (isinstance(total, numbers.Real) and not isinstance(total, bool)
                                  and math.isfinite(total) and total > 0):
        yield f"the total {_shown(total)}", "a total is a number above 0"
    if unit is not None and not (isinstance(unit, str) and len(unit.encode()) <= 64):
        yield f"the unit {_shown(unit)}", "a unit is text of at most 64 bytes"


def _cells(name, cells):
    if name is not None and not _identifier(name):
        yield f"the table {_shown(name)}: {_NAMED}"
    for key, value in cells.items():
        if not _identifier(key):
            yield f"{_shown(key)}: {_NAMED}"
        elif isinstance(value, bool):
            yield f"{key}={value}: report 1 or 0"
        elif isinstance(value, str) and len(value.encode()) > 1024:
            yield f"{key}: its text is over 1024 bytes"
        elif not isinstance(value, (int, float, str, type(None))):
            yield f"{key}, a {type(value).__name__}: report a number or text"


def _stage(total, unit):
    """A stage's total and unit, leaving out each one not given so the phase keeps what it has."""
    return {key: value for key, value in (("of", total), ("unit", unit)) if value is not None}


@_guarded
def plan(stages, rank=None):
    """Declares every stage the run goes through, in order, replacing any plan declared before.

    Each stage is a name, or a dict with "phase" and optionally "of" and "unit":
    plan(["install", {"phase": "train", "of": 5000, "unit": "steps"}, "eval"]).
    A stage that runs again is listed again where it recurs, never twice in a row.
    """
    if isinstance(stages, str):
        return _refuse(ValueError(f"plan() dropped its plan: it takes a list of stages, "
                                  f"got the text {_shown(stages)}"))
    listed = []
    for stage in stages:
        stage = {"phase": stage} if isinstance(stage, str) else dict(stage)
        name = stage.get("phase")
        if not isinstance(name, str) or not name:
            return _refuse(ValueError(f"plan() dropped its plan: each stage needs a phase name, "
                                      f"got {_shown(stage)}"))
        if listed and listed[-1]["phase"] == name:
            return _refuse(ValueError(f"plan() dropped its plan: {name!r} is listed twice in a row; "
                                      "list it again only after another stage"))
        listed.append(stage)

    def problems():
        if len(listed) > 64:
            yield f"the whole plan: it lists {len(listed)} stages, at most 64"
        for stage in listed:
            for what, rule in _stage_problems(stage["phase"], stage.get("of"), stage.get("unit")):
                yield f"the whole plan for {what}: {rule}"

    if rank is None:
        rank = int(os.environ.get("RANK") or os.environ.get("SLURM_PROCID") or "0")
    if rank == 0:
        _warn(problems())
        with _lock:
            sys.stdout.write("::orx:: " + json.dumps({"plan": listed}, separators=(",", ":")) + "\n")
            sys.stdout.flush()


class progress:
    # A reporter whose construction failed still answers every call, by reporting nothing.
    _enabled = False
    _interval = 1.0
    _pending = None
    _last = 0.0
    _lock = _lock

    @_guarded
    def __init__(self, total=None, unit=None, rank=None, interval=1.0, start=0, phase=None):
        if rank is None:
            rank = int(os.environ.get("RANK") or os.environ.get("SLURM_PROCID") or "0")
        self._enabled = rank == 0
        self._interval = max(0.0, float(interval))
        with self._lock:
            global _origin
            if _origin is None:
                _origin = time.monotonic()
            # Naming the phase here lets a script with no shell around it start in a named stage.
            named = {} if phase is None else {"phase": phase}
            if self._enabled:
                _warn(f"{what}: {rule}" for what, rule in _stage_problems(phase, total, unit))
            self._write({**named, "step": start, **_stage(total, unit)})
        atexit.register(self.flush)

    def __getattr__(self, name):
        return _missing("run", name, "a reporter has step, phase, row, spend and flush")

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.flush()
        return False

    @staticmethod
    def _metrics(metrics):
        result = {}
        for key, value in metrics.items():
            try:
                if not isinstance(value, (str, int, float, bool, type(None))) and hasattr(value, "item"):
                    value = value.item()
                json.dumps(value, allow_nan=True)
            except Exception:
                _refuse(TypeError(f"the measure {key}, a {type(value).__name__}, was dropped: "
                                  "report a number or text"))
                continue
            result[key] = value
        return result

    def _write(self, record):
        if self._enabled:
            record = {**record, "t": time.monotonic() - _origin}
            sys.stdout.write("::orx:: " + json.dumps(record, allow_nan=True, separators=(",", ":")) + "\n")
            sys.stdout.flush()
        self._last = time.monotonic()

    @_guarded
    def flush(self):
        with self._lock:
            if self._pending is not None:
                pending, self._pending = self._pending, None
                self._write(pending)

    @_guarded
    def step(self, step, **metrics):
        with self._lock:
            metrics = self._metrics(metrics)
            if self._enabled:
                _warn(_cells(None, metrics))
            merged = {} if self._pending is None else self._pending["m"].copy()
            merged.update({key: value for key, value in metrics.items() if value is not None})
            self._pending = {"step": step, "m": merged}
            nonfinite = any(isinstance(v, float) and not math.isfinite(v) or
                            isinstance(v, str) and v in ("NaN", "Infinity", "-Infinity")
                            for v in metrics.values())
            if nonfinite or time.monotonic() - self._last >= self._interval:
                self.flush()

    @_guarded
    def phase(self, name, total=None, unit=None):
        """Starts the next stage now; `with run.phase(...) as p:` also flushes when it ends."""
        with self._lock:
            self.flush()
            if self._enabled:
                _warn(f"{what}: {rule}" for what, rule in _stage_problems(name, total, unit))
            self._write({"phase": name, "step": 0, **_stage(total, unit)})
        return self

    @_guarded
    def row(self, name, **cells):
        with self._lock:
            self.flush()
            cells = self._metrics(cells)
            if self._enabled:
                _warn(_cells(name, cells))
            self._write({"row": name, "m": cells})

    @_guarded
    def spend(self, cumulative_usd):
        with self._lock:
            self.flush()
            self._write({"spend": cumulative_usd})


_METHODS = {name for name in vars(progress) if not name.startswith("_")}
