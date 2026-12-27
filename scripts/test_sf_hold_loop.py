"""Small in-memory tests for full precision, evidence separation and fail-closed ECO selection."""
import copy
import unittest

from sf_signoff import hold_loop as loop


def result(name, hold=85.):
    return dict(id=name, run_id="run"+name, layout_sha256="g"+name,
                checked_sha256="fill"+name, project_sha256="p"+name, head="r"+name,
                setup_ns=0.2, hold_ps=hold, corners=[dict(status="PASS")],
                limits=dict.fromkeys(loop.quality.LIMITS, 0),
                counts=dict.fromkeys(loop.quality.PHYSICAL, 0),
                sta="PASS", drc="PASS", lvs="PASS", erc="PASS", status="CHECKED",
                cap_ff=1234.5)


class Selection(unittest.TestCase):
    def setUp(self):
        self.base = result("base", 28.)
        self.rows = [result("a", 79.9999), result("b", 80.), result("c", 83.)]

    def test_no_rounding_before_comparison(self):
        self.assertEqual(loop.rank(self.base, self.rows, 80), "c")
        self.assertFalse(self.rows[0]["target_met"])
        self.assertTrue(self.rows[1]["target_met"])

    def test_never_select_a_regression_or_a_missing_check(self):
        for field, val in [("sta", "INCONCLUSIVE"), ("lvs", "FAIL"), ("erc", "NOT_RUN"),
                           ("drc", "FAIL"), ("corners", []), ("pre_regressions", ["bad"]), ("setup_ns", -0.01), ("corners", [dict(status="FAIL")]),
                           ("limits", dict(max_slew_violations=1)), ("counts", dict(drc=2))]:
            rows = copy.deepcopy(self.rows)
            rows[2][field] = val
            self.assertEqual(loop.rank(self.base, rows, 80), "b", field)
            self.assertEqual(rows[2]["status"], "REJECTED")

    def test_no_success_from_missing_or_identical_evidence(self):
        for column in ["layout_sha256", "head", "project_sha256", "checked_sha256", "run_id"]:
            rows = copy.deepcopy(self.rows)
            rows[1][column] = rows[2][column]
            with self.assertRaises(ValueError):
                loop.rank(self.base, rows, 80)
        self.assertIsNone(loop.rank(self.base, [dict(status="INCOMPLETE")], 80))

    def test_rejects_old_head_or_ambiguous_candidate(self):
        plan = dict(schema="siliconforge.hold-plan.v1", head="current", target_ps=80,
                    release_allowed=False, candidates=[dict(id=i, sha256=i*64) for i in "abc"])
        base = dict(db_head="current")
        self.assertEqual(len(loop.spec(plan, base)), 3)
        with self.assertRaises(ValueError):
            loop.spec(plan, dict(db_head="previous"))
        plan["candidates"][2]["sha256"] = "b"*64
        with self.assertRaises(ValueError):
            loop.spec(plan, base)

    def test_inconsistent_corner_aggregate(self):
        report = dict(corners=[dict(corner="ff", setup=dict(wns_ns=.2), status="PASS",
                                    hold=dict(wns_ns=.01, endpoint="u/D"))],
                      setup=dict(wns_ns=.2), hold=dict(wns_ns=.08))
        with self.assertRaises(ValueError):
            loop.brief({}, report)


if __name__ == "__main__":
    unittest.main()
