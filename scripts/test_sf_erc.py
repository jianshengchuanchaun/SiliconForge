"""Synthetic hierarchical Calibre evidence. No checker, layout or network."""
import json
from pathlib import Path
from types import SimpleNamespace
import tempfile
import unittest
from unittest.mock import patch

if __package__:
    from .sf_signoff import flow
    from .sf_signoff.reports import parse_erc
    from .sf_signoff.profile import digest
    from .test_sf_reports import lvs
else:
    from sf_signoff import flow
    from sf_signoff.reports import parse_erc
    from sf_signoff.profile import digest
    from test_sf_reports import lvs

RULES = ["PATH.A", "FLOAT.B"]
EXT = b"LAYOUT NAME: input.gds ('DEMO')\nCALIBRE VERSION: v1\n"
REPORT = lvs().replace("SOURCE", "DEMO").replace("DEMO NAME:", "SOURCE NAME:").encode()
JOBS = {"lvs": {"exit_code": 0, "elapsed_ms": 123}}


def database(hit=False):
    n = int(hit)
    shape = "e 1 1\n-5 0 5 1\n" if hit else ""
    return (f"DEMO 1000\nPATH.A\n{n} {n} 1\nSynthetic rule notes\n{shape}"
            "FLOAT.B\n0 0 0\n").encode()


def log(hit=False):
    n = int(hit)
    footer = (f"--- QUERY DATABASE = test TOP CELL = DEMO\n"
              f"--- TOTAL RULECHECKS EXECUTED = 2\n--- TOTAL RESULTS GENERATED = {n} ({n*3})\n"
              f"--- ERC RESULTS DATABASE FILE = erc.db (ASCII)\n")
    return ('#DEFINE ERCCHECK YES\nLAYOUT PRIMARY "DEMO"\nERC MAXIMUM RESULTS ALL\n'
            "CALIBRE HIERARCHICAL ERC\nCALIBRE HIERARCHICAL ERC completed.\n"
            f"ERC PATHCHK completed.\n{footer}{footer}"
            "--- GRAND TOTAL NON-HYPER + LVS COMPARE TOTAL CPU TIME = 0\n").encode()


def outputs(hit=False):
    return {"erc.db":database(hit),"lvs.log":log(hit),"lvs.report":REPORT,"lvs.report.ext":EXT}


def bound(files, jobs=JOBS):
    return flow.bound_verdict("erc",jobs,files,"DEMO",expected_rules=RULES)


class ERC(unittest.TestCase):
    def test_confirmed_rule_set_and_conflicting_lvs(self):
        clean = bound(outputs())
        self.assertEqual(clean["status"],"PASS")
        self.assertEqual(clean["count"],0)
        self.assertEqual(clean["rules"],dict.fromkeys(RULES,0))
        self.assertEqual(clean["evidence"]["checks_executed"],2)
        self.assertEqual(clean["evidence"]["database_sha256"],digest(database()))
        self.assertTrue(clean["evidence"]["checks_complete"])
        self.assertEqual(clean["evidence"]["rdb_units_per_um"],1000)
        files = outputs(True)
        bad = flow.bound_verdict("erc",JOBS,files,"DEMO")
        self.assertEqual(bad["status"],"FAIL")
        self.assertEqual(bad["count"],1)
        self.assertEqual(bad["evidence"]["expanded_count"],3)
        self.assertEqual(bad["rules"],{"PATH.A":1,"FLOAT.B":0})
        self.assertEqual(bad["violations"][0]["bbox_dbu"],[-5,0,5,1])
        self.assertEqual(flow.bound_verdict("lvs",JOBS,files,"DEMO")["status"],"PASS")
        self.assertNotIn("Synthetic rule notes",json.dumps(bad))

    def test_zero_without_verified_scope_is_inconclusive(self):
        for missing in (None, [], ["PATH.A"], ["OTHER","PATH.A"], RULES + ["EXTRA"],
                        RULES + ["FLOAT.B"], "PATH.A", [None]):
            with self.subTest(missing=missing):
                state = parse_erc(database(),log(),REPORT,EXT,expected_rules=missing)
                self.assertEqual((state["status"],state["count"]),("UNKNOWN",None))
        self.assertEqual(parse_erc(database(),log(),REPORT,EXT,expected_top="OTHER",
                                   expected_rules=RULES)["status"],"UNKNOWN")

    def test_invalid_pathchk_no_matter_which_file_carries_it(self):
        warnings = (b"ERROR IN PATHCHK",b"WARNING: Invalid PATHCHK request: operation aborted.",
                    b"ERC NET GRAPH initialization aborted",
                    b"WARNING: POWER nets required by ERC operations do not exist.")
        for name in (*outputs(),"lvs.report.shorts"):
            for warning in warnings:
                with self.subTest(name=name,warning=warning):
                    files = outputs()
                    if name=="erc.db":
                        files[name]=files[name].replace(b"Synthetic rule notes",warning)
                    else:
                        files[name]=files.get(name,b"")+warning+b"\n"
                    result=bound(files)
                    self.assertEqual((result["status"],result["count"]),("UNKNOWN",None))
                    self.assertEqual(result["evidence"]["reason"],"erc_or_pathchk_execution_error")
                    self.assertEqual(result["evidence"]["reported_count"],0)

    def test_missing_truncated_or_inconsistent_reports(self):
        for key in outputs():
            files=outputs()
            del files[key]
            self.assertEqual(bound(files)["status"],"UNKNOWN")
            files[key]=b""
            self.assertEqual(bound(files)["status"],"UNKNOWN")
        for key,a,b in (
            ("lvs.log",b"ERCCHECK YES",b"ERCCHECK NO"),
            ("lvs.log",b"EXECUTED = 2",b"EXECUTED = 1"),
            ("lvs.log",b"GENERATED = 0",b"GENERATED = 1"),
            ("lvs.log",b"ERC PATHCHK completed.",b""),
            ("lvs.log",b"DEMO",b"OTHER"),
            ("lvs.report",b"DEMO",b"OTHER"),
            ("lvs.report.ext",b"v1",b"v2"),
            ("erc.db",b"FLOAT.B",b"PATH.A"),
            ("erc.db",b"DEMO",b"OTHER"),
            ("erc.db",b"1000",b"0"),
            ("erc.db",b"0 0 1",b"0 2 1"),
            ("erc.db",b"0 0 0",b""),
            ("erc.db",b"FLOAT.B\n0 0 0\n",b""),
        ):
            with self.subTest(key=key,a=a,b=b):
                files=outputs()
                files[key]=files[key].replace(a,b,1)
                self.assertEqual(bound(files)["status"],"UNKNOWN")
        files=outputs(True)
        files["erc.db"]=files["erc.db"].replace(b"e 1 1",b"e 2 1")
        self.assertEqual(bound(files)["status"],"UNKNOWN")
        for meta in ({},{"exit_code":False},{"exit_code":1},{"exit_code":0,"oversized":True}):
            self.assertEqual(bound(outputs(),{"lvs":meta})["status"],"UNKNOWN")
        pins={name:digest(data) for name,data in outputs().items()}
        job={"lvs":{"exit_code":0,"report_sha256":pins}}
        self.assertEqual(bound(outputs(),job)["status"],"PASS")
        pins["erc.db"]=digest(b"stale")
        self.assertEqual(bound(outputs(),job)["status"],"UNKNOWN")
        files=outputs()
        files["lvs.log"]=b"--- TOTAL RULECHECKS EXECUTED = 1\n"+files["lvs.log"]
        self.assertEqual(bound(files)["status"],"UNKNOWN")

    def test_lvs_differences_do_not_mask_erc_and_neither_do_execution_errors(self):
        for text in (b"Different numbers of nets",b"Connectivity errors"):
            for suffix in (b".",b" (see below)."):
                line = b"  Error:    " + text + suffix
                for error,expected in ((line,"FAIL"),(line+b" Plus another error.","UNKNOWN"),
                                       (b"Error: Unknown problem.","UNKNOWN")):
                    files=outputs(True)
                    files["lvs.report"]=REPORT.replace(b"CORRECT",b"INCORRECT").replace(
                        b"Total CPU Time:",error+b"\nTotal CPU Time:")
                    self.assertEqual(bound(files)["status"],expected)
                    files["lvs.report.ext"]+=line+b"\n"
                    self.assertEqual(bound(files)["status"],"UNKNOWN")
                files=outputs(True)
                files["lvs.report"]=REPORT.replace(b"Total CPU Time:",line+b"\nTotal CPU Time:")
                self.assertEqual(bound(files)["status"],"UNKNOWN")

    def test_bound_stage_compaction_and_legacy(self):
        with tempfile.TemporaryDirectory() as tmp:
            p=Path(tmp)
            layout=p/"input.gds"
            layout.write_bytes(b"fixture")
            kit=SimpleNamespace(root=p,values=dict(cell="DEMO",lvs_deck="test",erc_checks=RULES),
                                inputs=lambda data:{})
            worker=flow.Run("stub",kit,None)
            with patch.object(flow,"launch",return_value=(JOBS,outputs(True))):
                stage=worker.check("checked",layout,("lvs",))
            self.assertEqual(stage["erc"]["status"],"FAIL")
            self.assertEqual(stage["lvs"]["status"],"PASS")
            compact=flow.compact(stage)
            self.assertEqual(compact["erc"]["rules"]["FLOAT.B"],0)
            self.assertNotIn("violations",compact["erc"])
            self.assertEqual(compact["erc"]["evidence"]["database_sha256"],stage["report_sha256"]["erc.db"])
            self.assertEqual(json.loads((worker.root/"checked"/"evidence.json").read_bytes()),stage)
            del stage["erc"]
            self.assertNotIn("erc",flow.compact(stage))
            kit.values["drc_deck"]="test"
            with patch.object(flow,"launch",return_value=({"drc":{"exit_code":1}},{})):
                self.assertNotIn("erc",worker.check("drc",layout,("drc",)))


if __name__ == "__main__":
    unittest.main()
