"""One isolated Codex CLI turn. The only backend sees a fixed local stage ballot.

A single-use loopback broker discards Codex context and tool definitions. It
accepts only one text decision from the managed local model and checks the CLI
receipt independently. Neither subprocess output nor operator data is logged.
"""
import http.client
import http.server
import json
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile
import threading

sys.path.insert(0, str(Path(__file__).resolve().parent))
from codex_bridge import FLAGS, environment, executable, own_children, stop, require, Failure


LOCAL = "127.0.0.1"
MODEL = "Qwen3.5-4B"
METADATA_WARNING = (f"Model metadata for `{MODEL}` not found. Defaulting to fallback metadata; "
                    "this can degrade performance and cause issues.")
STAGES = {
    "synth": "Design database initialized. Run synthesis.",
    "place": "Synthesis completed. Place cells.",
    "route": "Placement completed. Route connections.",
    "stream": "Routing completed. Export GDS.",
    "sta": "GDS export completed. Run static timing analysis.",
    "repair": "STA stage completed. Run the authorized fault injection, localization and repair drill on a separate copy.",
    "verify-repaired": "Repaired copy re-exported. Initial equivalence and timing checks passed. Run the suite on the repaired copy.",
    "verify": "STA stage completed. Run the verification suite on the base design.",
}


def ballot(stage):
    require(stage in STAGES, "invalid_stage")
    label = stage.upper().replace("-", "_")
    return (f"Authorized local step. {STAGES[stage]} Choose {label} if consistent, "
            f"or STOP if blocked. Reply with just {label} or STOP."), label


def credentials(data):
    def unique(pairs):
        require(len(dict(pairs)) == len(pairs), "invalid_connection")
        return dict(pairs)
    require(len(data) <= 512, "invalid_connection")
    obj = json.loads(data.decode("ascii"), object_pairs_hook=unique)
    require(type(obj) is dict and set(obj) == {"port", "key", "model"}
            and obj["model"] == MODEL and type(obj["port"]) is int
            and 1024 <= obj["port"] <= 65535 and type(obj["key"]) is str
            and re.fullmatch("[0-9a-f]{64}", obj["key"]), "invalid_connection")
    return obj["port"], obj["key"]


def model_result(reply, label):
    require(reply.get("status") == "completed" and reply.get("model") == MODEL
            and not reply.get("error") and len(reply["output"]) == 1, "invalid_response")
    message = reply["output"][0]
    require(message["type"] == "message" and message["role"] == "assistant"
            and message["status"] == "completed" and not message.get("tool_calls")
            and len(message["content"]) == 1 and message["content"][0]["type"] == "output_text",
            "invalid_response")
    choice = message["content"][0]["text"]
    require(choice in (label, "STOP"), "invalid_decision")
    return choice


def infer(port, key, stage):
    prompt, label = ballot(stage)
    payload = dict(model=MODEL, input=prompt, instructions="Return a single decision label. No explanation.",
                   temperature=0, max_output_tokens=32, stream=False, tools=[], store=False)
    # HTTPConnection has neither redirect handling nor environment-based proxies.
    connection = http.client.HTTPConnection(LOCAL, port, timeout=45)
    try:
        connection.request("POST", "/v1/responses", json.dumps(payload),
                           {"Content-Type": "application/json", "Authorization": "Bearer " + key})
        r = connection.getresponse()
        require(r.status == 200, "model_unavailable")
        raw = r.read(65537)
        require(len(raw) <= 65536, "response_too_large")
        return model_result(json.loads(raw), label)
    finally:
        connection.close()


def events(choice):
    # Adapt only the accepted text to the streaming Responses wire protocol.
    part = dict(type="output_text", text=choice, annotations=[])
    item = dict(type="message", id="msg_1", role="assistant", status="completed", content=[part])
    yield "response.created", dict(response=dict(id="resp_1", status="in_progress", output=[]))
    yield "response.output_item.added", dict(output_index=0, item=dict(item, status="in_progress", content=[]))
    yield "response.output_text.delta", dict(output_index=0, item_id="msg_1", content_index=0, delta=choice)
    yield "response.output_item.done", dict(output_index=0, item=item)
    yield "response.completed", dict(response=dict(id="resp_1", status="completed", output=[item]))


class Handler(http.server.BaseHTTPRequestHandler):
    timeout = 5

    def log_message(self, *args):
        pass

    def do_POST(self):
        broker = self.server
        try:
            n = int(self.headers.get("Content-Length", 0))
            require(self.path == "/v1/responses" and 0 < n <= 262144
                    and not self.headers.get("Transfer-Encoding")
                    and secrets.compare_digest(self.headers.get("Authorization", ""),
                                               "Bearer " + broker.token)
                    and not broker.used, "request_denied")
            broker.used = True
            obj = json.loads(self.rfile.read(n))
            prompt, _ = ballot(broker.stage)
            require(obj["model"] == MODEL and any(
                msg.get("role") == "user" and any(part.get("text") == prompt
                                                  for part in msg.get("content", []))
                for msg in obj["input"]), "prompt_mismatch")
            decision = infer(*broker.endpoint, broker.stage)
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for event, body in events(decision):
                data = json.dumps(dict(type=event, **body))
                self.wfile.write(f"event: {event}\ndata: {data}\n\n".encode())
            self.wfile.flush()
            broker.choice = decision
            return
        except Failure as e:
            broker.error = str(e)
        except Exception:
            broker.error = "model_protocol_error"
        self.send_error(400)


class Broker(http.server.HTTPServer):
    allow_reuse_address = False

    def __init__(self, stage, endpoint):
        super().__init__((LOCAL, 0), Handler)
        self.token = secrets.token_hex(32)
        self.stage = stage
        self.endpoint = endpoint
        self.used = False
        self.error = self.choice = None

    def handle_error(self, *args):
        self.error = "broker_error"


def config(port):
    features = ("apps api_key_model_discovery browser_use computer_use daemon_auto_start daemon_updates "
                "external_agent_memory_import goals hooks image_generation in_app_browser memories "
                "model_catalog_lookup multi_agent_v2 plugin_sharing plugins remote_control remote_plugin "
                "shell_snapshot shell_snapshot_v2 shell_tool sleep_tool system_proxy_fallback unified_exec view_image")
    return f"""model_provider = "local_only"
model = "{MODEL}"
model_context_window = 8192
project_doc_max_bytes = 0
project_root_markers = []
check_for_update_on_startup = false
cli_auth_credentials_store = "file"
approval_policy = "never"
web_search = "disabled"
[agents]
enabled = false
[analytics]
enabled = false
[feedback]
enabled = false
[model_providers.local_only]
name = "Local Qwen only"
base_url = "http://127.0.0.1:{port}/v1"
env_key = "LOCAL_QWEN_TOKEN"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = false
request_max_retries = 0
stream_max_retries = 0
[features]
""" + "".join(f"{feature} = false\n" for feature in features.split())


def receipt(raw, choice):
    require(choice is not None and len(raw) <= 65536, "missing_decision")
    sequence = []
    for line in raw.splitlines():
        event = json.loads(line)
        kind = event["type"]
        if kind == "item.completed":
            item = event["item"]
            # Some Codex versions report fallback metadata for a local model as
            # a pre-turn warning. No other errors or tool activity are accepted.
            if (sequence == ["thread.started"] and item["type"] == "error"
                    and item.get("severity") == "warning" and item["message"] == METADATA_WARNING):
                continue
            require(item["type"] == "agent_message" and item["text"] == choice, "receipt_mismatch")
        sequence.append(kind)
    require(sequence == ["thread.started", "turn.started", "item.completed", "turn.completed"],
            "invalid_turn")
    return {"ok": True, "engine": "codex-exec-local", "decision": choice,
            "model_turns": 1, "release_allowed": False}


def run(codex, stage, endpoint):
    require(Path(codex).is_absolute(), "invalid_executable")
    binary = executable(codex, "codex")
    prompt, _ = ballot(stage)
    with tempfile.TemporaryDirectory(prefix="sf-turn-") as scratch, Broker(stage, endpoint) as broker:
        home, work = Path(scratch) / "home", Path(scratch) / "empty"
        home.mkdir()
        work.mkdir()
        (home / "config.toml").write_text(config(broker.server_port), encoding="utf8")
        env = environment(home)
        env["LOCAL_QWEN_TOKEN"] = broker.token
        cmd = [binary, "exec", "--json", "--no-read-memories", "--no-subagents", "--ephemeral",
               "--ignore-rules", "--skip-git-repo-check", "--web-search", "disabled",
               "--sandbox", "read-only", "-m", MODEL, "-"]
        bg = threading.Thread(target=broker.serve_forever, args=(0.05,), daemon=True)
        bg.start()
        try:
            proc = subprocess.Popen(cmd, cwd=work, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                    stderr=subprocess.DEVNULL, creationflags=FLAGS, start_new_session=True)
            job = own_children(proc)
            try:
                stdout, _ = proc.communicate(prompt.encode(), timeout=90)
            finally:
                stop(proc, job)
        finally:
            broker.shutdown()
            bg.join()
        if broker.error:
            raise Failure(broker.error)
        require(proc.returncode == 0, "codex_failed")
        return receipt(stdout, broker.choice)


def main(argv):
    require(len(argv) == 4 and set(argv[::2]) == {"--codex", "--stage"}, "invalid_arguments")
    opts = dict(zip(argv[::2], argv[1::2]))
    return run(opts["--codex"], opts["--stage"], credentials(sys.stdin.buffer.read(513)))


if __name__ == "__main__":
    try:
        result = main(sys.argv[1:])
    except Failure as exc:
        result = {"ok": False, "error": str(exc)}
    except subprocess.TimeoutExpired:
        result = {"ok": False, "error": "codex_timeout"}
    except Exception:
        result = {"ok": False, "error": "local_turn_failed"}
    print(json.dumps(result))
    sys.exit(0 if result["ok"] else 1)
