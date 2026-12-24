"""Synthetic module ERC evidence. No kit, design, executable or host required."""
import hashlib
import unittest

if __package__:
    from .sf_signoff.gf_block import DB, SUMMARY, parse_block_erc
    from .test_sf_erc import database, EXT, REPORT
else:
    from sf_signoff.gf_block import DB, SUMMARY, parse_block_erc
    from test_sf_erc import database, EXT, REPORT


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


SCOPE = digest(b"FLOAT.B\nPATH.A")


def files(hit=False):
    n = int(hit)
    footer = (f"--- QUERY DATABASE = db TOP CELL = DEMO\n"
              f"--- TOTAL RULECHECKS EXECUTED = 2\n--- TOTAL RESULTS GENERATED = {n} ({n*4})\n"
              f"--- ERC RESULTS DATABASE FILE = ./{DB} (ASCII)\n"
              f"--- ERC SUMMARY REPORT FILE = ./{SUMMARY}\n")
    log = ("setenv   RUN_ERC  RUN_ALL\nsetenv ERC_OTHER TRUE\nsetenv BEOL_STACK DEMO_STACK\n"
           "setenv LAYOUT_PRIMARY DEMO\nCALIBRE HIERARCHICAL ERC\n"
           "ERC PATHCHK completed.\nCALIBRE HIERARCHICAL ERC completed.\n"
           f"{footer}{footer}--- GRAND TOTAL DEMO + LVS COMPARE TOTAL CPU TIME = 1\n")
    summary = ("=== CALIBRE::ERC-H SUMMARY REPORT\nCalibre Version: v1\nLayout Primary Cell: DEMO\n"
               "--- RULECHECK RESULTS STATISTICS\n---\n"
               f"RULECHECK PATH.A ..... TOTAL Result Count = {n} ({n*4})\n"
               "RULECHECK FLOAT.B .... TOTAL Result Count = 0 (0)\n"
               "--- SUMMARY\nTOTAL Original Layer Geometries: 42 (42)\n"
               "TOTAL ERC RuleChecks Executed: 2\n"
               f"TOTAL ERC RuleCheck Results Generated: {n} ({n*4})\n")
    return {DB: database(hit), SUMMARY: summary.encode(), "lvs.log": log.encode(),
            "lvs.report": REPORT, "lvs.report.ext": EXT}


def run(outputs, *, scope=SCOPE, stack="DEMO_STACK", **values):
    job = {"exit_code": 0, "report_sha256": {k: digest(b) for k, b in outputs.items()}}
    job.update(values)
    return parse_block_erc(outputs, job, "DEMO", stack=stack, expected_rules_sha256=scope)


class ModuleERC(unittest.TestCase):
    def test_complete_rule_set_and_expansion(self):
        for hit in (True, False):
            raw = files(hit)
            result = run(raw)
            self.assertEqual(result["status"], "FAIL" if hit else "PASS", result)
            self.assertEqual(result["rules"], {"FLOAT.B": 0, "PATH.A": int(hit)})
            self.assertEqual(result["count"], int(hit))
            self.assertEqual(result["evidence"]["expanded_count"], int(hit)*4)
            self.assertEqual(result["evidence"]["database_sha256"], digest(raw[DB]))
            self.assertEqual(result["evidence"]["context_sha256"][SUMMARY], digest(raw[SUMMARY]))

    def test_missing_truncated_or_inconsistent_raw_evidence(self):
        for name in files():
            raw = files()
            del raw[name]
            self.assertEqual(run(raw)["status"], "UNKNOWN")
        for name, old, replacement in [
            (DB, b"DEMO", b"OTHER"), (DB, b"1 1 1", b"0 1 1"),
            (SUMMARY, b"PATH.A", b"OTHER.A"), (SUMMARY, b"v1", b"v2"),
            (SUMMARY, b"1 (4)", b"1 (5)"), (SUMMARY, b"FLOAT.B", b"PATH.A"),
            ("lvs.log", b"RUN_ALL", b"NONE"), ("lvs.log", b"DEMO_STACK", b"OTHER"),
            ("lvs.log", b"PATHCHK completed", b"PATHCHK aborted"),
            ("lvs.log", b"1 (4)", b"1 (3)"), ("lvs.log", b"TOP CELL = DEMO", b"TOP CELL = OTHER"),
            ("lvs.report.ext", b"v1", b"v2"),
        ]:
            with self.subTest(name=name, old=old, new=replacement):
                raw = files(True)
                self.assertIn(old, raw[name])
                raw[name] = raw[name].replace(old, replacement, 1)
                self.assertEqual(run(raw)["status"], "UNKNOWN")
        for filename in (*files(), "lvs.report.shorts"):
            raw = files()
            raw[filename] = b"ERROR IN PATHCHK\n" + raw.get(filename, b"")
            self.assertEqual(run(raw)["status"], "UNKNOWN")

    def test_job_scope_and_integrity(self):
        raw = files()
        for change in ({"exit_code": 1}, {"oversized": True}, {"report_sha256": {}},
                       {"scope": None}, {"scope": digest(b"PATH.A")}, {"stack": "OTHER"}):
            self.assertEqual(run(raw, **change)["status"], "UNKNOWN")
        self.assertEqual(run(dict(raw, **{"erc.db": raw[DB]}))["status"], "UNKNOWN")


if __name__ == "__main__":
    unittest.main()
