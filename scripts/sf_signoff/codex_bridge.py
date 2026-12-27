"""Local Codex app-server client for a single, host-selected SiliconForge MCP grant.

No model turn, prompt, shell command, user profile or external MCP registry. The
host supplies the command and the checkpoint. No automatic retry after a write.
"""
import argparse
import json
import os
from pathlib import Path
import queue
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time


SERVER = "siliconforge"
ENGINE = "codex-app-server"
READ = {"list_modules", "design_status", "query_object", "diff_revision"}
STEPS = ("synth", "place", "route", "stream", "sta")
START = 600
RUN = 3600
MAX = 4 << 20
FLAGS = getattr(subprocess, "CREATE_NO_WINDOW", 0)


class Failure(Exception):
    """Only constant error codes are suitable for Studio."""


def require(ok, code):
    if not ok:
        raise Failure(code)


def executable(value, name):
    value = shutil.which(value) if value in (name, name + ".exe") else value
    require(value and Path(value).is_absolute(), "executable_not_found")
    require(not str(value).startswith(("\\\\", "//")), "local_executable_required")
    path = Path(value).resolve(strict=True)
    require(not str(path).startswith(("\\\\", "//")), "local_executable_required")
    require(path.is_file() and path.name.lower() in (name, name + ".exe"), "invalid_executable")
    return path


def environment(directory):
    # No inherited account tokens, profiles, telemetry exporters or proxy credentials.
    keep = {"SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC", "PATHEXT",
            "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE"}
    env = {k: v for k, v in os.environ.items() if k.upper() in keep}
    if os.name == "nt":
        system = Path(os.environ["SYSTEMROOT"]) / "System32"
        env["PATH"] = os.pathsep.join(map(str, [system, system / "WindowsPowerShell/v1.0"]))
    else:
        env.update(PATH=os.defpath, LANG="C.UTF-8")
    for key in ("HOME", "USERPROFILE", "CODEX_HOME", "TEMP", "TMP", "TMPDIR",
                "LOCALAPPDATA", "APPDATA", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"):
        env[key] = str(directory)
    env.update(HTTP_PROXY="http://127.0.0.1:1", HTTPS_PROXY="http://127.0.0.1:1",
               ALL_PROXY="http://127.0.0.1:1", NO_PROXY="127.0.0.1,localhost",
               DO_NOT_TRACK="1", OTEL_SDK_DISABLED="true")
    return env


def config(cli, db, module):
    args = ["mcp", "--design-db", str(db)]
    if module:
        require(module in STEPS, "invalid_module")
        args.extend(("--allow-step", module, module + "-agent"))
    # JSON basic strings are valid TOML strings for filesystem names. Keep
    # non-ASCII as UTF-8 rather than encoding surrogate pairs in TOML.
    def encode(value):
        return json.dumps(value, ensure_ascii=False)

    return f"""model_provider = "sf_local"
check_for_update_on_startup = false
web_search = "disabled"
[analytics]
enabled = false
[feedback]
enabled = false
[model_providers.sf_local]
name = "Local MCP only"
base_url = "http://127.0.0.1:1/v1"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = false
[mcp_servers.{SERVER}]
command = {encode(str(cli))}
args = {encode(args)}
startup_timeout_sec = {START}
tool_timeout_sec = {RUN}
"""


class Client:
    def __init__(self, proc):
        self.proc = proc
        self.inbox = queue.Queue(maxsize=64)
        self.sequence = 0
        self.calls = []
        self.reader = threading.Thread(target=self.consume, daemon=True)
        self.reader.start()

    def consume(self):
        try:
            while True:
                raw = self.proc.stdout.readline(MAX + 1)
                if not raw or len(raw) > MAX:
                    break
                event = json.loads(raw)
                if "id" in event:
                    self.inbox.put(event)
        except (ValueError, OSError, TypeError):
            pass
        finally:
            self.inbox.put(None)

    def send(self, **msg):
        self.proc.stdin.write(json.dumps(msg).encode() + b"\n")
        self.proc.stdin.flush()

    def rpc(self, method, params, timeout=START + 15):
        self.sequence += 1
        self.send(id=self.sequence, method=method, params=params)
        deadline = time.monotonic() + timeout
        while True:
            try:
                remaining = deadline - time.monotonic()
                require(remaining > 0, "codex_rpc_timeout")
                msg = self.inbox.get(timeout=remaining)
            except queue.Empty:
                raise Failure("codex_rpc_timeout") from None
            require(msg is not None, "codex_disconnected")
            if "method" in msg:
                self.send(id=msg["id"], error=dict(code=-32601, message="No host approvals"))
                continue
            require(msg.get("id") == self.sequence and isinstance(msg.get("result"), dict),
                    "codex_rpc_failed")
            return msg["result"]

    def start(self, directory, writable):
        hello = self.rpc("initialize", dict(clientInfo=dict(name="siliconforge", version="1"),
                                           capabilities=dict(experimentalApi=True)))
        self.send(method="initialized")
        opts = dict(cwd=str(directory), ephemeral=True, sandbox="read-only", approvalPolicy="never")
        self.thread = self.rpc("thread/start", opts)["thread"]["id"]
        params = dict(serverName=SERVER, threadId=self.thread, detail="toolsAndAuthOnly")
        inventory = self.rpc("mcpServerStatus/list", params)["data"]
        require(len(inventory) == 1 and inventory[0]["name"] == SERVER, "wrong_mcp_server")
        self.tools = sorted(inventory[0]["tools"])
        require(set(self.tools) == READ | ({"run_module"} if writable else set()),
                "unexpected_mcp_tools")
        match = re.search(r"[0-9]+\.[0-9]+\.[0-9]+(?:-(?:alpha|beta|rc)(?:\.[0-9]+)*)?",
                          hello.get("userAgent", ""))
        self.version = match[0] if match else "unknown"

    def call(self, tool, **arguments):
        require(tool in self.tools, "tool_not_granted")
        params = dict(server=SERVER, threadId=self.thread, tool=tool, arguments=arguments)
        reply = self.rpc("mcpServer/tool/call", params, timeout=RUN + 15)
        require(not reply.get("isError"), "mcp_tool_failed")
        body = json.loads(reply["content"][0]["text"])
        require(isinstance(body, dict), "invalid_mcp_result")
        self.calls.append(tool)
        return body


def validate_state(state):
    require(state.get("schema") == "siliconforge.db-status.v1"
            and state.get("release_allowed") is False
            and re.fullmatch("[0-9a-f]{64}", state["head"])
            and state["history"][-1]["head"] == state["head"], "invalid_status")


def execute(client, module, head):
    before = client.call("design_status")
    validate_state(before)
    grant = before.pop("grant", None)
    if not module:
        require(grant is None, "unexpected_write_grant")
        return before
    actor = module + "-agent"
    require(before["head"] == head and before["next"] == module
            and grant == dict(head=head, module=module, actor=actor), "stale_or_wrong_grant")
    catalog = client.call("list_modules")
    require(any(m["id"] == module and m["requires"] == before["stage"]
                for m in catalog["modules"] + catalog.get("optional_modules", [])),
            "module_precondition")
    result = client.call("run_module", expected_head=head)
    validate_state(result)
    require(result["stage"] == module and result["revision"] == before["revision"] + 1
            and result["history"][-1]["parent"] == head
            and result["history"][-1]["actor"] == actor
            and result["project_sha256"] == before["project_sha256"]
            and result["verification"] == dict(drc="NOT_RUN", lvs="NOT_RUN", erc="NOT_RUN"),
            "invalid_handoff")
    after = client.call("design_status")
    require(after.pop("grant") is None and result == after, "unconfirmed_step")
    return after


def own_children(proc):
    """Assign only this new Windows process and its future children to a job.

    The app server launches the MCP child after thread/start. Do this before
    sending any protocol messages. Some outer Windows jobs deny nested jobs.
    """
    if os.name != "nt":
        return None
    import ctypes
    from ctypes.wintypes import BOOL, DWORD, HANDLE
    api = ctypes.WinDLL("kernel32", use_last_error=True)
    api.CreateJobObjectW.argtypes = [ctypes.c_void_p, ctypes.c_wchar_p]
    api.CreateJobObjectW.restype = HANDLE
    api.AssignProcessToJobObject.argtypes = [HANDLE, HANDLE]
    api.AssignProcessToJobObject.restype = BOOL
    api.TerminateJobObject.argtypes = [HANDLE, DWORD]
    api.TerminateJobObject.restype = BOOL
    api.CloseHandle.argtypes = [HANDLE]
    api.CloseHandle.restype = BOOL
    handle = api.CreateJobObjectW(None, None)
    if not handle:
        return None
    if not api.AssignProcessToJobObject(handle, int(proc._handle)):
        api.CloseHandle(handle)
        return None
    return api, handle


def stop(proc, job):
    try:
        proc.stdin.close()
    except OSError:
        pass
    try:
        proc.wait(timeout=6)
    except subprocess.TimeoutExpired:
        if os.name == "posix":
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        else:
            proc.kill()
        proc.wait(timeout=6)
    finally:
        if job:
            api, handle = job
            api.TerminateJobObject(handle, 1)
            api.CloseHandle(handle)
        proc.stdout.close()


def run(action, codex, cli, db=None, module=None, head=None):
    require(action in ("probe", "status", "step") and (db is None) == (action == "probe"),
            "invalid_request")
    if action == "step":
        require(module in STEPS and re.fullmatch("[0-9a-f]{64}", head or ""), "invalid_step")
    else:
        require(module is None and head is None, "unexpected_grant")
    cli = executable(cli, "siliconforge")
    codex = executable(codex, "codex")
    with tempfile.TemporaryDirectory(prefix="sf-codex-") as tmp:
        directory = Path(tmp).resolve(strict=True)
        env = environment(directory)
        if action == "probe":
            sample = cli.parent / "examples/rtl/pipe32/project.json"
            if not sample.is_file():
                sample = Path(__file__).resolve().parents[2] / "examples/counter/project.json"
            require(sample.is_file(), "example_missing")
            db = directory / "demo"
            job = subprocess.run([cli, "db", "init", sample, db], cwd=directory, env=env,
                                 capture_output=True, timeout=120, creationflags=FLAGS)
            require(job.returncode == 0, "demo_init_failed")
        require(not str(db).startswith(("\\\\", "//")), "local_database_required")
        db = Path(db).resolve(strict=True)
        require(not str(db).startswith(("\\\\", "//")), "local_database_required")
        require(db.is_dir() and (db / "r0/manifest.json").is_file(), "database_missing")
        (directory / "config.toml").write_text(config(cli, db, module), encoding="utf8")
        proc = subprocess.Popen([codex, "app-server"], cwd=directory, env=env, stdin=subprocess.PIPE,
                                start_new_session=(os.name == "posix"),
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, creationflags=FLAGS)
        owned = None
        try:
            owned = own_children(proc)
            client = Client(proc)
            client.start(directory, bool(module))
            state = execute(client, module, head)
            return dict(ok=True, engine=ENGINE, version=client.version, tools=client.tools,
                        calls=client.calls, status=state, action=action, model_turns=0,
                        release_allowed=False)
        finally:
            stop(proc, owned)


class Options(argparse.ArgumentParser):
    def error(self, message):
        raise Failure("invalid_arguments")


def main():
    p = Options(allow_abbrev=False)
    p.add_argument("action", choices=("probe", "status", "step"))
    p.add_argument("--codex", default="codex")
    p.add_argument("--cli", required=True)
    p.add_argument("--db")
    p.add_argument("--module", choices=STEPS)
    p.add_argument("--head")
    try:
        result = run(**vars(p.parse_args()))
        output = json.dumps(result, separators=(",", ":"), allow_nan=False)
    except (Failure, OSError, ValueError, TypeError, KeyError, IndexError, AttributeError,
            RuntimeError, subprocess.SubprocessError) as exc:
        result = dict(ok=False, engine=ENGINE, release_allowed=False,
                      error=str(exc) if isinstance(exc, Failure) else "codex_local_error")
        output = json.dumps(result, separators=(",", ":"))
    print(output)
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
