"""Offline contract checks. Optional live run uses the bundled synthetic pipe32 only."""
from copy import deepcopy
from pathlib import Path
from unittest import mock
import json
import os
import subprocess
import sys
import tempfile
import tomllib
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from sf_signoff import codex_bridge as bridge


OLD = "a" * 64
NEW = "b" * 64


def status():
    return dict(schema="siliconforge.db-status.v1", stage="init", revision=0,
                project_sha256="c" * 64, next="synth", release_allowed=False, head=OLD,
                history=[dict(head=OLD, actor="operator")])


class Step:
    def __init__(self):
        self.calls = []
        self.before = status()
        self.before["grant"] = dict(head=OLD, module="synth", actor="synth-agent")
        self.result = status()
        self.result.update(stage="synth", revision=1, next="place", head=NEW,
                           verification=dict(drc="NOT_RUN", lvs="NOT_RUN", erc="NOT_RUN"))
        self.result["history"].append(dict(head=NEW, actor="synth-agent", parent=OLD))
        self.after = dict(self.result, grant=None)
        self.catalog = dict(modules=[dict(id="synth", requires="init")])

    def call(self, name, **args):
        post = any(tool == "run_module" for tool, _ in self.calls)
        self.calls.append((name, args))
        return deepcopy(dict(design_status=self.after if post else self.before,
                             list_modules=self.catalog, run_module=self.result)[name])


class Bridge(unittest.TestCase):
    def test_no_model_no_inherited_keys_and_toml_quoting(self):
        with mock.patch.dict(os.environ, {"OPENAI_API_KEY": "fake", "CODEX_HOME": "outside",
                                         "API_SECRET": "fake", "HTTPS_PROXY": "external"}):
            env = bridge.environment(Path("isolated"))
        self.assertNotIn("OPENAI_API_KEY", env)
        self.assertNotIn("API_SECRET", env)
        self.assertEqual(env["CODEX_HOME"], "isolated")
        self.assertEqual(env["HTTPS_PROXY"], "http://127.0.0.1:1")
        db = Path('sample "rtl" 数据库') / "db"
        cli = Path("my programs") / "siliconforge"
        doc = tomllib.loads(bridge.config(cli, db, None))
        self.assertFalse(doc["analytics"]["enabled"])
        self.assertFalse(doc["feedback"]["enabled"])
        model = doc["model_providers"][doc["model_provider"]]
        self.assertEqual(model["base_url"], "http://127.0.0.1:1/v1")
        self.assertFalse(model["requires_openai_auth"])
        entry = doc["mcp_servers"][bridge.SERVER]
        self.assertEqual(entry["command"], str(cli))
        self.assertEqual(entry["args"], ["mcp", "--design-db", str(db)])
        self.assertEqual(entry["tool_timeout_sec"], 3600)
        self.assertEqual(entry["startup_timeout_sec"], 600)

    def test_single_grant_and_readback(self):
        client = Step()
        self.assertEqual(bridge.execute(client, "synth", OLD), client.result)
        self.assertEqual(client.calls, [("design_status", {}), ("list_modules", {}),
                                        ("run_module", dict(expected_head=OLD)),
                                        ("design_status", {})])

    def test_read_only_rejects_implicit_write_grant(self):
        client = Step()
        with self.assertRaises(bridge.Failure):
            bridge.execute(client, None, None)
        client.before["grant"] = None
        self.assertEqual(bridge.execute(client, None, None), status())
        self.assertEqual(client.calls, [("design_status", {})] * 2)

    def test_refuse_unexpected_or_stale_authority(self):
        with self.assertRaises(bridge.Failure):
            bridge.config("siliconforge", "db", "verify")
        for change in (lambda s: s.before["grant"].update(actor="other"),
                       lambda s: s.before.update(next="sta"),
                       lambda s: s.catalog["modules"][0].update(requires="route"),
                       lambda s: s.before["grant"].update(head=NEW),
                       lambda s: s.before.update(release_allowed=True)):
            client = Step()
            change(client)
            with self.assertRaises(bridge.Failure):
                bridge.execute(client, "synth", OLD)
            self.assertNotIn("run_module", [k for k, _ in client.calls])
        client = Step()
        with self.assertRaises(bridge.Failure):
            bridge.execute(client, "synth", NEW)
        self.assertEqual(client.calls, [("design_status", {})])

    def test_uncertain_commit_never_retries(self):
        for change in (lambda s: s.result["history"][-1].update(parent=NEW),
                       lambda s: s.after.update(grant=s.before["grant"]),
                       lambda s: s.result.update(project_sha256=NEW),
                       lambda s: s.result.update(release_allowed=True),
                       lambda s: s.after.update(head=OLD),
                       lambda s: s.result["verification"].update(lvs="PASS")):
            client = Step()
            change(client)
            with self.assertRaises(bridge.Failure):
                bridge.execute(client, "synth", OLD)
            self.assertEqual([k for k, _ in client.calls].count("run_module"), 1)

    def test_errors_do_not_disclose_input_paths(self):
        proc = subprocess.run([sys.executable, "-I", "-B", bridge.__file__, "status",
                               "--cli", "unused-path", "--db", "unused-path"],
                              capture_output=True, timeout=20)
        self.assertNotEqual(proc.returncode, 0)
        self.assertNotIn(b"unused-path", proc.stdout + proc.stderr)
        message = json.loads(proc.stdout)
        self.assertFalse(message["ok"] or message["release_allowed"])

    @unittest.skipUnless(os.environ.get("SF_CODEX_BRIDGE_TEST_CLI"),
                         "optional public demo with an installed Codex app-server and Studio CLI")
    def test_live_public_demo(self):
        cli = Path(os.environ["SF_CODEX_BRIDGE_TEST_CLI"]).resolve(strict=True)
        codex = os.environ.get("SF_CODEX_BRIDGE_TEST_EXE", "codex")
        with tempfile.TemporaryDirectory() as scratch:
            db = Path(scratch) / "db"
            demo = cli.parent / "examples/rtl/pipe32/project.json"
            state = json.loads(subprocess.check_output([cli, "db", "init", demo, db], timeout=120))
            for phase in bridge.STEPS:
                response = bridge.run("step", codex, cli, db, phase, state["head"])
                self.assertTrue(response["ok"])
                self.assertEqual(response["model_turns"], 0)
                self.assertEqual(response["calls"].count("run_module"), 1)
                state = response["status"]
                self.assertEqual(state["stage"], phase)
            self.assertEqual(bridge.run("status", codex, cli, db)["status"], state)
            self.assertEqual((state["top"], state["timing"]["status"]), ("pipe32", "PASS"))


if __name__ == "__main__":
    unittest.main()
