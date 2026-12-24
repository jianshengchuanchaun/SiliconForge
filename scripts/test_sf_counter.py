"""No PDK or checker needed to test evidence rejection and trigger rules."""
import json
import os
import tempfile
from pathlib import Path
import unittest

from sf_signoff.counter import action, check_scope, digest, accept, qualified_mapping, timing_mapping, recover_mapping


class CounterEvidence(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.directory = d = Path(temp.name)
        self.layout, self.source = b"layout", b"reference"
        (d / "input.gds").write_bytes(self.layout)
        (d / "source.cdl").write_bytes(self.source)
        (d / "checked").mkdir()
        pins = {}
        for name in ("drc.log", "drc.summary", "drc.results", "lvs.log", "lvs.report",
                     "ERC_results.rep", "ERC_results.asc"):
            data = name.encode()
            (d / "checked" / name).write_bytes(data)
            pins[name] = digest(data)
        self.v = dict(layout_sha256=digest(self.layout), report_sha256=pins)
        for k in ("drc", "lvs", "erc"):
            self.v[k] = dict(status="PASS", count=0, tool_version="test",
                             evidence=dict(executed_rules_sha256=digest(k.encode()),
                                           checks_complete=True, checks_executed=3))
        self.v["drc"].update(status="FAIL", count=2, rules={"A": 1, "B": 1, "C": 0})
        self.b = dict(top="top", mapped_sha256=digest(b"logic"))
        self.q = dict(outcome="CHECKED", mode="both", release_allowed=False,
                      cell="top", source_primary="top", checked=self.v,
                      kit=dict(stack="fixture", source_sha256=digest(self.source),
                               deck_hashes={"drc": digest(b"rules")},runner_sha256=digest(b"runner")),
                      external_voltage_assumptions={"GND": 0})
        self.steps = [dict(id="fix", when=["B"], allowed=["A","B"])]

    def scope(self):
        return check_scope(self.q, self.layout, self.source, self.directory, self.b)

    def test_trigger_allows_known_rules_once(self):
        self.assertEqual(action(self.v, self.steps, set()), self.steps[0])
        self.assertIsNone(action(self.v, self.steps, {"fix"}))
        self.v["drc"]["rules"]["C"] = 1
        self.assertIsNone(action(self.v, self.steps, set()))
        self.v["drc"]["rules"] = {"A": 2}
        self.assertIsNone(action(self.v, self.steps, set()))

    def test_incomplete_or_failed_lvs_stops(self):
        for check, state in (("lvs","FAIL"),("erc","NOT_RUN"),("drc","PASS")):
            old = self.v[check]["status"]
            self.v[check]["status"] = state
            self.assertIsNone(action(self.v, self.steps, set()))
            self.v[check]["status"] = old

    def test_timing_trigger_and_non_regression(self):
        step = dict(id="fanout", when=["STA_FAILURE", "A"], allowed=["A","B"])
        self.assertIsNone(action(self.v, [step], set()))
        self.v["timing"] = dict(status="INCONCLUSIVE")
        self.assertEqual(action(self.v, [step], set()), step)
        self.v["drc"]["rules"]["other"] = 1
        self.assertIsNone(action(self.v, [step], set()))
        self.v["drc"].update(status="PASS",rules={})
        self.assertIsNone(action(self.v, [step], set()))
        step.update(when=["STA_FAILURE"])
        self.assertEqual(action(self.v, [step], set()), step)
        self.v["timing"]["status"] = "PASS"
        self.assertIsNone(action(self.v, [step], set()))

        path = dict(wns_ns=0.12, violations=0)
        base = dict(drc_count=1, erc_count=0, lvs="PASS",
                    timing=dict(status="PASS", setup=path, hold=path))
        better = {**base, "drc_count":0}
        self.assertTrue(accept(base, better))
        self.assertFalse(accept(base, {**better, "timing":None}))
        self.assertFalse(accept(base, {**better, "lvs":"FAIL"}))
        for state in ("FAIL","INCONCLUSIVE"):
            pending = {**better, "timing":{**base["timing"],"status":state}}
            self.assertFalse(accept(base, pending))
            self.assertTrue(accept(pending, better))
            self.assertFalse(accept(pending, {**better, "erc_count":1}))

    def test_proven_remap_on_relative_trial(self):
        relative = tempfile.TemporaryDirectory(dir=".")
        self.addCleanup(relative.cleanup)
        trial = Path(os.path.relpath(relative.name))
        root = trial / "db/r0/inputs"
        (root/"lib").mkdir(parents=True)
        (trial/"build").mkdir()
        project = dict(rtl="top.v", library="std.gds", map="lib/map.json",
                       sha256={"top.v":digest(b"rtl"), "std.gds":digest(b"library")})
        (root/"project.json").write_text(json.dumps(project))
        proof = dict(status="PASS", method="symbolic_counter_and_directed_transitions",
                     symbolic_transitions=32)
        def scope(mapping):
            raw = json.dumps(mapping).encode()
            (root/"lib/map.json").write_bytes(raw)
            synth = dict(verification=proof, width=4, mapped_sha256=self.b["mapped_sha256"],
                         rtl_sha256=digest(b"rtl"), map_sha256=digest(raw), ports=["rst","clk"])
            (trial/"build/synth.json").write_text(json.dumps(synth))
            return qualified_mapping(trial, self.b)
        ref = scope({"cells":{}})
        self.assertEqual(ref, scope({"cells":{}, "reset_fanout":2}))
        self.assertNotEqual(ref, scope({"cells":{"XOR":"other"}}))
        self.assertRaises(ValueError, scope, {"reset_fanout":0})
        proof.update(symbolic_transitions=31)
        self.assertRaises(ValueError, scope, {})

    def test_clock_repair_needs_logic_and_cdl_evidence(self):
        d = self.directory
        root = d/"db/r0/inputs"
        root.mkdir(parents=True)
        (d/"build").mkdir()
        pins = {x:digest(x.encode()) for x in ("rtl","map","library")}
        (root/"project.json").write_text(json.dumps(dict(rtl="rtl",map="map",library="library",sha256=pins)))
        tree = dict(schema="siliconforge.cts.v1", clock_polarity_verified=True, depth=2, buffers=4,
                    sinks=8, input_mapped_sha256=digest(b"original"))
        s = dict(cts=tree, inputs=["clk","rst"], ports=["clk","rst","y"], design_kind="sequential",
                 rtl_sha256=pins["rtl"],map_sha256=pins["map"],verification=dict(status="PASS"),
                 mapped_sha256=self.b["mapped_sha256"])
        (d/"build/synth.json").write_text(json.dumps(s))
        proof = dict(symbolic_method="canonical ROBDD roots per bit",symbolic_bits=9,
                     symbolic_assignments="512",reference_sha256=digest(self.source),cdl_binding_checked=True,
                     cdl_library_sha256=pins["library"],liberty_sha256=digest(b"liberty"),
                     output_vector_sha256=digest(b"results"),clock_inverters=4,clock_depth=2,registers=8,
                     top="top",status="PASS",mismatches=0,mapped_sha256=self.b["mapped_sha256"])
        def scope(**changes):
            (d/"logic.json").write_text(json.dumps({**proof,**changes}))
            return timing_mapping(d,self.b,d/"source.cdl")
        self.assertEqual(scope()[0],tree["input_mapped_sha256"])
        for change in [dict(clock_depth=1),dict(mismatches=1),dict(symbolic_assignments="511"),
                       dict(cdl_binding_checked=False),dict(reference_sha256=digest(b"wrong"))]:
            self.assertRaises(ValueError,scope,**change)

    def test_recover_exact_pre_clock_pins(self):
        inv = dict(master="INV",pins=dict(A="A",Y="Z"))
        ff = dict(master="FF",pins=dict(D="D",CLK="CK",Q="Q"))
        mapping = dict(cells=dict(INV=inv,DFF=ff))
        original = b"module top(input wire clk, d, output wire q);\n  FF ff (.CK(clk), .D(d), .Q(q));\nendmodule\n"
        gates = [dict(kind="INV",master="INV",pins=dict(A=a,Z=z))
                 for a,z in zip(["clk","n0","n1","n2","d","n4"],["n0","n1","n2","n3","n4","n5"])]
        gates.append(dict(kind="DFF",master="FF",name="ff",pins=dict(CK="n3",D="n5",Q="q")))
        netlist = dict(top="top",inputs=["clk","d"],outputs=["q"],instances=gates,
                       wires=["n"+str(n) for n in range(6)],
                       cts=dict(buffers=4,signal_inverters=2,depth=4,root="clk",
                                input_mapped_sha256=digest(original)))
        self.assertEqual(recover_mapping(netlist,mapping),digest(original))
        for n,g in enumerate(gates[:-1]):
            g["name"]="buf"+str(n)
        changed = dict(netlist, instances=gates[:-1]+[dict(gates[-1],master="FF2")],
                       electrical_eco=dict(schema="siliconforge.electrical-eco.v1",release_allowed=False,
                           input_mapped_sha256=digest(b"mapped"), data_polarity_verified=True,
                           inverters=0, split={}, resize={"ff":"FF2"}, original_masters={"ff":"FF"}))
        tech=dict(drive_cells={"DFF":{"FF":1,"FF2":2}},drive_outputs={"DFF":"Q"})
        self.assertEqual(recover_mapping(changed,mapping,tech),digest(original))
        self.assertEqual(changed["instances"][-1]["master"], "FF2")
        self.assertRaises(ValueError,recover_mapping,changed,mapping)
        tech["drive_cells"]["DFF"]["FF2"]=1
        self.assertRaises(ValueError,recover_mapping,changed,mapping,tech)
        for wrong in ["clk","q","n4","n0"]:
            gates[-1]["pins"]["D"]=wrong
            self.assertRaises(ValueError,recover_mapping,netlist,mapping)
        gates[-1]["pins"]["D"]="n5"
        gates[3]["pins"]["A"]="n3"
        self.assertRaises(ValueError,recover_mapping,netlist,mapping)

    def test_report_and_input_must_match(self):
        self.scope()
        (self.directory / "checked" / "lvs.report").write_bytes(b"replaced")
        self.assertRaisesRegex(ValueError, "Report changed", self.scope)
        (self.directory / "source.cdl").write_bytes(b"new")
        self.assertRaisesRegex(ValueError, "Wrong input", self.scope)

    def test_missing_check_details(self):
        self.v["erc"]["evidence"]["checks_complete"] = False
        self.assertRaises(ValueError, self.scope)
        self.v["report_sha256"].clear()
        self.assertRaisesRegex(ValueError, "Missing physical", self.scope)

    def test_detect_scope_changes(self):
        first = self.scope()
        self.v["erc"]["evidence"]["executed_rules_sha256"] = digest(b"other")
        second = self.scope()
        self.assertNotEqual(first, second)
        self.q["external_voltage_assumptions"] = {"GND": 1}
        self.assertNotEqual(second, self.scope())
        self.v["drc"]["count"] = 3
        self.assertRaises(ValueError, self.scope)


if __name__ == "__main__":
    unittest.main()
