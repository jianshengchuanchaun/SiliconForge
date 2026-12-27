"""Offline fixtures for the multi-RC execution and review boundary."""
import copy
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from sf_signoff import pex_matrix as matrix
from test_sf_reports import lvs


def files(n):
    return [dict(rc_corner="rc"+str(i), spef=dict(sha256=str(i)*64),
                 inventory=dict(sha256="a"*64)) for i in range(n)]


PVT = ["slow", "typical", "fast"]
TARGET = {"hold_ps": 100, "setup_ns": 1.8}


def batches(sources):
    for assignment in matrix.assignments(PVT, sources):
        rows = [dict(mode=mode, corner=c["corner"], rc_corner=c["rc_corner"], status="PASS",
                     target_met=True, hold_ps=105, setup_ns=2.0,
                     spef_sha256=c["spef"]["sha256"], network_sha256=c["spef"]["sha256"],
                     inventory_sha256=c["inventory"]["sha256"])
                for c in assignment for mode in ["functional", "stress"]]
        yield dict(status="TARGET_MET", target_met=True, scenarios=rows, review_reasons=[])


class Coverage(unittest.TestCase):
    def test_full_cross_product_includes_every_pair_once(self):
        for n in (1, 2, 3, 5):
            source = files(n)
            data = list(batches(source))
            result = matrix.summarize(PVT, source, data, TARGET)
            self.assertEqual(result["scenario_count"], 6*n)
            self.assertEqual(result["distinct_rc_networks"], n)
            self.assertTrue(result["target_met"])
            self.assertFalse(result["release_allowed"] or result["signoff"])

    def test_missing_duplicated_or_stale_scenario(self):
        for kind in ("missing", "duplicate", "inventory", "spef", "nonfinite"):
            source = files(3)
            data = list(batches(source))
            rows = data[-1]["scenarios"]
            if kind == "missing":
                rows.pop()
            elif kind == "duplicate":
                rows[-1] = copy.deepcopy(rows[-2])
            elif kind == "nonfinite":
                rows[0]["hold_ps"] = float("inf")
            else:
                rows[-1][kind + "_sha256"] = "f"*64
            with self.assertRaises(ValueError, msg=kind):
                matrix.summarize(PVT, source, data, TARGET)

    def test_worst_unrounded_slack_and_review(self):
        source = files(3)
        data = list(batches(source))
        data[-1]["scenarios"][-1]["hold_ps"] = 99.99999
        data[0]["scenarios"][0]["setup_ns"] = 1.799999
        result = matrix.summarize(PVT, source, data, TARGET)
        self.assertFalse(result["target_met"])
        self.assertEqual(result["worst_hold"]["mode"], "stress")
        self.assertEqual(result["worst_setup"]["mode"], "functional")
        data = list(batches(source))
        data[0]["review_reasons"] = ["STACK_UNCONFIRMED"]
        result = matrix.summarize(PVT, source, data, TARGET)
        self.assertEqual(result["status"], "INCONCLUSIVE")
        self.assertFalse(result["target_met"])

    def test_reusing_a_topology_with_different_byte_hashes(self):
        source = files(2)
        data = list(batches(source))
        data[1]["scenarios"][0]["network_sha256"] = "0"*64
        result = matrix.summarize(PVT, source, data, TARGET)
        self.assertIn("REUSED_RC_NETWORK", result["review_reasons"])
        self.assertFalse(result["target_met"])


class Provenance(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.binding = dict(verify_head="a"*64, checked_sha256="b"*64,
                            source_sha256="c"*64, stack_confirmed=False, top="DEMO")
        self.spef = self.root/"data.spef"
        self.spef.write_bytes(b'*SPEF "IEEE 1481-1998"\n*DESIGN "DEMO"\n*PROGRAM "Synthetic"\n'
                              b'*C_UNIT 1 FF\n*R_UNIT 1 OHM\n*D_NET a 2\n*CAP\n1 a 2\n'
                              b'*RES\n1 a a:1 3\n*END\n')
        for name in ("lvs.log", "xact.log"):
            (self.root/name).write_text("xACT Errors = 0\nxACT Warnings = 0\n")
        report = lvs().replace("'SOURCE'", "'DEMO'").replace(" DEMO SOURCE", " DEMO DEMO")
        (self.root/"lvs.report").write_text(report)
        self.job = self.root/"receipt.json"
        self.plan = self.root/"plan.json"
        self.data = dict(schema="siliconforge.pex-run.v1", binding=self.binding,
                         engine="Calibre xACT", format="SPEF", corner="typ",
                         netlist=self.spef.name, deck_sha256="f"*64, technology_sha256="a"*64,
                         log="xact.log", exit_code=0, lvs="CORRECT", release_allowed=False,
                         log_sha256=matrix.digest(self.root/"xact.log"),
                         lvs_report_sha256=matrix.digest(self.root/"lvs.report"),
                         steps=[dict(stage=k, log_sha256=matrix.digest(self.root/(k+".log")),
                                     exit_code=0, args=args) for k, args in
                                zip(("lvs", "xact"), matrix.pex.xact_commands("flat", 1))])
        self.req = dict(schema="siliconforge.pex-matrix-plan.v1", binding=self.binding, target=TARGET,
                        jobs=[], action="import", release_allowed=False)
        self.stage()

    def stage(self):
        self.data["netlist_sha256"] = matrix.digest(self.spef)
        self.job.write_text(json.dumps(self.data))
        self.req["jobs"] = [dict(corner="typ", file=self.job.name, sha256=matrix.digest(self.job))]
        self.pin = self.save()

    def save(self):
        self.plan.write_text(json.dumps(self.req))
        return matrix.digest(self.plan)

    def prepare(self):
        _, jobs = matrix.inputs(self.plan, self.pin, self.binding, False)
        with patch.object(matrix.pex, "verified", return_value=self.binding):
            return matrix.materialize(self.root/"db", self.root, jobs, False, self.binding)

    def test_raw_receipt_import_rebuilds_inventory(self):
        f, = self.prepare()
        self.assertEqual(f["rc_corner"], "typ")
        self.assertEqual(f["spef"]["sha256"], matrix.digest(self.spef))
        self.assertEqual(f["inventory"]["sha256"], matrix.digest(self.root/"rc-0/pex/manifest.json"))

    def test_changed_log_invalidates_access(self):
        (self.root/"lvs.log").write_bytes(b"changed")
        with self.assertRaises(ValueError):
            self.prepare()

    def test_spef_uses_the_design_reference_in_svdb(self):
        commands = matrix.pex.xact_commands("gate", 2, spef_top="DEMO")
        self.assertEqual(commands[0][-1], "svdb/DEMO.sp")
        steps = [dict(args=a) for a in commands]
        matrix.pex._check_xact_commands(steps, "gate", "DEMO")
        with self.assertRaises(ValueError):
            matrix.pex._check_xact_commands(steps, "gate", "OTHER")
        with self.assertRaises(ValueError):
            matrix.pex.xact_commands("gate", 2, spef_top="../DEMO")
        self.assertEqual(matrix.pex.xact_commands("gate", 2)[0][-1], "svdb/design.sp")

    def test_zero_exit_with_error_count(self):
        self.data["engine"] = "calibre  xact"
        log = self.root/"xact.log"
        log.write_bytes(b"xACT Errors = 2\n")
        self.data["steps"][-1]["log_sha256"] = self.data["log_sha256"] = matrix.digest(log)
        self.stage()
        with self.assertRaisesRegex(ValueError, "reports errors"):
            self.prepare()

    def test_missing_error_count(self):
        log = self.root/"xact.log"
        log.write_bytes(b"xACT Warnings = 0\n")
        self.data["steps"][-1]["log_sha256"] = self.data["log_sha256"] = matrix.digest(log)
        self.stage()
        with self.assertRaisesRegex(ValueError, "Missing xACT"):
            self.prepare()

    def test_audited_spef_cannot_cross_into_mcmm(self):
        self.spef.write_bytes(self.spef.read_bytes().replace(b"1 a a:1 3\n", b"1 a a:1 3\n2 a a:1 -1\n"))
        self.data["audit_signed_resistors"] = True
        self.stage()
        with self.assertRaisesRegex(ValueError, "unverified extraction"):
            self.prepare()
        inv = matrix.obj(self.root/"rc-0/pex/manifest.json")
        self.assertEqual((inv["status"], inv["negative_resistors"], inv["resistance_ohm"]), ("REVIEW", 1, 2.))
        self.assertFalse(inv["sta_backannotated"] or inv["release_allowed"])

    def test_mismatched_mirrors_suppress_totals_even_without_negative_r(self):
        original = self.spef.read_bytes()
        self.spef.write_bytes(original.replace(b"1 a 2\n", b"1 a 2\n2 a b 2\n")
                              + b"*D_NET b 4\n*CAP\n1 b a 4\n*END\n")
        self.data["audit_mirrored_coupling"] = True
        self.stage()
        with self.assertRaisesRegex(ValueError, "unverified extraction"):
            self.prepare()
        inv = matrix.obj(self.root/"rc-0/pex/manifest.json")
        self.assertEqual((inv["status"], inv["mirrored_conflicts"], inv["raw_capacitor_records"]),
                         ("REVIEW", 1, 3))
        self.assertIsNone(inv["capacitors"])
        self.assertIsNone(inv["capacitance_ff"])
        self.assertFalse(inv["sta_backannotated"] or inv["release_allowed"])

    def test_explicit_authorization_is_mandatory(self):
        self.req["action"] = "xact"
        with self.assertRaises(ValueError):
            matrix.inputs(self.plan, self.save(), self.binding, False)
        self.req["action"] = "import"
        with self.assertRaises(ValueError):
            matrix.inputs(self.plan, self.save(), self.binding, True)

    def test_wrong_design(self):
        self.spef.write_bytes(self.spef.read_bytes().replace(b"DEMO", b"OTHER"))
        self.stage()
        with self.assertRaisesRegex(ValueError, "Wrong SPEF"):
            self.prepare()

    def test_internal_replay_is_not_external(self):
        self.spef.write_bytes(self.spef.read_bytes().replace(b"Synthetic", b"sf-sta"))
        self.stage()
        with self.assertRaisesRegex(ValueError, "Internal exports"):
            self.prepare()

    def test_untrusted_paths_duplicate_rc_and_digest(self):
        with self.assertRaises(ValueError):
            matrix.inputs(self.plan, "0"*64, self.binding, False)
        self.req["jobs"] *= 2
        with self.assertRaisesRegex(ValueError, "duplicate"):
            matrix.inputs(self.plan, self.save(), self.binding, False)
        self.req["jobs"] = [dict(corner="typ", file="../receipt.json", sha256=matrix.digest(self.job))]
        with self.assertRaisesRegex(ValueError, "Unsafe"):
            matrix.inputs(self.plan, self.save(), self.binding, False)


if __name__ == "__main__":
    unittest.main()

