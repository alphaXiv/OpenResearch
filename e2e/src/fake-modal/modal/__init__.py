import asyncio, os, shutil, subprocess, sys, types
from pathlib import Path

from fake_sandbox import Box

SANDBOXES = Path(os.environ["FAKE_SANDBOXES"])


def _module(name, **values):
    module = types.ModuleType(f"modal.{name}")
    module.__dict__.update(values)
    sys.modules[module.__name__] = module
    return module


class AuthError(Exception): ...
class InvalidError(Exception): ...
class NotFoundError(Exception): ...


class _Synchronizer:
    def create_blocking(self, stream):
        def read(*args):
            loop, items = asyncio.new_event_loop(), stream(*args)
            while True:
                try:
                    yield loop.run_until_complete(anext(items))
                except StopAsyncIteration:
                    return

        return read


async def _follow_output(sandbox, offset):
    while True:
        ended = sandbox.poll() is not None
        data = sandbox._output.read_bytes()[offset:]
        if data:
            offset += len(data)
            yield data, offset
        elif ended:
            return
        else:
            await asyncio.sleep(0.02)


class _StreamReaderThroughServer:
    def __init__(self, sandbox):
        self._sandbox, self._last_entry_id = sandbox, ""

    async def _get_logs(self):
        async for data, offset in _follow_output(self._sandbox, int(self._last_entry_id or 0)):
            self._last_entry_id = str(offset)
            yield data


_module("exception", AuthError=AuthError, InvalidError=InvalidError, NotFoundError=NotFoundError)
_module("_utils", __path__=[])
_module("_utils.async_utils", synchronizer=_Synchronizer())
io_streams = _module("io_streams", _stdio_stream_from_command_router=_follow_output, _StreamReaderThroughServer=_StreamReaderThroughServer)


class Client:
    from_env = staticmethod(lambda: types.SimpleNamespace(hello=lambda: None))


class App:
    lookup = staticmethod(lambda name, create_if_missing: name)


class Image:
    from_registry = staticmethod(lambda name: Image())
    dockerfile_commands = lambda self, *commands: self


class Secret:
    from_dict = staticmethod(dict)


class Workspace:
    from_context = staticmethod(lambda: types.SimpleNamespace(billing=types.SimpleNamespace(rates=dict, report=lambda **_: [])))


class Sandbox:
    def __init__(self, id):
        self.object_id = id
        self._box = Box(SANDBOXES / id)
        self._output = SANDBOXES / id / "output"
        self._main = SANDBOXES / id / "main"
        self._gpu = SANDBOXES / id / "gpu"
        self.stdout = types.SimpleNamespace(_impl=_StreamReaderThroughServer(self) if self._gpu.exists() else types.SimpleNamespace(_params=self))
        self.filesystem = types.SimpleNamespace(copy_from_local=lambda source, target: shutil.copy(source, self._running().inside(target)))

    def _running(self):
        if self.poll() is not None:
            raise RuntimeError("Sandbox already finished")
        return self._box

    @staticmethod
    def create(command, *args, app, image, timeout, secrets=(), tags=None, gpu=None, cpu=None, memory=None):
        id = f"sb-{os.urandom(8).hex()}"
        (SANDBOXES / id).mkdir(parents=True)
        if gpu:
            (SANDBOXES / id / "gpu").touch()
        sandbox = Sandbox(id)
        env = {name: value for secret in secrets for name, value in secret.items()}
        with sandbox._output.open("wb") as output:
            main, _ = sandbox._box.start(command, args, env, stdout=output, stderr=subprocess.DEVNULL)
        sandbox._main.write_text(main)
        return sandbox

    @staticmethod
    def from_id(id):
        if not (SANDBOXES / id).exists():
            raise NotFoundError(id)
        return Sandbox(id)

    def exec(self, command, *args):
        id, child = self._running().start(command, args, stdin=subprocess.PIPE, text=False, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        stdin = types.SimpleNamespace(write=child.stdin.write, drain=lambda: child.stdin.closed or child.stdin.flush(), write_eof=child.stdin.close)
        read = lambda stream: types.SimpleNamespace(read=lambda: stream.read().decode())
        return types.SimpleNamespace(stdin=stdin, stdout=read(child.stdout), stderr=read(child.stderr), poll=lambda: self._box.exit_code(id), wait=lambda: self._box.wait(id))

    def poll(self):
        return self._box.exit_code(self._main.read_text())

    def terminate(self):
        self._box.kill()
