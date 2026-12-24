"""Generated test fixtures for Calibre summary, ASCII results and LVS report readers."""
import json
import unittest

if __package__:
    from .sf_signoff.reports import parse_drc, parse_lvs
else:
    from sf_signoff.reports import parse_drc, parse_lvs


def drc(n=0, m=0):
    return f"""==============================
=== CALIBRE::DRC-H SUMMARY REPORT
Calibre Version: v1
Layout Primary Cell: DEMO
--- RULECHECK RESULTS STATISTICS
---
RULECHECK W.1 .... TOTAL Result Count = {n} ({n})
RULECHECK S.1 .... TOTAL Result Count = {m} ({m})
--- RULECHECK RESULTS STATISTICS (BY CELL)
---
CELL DEMO .... TOTAL Result Count = {n+m} ({n+m})
    RULECHECK W.1 ..... TOTAL Result Count = {n} ({n})
--- SUMMARY
---
TOTAL Original Layer Geometries: 42 (42)
TOTAL DRC RuleChecks Executed: 2
TOTAL DRC Results Generated: {n+m} ({n+m})
"""


ASCII = """DEMO 2000
W.1
1 1 1 Jan 1 00:00:00 2026
Synthetic description
p 1 4
CN DEMO c 1 0 0 1 0 0 0
-10 5
20 5
20 12
-10 12
S.1
1 1 0
e 1 2
4 -3 4 4
2 9 2 -6
META
0 0 1
Metadata outside the rule table
"""


def lvs(verdict="CORRECT"):
    return f"""    #############
    ## C A L I B R E    S Y S T E M ##
    ## L V S   R E P O R T ##
LAYOUT NAME: private/input.sp ('DEMO')
SOURCE NAME: private/ref.cdl ('SOURCE')
CALIBRE VERSION: v1
OVERALL COMPARISON RESULTS
   #      #    {verdict}   #     |
*********************
 CELL   SUMMARY
*********************
 Result   Layout    Source
 -----    ------    ------
 {verdict} DEMO SOURCE

*********************
 CELL COMPARISON RESULTS ( TOP LEVEL )
 #     {verdict}     #
*********************
 SUMMARY
*********************
Total CPU Time: 1 sec
Total Elapsed Time: 2 sec
"""


class ReportTests(unittest.TestCase):
    def assert_unknown(self, description):
        self.assertEqual(description["status"], "UNKNOWN")
        self.assertIsNone(description["count"])
        self.assertEqual(description["violations"], [])
        self.assertIn("reason", description["evidence"])

    def test_clean_drc_requires_real_rule_counts(self):
        data = parse_drc(drc().replace("\n", "\r\n"), "DEMO 2000\n")
        self.assertEqual((data["status"], data["count"]), ("PASS", 0))
        self.assertEqual(data["evidence"]["primary"], "DEMO")
        self.assertEqual(data["evidence"]["checks_executed"], 2)
        self.assertEqual(data["violations"], [])

    def test_missing_incomplete_and_conflicting_drc(self):
        for bad in ("", "DRC PASS", "TOTAL DRC Results Generated: 0", drc() + drc(),
                    drc().replace("42 (42)", "0 (0)"), drc().replace("Executed: 2", "Executed: 0"),
                    drc().replace("Executed: 2", "Executed: 3"), drc() + "ABORTED",
                    drc(1).replace("Generated: 1 (1)", "Generated: 0 (0)"),
                    drc().replace("Generated: 0 (0)", "Generated: 0 (1)"),
                    drc().replace("Generated: 0 (0)", "Generated: BAD"),
                    drc().replace("RULECHECK W.1", "RULECHECK S.1"),
                    drc().replace("CELL DEMO .... TOTAL Result Count = 0 (0)",
                                  "CELL DEMO .... TOTAL Result Count = 1 (1)")):
            with self.subTest(bad=bad):
                self.assert_unknown(parse_drc(bad))
        self.assert_unknown(parse_drc(drc(), ASCII))

    def test_markers_and_scale(self):
        data = parse_drc(drc(1, 1), ASCII)
        self.assertEqual((data["status"], data["count"]), ("FAIL", 2))
        self.assertEqual([v["kind"] for v in data["violations"]], ["polygon", "edge"])
        self.assertEqual([v["bbox_dbu"] for v in data["violations"]], [[-10, 5, 20, 12], [2, -6, 4, 9]])
        self.assertEqual(data["evidence"]["rdb_units_per_um"], 2000)
        self.assertEqual(data["evidence"]["located_count"], 2)
        self.assertNotIn("Synthetic description", json.dumps(data))

    def test_conditional_checks_are_reported_separately(self):
        sample = drc().replace("--- RULECHECK RESULTS STATISTICS (BY CELL)",
                              "RULECHECK MODULE.DATA .... NOT EXECUTED\n"
                              "--- RULECHECK RESULTS STATISTICS (BY CELL)")
        result = parse_drc(sample)
        self.assertEqual(result["status"], "PASS")
        self.assertEqual(result["evidence"]["checks_executed"], 2)
        self.assertEqual(result["evidence"]["checks_not_executed"], 1)
        self.assert_unknown(parse_drc(sample.replace("MODULE.DATA", "W.1")))

    def test_bad_marker_or_wrong_design(self):
        for bad in (" ", "DEMO 0", ASCII.replace("DEMO 2000", "OTHER 2000"),
                    ASCII.replace("W.1", "S.1"), ASCII.replace("1 1 1 Jan", "2 1 1 Jan"),
                    ASCII.replace("20 12", "20.0 12"), ASCII.replace("e 1 2", "e 1 9999999999"),
                    ASCII.replace("p 1 4", "p 1 2"), ASCII.replace("20 12", "x y"),
                    ASCII.replace("p 1 4", "t 1 4"), ASCII + "W.1\n"):
            with self.subTest(bad=bad[:32]):
                self.assert_unknown(parse_drc(drc(1, 1), bad))

    def test_child_and_transformed_markers_unlocated(self):
        for marker in ("CN CHILD c 1 0 0 1 0 0 0", "CN DEMO c 1 0 0 1 2 2 0"):
            data = parse_drc(drc(1, 1), ASCII.replace("CN DEMO c 1 0 0 1 0 0 0", marker))
            self.assertEqual(data["status"], "FAIL")
            self.assertEqual(data["evidence"]["unlocated_count"], 1)
            self.assertEqual(data["violations"][-1]["rule"], "W.1")
            self.assertIsNone(data["violations"][-1]["bbox_dbu"])

    def test_partial_database_and_missing_database(self):
        data = parse_drc(drc(3, 1), ASCII)
        self.assertEqual(data["count"], 4)
        self.assertEqual(data["evidence"]["unlocated_count"], 2)
        self.assertEqual(sum(row["count"] for row in data["violations"]), 4)
        data = parse_drc(drc(4))
        self.assertEqual(data["violations"][0]["count"], 4)
        self.assertIsNone(data["evidence"]["rdb_units_per_um"])

    def test_correct_lvs_and_privacy(self):
        data = parse_lvs(lvs())
        self.assertEqual((data["status"], data["count"]), ("PASS", 0))
        self.assertEqual(data["evidence"]["layout_primary"], "DEMO")
        self.assertEqual(data["evidence"]["source_primary"], "SOURCE")
        self.assertNotIn("private", json.dumps(data))

    def test_incorrect_lvs(self):
        data = parse_lvs(lvs("INCORRECT"))
        self.assertEqual((data["status"], data["count"]), ("FAIL", 1))
        self.assertEqual(data["violations"][0]["layout_cell"], "DEMO")
        self.assertEqual(data["evidence"]["count_unit"], "incorrect_cells")

    def test_spoofed_conflicting_or_incomplete_lvs(self):
        for bad in ("", "✅ CORRECT", "LVS REPORT\nOVERALL COMPARISON RESULTS\nCORRECT\n",
                    lvs() + lvs(), lvs().split("Total Elapsed Time")[0],
                    lvs().replace("CORRECT DEMO SOURCE", "INCORRECT DEMO SOURCE"),
                    lvs().replace("CORRECT DEMO SOURCE", "CORRECT WRONG SOURCE"),
                    lvs().replace("CORRECT DEMO SOURCE", "NOT COMPARED DEMO SOURCE"),
                    lvs().replace("Total CPU", "Error: connectivity errors\nTotal CPU"),
                    lvs().replace("CORRECT", "INCORRECT", 1), lvs() + "FATAL",
                    lvs().replace("CORRECT DEMO SOURCE", "CORRECT DEMO SOURCE\nCORRECT DEMO SOURCE"),
                    lvs().replace("CORRECT DEMO SOURCE", "CORRECT DEMO SOURCE\nUNKNOWN CHILD CHILD")):
            with self.subTest(bad=bad[:40]):
                self.assert_unknown(parse_lvs(bad))


if __name__ == "__main__":
    unittest.main()
