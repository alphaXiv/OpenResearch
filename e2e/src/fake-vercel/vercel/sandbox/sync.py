import json, os, shutil, signal, subprocess, time, types, uuid
from pathlib import Path

from . import SandboxApiError

SANDBOXES = Path(os.environ["FAKE_VERCEL_SANDBOXES"])


def create_sandbox(*, name, tags=None, **options):
    if (SANDBOXES / name).exists():
        raise SandboxApiError(409, f"Sandbox {name} already exists")
    (SANDBOXES / name).mkdir(parents=True)
    box = Sandbox(name)
    box._save(status="running", tags=tags or {})
    return box


def get_sandbox(*, name):
    if not (SANDBOXES / name).exists():
        raise SandboxApiError(404, f"Sandbox {name} not found")
    return Sandbox(name)


class Sandbox:
    def __init__(self, name):
        self.name = name
        self._root = SANDBOXES / name
        self.fs = types.SimpleNamespace(write_text=self._write_text, open=self._open)

    status = property(lambda self: self._state()["status"])
    tags = property(lambda self: self._state()["tags"])

    def _state(self):
        return json.loads((self._root / "state.json").read_text())

    def _save(self, **changes):
        state = self._root / "state.json"
        merged = {**(self._state() if state.exists() else {}), **changes}
        part = self._root / f"state.{os.getpid()}"
        part.write_text(json.dumps(merged))
        part.rename(state)

    def _inside(self, text):
        return text.replace("/tmp/orx-", f"{self._root}/orx-")

    def _write_text(self, path, text, mode=0o644):
        Path(self._inside(path)).write_text(self._inside(text))

    def _open(self, path, mode, permissions=0o644):
        return open(self._inside(path), mode)

    def _start(self, command, args, **streams):
        id = f"cmd_{uuid.uuid4().hex}"
        exit_file = self._root / f"{id}.exit"
        record = 'file=$1; shift; "$@"; echo $? > "$file.part"; mv "$file.part" "$file"'
        child = subprocess.Popen(
            ["bash", "-c", record, "bash", str(exit_file), command, *map(self._inside, args)],
            cwd=self._root, env={"HOME": str(self._root), "PATH": os.environ["PATH"]},
            stdin=subprocess.DEVNULL, start_new_session=True, text=True, **streams,
        )
        (self._root / f"{id}.pid").write_text(str(child.pid))
        return id, child

    def create_process(self, command, args, *, kill_after=None, stdout=subprocess.PIPE, stderr=subprocess.PIPE):
        id, child = self._start(command, args, stdout=stdout, stderr=stderr)
        return types.SimpleNamespace(id=id, stdout=child.stdout, wait=lambda: self._exit_code(id))

    def run_process(self, command, args, *, capture_output=False):
        id, child = self._start(command, args, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        output, _ = child.communicate()
        return types.SimpleNamespace(returncode=self._exit_code(id), stdout=output if capture_output else None)

    def get_process(self, id, wait=False):
        return types.SimpleNamespace(returncode=self._exit_code(id))

    def _exit_code(self, id):
        exit_file = self._root / f"{id}.exit"
        while not exit_file.exists():
            time.sleep(0.02)
        return int(exit_file.read_text())

    def update(self, *, tags):
        self._save(tags=tags)

    def stop(self):
        for started in self._root.glob("cmd_*.pid"):
            if not started.with_suffix(".exit").exists():
                try:
                    os.killpg(int(started.read_text()), signal.SIGKILL)
                except ProcessLookupError:
                    pass
        self._save(status="stopped")

    def destroy(self, *, delete_orphan_snapshots=False):
        shutil.rmtree(self._root)
