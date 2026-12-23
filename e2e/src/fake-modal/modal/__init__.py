import os, sys, types
from pathlib import Path

STATES = Path(os.environ["FAKE_MODAL_SANDBOXES"])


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
            import asyncio

            async def drain():
                return [item async for item in stream(*args)]

            return iter(asyncio.run(drain()))

        return read


_module("exception", AuthError=AuthError, InvalidError=InvalidError, NotFoundError=NotFoundError)
_module("_utils", __path__=[])
_module("_utils.async_utils", synchronizer=_Synchronizer())
io_streams = _module("io_streams")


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


class _Stdout:
    async def __aiter__(self):
        yield "hello\n"


class Sandbox:
    def __init__(self, id):
        self.object_id = id
        self.state = STATES / id
        self.stdout = _Stdout()
        self.filesystem = types.SimpleNamespace(copy_from_local=lambda source, target: None)

    @staticmethod
    def create(*command, **options):
        sandbox = Sandbox(f"sb-{len(list(STATES.iterdir())) + 1}")
        sandbox.state.write_text("running")
        return sandbox

    @staticmethod
    def from_id(id):
        if not (STATES / id).exists():
            raise NotFoundError(id)
        return Sandbox(id)

    def exec(self, *command):
        return types.SimpleNamespace(wait=lambda: 0)

    def poll(self):
        return {"running": None, "finished": 0, "terminated": 137}[self.state.read_text()]

    def terminate(self):
        self.state.write_text("terminated")
