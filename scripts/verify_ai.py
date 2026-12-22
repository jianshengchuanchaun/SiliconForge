"""Offline integration tests. Only synthetic GDS and loopback HTTP are used."""
import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[1]
EXE = "siliconforge.exe" if os.name == "nt" else "siliconforge"
CELL = "ARRAY_CORE"
SAMPLE = ROOT / "examples/array-core.gds"
SECRET = "fixture-token-only"


@contextmanager
def server():
    calls = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            calls.append((payload, self.headers.get("Authorization")))
            code = {"/429": 429, "/redirect": 307}.get(self.path, 200)
            text = f"reply-{len(calls)}-{payload['model']}"
            if self.path == "/echo":
                text += SECRET
            answer = {"choices": [{"message": {"content": text}}],
                      "usage": {"prompt_tokens": 9, "completion_tokens": 3}}
            if self.path == "/invalid":
                answer = {"secret": SECRET}
            if self.path == "/truncated":
                answer["choices"][0]["finish_reason"] = "length"
            body = json.dumps(answer if code == 200 else {"error": SECRET}).encode()
            self.send_response(code)
            if code == 307:
                self.send_header("Location", "/other")
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as http:
        worker = threading.Thread(target=http.serve_forever, daemon=True)
        worker.start()
        try:
            yield "http://127.0.0.1:" + str(http.server_port), calls
        finally:
            http.shutdown()
            worker.join()


def verify(binary, tmp, url, calls):
    env = dict(os.environ, SF_TEST_KEY=SECRET)
    env.pop("OPENAI_API_KEY", None)
    config = json.loads((ROOT / "examples/ai.example.json").read_text(encoding="utf8"))
    profile = tmp / "profile.json"
    output = tmp / "copy.gds"
    source = SAMPLE.read_bytes()
    for model in config["models"]:
        model["endpoint"] = url + "/v1/chat/completions"
    config["models"][0]["key_env"] = "SF_TEST_KEY"

    def write():
        profile.write_text(json.dumps(config), encoding="utf8")

    def cli(*args, error=False):
        res = subprocess.run([binary, *args], env=env, capture_output=True, encoding="utf8", timeout=25)
        assert SECRET not in res.stderr + res.stdout
        assert res.returncode == int(error), res.stderr
        return json.loads(res.stderr if error else res.stdout)

    write()
    assert not cli("ai", "check", profile)["network_used"]
    remote = ROOT / "examples/ai.openai.json"
    assert "disabled" in cli("ai", remote, "discuss", "x", error=True)["message"]
    assert "OPENAI_API_KEY" in cli("ai", remote, "complex", "x", "--allow-remote", error=True)["message"]
    cloud = ROOT / "examples/ai.cloud.json"
    assert "disabled" in cli("ai", cloud, "auto", "hello", error=True)["message"]
    assert "OPENAI_API_KEY" in cli("ai", cloud, "auto", "hello", "--allow-remote", error=True)["message"]
    assert not calls
    res = cli("ai", profile, "discuss", "Review only the counts", "--layout", SAMPLE, "--cell", CELL)
    assert [c["id"] for c in res["calls"]] == ["small", "large", "small", "large", "large"]
    assert [c["phase"] for c in res["calls"]] == ["opinion", "opinion", "review", "review", "synthesis"]
    assert res["answer"] == "reply-5-local-large" and res["verification"]["drc"] == "NOT_RUN"
    assert len(calls) == 5
    assert [auth for _, auth in calls] == ["Bearer " + SECRET, None] * 2 + [None]
    prompts = [data["messages"][1]["content"] for data, _ in calls]
    assert all("807" in p and "array-core.gds" not in p and "details" not in p for p in prompts)
    assert all("reply-" not in p for p in prompts[:2])
    assert all("reply-1" in p and "reply-2" in p and "reply-3" not in p for p in prompts[2:4])
    assert "reply-3" in prompts[4] and "reply-4" in prompts[4]
    for mode, text, target in [("auto", "汇总", "small"), ("auto", "诊断问题", "large"),
                               ("basic", "Review", "small"), ("complex", "Count", "large"),
                               ("single", "Count", "large")]:
        opts = ["--model", "large"] if mode == "single" else []
        resp = cli("ai", profile, mode, text, *opts)
        assert len(resp["calls"]) == 1 and resp["calls"][0]["id"] == target
        assert calls[-1][0]["messages"][1]["content"] == text
    for path, msg in [("/429", "429"), ("/redirect", "307"), ("/invalid", "Missing"),
                      ("/truncated", "truncated")]:
        count = len(calls)
        config["models"][0]["endpoint"] = url + path
        write()
        assert msg in cli("ai", profile, "discuss", "hello", error=True)["message"]
        assert len(calls) == count + 1
    config["models"][0]["endpoint"] = url + "/echo"
    write()
    assert "[redacted]" in cli("ai", profile, "basic", "x")["answer"]
    print("PASS routing, peer exchange, summary opt-in, credentials, remote gate and HTTP failures")

    def request(name, arguments):
        return {"method": "tools/call", "params": {"name": name, "arguments": arguments}}

    def session(options, requests):
        seq = [{"method": "initialize", "params": {"protocolVersion": "2025-11-25"}},
               {"method": "tools/list"}, *requests]
        lines = [json.dumps(dict(item, jsonrpc="2.0", id=i)) for i, item in enumerate(seq)]
        lines.insert(1, json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}))
        res = subprocess.run([binary, "mcp", SAMPLE, *options], env=env, capture_output=True,
                             input="\n".join(lines) + "\n", encoding="utf8", timeout=25, check=True)
        replies = list(map(json.loads, res.stdout.splitlines()))
        assert [r["id"] for r in replies] == list(range(len(seq)))
        assert replies[0]["result"]["protocolVersion"] == "2025-11-25"
        return replies[1:]

    box = dict(cell=CELL, layer=44, datatype=8, x1=-5, y1=-3, x2=6, y2=3)
    reads = session([], [request("save_box", box), request("ai_consult", {}), request("shell", {}),
                         request("preview_box", dict(box, x2=-5)), request("preview_box", box),
                         request("cell_summary", {"cell": CELL}), request("layout_summary", {})])
    assert len(reads[0]["result"]["tools"]) == 3
    assert all("error" in r for r in reads[1:4]) and reads[4]["result"]["isError"]

    def content(reply):
        return json.loads(reply["result"]["content"][0]["text"])

    assert content(reads[5])["after"]["rectangle_occurrences"] == 808
    assert content(reads[6])["rectangle_occurrences"] == 807
    assert len(content(reads[7])["cells"]) == 3
    writes = session(["--output", output, "--config", profile], [
        request("save_box", dict(box, path="untrusted.gds")), request("save_box", box),
        request("save_box", box), request("ai_consult", dict(mode="auto", prompt="review", cell=CELL))])
    assert len(writes[0]["result"]["tools"]) == 5
    assert writes[1]["result"]["isError"] and content(writes[2])["bytes_written"] == output.stat().st_size
    assert writes[3]["result"]["isError"] and content(writes[4])["calls"][0]["id"] == "large"
    assert SAMPLE.read_bytes() == source
    assert next(s for s in cli("inspect", output)["cells"] if s["name"] == CELL)["rectangle_occurrences"] == 808
    print("PASS MCP initialization, read-only defaults, preview, copy, overwrite refusal and consultation")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path)
    args = parser.parse_args()
    binary = args.binary or (ROOT / EXE if (ROOT / EXE).is_file() else ROOT / "target/debug" / EXE)
    with tempfile.TemporaryDirectory() as tmp, server() as (url, calls):
        verify(binary.resolve(), Path(tmp), url, calls)
