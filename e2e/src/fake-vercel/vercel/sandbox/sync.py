import json, os, shutil, subprocess, types
from pathlib import Path

from fake_sandbox import Box

from . import SandboxApiError

SANDBOXES = Path(os.environ["FAKE_SANDBOXES"])


def create_sandbox(*, name, tags=None, **options):
    if (SANDBOXES / name).exists():
        raise SandboxApiError(409, f"Sandbox {name} already exists")
    (SANDBOXES / name).mkdir(parents=True)
    sandbox = Sandbox(name)
    sandbox._save({"status": "running", "tags": tags or {}})
    return sandbox


def get_sandbox(*, name):
    if not (SANDBOXES / name).exists():
        raise SandboxApiError(404, f"Sandbox {name} not found")
    return Sandbox(name)


class Sandbox:
    def __init__(self, name):
        self.name = name
        self._box = Box(SANDBOXES / name)
        self._state_file = SANDBOXES / name / "state.json"
        self.fs = types.SimpleNamespace(write_text=self._write_text, open=self._open)

    status = property(lambda self: self._state()["status"])
    tags = property(lambda self: self._state()["tags"])

    def _state(self):
        return json.loads(self._state_file.read_text())

    def _save(self, state):
        part = self._state_file.with_suffix(f".{os.getpid()}")
        part.write_text(json.dumps(state))
        part.rename(self._state_file)

    def _write_text(self, path, text, mode=0o644):
        Path(self._box.inside(path)).write_text(self._box.inside(text))

    def _open(self, path, mode, permissions=0o644):
        return open(self._box.inside(path), mode)

    def create_process(self, command, args, *, kill_after=None, stdout=subprocess.PIPE, stderr=subprocess.PIPE):
        id, child = self._box.start(command, args, stdout=stdout, stderr=stderr)
        return types.SimpleNamespace(id=id, stdout=child.stdout, wait=lambda: self._box.wait(id))

    def run_process(self, command, args, *, capture_output=False):
        id, child = self._box.start(command, args, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        output, _ = child.communicate()
        return types.SimpleNamespace(returncode=self._box.wait(id), stdout=output if capture_output else None)

    def get_process(self, id, wait=False):
        return types.SimpleNamespace(returncode=self._box.wait(id))

    def update(self, *, tags):
        self._save({**self._state(), "tags": tags})

    def stop(self):
        self._box.kill()
        self._save({**self._state(), "status": "stopped"})

    def destroy(self, *, delete_orphan_snapshots=False):
        shutil.rmtree(self._box.root)
