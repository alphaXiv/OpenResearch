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


_module("exception", AuthError=AuthError, InvalidError=InvalidError, NotFoundError=NotFoundError)
_module("_utils", __path__=[])
_module("_utils.async_utils", synchronizer=_Synchronizer())
io_streams = _module("io_streams", _stdio_stream_from_command_router=_follow_output)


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
        self.stdout = types.SimpleNamespace(_impl=types.SimpleNamespace(_params=self))
        self.filesystem = types.SimpleNamespace(copy_from_local=lambda source, target: shutil.copy(source, self._box.inside(target)))

    @staticmethod
    def create(command, *args, secrets=(), **options):
        id = f"sb-{os.urandom(8).hex()}"
        (SANDBOXES / id).mkdir(parents=True)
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
        id, _ = self._box.start(command, args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        return types.SimpleNamespace(wait=lambda: self._box.wait(id))

    def poll(self):
        return self._box.exit_code(self._main.read_text())

    def terminate(self):
        self._box.kill()
