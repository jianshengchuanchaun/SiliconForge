"""Offline full-chip profile, bridge and job regressions using synthetic data."""
from contextlib import ExitStack, redirect_stdout
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

if __package__:
    from .sf_signoff import bridge
    from .test_sf_reports import drc, lvs
else:
    from sf_signoff import bridge
    from test_sf_reports import drc, lvs

# The bridge uses absolute imports when started as an isolated Python worker.
# Patch the exact same module when unittest loads this file as a package.
chip = sys.modules[bridge.Chip.__module__]
GDS = b"synthetic hierarchy"
SOURCE = b".subckt CHILD A B\n.ends CHILD\n.SUBCKT DEMO A B\nX0 A B CHILD\n.ends DEMO\n"
HOST = "designer@eda-test.example.invalid"
REPORTS = {
    "drc": ("drc.summary", drc().encode()),
    "lvs": ("lvs.report", lvs().replace("('SOURCE')", "('DEMO')")
            .replace("DEMO SOURCE", "DEMO DEMO").encode()),
}


class FullChipTests(unittest.TestCase):
    def setUp(self):
        use = ExitStack()
        self.addCleanup(use.close)
        self.root = Path(use.enter_context(tempfile.TemporaryDirectory())).resolve()
        use.enter_context(patch.dict(os.environ, {}, clear=True))
        self.profile = self.root / "profile.json"
        self.source = self.root / "design.cdl"
        self.source.write_bytes(SOURCE)
        assets = {"hier.gds": GDS, "demo.map": b"EXAMPLE drawing 3 1\n"}
        for name, data in assets.items():
            (self.root / name).write_bytes(data)
        self.manifest = {
            "schema": "siliconforge.chip.v1", "kit": "Example process",
            "stack": "SYNTH", "stack_confirmed": False, "cell": "DEMO",
            "deck_versions": {"drc": "test", "lvs": "test"}, "release_allowed": False,
            "deck_hashes": {k: chip.digest(k.encode()) for k in REPORTS},
            "layout": "hier.gds", "layermap": "demo.map",
            "runner_sha256": chip.digest(b"local-test-runner"),
            "asset_hashes": {k: chip.digest(v) for k, v in assets.items()},
        }
        self.raw = json.dumps(self.manifest).encode()
        self.profile.write_bytes(self.raw)
        self.cells = [{"name": "DEMO", "top": True}, {"name": "CHILD", "top": False}]
        use.enter_context(patch.object(chip, "cli", side_effect=self.inspect))
        # Never start SSH, a local program or an EDA worker, including on test failure.
        use.enter_context(patch.object(chip.subprocess, "run",
                                       side_effect=AssertionError("Unexpected external command")))

    def inspect(self, _exe, op, layout, *args):
        self.assertEqual(layout, self.root / "hier.gds")
        if op == "inspect":
            return {"cells": self.cells, "dbu_m": 1e-9}
        self.assertEqual(op, "check-layers")
        self.assertEqual(args, (self.root / "demo.map",))
        return {"used_pairs": 2, "covered_pairs": 1, "missing_count": 1,
                "ambiguous_pairs": 0, "missing_pairs": [[8, 9]]}

    def read(self, source=None, **overrides):
        raw = json.dumps({**self.manifest, **overrides}).encode()
        return chip.Chip(self.profile, raw, "mock-cli", source)

    def invoke(self, mode, *extra, data=GDS, **env):
        args = ["bridge.py", "--profile", str(self.profile), "--cli", "mock-cli",
                "--mode", mode, *map(str, extra)]
        stdout = io.StringIO()
        with io.TextIOWrapper(io.BytesIO(data)) as stdin, patch.object(sys, "argv", args), \
                patch.object(sys, "stdin", stdin), patch.dict(os.environ, env), \
                redirect_stdout(stdout):
            bridge.main()
        return json.loads(stdout.getvalue())

    def test_profile_preserves_unresolved_layers_and_missing_lvs_input(self):
        info = self.invoke("pdk")
        self.assertEqual(info["scope"], "full_chip")
        self.assertEqual(info["profile_sha256"], chip.digest(self.raw))
        self.assertEqual(info["reference_sha256"], chip.digest(GDS))
        self.assertFalse(info["lvs_ready"])
        self.assertIsNone(info["source_sha256"])
        self.assertFalse(info["release_allowed"])
        self.assertEqual(info["missing_pairs"], [[8, 9]])
        self.assertNotIn("EXAMPLE", json.dumps(info))
        self.assertNotIn(self.root.name, json.dumps(info))
        with_source = self.invoke("pdk", "--source", self.source)
        self.assertTrue(with_source["lvs_ready"])
        self.assertEqual(with_source["source_sha256"], chip.digest(SOURCE))
        self.assertEqual(with_source["profile_sha256"], info["profile_sha256"])
        self.assertFalse((self.root / "runs").exists())

    def test_context_warnings_use_explicit_pairs(self):
        report={"layers":[[1,1],[2,3]]}
        config={"context_layers":{"Die":[1,1],"Inner":[2,1]}}
        self.assertEqual(chip.context_check(config,report)["absent_context_layers"],["Inner"])
        report["layers"].append([2,1])
        self.assertEqual(chip.context_check(config,report)["context_status"],"PAIRS_PRESENT")
        self.assertEqual(chip.context_check({},report),{})
        for bad in ([], {"one":[-1,2]}, {"one":[True,2]}, {"bad label":[4,2]}):
            with self.assertRaises(ValueError):
                chip.context_check({"context_layers":bad},report)

    def test_perimeter_requires_both_declared_layers(self):
        spec = {"context_layers":{"CHIPEDGE":[1, 0],"GUARDEDG":[2, 0]}}
        for layers, status in [([], "MISSING_OUTER"), ([[1, 0]], "MISSING_INNER"),
                               ([[1, 0],[2, 0]], "PAIR_PRESENT")]:
            self.assertEqual(chip.context_check(spec, {"layers":layers})["boundary_context"], status)
        single = {"context_layers":{"CHIPEDGE":[1, 0]}}
        self.assertNotIn("boundary_context", chip.context_check(single, {"layers":[[1, 0]]}))

    def test_progress_never_implies_verdict(self):
        dest = self.root/"sf-test"/"checked"
        dest.mkdir(parents=True)
        job = chip.RemoteJob([], self.read().info, dest, "drc")
        for status in [b"active", b"active\nOPS COMPLETE = 11 OF 10  ELAPSED TIME = 1",
                       b"active\nOPS COMPLETE = 10 OF 10  ELAPSED TIME = 4"]:
            with patch.object(job, "request", return_value=status):
                self.assertIsNone(job.poll())
            data = json.loads((dest.parent/"progress.json").read_bytes())
            self.assertEqual(data["run_id"], "sf-test")
            self.assertEqual(data.get("ops"), 10 if b"10 OF" in status else None)
            self.assertNotIn("status", data)
            self.assertFalse((dest.parent/"result.json").exists())
        with patch.object(job, "request", return_value=b"active\nRDB_BYTES 10463691038\nLOG_AGE 124"):
            self.assertIsNone(job.poll())
        data = json.loads((dest.parent/"progress.json").read_bytes())
        self.assertEqual(data["rdb_bytes"],10463691038)
        self.assertEqual(data["log_age_s"],124)
        self.assertNotIn("status",data)
        with patch.object(job, "request", return_value=b"0"):
            self.assertEqual(job.poll(), 0)
        with patch.object(job, "request", return_value=b"unrecognized"):
            with self.assertRaises(ValueError):
                job.poll()

    def test_profile_validation_precedes_run(self):
        for changes in ({"release_allowed": True}, {"runner_sha256": "bad"},
                        {"runner_sha256": "x" * 64}, {"cell": "DEMO OTHER"},
                        {"stack_confirmed": "yes"}, {"asset_hashes": {}}):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.read(**changes)
        for name in self.manifest["asset_hashes"]:
            path = self.root / name
            old = path.read_bytes()
            path.write_bytes(old + b"changed")
            with self.subTest(asset=name), self.assertRaises(ValueError):
                self.read()
            path.write_bytes(old)

    def test_top_must_be_unique_and_match(self):
        for names in ([], ["OTHER"], ["DEMO", "SECOND"]):
            self.cells = [{"name": name, "top": True} for name in names]
            with self.subTest(names=names), self.assertRaises(ValueError):
                self.read()

    def test_source_requires_one_exact_top_and_no_unresolved_dependencies(self):
        for data in (b"", b"* no subcircuit\n", b".SUBCKT demo A B\n.ends\n",
                     b".SUBCKT OTHER A B\n.ends\n", SOURCE + SOURCE, SOURCE + b"\0",
                     SOURCE + b".include other.cdl\n", SOURCE + b"   .LIB models\n"):
            self.source.write_bytes(data)
            with self.subTest(data=data), self.assertRaises(ValueError):
                self.invoke("pdk", "--source", self.source)

    def test_pinned_cdl_and_explicit_override(self):
        hashes = dict(self.manifest["asset_hashes"])
        hashes[self.source.name] = chip.digest(SOURCE)
        self.manifest.update(source=self.source.name, asset_hashes=hashes)
        self.assertEqual(self.read().info["source_sha256"], chip.digest(SOURCE))
        alternate = self.root / "alternate.cdl"
        alternate.write_bytes(b".subckt DEMO A B\n.ends DEMO\n")
        self.assertEqual(self.read(alternate).info["source_sha256"], chip.hash_file(alternate))
        self.source.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            self.read(alternate)

    def test_bridge_rejects_stale_profile_hash_and_replaced_layout(self):
        bad = chip.digest(b"other input")
        for options, kwargs in [
            (["--fingerprint", bad], {}),
            ([], {"SF_EXPECT_PROFILE_SHA256": bad}),
            ([], {"SF_EXPECT_GDS_SHA256": bad}),
            ([], {"SF_EXPECT_GDS_SHA256": chip.digest(GDS), "data": GDS + b"changed"}),
            ([], {"SF_EXPECT_SOURCE_SHA256": chip.digest(SOURCE)}),
            (["--source", self.source], {"SF_EXPECT_SOURCE_SHA256": bad}),
        ]:
            with self.subTest(options=options, kwargs=kwargs), self.assertRaises(ValueError):
                self.invoke("drc", "--eda-host", HOST, *options, **kwargs)
        self.assertFalse((self.root / "runs").exists())

    def test_rejects_full_chip_edits_and_missing_lvs_source(self):
        for mode in ("repair", "lvs", "both"):
            with self.subTest(mode=mode), self.assertRaises(ValueError):
                self.invoke(mode, "--eda-host", HOST)
        with self.assertRaises(ValueError):
            self.invoke("repair", "--source", self.source, "--eda-host", HOST)
        self.assertFalse((self.root / "runs").exists())

    def test_host_must_be_explicit_and_cannot_contain_options(self):
        kit = self.read()
        for host in (None, "", "-V", "a@@host", "u@-host", "host x", "a:b",
                     "u@host\nother", "host;extra", "u@a/b", "u@a$other"):
            with self.subTest(host=host), self.assertRaises(ValueError):
                kit.run(GDS, "drc", host)
        for host in (HOST, "eda-host", "127.0.0.1"):
            cmd = chip.ssh(host)
            self.assertEqual(cmd[-1], host)
            self.assertIn("StrictHostKeyChecking=yes", cmd)
            self.assertIn("BatchMode=yes", cmd)
            self.assertIn("ForwardAgent=no", cmd)
        self.assertFalse((self.root / "runs").exists())

    def test_failed_upload_hash_stops_before_launch(self):
        root = self.root / "sf-job"
        dest = root / "checked"
        dest.mkdir(parents=True)
        job = chip.RemoteJob(chip.ssh(HOST), self.read().info, dest, "drc")
        with patch.object(job, "request", side_effect=[b"", b"wrong-hash  input.gds"]) as request:
            with self.assertRaisesRegex(ValueError, "Uploaded file differs"):
                job.execute(GDS, None)
            self.assertEqual(request.call_count, 2)

    def test_unavailable_worker_is_blocked_and_does_not_grant_release(self):
        with patch.object(chip.RemoteJob, "execute", side_effect=OSError("synthetic error")):
            result = self.invoke("both", "--eda-host", HOST, "--source", self.source,
                                 "--fingerprint", chip.digest(self.raw),
                                 SF_EXPECT_PROFILE_SHA256=chip.digest(self.raw),
                                 SF_EXPECT_SOURCE_SHA256=chip.digest(SOURCE),
                                 SF_EXPECT_GDS_SHA256=chip.digest(GDS))
        self.assertEqual(result["outcome"], "BLOCKED")
        self.assertFalse(result["release_allowed"])
        self.assertFalse(result["repair_accepted"])
        self.assertEqual(result["human_approval"], "PENDING")
        self.assertEqual(result["checked"]["layout_sha256"], chip.digest(GDS))
        for kind in ("drc", "lvs"):
            self.assertNotEqual(result["checked"][kind]["status"], "PASS")
        run = self.root / "runs" / result["run_id"]
        self.assertEqual(json.loads((run / "result.json").read_bytes()), result)
        self.assertFalse((run / "candidate.gds").exists())

    def save_job(self, dest, kind, report=None):
        name, default = REPORTS[kind]
        report = default if report is None else report
        record = {k: self.manifest[k] for k in ("runner_sha256", "stack", "kit", "cell")}
        record.update(mode=kind, release_allowed=False, inputs_unchanged=True, exit_code=0,
                      layout_sha256=chip.digest(GDS), deck_sha256=self.manifest["deck_hashes"][kind],
                      report_sha256={name: chip.digest(report)})
        if kind == "lvs":
            record["input_sha256"] = {"source.cdl": chip.digest(SOURCE)}
        (dest / name).write_bytes(report)
        (dest / (kind + ".job.json")).write_bytes(json.dumps(record).encode())
        return record

    def test_confirm_job_rejects_missing_or_mismatched_evidence(self):
        info = self.read(self.source).info
        bad = chip.digest(b"unrelated")
        for kind, (name, report) in REPORTS.items():
            path = self.root / (kind + ".job.json")
            (self.root / name).write_bytes(report)
            with self.subTest(kind=kind, missing=True), self.assertRaises(ValueError):
                chip.confirm_job(self.root, kind, info, 0)
            valid = self.save_job(self.root, kind)
            self.assertEqual(chip.confirm_job(self.root, kind, info, 0), valid)
            changes = dict(mode="other", release_allowed=True, inputs_unchanged=False, exit_code=1,
                           runner_sha256=bad, stack="OTHER", kit="OTHER", cell="OTHER",
                           layout_sha256=bad, deck_sha256=bad, report_sha256={name: bad})
            if kind == "lvs":
                changes["input_sha256"] = {"source.cdl": bad}
            for field, value in changes.items():
                path.write_bytes(json.dumps({**valid, field: value}).encode())
                with self.subTest(kind=kind, field=field), self.assertRaises(ValueError):
                    chip.confirm_job(self.root, kind, info, 0)
            self.save_job(self.root, kind)
            (self.root / name).write_bytes(report + b"modified")
            with self.subTest(kind=kind, tampered=True), self.assertRaises(ValueError):
                chip.confirm_job(self.root, kind, info, 0)

    def test_only_verified_reports_can_pass_and_never_authorize_release(self):
        def fetch(job):
            self.save_job(job.dest, job.kind)

        with patch.object(chip.RemoteJob, "execute", return_value=0), \
                patch.object(chip.RemoteJob, "fetch", fetch):
            result = self.invoke("both", "--source", self.source, "--eda-host", HOST)
        self.assertEqual(result["outcome"], "CHECKED")
        for kind in REPORTS:
            self.assertEqual(result["checked"][kind]["status"], "PASS")
        self.assertFalse(result["release_allowed"])
        self.assertFalse(result["repair_accepted"])
        self.assertEqual(result["human_approval"], "PENDING")

    def test_malformed_job_types_are_validation_errors(self):
        info = self.read(self.source).info
        valid = self.save_job(self.root, "lvs")
        for rc in (False, 0.0):
            with self.subTest(rc=rc), self.assertRaises(ValueError):
                chip.confirm_job(self.root, "lvs", info, rc)
        for field, bad_values in [("exit_code", (False, 0.0)), ("input_sha256", (None, [])),
                                  ("report_sha256", (None, []))]:
            for value in bad_values:
                record = {**valid, field: value}
                (self.root / "lvs.job.json").write_bytes(json.dumps(record).encode())
                with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                    chip.confirm_job(self.root, "lvs", info, 0)

    def test_incomplete_reports_and_nonzero_exit_cannot_pass(self):
        def fetch(job):
            if report is None:
                (job.dest / "drc.summary").write_bytes(drc().encode())
            else:
                self.save_job(job.dest, job.kind, report)

        for rc, report, outcome in [
            (0, None, "BLOCKED"),
            (0, b"incomplete report\n", "INCONCLUSIVE"),
            (0, drc().replace("DEMO", "OTHER").encode(), "INCONCLUSIVE"),
            (1, drc().encode(), "BLOCKED"),
        ]:
            with self.subTest(rc=rc, report=report), patch.object(chip.RemoteJob, "execute", return_value=rc), \
                    patch.object(chip.RemoteJob, "fetch", fetch):
                result = self.invoke("drc", "--eda-host", HOST)
                self.assertEqual(result["outcome"], outcome)
                self.assertEqual(result["checked"]["drc"]["status"], "UNKNOWN")
                self.assertEqual(result["checked"]["lvs"]["status"], "NOT_RUN")
                self.assertFalse(result["release_allowed"])


if __name__ == "__main__":
    unittest.main()
