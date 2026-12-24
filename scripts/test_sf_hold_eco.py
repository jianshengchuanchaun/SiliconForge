"""Synthetic hold ECO fixtures with nonstandard names. No PDK, executable or network required."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from sf_signoff import hold_eco as eco


def fixture():
    tech = dict(schema="siliconforge.fabric.v1", drive_outputs={"DFF": "Y", "AND2": "Z"},
                dbu_per_micron=1000, row_sites=2000, site=100, panel_rows=4, timing_sweeps=3)
    mapping = {"cells": {"DFF": {"pins": {"D": "DI"}}}}
    cells = []
    for i in "abc":
        cells.extend([dict(kind="DFF", name=i, pins=dict(DI="in"+i, Y="out"+i, CLK="clock")),
                      dict(kind="AND2", name="mux"+i, pins=dict(A="out"+i, B="en", Z="in"+i))])
    synth = dict(schema="siliconforge.synthesis.v1", top="chip", ports=["clock", "en"], instances=cells)
    caps = {"in"+c: float(i) for i, c in enumerate("cba", 1)}
    caps.update({"out"+c: 1.0 for c in "abc"})
    hold = dict(wns_ns=.052, endpoint="pin:a/DI", startpoint="pin:a/Y",
                critical_path=[dict(id="pin:a/DI", net="ina")],
                violations=0, violating_endpoints=[])
    sta = dict(schema="siliconforge.sta.v1", top="chip", synthetic=False, timed_nets=len(caps),
               corner="fast", hold=hold, setup=dict(wns_ns=.8))
    return tech, mapping, synth, sta, caps


def database(root, post=False):
    """Build an isolated, pinned test chain with distinct SDC and timing bundle paths."""
    tech, mapping, synth, sta, caps = fixture()
    encode, sha = eco.encode, eco.sha
    spef = ("*C_UNIT 1 FF\n" + "".join(f"*D_NET {k} {v}\n" for k, v in caps.items())).encode()
    files = {"tech.json": encode(tech), "map.json": encode(mapping), "chip.v": b"rtl", "lib/cells.gds": b"cells"}
    p = dict(schema="siliconforge.rtl-project.v1", tech="tech.json", rtl="chip.v", map="map.json",
             library="lib/cells.gds", sha256={k: sha(v) for k, v in files.items()},
             timing=dict(sdc="in/chip.sdc", library="timing.json", sdc_sha256=sha(b"SDC"),
                         library_sha256=sha(b"liberty")))
    files["project.json"] = encode(p)
    synth.update(map_sha256=sha(files["map.json"]), rtl_sha256=sha(b"rtl"), mapped_sha256=sha(b"mapped"))
    build = dict(project_sha256=sha(files["project.json"]), mapped_sha256=sha(b"mapped"),
                 layout_sha256=sha(b"layout"), top="chip", global_route={})
    db = root / "db"
    parent = None

    def revision(i, stage, items):
        nonlocal parent
        directory = db / f"r{i}"
        for name, raw in items.items():
            f = directory / name
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_bytes(raw)
        rev = encode(dict(schema="siliconforge.revision.v1", revision=i, stage=stage, parent=parent,
                          files={k: sha(v) for k, v in items.items()}))
        (directory / "manifest.json").write_bytes(rev)
        parent = sha(rev)

    revision(0, "init", {**{"inputs/"+k: v for k, v in files.items()},
                         "constraints.sdc": b"SDC", "timing-library.json": b"liberty"})
    for i, stage in enumerate(("synth", "place", "route"), 1):
        revision(i, stage, {"index.json": b"{}"})
    revision(4, "stream", {"artifacts/result.json": encode(build), "artifacts/synth.json": encode(synth),
                           "artifacts/layout.gds": b"layout", "artifacts/mapped.v": b"mapped"})
    sta.update(mapped_sha256=sha(b"mapped"), sdc_sha256=sha(b"SDC"), library_sha256=sha(b"liberty"),
               parasitics={"spef_sha256": sha(spef)})
    b = dict(stage="pre_fill_routing", stream_head=parent, layout_sha256=sha(b"layout"),
             mapped_sha256=sha(b"mapped"), project_sha256=sha(files["project.json"]),
             sdc_sha256=sha(b"SDC"), library_sha256=sha(b"liberty"))
    sta["binding"] = b
    revision(5, "sta", {"timing.json": encode(sta), "routing.spef": spef})
    if post:
        revision(6, "verify", {"input.gds": b"filled", "fill-report.json": b"fill"})
        b.update(stage="post_fill_estimate", verify_head=parent, checked_sha256=sha(b"filled"),
                 fill_sha256=sha(b"fill"), pex_sha256=sha(b"extraction"))
        pf = root / "postfill"
        pf.mkdir()
        post_files = {"timing.json": encode(sta), "postfill.spef": spef, "extraction.json": b"extraction"}
        for name, raw in post_files.items():
            (pf / name).write_bytes(raw)
        (pf / "manifest.json").write_bytes(encode(dict(schema="siliconforge.postfill.v1", binding=b,
            files={k: sha(v) for k, v in post_files.items()})))
    policy = root / "policy.json"
    policy.write_bytes(encode(dict(schema=eco.POLICY, max_targets=2)))
    return db, policy


class HoldPolicy(unittest.TestCase):
    def setUp(self):
        self.tech, self.mapping, self.synth, self.sta, self.caps = fixture()

    def evaluate(self, congestion=None, **kwargs):
        return eco.recommend(self.tech, self.mapping, self.synth, self.sta, self.caps,
                             congestion or {}, {**eco.DEFAULTS, **kwargs})

    def test_positive_wns_and_inferred_feedback_peers_are_distinct(self):
        result = self.evaluate(max_targets=2)
        self.assertEqual(result["status"], "RECOMMENDED")
        self.assertEqual(result["tech_patch"], {"hold_min_span_dbu": {"ina": 47000, "inc": 47000},
                                                "congestion_effort": 1})
        first, second = result["targets"]
        self.assertTrue(first["feedback"])
        self.assertEqual(first["slack_ns"], .052)
        self.assertIsNone(second["slack_ns"])
        self.assertEqual(second["reason"], "structural_peer")
        self.assertNotIn("hold_min_span_dbu", self.tech)

    def test_negative_slack_outranks_structural_feedback(self):
        hold = self.sta["hold"]
        hold.update(wns_ns=-.02, violations=2, violating_endpoints=[
            dict(id="pin:b/DI", startpoint="port:en", slack_ns=-.01),
            dict(id="pin:a/DI", startpoint="pin:a/Y", slack_ns=-.02)])
        rows = self.evaluate(max_targets=2)["targets"]
        self.assertEqual([q["net"] for q in rows], ["ina", "inb"])
        self.assertFalse(rows[1]["feedback"])

    def test_no_auto_changes_on_satisfied_or_unsupported_path(self):
        self.assertEqual(self.evaluate(target_ps=50)["status"], "NO_ACTION")
        self.synth["ports"].append("ina")
        self.assertEqual(self.evaluate()["status"], "REVIEW_REQUIRED")
        self.synth["ports"].pop()
        self.synth["instances"][1]["name"] = "u_cts_x"
        self.assertEqual(self.evaluate()["status"], "REVIEW_REQUIRED")
        self.tech["panel_rows"] = None
        self.assertFalse(self.evaluate()["tech_patch"])

    def test_no_opposing_hints_or_silent_overwrites(self):
        self.sta["slow_pins_ps"] = {"a": {"net": "ina"}, "b": {"net": "inb"}}
        self.tech.update(congestion_effort=3, sink_weights={"inb": 3}, hold_min_span_dbu={"inc": 18000})
        patch = self.evaluate()["tech_patch"]
        self.assertEqual(patch["sink_weights"], {"inb": 6})
        self.assertEqual(patch["hold_min_span_dbu"], {"ina": 47000, "inc": 18000})
        self.assertNotIn("congestion_effort", patch)
        self.tech["hold_min_span_dbu"]["ina"] = 30000
        self.assertFalse(self.evaluate({"target_shortfall_dbu": {"ina": 2000}})["targets"])

    def test_shortfall_uses_only_a_single_load_adjacent_path_segment(self):
        self.tech["hold_min_span_dbu"] = {"ina": 40000}
        self.synth["instances"][1]["pins"]["A"] = "earlier"
        self.synth["instances"].append(dict(kind="AND2", name="gate",
                                           pins=dict(A="outa", B="en", Z="earlier")))
        self.sta["hold"]["critical_path"] = [dict(id="pin:gate/Z", net="earlier"),
                                             dict(id="pin:muxa/Z", net="ina"),
                                             dict(id="pin:a/DI", net="ina")]
        metrics = dict(target_shortfall_dbu={"ina": 18000})
        r = self.evaluate(metrics, max_targets=1)
        self.assertEqual(r["targets"][0]["reason"], "reported_upstream")
        self.assertEqual(r["tech_patch"]["hold_min_span_dbu"], {"ina": 40000, "earlier": 47000})
        self.synth["instances"][3]["pins"]["B"] = "earlier"
        self.assertEqual(self.evaluate(metrics)["status"], "REVIEW_REQUIRED")

    def test_capacity_and_rerun_bounds(self):
        self.tech.update(hold_min_span_dbu={"keep-"+str(i): 40000 for i in range(128)})
        self.assertEqual(self.evaluate()["status"], "REVIEW_REQUIRED")
        self.tech["hold_min_span_dbu"] = {"ina": 48000}
        self.assertEqual(self.evaluate(max_targets=1)["targets"][0]["requested_dbu"], 50000)
        self.tech["hold_min_span_dbu"] = {"ina": 50000}
        self.assertEqual(self.evaluate()["status"], "REVIEW_REQUIRED")
        self.sta["clamped_lookups"] = 1
        self.assertEqual(self.evaluate(target_ps=10)["status"], "REVIEW_REQUIRED")

    def test_resize_requires_explicit_policy_and_exhausted_critical_panel(self):
        self.tech.update(panel_rows=4, panel_heights=[4], rows=4, height=100,
                         hold_min_span_dbu={"ina": 20000}, origin=[0, 200])
        metrics = dict(target_shortfall_dbu={"ina": 4000}, channels={"ina": 300},
                       peak_demand=[9], track_capacity=[10])
        self.assertEqual(self.evaluate(metrics)["status"], "REVIEW_REQUIRED")
        r = self.evaluate(metrics, max_extra_rows=2)
        self.assertTrue(r["outline_change"]["approval_required"])
        self.assertEqual(r["outline_change"]["height_increase_dbu"], 200)
        self.assertEqual(r["tech_patch"], {"panel_heights": [6], "rows": 6})
        self.assertEqual(self.tech["panel_heights"], [4])
        metrics["peak_demand"] = [8]
        self.assertFalse(self.evaluate(metrics, max_extra_rows=2)["tech_patch"])
        metrics["peak_demand"] = [10]
        self.tech["hold_min_span_dbu"]["inb"] = 5000
        metrics["target_shortfall_dbu"]["inb"] = 0
        self.assertFalse(self.evaluate(metrics, max_extra_rows=2)["tech_patch"])

    def test_bad_policy_and_names(self):
        for invalid in [dict(max_extra_rows=3), dict(max_extra_rows=True), dict(target_ps=True), dict(sdc="new"), dict(max_targets=129), dict(span_um=-2),
                        dict(congestion_effort=5), dict(stage="manual"), dict(sink_weight=33)]:
            self.assertRaises(ValueError, eco.policy, eco.encode(dict(schema=eco.POLICY, **invalid)))
        self.assertRaises(ValueError, eco.policy, b'{"schema":"a","schema":"b"}')
        for name in ("..", "../sdc", "/tmp/chip", "a/../../b", "x:y"):
            self.assertRaises(ValueError, eco.asset, name)


class HoldCandidate(unittest.TestCase):
    def test_standalone_immutable_inputs_and_candidate(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            db, policy = database(root)
            out = root / "result"
            args = [sys.executable, "-I", "-B", eco.__file__, db, policy, out]
            stdout = subprocess.check_output(args)
            self.assertEqual(stdout, (out / "manifest.json").read_bytes())
            r = json.loads(stdout)
            self.assertEqual(r["policy_sha256"], eco.sha(policy.read_bytes()))
            self.assertEqual(r["schema"], "siliconforge.hold_eco.v1")
            self.assertFalse(r["candidate_verified"] or r["release_allowed"])
            project = out / r["candidate_project"]
            self.assertEqual(eco.sha(project.read_bytes()), r["candidate_sha256"])
            p = json.loads(project.read_bytes())
            self.assertEqual(eco.sha((project.parent / "tech.json").read_bytes()), p["sha256"]["tech.json"])
            self.assertEqual((project.parent / "in/chip.sdc").read_bytes(), b"SDC")
            self.assertEqual((project.parent / "timing.json").read_bytes(), b"liberty")
            self.assertNotIn("hold_min_span_dbu", json.loads((db / "r0/inputs/tech.json").read_bytes()))
            self.assertRaises(ValueError, eco.run, db, policy, out)
            self.assertRaises(ValueError, eco.run, db, policy, db / "new")
            self.assertEqual(stdout, (out / "manifest.json").read_bytes())

    def test_postfill_preferred_and_no_silent_fallback_when_changed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            db, policy = database(root, post=True)
            r = eco.run(db, policy, root / "result")
            self.assertEqual(r["stage"], "post_fill_estimate")
            (root / "postfill/timing.json").write_bytes(b"{}")
            self.assertRaises(ValueError, eco.run, db, policy, root / "invalid")
            self.assertFalse((root / "invalid").exists())

    def test_changed_routed_evidence_rejected(self):
        for name in ("r0/constraints.sdc", "r4/artifacts/synth.json", "r4/artifacts/layout.gds", "r5/routing.spef", "r5/timing.json"):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                db, policy = database(root)
                (db / name).write_bytes(b"changed")
                self.assertRaises(ValueError, eco.run, db, policy, root / "invalid")
                self.assertFalse((root / "invalid").exists())


if __name__ == "__main__":
    unittest.main()
