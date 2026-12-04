import base64
import concurrent.futures
import json
import os
import signal
import struct
import subprocess
import sys
import tempfile
import threading
import time

if sys.version_info < (3, 6):
    raise RuntimeError("OpenResearch SSH monitoring requires Python 3.6 or newer")

VERSION = 1
LIMIT = 1024 * 1024
CHUNK = 256 * 1024
output_lock = threading.Lock()
upload_lock = threading.Lock()
uploads = {}
lanes = {name: concurrent.futures.ThreadPoolExecutor(max_workers=count)
         for name, count in (("control", 2), ("logs", 2), ("status", 2), ("commands", 4))}
slots = {name: threading.BoundedSemaphore(count) for name, count in
         (("control", 2), ("logs", 32), ("status", 2), ("commands", 4))}


def send(value):
    data = json.dumps(value, separators=(",", ":")).encode()
    if len(data) > LIMIT:
        raise ValueError("helper response exceeds frame limit")
    with output_lock:
        sys.stdout.buffer.write(struct.pack("!I", len(data)) + data)
        sys.stdout.buffer.flush()


def read_exact(size):
    data = bytearray()
    while len(data) < size:
        part = sys.stdin.buffer.read(size - len(data))
        if not part:
            raise EOFError()
        data.extend(part)
    return bytes(data)


def encode(data):
    return base64.b64encode(data).decode("ascii")


def execute(command, source=None, timeout=None):
    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        child = subprocess.Popen(command, shell=True, executable="/bin/sh",
                                 stdin=source or subprocess.DEVNULL,
                                 stdout=stdout, stderr=stderr, start_new_session=True)
        try:
            child.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            os.killpg(child.pid, signal.SIGKILL)
            child.wait()
            return {"code": 124, "stdout": "", "stderr": encode(b"Remote command timed out; its outcome may be uncertain.")}
        stdout.seek(0)
        stderr.seek(0)
        result = stdout.read(CHUNK + 1)
        error = stderr.read(16384)
        if len(result) > CHUNK:
            return {"code": 125, "stdout": "", "stderr": encode(b"Remote command output exceeds 256 KiB.")}
        return {"code": child.returncode, "stdout": encode(result), "stderr": encode(error)}


def dispatch(request):
    op = request["op"]
    if op == "ping":
        return {"version": VERSION}
    if op == "exec":
        data = base64.b64decode(request.get("input", ""), validate=True)
        with tempfile.TemporaryFile() as source:
            source.write(data)
            source.seek(0)
            return execute(request["command"], source,
                           120 if request.get("lane") in ("control", "status") else None)
    if op == "upload_start":
        with upload_lock:
            for expired in [token for token, (_, touched) in uploads.items()
                            if time.monotonic() - touched > 300]:
                uploads.pop(expired)[0].close()
            if len(uploads) >= 4:
                raise ValueError("Too many pending uploads")
            token = os.urandom(24).hex()
            uploads[token] = (tempfile.TemporaryFile(), time.monotonic())
        return {"token": token}
    if op == "upload_chunk":
        data = base64.b64decode(request["data"], validate=True)
        if len(data) > CHUNK:
            raise ValueError("Upload chunk too large")
        with upload_lock:
            file, _ = uploads[request["token"]]
            file.write(data)
            uploads[request["token"]] = (file, time.monotonic())
        return {}
    if op == "upload_abort":
        with upload_lock:
            upload = uploads.pop(request["token"], None)
        if upload:
            upload[0].close()
        return {}
    if op == "upload_commit":
        with upload_lock:
            file, _ = uploads.pop(request["token"])
        with file:
            file.seek(0)
            return execute(request["command"], file,
                           120 if request.get("lane") in ("control", "status") else None)
    raise ValueError("Unsupported helper operation")


def handle(request, lane):
    try:
        send({"id": request["id"], "result": dispatch(request)})
    except Exception as error:
        send({"id": request["id"], "error": str(error)[:4096]})
    finally:
        slots[lane].release()


def main():
    sys.stdout.buffer.write(b"__ORX_SSH_HELPER_V1__\n")
    sys.stdout.buffer.flush()
    send({"version": VERSION})
    while True:
        size = struct.unpack("!I", read_exact(4))[0]
        if size > LIMIT:
            raise ValueError("Frame exceeds limit")
        request = json.loads(read_exact(size))
        op = request.get("op")
        if op == "ping":
            send({"id": request["id"], "result": {"version": VERSION}})
            continue
        lane = request.get("lane", "commands")
        if lane not in slots or not slots[lane].acquire(blocking=False):
            send({"id": request["id"], "error": "Helper request queue is full"})
            continue
        lanes[lane].submit(handle, request, lane)


if __name__ == "__main__":
    try:
        main()
    except EOFError:
        pass
    except Exception as error:
        print("OpenResearch SSH helper: " + str(error), file=sys.stderr, flush=True)
    finally:
        # A lost controller must not keep the helper alive behind blocked commands.
        os._exit(0)
