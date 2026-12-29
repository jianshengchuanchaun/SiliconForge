"""Offline tests for the isolated Codex decision path. No CLI or model required."""
from copy import deepcopy
import http.client
import json
import os
from pathlib import Path
import subprocess
import sys
import threading
import tomllib
import unittest
from unittest.mock import patch

from sf_signoff import codex_turn as turn


KEY = "5c" * 32
ENDPOINT = (31824, KEY)
ARGS = {"port": ENDPOINT[0], "key": KEY, "model": turn.MODEL}


def encode(data):
    return json.dumps(data).encode()


def model(choice):
    return {"status": "completed", "model": turn.MODEL,
            "output": [{"type": "message", "role": "assistant", "status": "completed",
                        "content": [{"type": "output_text", "text": choice}]}]}


def transcript(choice):
    return [{"type": "thread.started"},
            {"type": "item.completed", "item": {"type": "error", "severity": "warning",
                                                "message": turn.METADATA_WARNING}},
            {"type": "turn.started"},
            {"type": "item.completed", "item": {"type": "agent_message", "text": choice}},
            {"type": "turn.completed"}]


def lines(events):
    return b"\n".join(map(encode, events))


class LocalDecisions(unittest.TestCase):
    def test_stage_ballots(self):
        for stage in ("synth", "place", "route", "stream", "sta", "repair", "verify", "verify-repaired"):
            prompt, label = turn.ballot(stage)
            self.assertEqual(label, stage.upper().replace("-", "_"))
            self.assertIn(label, prompt)
            self.assertIn("STOP", prompt)
            self.assertLess(len(prompt), 320)
            for choice in (label, "STOP"):
                self.assertEqual(choice, turn.model_result(model(choice), label))
                self.assertEqual(turn.receipt(lines(transcript(choice)), choice),
                                 dict(engine="codex-exec-local", decision=choice, ok=True,
                                      model_turns=1, release_allowed=False))
        for invalid in ("", "signoff", "publish", "verify && upload", "synth\n"):
            with self.assertRaises(turn.Failure):
                turn.ballot(invalid)

    def test_only_pinned_local_endpoint(self):
        self.assertEqual(turn.credentials(encode(ARGS)), ENDPOINT)
        invalid = [dict(ARGS, host="localhost"), dict(ARGS, model="alternate"),
                   dict(ARGS, key=KEY + "\n"), dict(ARGS, key=KEY[:-1]), dict(ARGS, key=KEY.upper())]
        invalid.extend(dict(ARGS, port=x) for x in (True, -1, 0, 80, 65536, 12345.0, "34567"))
        for raw in [encode(x) for x in invalid] + [b'{"port":9999,' + encode(ARGS)[1:], b" " * 513]:
            with self.assertRaises(turn.Failure):
                turn.credentials(raw)

    def test_no_unexpected_model_output(self):
        reply = model("VERIFY")
        for invalid in (model("verify"), model("VERIFY\n"), model("VERIFY_REPAIRED"),
                        model("VERIFY STOP"), dict(reply, status="incomplete"),
                        dict(reply, model="wrong"), dict(reply, output=reply["output"] * 2),
                        dict(reply, output=[dict(reply["output"][0], tool_calls=[{}])]),
                        dict(reply, output=[dict(reply["output"][0], status="incomplete")])):
            with self.assertRaises(turn.Failure):
                turn.model_result(invalid, "VERIFY")

    def test_exact_codex_receipt_and_zero_tool_items(self):
        valid = transcript("STA")
        for events in (transcript("STOP"), valid[:-1], valid + valid,
                       valid[:3] + [{"type": "item.started"}] + valid[3:],
                       valid[1:]):
            with self.assertRaises(turn.Failure):
                turn.receipt(lines(events), "STA")
        for i, changes in ((1, {"message": "unexpected"}), (1, {"severity": "error"}),
                           (3, {"type": "command_execution"}), (3, {"text": "STA\n"})):
            bad = deepcopy(valid)
            bad[i]["item"].update(changes)
            with self.assertRaises(turn.Failure):
                turn.receipt(lines(bad), "STA")

    def test_direct_loopback_request_never_follows_redirects(self):
        with patch.object(turn.http.client, "HTTPConnection") as factory:
            client = factory.return_value
            reply = client.getresponse.return_value
            reply.status = 200
            reply.read.return_value = encode(model("REPAIR"))
            self.assertEqual(turn.infer(*ENDPOINT, "repair"), "REPAIR")
            factory.assert_called_once_with("127.0.0.1", ENDPOINT[0], timeout=45)
            method, path, body, headers = client.request.call_args.args
            self.assertEqual((method, path), ("POST", "/v1/responses"))
            self.assertEqual(headers["Authorization"], "Bearer " + KEY)
            payload = json.loads(body)
            self.assertEqual(payload["input"], turn.ballot("repair")[0])
            self.assertEqual(payload["tools"], [])
            self.assertFalse(payload["store"] or payload["stream"])
            self.assertNotIn(KEY, body)
            reply.status = 307
            with self.assertRaises(turn.Failure):
                turn.infer(*ENDPOINT, "repair")
            self.assertEqual(factory.call_count, 2)
            self.assertEqual(client.request.call_count, 2)
            self.assertEqual(client.close.call_count, 2)

    def test_broker_rejects_wrong_key_and_modified_prompt_before_inference(self):
        for use_key, expected in ((False, "request_denied"), (True, "prompt_mismatch")):
            with turn.Broker("route", ENDPOINT) as broker, patch.object(turn, "infer") as infer:
                worker = threading.Thread(target=broker.handle_request, daemon=True)
                worker.start()
                conn = http.client.HTTPConnection(turn.LOCAL, broker.server_port, timeout=4)
                token = broker.token if use_key else "untrusted"
                body = {"model": turn.MODEL, "input": [{"role": "user", "content": [{"text": "other"}]}]}
                try:
                    conn.request("POST", "/v1/responses", encode(body), {"Authorization": "Bearer " + token})
                    self.assertEqual(conn.getresponse().status, 400)
                    self.assertEqual(broker.error, expected)
                    infer.assert_not_called()
                finally:
                    conn.close()
                    worker.join(timeout=5)

    def test_broker_discards_context_and_can_be_used_only_once(self):
        prompt = turn.ballot("route")[0]
        with turn.Broker("route", ENDPOINT) as broker, patch.object(turn, "infer", return_value="ROUTE") as infer:
            worker = threading.Thread(target=broker.serve_forever, args=(0.02,), daemon=True)
            worker.start()

            def send(token, text):
                obj = {"model": turn.MODEL, "input": [{"role": "user", "content": [{"text": text}]}],
                       "instructions": "discard-context", "tools": [{"name": "unused_tool"}]}
                conn = http.client.HTTPConnection(turn.LOCAL, broker.server_port, timeout=4)
                try:
                    conn.request("POST", "/v1/responses", encode(obj), {"Authorization": "Bearer " + token})
                    response = conn.getresponse()
                    return response.status, response.read()
                finally:
                    conn.close()
            try:
                self.assertNotEqual(broker.token, KEY)
                code, body = send(broker.token, prompt)
                self.assertEqual(code, 200)
                self.assertIn(b"response.completed", body)
                self.assertIn(b"ROUTE", body)
                for value in (KEY, broker.token, "discard-context", "unused_tool"):
                    self.assertNotIn(value.encode(), body)
                self.assertEqual(send(broker.token, prompt)[0], 400)
                infer.assert_called_once_with(*ENDPOINT, "route")
                self.assertEqual(broker.error, "request_denied")
            finally:
                broker.shutdown()
                worker.join()

    def test_cli_failure_does_not_disclose_secrets(self):
        result = subprocess.run([sys.executable, "-I", "-B", "-X", "utf8", turn.__file__,
                                 "--codex", "private-name", "--stage", "route"],
                                input=encode(ARGS), timeout=15, capture_output=True)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(json.loads(result.stdout), {"ok": False, "error": "invalid_executable"})
        self.assertEqual(result.stderr, b"")

    def test_isolated_home_is_removed_even_on_no_model_call(self):
        exe = str(Path(sys.executable).resolve())
        with patch.dict(os.environ, {"OPENAI_API_KEY": KEY, "LOCAL_QWEN_TOKEN": KEY}), \
                patch.object(turn, "executable", return_value=exe), \
                patch.object(turn, "own_children", return_value=None), patch.object(turn, "stop"), \
                patch.object(turn.subprocess, "Popen") as launch:
            observed = {}

            def inspect(prompt, timeout):
                opts = launch.call_args.kwargs
                env = opts["env"]
                home = Path(env["CODEX_HOME"])
                observed["root"] = home.parent
                self.assertEqual(Path(env["HOME"]), home)
                self.assertEqual(list(opts["cwd"].iterdir()), [])
                self.assertNotIn(KEY, json.dumps(env))
                self.assertNotIn(KEY, str(launch.call_args.args))
                self.assertEqual(prompt.decode(), turn.ballot("place")[0])
                raw = (home / "config.toml").read_text("utf8")
                self.assertNotIn(KEY, raw)
                self.assertNotIn(env["LOCAL_QWEN_TOKEN"], raw)
                config = tomllib.loads(raw)
                self.assertFalse(config["agents"]["enabled"] or config["features"]["shell_tool"])
                self.assertEqual(config["web_search"], "disabled")
                self.assertNotIn("mcp_servers", config)
                provider = config["model_providers"]["local_only"]
                self.assertTrue(provider["base_url"].startswith("http://127.0.0.1:"))
                self.assertFalse(provider["requires_openai_auth"] or provider["supports_websockets"])
                return lines(transcript("PLACE")), None

            launch.return_value.communicate.side_effect = inspect
            launch.return_value.returncode = 0
            with self.assertRaisesRegex(turn.Failure, "missing_decision"):
                turn.run(exe, "place", ENDPOINT)
            self.assertFalse(observed["root"].exists())


if __name__ == "__main__":
    unittest.main()
