import os, signal, subprocess, time, uuid
from pathlib import Path


class Box:
    def __init__(self, root):
        self.root = Path(root)

    def inside(self, text):
        return text.replace("/tmp/orx-", f"{self.root}/orx-").replace("cd /tmp;", f"cd {self.root};")

    def start(self, command, args, env=None, stdin=subprocess.DEVNULL, text=True, **streams):
        id = f"cmd_{uuid.uuid4().hex}"
        record = 'file=$1; shift; "$@"; echo $? > "$file.part"; mv "$file.part" "$file"'
        child = subprocess.Popen(
            ["bash", "-c", record, "bash", str(self._exit_file(id)), command, *map(self.inside, args)],
            cwd=self.root, env={"HOME": str(self.root), "PATH": os.environ["PATH"], **(env or {})},
            stdin=stdin, start_new_session=True, text=text, **streams,
        )
        (self.root / f"{id}.pid").write_text(str(child.pid))
        return id, child

    def exit_code(self, id):
        return int(self._exit_file(id).read_text()) if self._exit_file(id).exists() else None

    def wait(self, id):
        while (code := self.exit_code(id)) is None:
            time.sleep(0.02)
        return code

    def kill(self):
        for started in self.root.glob("cmd_*.pid"):
            if self.exit_code(started.stem) is None:
                try:
                    os.killpg(int(started.read_text()), signal.SIGKILL)
                except ProcessLookupError:
                    pass
                self._exit_file(started.stem).write_text("137")

    def _exit_file(self, id):
        return self.root / f"{id}.exit"
