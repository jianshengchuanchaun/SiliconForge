"""Offline tests of the status reader. All SSH transport is mocked."""
import contextlib
import io
import json
import os
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

if __package__:
    from .sf_signoff import monitor as m
else:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from sf_signoff import monitor as m


class MonitorTests(unittest.TestCase):
    def setUp(self):
        stack = contextlib.ExitStack()
        self.addCleanup(stack.close)
        self.root = Path(stack.enter_context(tempfile.TemporaryDirectory())).resolve()
        self.base = self.root / ".local/share/siliconforge"
        self.chip = self.base / "runs/sf-alpha-drc"
        self.block = self.base / "blocks11/sf-dig-beta"
        self.chip.mkdir(parents=True)
        self.proc = self.root / "proc"
        self.proc.mkdir()
        (self.proc / "uptime").write_text("1000.00 1337.50")
        self.calls = stack.enter_context(patch.object(m.subprocess, "run",
                                                      side_effect=AssertionError("unexpected SSH")))
        self.tasks = ["chip:sf-alpha", "block:sf-dig-beta"]
        self.out = str(self.root / "measurements")
        self.host = "test@eda.invalid"
        self.links = {}

    def process(self, pid, cwd, args):
        p = self.proc / str(pid)
        p.mkdir()
        self.links[str(p / "cwd")] = str(cwd)
        (p / "cmdline").write_bytes(args)
        fields = [0] * 22
        fields[0], fields[11], fields[12], fields[19], fields[21] = "R", 9900, 700, 90000, 123
        (p / "stat").write_text(str(pid) + " (calibre) " + " ".join(map(str, fields)))

    def read(self):
        # Simulate procfs on Windows without creating symlinks.
        with (patch.object(os, "sysconf", side_effect={"SC_CLK_TCK":100,
                    "SC_PAGE_SIZE":4096}.__getitem__, create=True),
                patch.object(os, "getuid", return_value=self.root.stat().st_uid, create=True),
                patch.object(os, "O_NOFOLLOW", getattr(os, "O_NOFOLLOW", 0), create=True),
                patch.object(os, "O_NONBLOCK", getattr(os, "O_NONBLOCK", 0), create=True),
                patch.object(os, "readlink", side_effect=self.links.__getitem__)):
            return m.probe(self.tasks, self.root, self.proc)

    def test_matching_process_and_stalled_log(self):
        (self.chip / "drc.log").write_bytes(
            b"private text\nOPS COMPLETE = 123 OF 400  ELAPSED TIME = 7\n"
            b"DEMO.W.1 = INT X < 0.5 PRIVATE RULE\n")
        os.utime(self.chip / "drc.log", (1000, 1000))
        (self.chip / "drc.results").write_bytes(b"no raw data")
        self.process(34, self.chip, b"/bin/calibre\0-drc\0-hier\0")
        self.process(35, self.chip, b"/bin/calibre\0-lvs\0")
        self.process(36, self.chip, b"/bin/wrong\0-drc\0")
        self.process(37, self.root, b"/bin/calibre\0-drc\0")
        with patch.object(os, "open", wraps=os.open) as opened:
            task, missing = self.read()
        self.assertFalse(any(Path(c.args[0]).parent == self.proc / "37" for c in opened.call_args_list))
        self.assertEqual(task["pid"], 34)
        self.assertEqual(task["state"], "LOG_STALE")
        self.assertEqual(task["cpu_percent"], 106.0)
        self.assertEqual(task["rss_kb"], 492)
        self.assertEqual(task["elapsed_s"], 100)
        self.assertEqual(task["log_elapsed_s"], 7)
        self.assertEqual(task["ops"], 123)
        self.assertEqual(task["rdb_bytes"], 11)
        self.assertEqual(task["last_operation"], "DEMO.W.1 INT")
        self.assertNotIn("PRIVATE", json.dumps(task))
        self.assertEqual(missing["state"], "NO_CONTACT")
        self.assertNotIn("pid", missing)
        counters = self.proc / "34/stat"
        counters.write_text(counters.read_text().replace(") R ", ") T "))
        paused = self.read()[0]
        self.assertEqual(paused["state"], "PAUSED")
        self.assertNotIn("paused", paused)
        self.assertEqual(paused["pid"], 34)

    def test_block_active_stage_and_receipts_are_not_verdicts(self):
        for kind in ("drc", "lvs"):
            (self.block / kind).mkdir(parents=True)
        stage = self.block / "lvs"
        (stage / "lvs.log").write_bytes(b"LVS...")
        self.process(10, stage, b"/bin/calibre\0-lvs\0")
        item = self.read()[1]
        self.assertEqual((item["kind"], item["state"]), ("lvs", "RUNNING"))
        self.links[str(self.proc / "10/cwd")] = "elsewhere"
        self.assertEqual(self.read()[1]["state"], "NO_CONTACT")
        job = dict(schema="siliconforge.gf22-block-job.v1", mode="lvs", release_allowed=False,
                   exit_code=0, inputs_unchanged=True, report_sha256={"lvs.report":"a"*64})
        (stage / "job.json").write_text(json.dumps(job))
        self.assertEqual(self.read()[1]["state"], "RECEIPT_ERROR")
        (stage / "lvs.report").write_bytes(b"mismatch")
        row = self.read()[1]
        self.assertEqual(row["state"], "RECEIPT_READY")
        self.assertNotIn("PASS", json.dumps(row))
        (stage / "job.json").write_text('{"bad"')
        self.assertEqual(self.read()[1]["state"], "RECEIPT_ERROR")

    def test_only_explicit_valid_requests(self):
        for spec in ("chip:sf-../out", "block:SF-ab", "chip:sf-x;id", "other:sf-id", "chip:sf-"+"a"*73):
            with self.assertRaises(ValueError):
                m.snapshot(self.host, self.out, [spec])
        for host in ("-oProxyCommand=no", "user@host extra", "host\ncmd"):
            with self.assertRaises(ValueError):
                m.snapshot(host, self.out, self.tasks)
        with self.assertRaises(ValueError):
            m.snapshot(self.host, self.out, ["chip:sf-same","block:sf-same"])
        self.calls.assert_not_called()
        self.assertFalse(Path(self.out).exists())

    def test_unrelated_local_output_is_not_replaced(self):
        path = Path(self.out) / "sf-alpha/progress.json"
        path.parent.mkdir(parents=True)
        data = json.dumps({"run_id": "sf-different", "timestamp": 99})
        path.write_text(data)
        with self.assertRaises(ValueError):
            m.snapshot(self.host, self.out, self.tasks)
        self.calls.assert_not_called()
        self.assertEqual(path.read_text(), data)

    def test_mocked_round_trip_and_invalid_response_keeps_previous_snapshot(self):
        def transport(args, input, **opts):
            query = json.loads(input)
            self.assertEqual(query["tasks"], self.tasks)
            self.assertIn("StrictHostKeyChecking=yes", args)
            self.assertIn("BatchMode=yes", args)
            self.assertIn("ForwardAgent=no", args)
            self.assertNotIn("sf-alpha", args[-1])
            payload = "SF_MONITOR " + query["token"] + " " + json.dumps(self.read())
            return SimpleNamespace(returncode=0, stdout=payload.encode())
        self.calls.side_effect = transport
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            self.assertEqual(m.main([self.host, self.out, *self.tasks]), 0)
        self.assertTrue(json.loads(buf.getvalue())["ok"])
        path = Path(self.out) / "sf-alpha/progress.json"
        original = path.read_bytes()
        self.assertEqual(json.loads(original)["host"], "eda.invalid")
        self.assertFalse(json.loads(original)["release_allowed"])
        self.assertTrue((Path(self.out) / "sf-dig-beta/progress.json").is_file())
        self.calls.side_effect = None
        self.calls.return_value = SimpleNamespace(returncode=0, stdout=b"SF_MONITOR wrong []\n")
        with self.assertRaises(ValueError):
            m.snapshot(self.host, self.out, self.tasks)
        rows = self.read()
        rows[-1]["run_id"] = "../unsafe"
        with patch.object(m, "fetch", return_value=rows), self.assertRaises(ValueError):
            m.snapshot(self.host, self.out, self.tasks)
        self.assertEqual(original, path.read_bytes())


if __name__ == "__main__":
    unittest.main()
