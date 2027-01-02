import asyncio
import json
import os
import re
import sys
import time
import urllib.error
import uuid

from gputty import kaggle as kg
from gputty._common import Fatal


def identity():
    username = kg.username()
    if not re.fullmatch(r"[A-Za-z0-9_-]{1,80}", username):
        raise ValueError()
    return username


def hours(value):
    if not re.fullmatch(r"[0-9]{1,12}(?:\.[0-9]{1,9})?s", value):
        raise ValueError()
    return float(value[:-1]) / 3600


def quota():
    result = kg.call("kernels.KernelsApiService", "GetAcceleratorQuotaStatistics", {})
    resources = []
    for kind in ("cpu", "gpu", "tpu"):
        q = result.get(kind + "Quota")
        if q is None:
            continue
        used = hours(q["timeUsed"])
        total = hours(q["totalTimeAllowed"])
        reserved = q.get("timeReserved")
        resources.append(dict(kind=kind, used=used, total=total, remaining=max(0, total-used),
                              reserved=hours(reserved) if reserved is not None else None))
    return dict(resources=resources, checkedAt=int(time.time()*1000), refreshAt=result.get("quotaRefreshTime"))


def start(req):
    kind = req["kind"]
    slug = req["username"] + "/orx-" + req["profile"][:12] + "-" + kind
    kg.ensure_notebook(slug)
    body = dict(slug=slug, language="python", kernelType="notebook", enableInternet=True)
    if kind != "cpu":
        body["machineShape"] = kg.SHAPES["--" + kind]
    for attempt in range(6):
        try:
            op = kg.call("kernels.KernelsApiService", "CreateKernelSession", body)
            break
        except kg.KaggleError as exc:
            if exc.status != 404 or attempt == 5:
                raise
            time.sleep(3)
    sid = str(op["metadata"]["kernelSessionId"])
    if not sid.isdecimal() or op.get("error"):
        raise ValueError()
    session = dict(id=sid, op=op.get("name"), url=op.get("response", {}).get("jupyterUrl"))
    session["public"] = dict(kind=kind, sessionId=sid, runId=req["run"], status="starting",
                             started=int(time.time()*1000))
    return session


REMOTE = r'''
def _orx_job(req):
    import os, base64, subprocess, sys, json, tarfile, io, pathlib, signal
    if req["action"] == "usage":
        probe = subprocess.run(["sh", "-c", req["probe"]], capture_output=True, timeout=10, check=True)
        model = next((line.partition(":")[2].strip() for line in pathlib.Path("/proc/cpuinfo").read_text().splitlines()
                      if line.startswith("model name")), "")
        tpu = None
        if req.get("kind") == "tpu":
            try:
                result = subprocess.run(["tpu-info", "dashboard", "--format", "json"],
                                        capture_output=True, timeout=4, check=True)
                dashboard = json.loads(result.stdout)
                topology = dashboard.get("topology")
                if isinstance(topology, str) and dashboard.get("devices"):
                    tpu = dict(topology=topology[:64], devices=[
                        dict(index=d["device_id"], dutyCycle=d.get("duty_cycle_pct"),
                             memoryUsedBytes=d.get("memory_used_bytes"),
                             memoryTotalBytes=d.get("memory_total_bytes"))
                        for d in dashboard["devices"]])
            except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError, AttributeError):
                tpu = None
        return dict(sample=probe.stdout.decode(errors="replace"), cpu=model, tpu=tpu)
    root = pathlib.Path("/kaggle/working") / ("orx-" + req["run"])
    log = root/"output.log"
    exit_file = root/"exit"
    pid_file = root/"pid"
    stopped = root/"cancelled"
    if req["action"] == "launch":
        if pid_file.exists() or exit_file.exists():
            return dict(stage="RUNNING")
        root.mkdir(mode=0o700)
        with tarfile.open(fileobj=io.BytesIO(base64.b64decode(req["source"])), mode="r:gz") as tar:
            tar.extractall(root/"repo", filter="data")
        env = dict(os.environ, PYTHONUNBUFFERED="1", ORX_RUN_ID=req["run"])
        with log.open("wb") as out:
            process = subprocess.Popen(["bash","-c",
                'timeout --foreground -k 15 "$1" bash -lc "$2"; result=$?; printf "%s" "$result" > ../exit.tmp; mv ../exit.tmp ../exit',
                "orx", str(req["timeout"]), req["command"]], cwd=root/"repo", env=env,
                stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT, start_new_session=True)
        pid_file.write_text(str(process.pid))
        return dict(stage="RUNNING")
    if req["action"] == "logs":
        if not log.exists() and not pid_file.exists():
            return dict(closed=True)
        with log.open("rb") as stream:
            stream.seek(req["cursor"])
            chunk = stream.read(262144)
            return dict(data=base64.b64encode(chunk).decode(), closed=not stream.read(1))
    if stopped.exists():
        return dict(stage="CANCELLED")
    if exit_file.exists():
        code = int(exit_file.read_text())
        return dict(stage="COMPLETED" if code == 0 else "ERROR", code=code)
    if not pid_file.exists():
        return dict(stage="FAILED")
    pid = int(pid_file.read_text())
    try:
        os.killpg(pid,0)
    except ProcessLookupError:
        return dict(stage="FAILED")
    if req["action"] == "cancel":
        os.killpg(pid,signal.SIGTERM)
        stopped.touch()
        return dict(stage="CANCELLED")
    return dict(stage="RUNNING")
'''


async def execute(session, req):
    from websockets.asyncio.client import connect
    if not re.fullmatch(r"[a-zA-Z0-9_-]+", req["run"]):
        raise ValueError()
    kernel = kg.shell_kernel(session)
    client = uuid.uuid4().hex
    ws = session["url"].replace("https://", "wss://", 1).rstrip("/")
    path = f"{ws}/api/kernels/{kernel}/channels?session_id={client}"
    code = REMOTE + "\nimport json\nprint(json.dumps(_orx_job(json.loads(" + repr(json.dumps(req)) + "))))"
    message = kg.jmsg("execute_request", dict(code=code, silent=False, store_history=False,
                      allow_stdin=False, user_expressions={}, stop_on_error=True), client)
    async with connect(path, max_size=2097152, open_timeout=12) as socket:
        await socket.send(json.dumps(message))
        result = ""
        async for raw in socket:
            reply = kg.parse_msg(raw)
            if reply.get("parent_header", {}).get("msg_id") != message["header"]["msg_id"]:
                continue
            tag = reply.get("msg_type", reply.get("header", {}).get("msg_type"))
            content = reply.get("content", {})
            if tag == "stream" and content.get("name") == "stdout":
                result += content["text"]
            if tag == "error" or (tag == "execute_reply" and content.get("status") == "error"):
                return {"error": "The Kaggle kernel failed to run the requested operation. Check the notebook."}
            if tag == "status" and content.get("execution_state") == "idle":
                return json.loads(result)
    raise ConnectionError()


def run(req):
    os.environ["KAGGLE_API_TOKEN"] = req.pop("token")
    action = req["action"]
    if action == "verify":
        return {"username": identity()}
    if "username" in req and identity() != req["username"]:
        return {"error": "The token belongs to another Kaggle account. Reconnect this account."}
    if action == "quota":
        return quota()
    if action == "start":
        return start(req)
    session = req.pop("session")
    if action == "stop":
        try:
            kg.cancel_session(int(session["id"]))
        except kg.KaggleError as exc:
            if exc.status != 404:
                raise
        return {}
    if action == "poll":
        if not session["url"]:
            status = kg.finish_pending(session)
            if status is False:
                session["public"]["status"] = "failed"
                return session
        if session["url"]:
            state = kg.alive(session)
            session["public"]["status"] = "ready" if state else "failed" if state is False else "unknown"
        return session
    if not session.get("url"):
        return dict(stage="FAILED", closed=True)
    try:
        return asyncio.run(asyncio.wait_for(execute(session, req), 75 if action=="launch" else 18))
    except urllib.error.HTTPError as exc:
        if exc.code in (404,410) and action not in ("launch", "usage"):
            return dict(stage="GONE", closed=True)
        raise


try:
    answer = run(json.load(sys.stdin))
except kg.KaggleError as exc:
    answer = {"error": {
        401: "Kaggle rejected the token. Check the account's API token.",
        403: "Kaggle denied access. Check the token, account verification and hardware access.",
        429: "Kaggle rate limit or quota reached. Wait before retrying.",
    }.get(exc.status, f"Kaggle request failed (HTTP {exc.status}). Check the account and retry.")}
except Fatal:
    answer = {"error": "Kaggle could not verify the token or prepare the notebook. Check your account."}
except (TimeoutError, ConnectionError, urllib.error.URLError):
    answer = {"error": "Could not reach Kaggle. Check the connection and retry."}
except Exception:
    answer = {"error": "Unexpected response from Kaggle. Check the session before retrying."}
print(json.dumps(answer))
