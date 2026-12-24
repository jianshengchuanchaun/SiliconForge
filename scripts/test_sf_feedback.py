"""Synthetic fixtures only. No commercial checker, PDK, account or network."""
import json
import os
from pathlib import Path
import shutil
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from sf_signoff import counter, feedback, handoff, quality, reports
from sf_signoff.profile import digest
import test_sf_gf_block as erc_fixture
import test_sf_reports as fixture


def sta(hold=0.01, cap=0):
    def path(slack):
        return dict(wns_ns=slack, tns_ns=min(slack, 0), violations=int(slack < 0),
                    endpoints=5, endpoint="ff", corner="slow")
    limits = dict(max_cap_violations=cap, max_slew_violations=0, clamped_lookups=0)
    return dict(schema="siliconforge.sta.v1", estimated=True, synthetic=True, release_allowed=False,
                binding={"stage": "pre_fill_routing"}, period_ns=2., setup=path(0.2), hold=path(hold),
                status="INCONCLUSIVE" if cap else "FAIL" if hold < 0 else "PASS",
                corners=[dict(corner="slow", setup_ns=0.2, hold_ns=hold, **limits)], **limits)


def checks(n, hold=0.01, cap=0):
    ok = dict(status="PASS", count=0, active_rules={})
    return dict(drc=dict(status="FAIL", count=n, active_rules={"A": n}) if n else ok,
                lvs=ok, erc=ok, sta=quality.timing(sta(hold, cap)))


class FeedbackPolicy(unittest.TestCase):
    def test_access_replay_requires_exact_project_and_fresh_jobs(self):
        import copy
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            def trial(name, n, start):
                v = checks(n)
                v["sta"]["binding"]["mapped_sha256"] = "gates"
                return dict(project_sha256=name,layout_sha256=name,checked_sha256="fill-"+name,
                            source_sha256="source",filled=True,checks=v,execution_scope_sha256="same",
                            project_scope=dict(rtl="r",cells="lib",liberty="tables",sdc="clock",process=name),
                            run_id=name,db_head=name,result_sha256=name,jobs=dict(start_unix=start,end_unix=start+2))
            a,b = trial("old",2,0),trial("new",0,4)
            recipe = dict(scope="verified_markers",project_sha256="old",candidate_sha256="new",
                          binding={"layout_sha256":"old"})
            with patch("sf_signoff.access_eco.run",return_value=recipe):
                self.assertTrue(feedback.compare_access(a,b,base,base/"policy.json")["accepted"])
                for key in ("execution_scope_sha256","project_sha256","source_sha256","filled"):
                    bad=copy.deepcopy(b)
                    bad[key]="other"
                    self.assertRaises(ValueError,feedback.compare_access,a,bad,base,base/"policy.json")
                b["jobs"]["start_unix"]=1
                self.assertRaises(ValueError,feedback.compare_access,a,b,base,base/"policy.json")
                b["jobs"]["start_unix"]=4
                recipe["scope"]="operator_selected_markers_only"
                self.assertRaises(ValueError,feedback.compare_access,a,b,base,base/"policy.json")


    def test_escape_floor_allows_more_padding_but_never_less(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "project.json"
            tech = p.parent / "tech.json"
            p.write_text(json.dumps(dict(tech="tech.json", rtl="a.v", library="a.gds",
                                         sha256={"a.v": "a", "a.gds": "b"})))
            tech.write_text('{"wire":[4,6,6]}')
            self.assertEqual(feedback.escape_floor(p), 0)
            original = feedback.project_scope(p)
            tech.write_text('{"wire":[4,6,6],"escape_min_area_dbu2":91}')
            self.assertEqual(original, feedback.project_scope(p))
            feedback.check_route_floor({}, feedback.escape_floor(p))
            current = dict(escape_min_area_dbu2=91)
            for area in (0, 90):
                self.assertRaises(ValueError, feedback.check_route_floor, current, area)
            feedback.check_route_floor(current, 91)
            feedback.check_route_floor(current, 92)
            for invalid in (False, -1, 0.5, 2**63):
                tech.write_text(json.dumps(dict(escape_min_area_dbu2=invalid)))
                self.assertRaises(ValueError, feedback.escape_floor, p)
            tech.write_text('{"wire":[4,8,6],"escape_min_area_dbu2":92}')
            self.assertNotEqual(original, feedback.project_scope(p))

    def test_no_rounding_or_missing_coverage(self):
        self.assertEqual(quality.timing(sta(-1e-14))["status"], "FAIL")
        self.assertEqual(quality.timing(sta(0.0))["status"], "PASS")
        for bad in (True, -1, 1.0, 2**63):
            self.assertRaises(ValueError, quality.count, bad)
        for bad in (float("inf"), float("nan"), False, "0", None):
            self.assertRaises(ValueError, quality.finite, bad)
        t = sta()
        for change in ({"hold": dict(t["hold"], tns_ns=-0.1)}, {"status": "FAIL"},
                       {"max_cap_violations": 1}, {"corners": []}, {"corners": t["corners"] * 2}):
            self.assertRaises(ValueError, quality.timing, dict(t, **change))

    def test_deficits_across_all_checks(self):
        before = checks(3, -1.1, 1)
        self.assertEqual(quality.evaluate(before, checks(0))["status"], "CHECKS_PASSED")
        self.assertEqual(quality.evaluate(before, checks(0, -0.1))["status"], "IMPROVED")
        self.assertFalse(quality.evaluate(before, checks(0, -0.1, 2))["accepted"])
        self.assertFalse(quality.evaluate(before, checks(0, -1.2))["accepted"])
        t = checks(1)
        t["drc"]["active_rules"] = {"new": 1}
        self.assertFalse(quality.evaluate(before, t)["accepted"])
        t = checks(0)
        t["sta"]["hold"]["endpoints"] -= 1
        self.assertRaises(ValueError, quality.evaluate, before, t)
        t = checks(0)
        t["sta"] = quality.timing(None)
        self.assertRaises(ValueError, quality.evaluate, before, t)

    def test_explicit_repair_triggers(self):
        v = checks(1, -0.01)
        base = dict(project_sha256="pin", result_sha256="hash", filled=False, checks=v)
        fix = dict(id="eco", allowed=["A"], when=["STA_FAILURE"], project="p", sha256="other", fill=True)
        plan = dict(steps=[dict(sha256="pin", fill=False), fix])
        self.assertEqual(feedback.select(base, plan)["id"], "eco")
        v["erc"] = dict(status="FAIL", count=1, active_rules={"FLOAT": 1})
        v["lvs"] = dict(status="FAIL", count=1, active_rules={})
        self.assertIsNone(feedback.select(base, plan))
        fix.update(when=["LVS_FAILURE", "ERC_FAILURE"], require_result_sha256="hash")
        self.assertIsNone(feedback.select(base, plan))
        fix["allowed_erc"] = ["FLOAT"]
        self.assertEqual(feedback.select(base, plan)["id"], "eco")
        fix["require_result_sha256"] = "changed"
        self.assertIsNone(feedback.select(base, plan))
        self.assertIn("LVS_MISMATCH", {r["category"] for r in quality.diagnose(v)})

    def test_no_stale_or_mismatched_recheck(self):
        a = dict(db_head="a", run_id="1", result_sha256="foo", scope_sha256="scope",
                 jobs=dict(start_unix=10, end_unix=20), checks=checks(1))
        b = dict(a, db_head="b", run_id="2", result_sha256="bar",
                 jobs=dict(start_unix=21, end_unix=30), checks=checks(0))
        self.assertTrue(feedback.compare(a, b)["accepted"])
        for key in ("db_head", "run_id", "result_sha256", "jobs"):
            self.assertRaises(ValueError, feedback.compare, a, dict(b, **{key: a[key]}))
        self.assertRaises(ValueError, feedback.compare, a, dict(b, scope_sha256="changed"))
        self.assertRaises(ValueError, feedback.repair, SimpleNamespace(authorize_verify=False))

    def test_paths_and_adapter_guard(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            p = root / "trial"
            p.mkdir()
            marker = root / "existing.json"
            marker.write_bytes(b"raise RuntimeError()")
            self.assertRaises(ValueError, feedback.output_ok, marker, p)
            self.assertRaises(ValueError, feedback.output_ok, p / "out", p)
            self.assertRaises(ValueError, counter.load_adapter, marker, "wrong")

    def test_missing_postfill_blocks_acceptance_but_preserves_verification(self):
        with tempfile.TemporaryDirectory() as temp:
            data = dict(candidate=dict(filled=True, checks=checks(0, 0.1)),
                        status="CHECKS_PASSED", accepted=True, preferred="candidate", reverified=True)
            with patch.object(feedback.subprocess, "run", return_value=SimpleNamespace(returncode=1)):
                feedback.postfill_gate("exe", Path(temp), data)
            self.assertEqual(data["postfill"]["status"], "INCONCLUSIVE")
            self.assertEqual(data["status"], "REVIEW")
            self.assertFalse(data["accepted"])
            self.assertTrue(data["reverified"])
            self.assertEqual(data["preferred"], "baseline")

    def test_filled_review_never_promotes_unverified_timing(self):
        for result in [(dict(status="REVIEW"), {}),
                       (dict(status="CHECKS_PASSED", post=dict(status="FAIL")), {}),
                       ValueError("corrupt receipt")]:
            data = dict(baseline=dict(filled=True, checks=checks(0)), status="CHECKS_PASSED")
            with patch.object(feedback, "inspect_filled", side_effect=[result]):
                feedback.review_filled("exe", Path("trial"), data)
            self.assertEqual(data["status"], "REVIEW")
            self.assertFalse(data.get("accepted", False))

    def test_density_fix_requires_candidate_postfill_only(self):
        base = dict(filled=False, checks=checks(1), db_head="one", run_id="one", result_sha256="one",
                    scope_sha256="scope", jobs={"end_unix": 1})
        base["checks"]["drc"]["active_rules"] = {"M1.DEN.1": 1}
        fixed = dict(base, filled=True, checks=checks(0), db_head="two", run_id="two",
                     result_sha256="two", jobs={"start_unix": 2})
        for outcome, expected in [
                ((dict(status="CHECKS_PASSED", post=dict(status="PASS")), sta()), "CHECKS_PASSED"),
                ((dict(status="REVIEW", post=dict(status="INCONCLUSIVE")), sta(cap=1)), "REVIEW"),
                ((dict(status="CHECKS_PASSED", post=dict(status="FAIL")), sta(-1.0)), "REVIEW"),
                ((None, None), "REVIEW"), (ValueError("stale receipt"), "REVIEW")]:
            with self.subTest(outcome=outcome):
                data = dict(baseline=base, candidate=fixed, **feedback.compare(base, fixed))
                self.assertEqual(data["status"], "CHECKS_PASSED")
                with patch.object(feedback, "inspect_filled", side_effect=[outcome]) as inspect:
                    feedback.review_filled("exe", Path("old"), data, Path("new"))
                inspect.assert_called_once_with("exe", Path("new"), fixed)
                self.assertNotIn("baseline_postfill", data)
                self.assertEqual(data["status"], expected)
                self.assertEqual(data["accepted"], expected == "CHECKS_PASSED")
                self.assertEqual(data["preferred"], "candidate" if data["accepted"] else "baseline")

    def test_removing_fill_cannot_bypass_comparison_or_repair(self):
        for repair in (True, False):
            data = dict(baseline=dict(filled=True, checks=checks(1)),
                        candidate=dict(filled=False, checks=checks(0)),
                        status="CHECKS_PASSED", accepted=True, preferred="candidate")
            with patch.object(feedback.subprocess, "run") as run:
                if repair:
                    feedback.postfill_gate("exe", Path("new"), data)
                else:
                    feedback.review_filled("exe", Path("old"), data, Path("new"))
                run.assert_not_called()
            self.assertEqual(data["status"], "REVIEW")
            self.assertFalse(data["accepted"])
            self.assertEqual(data["preferred"], "baseline")

    def test_fresh_postfill_rejects_hidden_corner_failures(self):
        rec = dict(filled=True, checks=checks(0), run_id="checker", db_head="head", checked_sha256="gds")
        for error in ("", "slew", "hold", "missing", "binding", "physical", "digest"):
            def generate(cmd, **kwargs):
                dest = cmd[-1]
                dest.mkdir()
                timing = sta()
                corner = timing["corners"][0]
                corner.update(status="PASS", period_ns=2., setup=timing["setup"],
                              hold=timing["hold"].copy())
                if error == "slew":
                    corner["max_slew_violations"] = 1
                if error == "hold":
                    corner["hold"]["wns_ns"] = -1e-14
                if error == "missing":
                    timing["corners"] = []
                binding = dict(stage="post_fill_estimate", verify_head="head", checked_sha256="gds",
                               run_id="checker", pex_sha256=digest(b"pex"), fill_sha256="b"*64)
                timing.update(binding={} if error == "binding" else binding,
                              parasitics={"spef_sha256": digest(b"spef")})
                files = {"extraction.json": b"pex", "postfill.spef": b"spef",
                         "timing.json": json.dumps(timing).encode()}
                for name, content in files.items():
                    (dest / name).write_bytes(content)
                if error == "digest":
                    (dest / "postfill.spef").write_bytes(b"changed")
                health = dict.fromkeys(quality.PHYSICAL, "PASS")
                if error == "physical":
                    health["drc"] = "FAIL"
                receipt = dict(schema="siliconforge.postfill.v1", status="CHECKS_PASSED", estimated=True,
                               physical=health, binding=binding, pre={"status":"PASS"}, post={"status":"PASS"},
                               files={k:digest(v) for k, v in files.items()}, **feedback.BOUNDS)
                raw = json.dumps(receipt).encode()
                (dest / "manifest.json").write_bytes(raw)
                return SimpleNamespace(returncode=0, stdout=raw)

            with self.subTest(error=error), patch.object(feedback.subprocess, "run", side_effect=generate):
                data = dict(baseline=rec, status="CHECKS_PASSED")
                feedback.review_filled("exe", Path("trial"), data)
                self.assertEqual(data["status"], "REVIEW" if error else "CHECKS_PASSED")

    def test_postfill_replay_needs_equal_coverage_and_clean_route(self):
        rec = dict(filled=True, checks=checks(0), run_id="checker", db_head="head", checked_sha256="gds")
        self.assertTrue(feedback.fill_search(rec))
        self.assertTrue(feedback.replay_safe(rec, checks(0)["sta"]))
        self.assertFalse(feedback.replay_safe(rec, checks(0, cap=1)["sta"]))
        self.assertFalse(feedback.fill_search(dict(rec, filled=False)))
        binding = dict(stage="post_fill_estimate", verify_head="head", checked_sha256="gds",
                       run_id="checker", pex_sha256="a"*64, fill_sha256="b"*64)
        self.assertTrue(feedback.bound_after(binding, rec))
        for key in binding:
            self.assertFalse(feedback.bound_after(dict(binding, **{key:"bad"}), rec))

        def measured(cap):
            value = sta(cap=cap)
            value["corners"][0].update(setup=value["setup"], hold=value["hold"])
            return value
        result = feedback.compare_postfill(rec, rec, measured(1), measured(0))
        self.assertEqual(result["status"], "CHECKS_PASSED")
        self.assertFalse(feedback.compare_postfill(rec, rec, measured(1), measured(2))["accepted"])
        bad = measured(0)
        bad["corners"][0]["setup"]["endpoints"] += 1
        self.assertRaises(ValueError, feedback.compare_postfill, rec, rec, measured(1), bad)

    def test_auto_never_loads_adapter_without_a_safe_candidate(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            args = SimpleNamespace(n=1, authorize_verify=False, out=root/"a", trial=root/"source", exe="exe")
            self.assertRaises(ValueError, feedback.automatic, args)
            args.authorize_verify = True
            for n in (0, 9, True):
                args.n = n
                self.assertRaises(ValueError, feedback.automatic, args)
            args.n = 1
            for i, state in enumerate((checks(2), checks(0), checks(0, -0.5))):
                args.out = root / f"try-{i}"
                value = dict(checks=state, issues=quality.diagnose(state))
                with patch.object(feedback, "evidence", return_value=value), \
                     patch.object(feedback, "search", return_value=({"status":"REJECTED"}, None)) as search, \
                     patch.object(counter, "load_adapter") as adapter:
                    verdict = feedback.automatic(args)
                    self.assertEqual(verdict, json.loads((args.out / "feedback.json").read_bytes()))
                    self.assertEqual(verdict["status"], "BLOCKED" if i < 2 else "NO_SAFE_CANDIDATE")
                    self.assertFalse(verdict["reverified"])
                    self.assertFalse(verdict["accepted"])
                    self.assertEqual(search.call_count, int(i == 2))
                    adapter.assert_not_called()

    def test_auto_rechecks_one_selected_copy_only(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            trial, out = root / "source", root / "out"
            step = dict(id="auto-timing", fill=True, sha256="chosen", project="search/best/project.json")
            args = SimpleNamespace(n=2, authorize_verify=True, out=out, trial=trial, exe="exe")
            prior = trial / "db/r0/inputs/project.json"
            prior.parent.mkdir(parents=True)
            prior.write_text(json.dumps(dict(map="map", tech="tech.json", sha256={"map":"same"})))
            base = dict(checks=checks(0, -0.5), issues=["hold"], filled=True,
                        project_scope={}, logic_proof_sha256="proof")

            def recommend(exe, db, folder, n, b):
                self.assertEqual((b, n, db), (base, 2, trial.resolve() / "db"))
                best = folder / "best/project.json"
                best.parent.mkdir(parents=True)
                shutil.copyfile(prior, best)
                (best.parent / "tech.json").write_text('{"escape_min_area_dbu2":91}')
                return {}, dict(project_sha256="chosen")

            with patch.object(feedback, "evidence", return_value=base), \
                 patch.object(feedback, "search", side_effect=recommend), \
                 patch.object(feedback, "project_scope", return_value={}), \
                 patch.object(feedback, "attempt") as submit:
                feedback.automatic(args)
                submit.assert_called_once()
                self.assertEqual(submit.call_args.args[1]["next"], step)
                self.assertEqual(submit.call_args.args[3], out.resolve() / step["project"])

    def test_auto_replay_mismatch_stops_before_adapter(self):
        with tempfile.TemporaryDirectory() as temp:
            out = Path(temp)
            adapter = out / "test.py"
            adapter.write_bytes(b"raise RuntimeError()")
            args = SimpleNamespace(authorize_verify=True, adapter=adapter,
                                   sha256=digest(adapter.read_bytes()), out=out, exe="exe")
            data = dict(next={"sha256":"pin"}, baseline={"top":"demo", "checks":checks(0,-1.)})
            build = dict(top="demo", layout_sha256="unrelated")
            stage = dict(head="sealed", stage="sta", timing=sta())
            with patch.object(handoff, "compile_mcp", return_value=(build,"sealed")), \
                 patch.object(handoff, "db_command", return_value=stage), \
                 patch.object(counter, "load_adapter") as adapter_call:
                result = feedback.attempt(args, data, {}, "unused", {"layout_sha256":"expected"})
                self.assertFalse(result["reverified"])
                self.assertEqual(result["status"], "NO_SAFE_CANDIDATE")
                adapter_call.assert_not_called()


def synthetic_verify(trial, step, build):
    """Synthetic adapter used solely to exercise DB plumbing in a temporary folder."""
    top = build["top"]
    failed = step["id"] == "initial"
    n = int(failed)
    run_id = "sf-synthetic-" + step["id"]
    out = trial / run_id
    checked = out / "checked"
    checked.mkdir(parents=True)
    inputs = {"input.gds": (trial / "build/layout.gds").read_bytes(), "source.cdl": b"* synthetic"}
    pins = {k: digest(b) for k, b in inputs.items()}
    for k, b in inputs.items():
        (out / k).write_bytes(b)
    data = {k: b.replace(b"DEMO", top.encode()) for k, b in erc_fixture.files().items()}
    data["drc.summary"] = fixture.drc(n, n).replace("DEMO", top).encode()
    data["drc.log"] = b"synthetic regression fixture"
    data["drc.results"] = (fixture.ASCII if failed else "DEMO 2000\n").replace("DEMO", top).encode()
    tool = digest(b"synthetic")
    kit = dict(stack=top + "_STACK", stack_confirmed=False, cell=top,
               source_sha256=pins["source.cdl"], runner_sha256=tool,
               deck_hashes=dict(drc=tool, lvs=tool))
    start = 100 if failed else 200
    v = dict(layout_sha256=pins["input.gds"])
    for kind in ("drc", "lvs"):
        job = dict(mode=kind, cell=top, source_primary=top, release_allowed=False, inputs_unchanged=True,
                   runner_sha256=tool, deck_sha256=tool, elapsed_ms=1000, exit_code=0,
                   layout_sha256=v["layout_sha256"], start_unix=start, end_unix=start + 1,
                   input_sha256=pins if kind == "lvs" else {"input.gds": v["layout_sha256"]},
                   report_sha256={k: digest(b) for k, b in data.items()})
        data[kind + ".job.json"] = json.dumps(job).encode()
    v["drc"] = reports.parse_drc(data["drc.summary"].decode(), data["drc.results"].decode())
    v["drc"]["rules"] = {"W.1": n, "S.1": n}
    v["lvs"] = reports.parse_lvs(data["lvs.report"].decode())
    v["erc"] = erc_fixture.parse_block_erc(data, job, top, stack=kit["stack"],
                                           expected_rules_sha256=erc_fixture.SCOPE)
    for k in quality.PHYSICAL:
        v[k].update(elapsed_ms=1000, exit_code=0, deck_sha256=tool, tool_version="synthetic")
    v["report_sha256"] = {k: digest(b) for k, b in data.items()}
    for k, b in data.items():
        (checked / k).write_bytes(b)
    value = dict(schema="siliconforge.signoff.v1", scope="hierarchical_block", mode="both",
                 cell=top, source_primary=top, outcome="CHECKED", release_allowed=False,
                 input_sha256=pins, checked=v, kit=kit, run_id=run_id,
                 external_voltage_assumptions={}, synthetic=True)
    (out / "result.json").write_text(json.dumps(value), encoding="utf8")
    return out / "source.cdl", out / "input.gds", out / "result.json"


@unittest.skipUnless(os.environ.get("SF_FEEDBACK_TEST_EXE"), "optional synthetic test with Rust CLI")
class FeedbackIntegration(unittest.TestCase):
    def test_authorized_isolated_retry(self):
        exe = Path(os.environ["SF_FEEDBACK_TEST_EXE"]).resolve(strict=True)
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            steps = []
            for i, name in enumerate(("initial", "reroute")):
                proj = root / name
                shutil.copytree(Path(__file__).resolve().parents[1] / "examples/counter", proj)
                file = proj / "project.json"
                p = json.loads(file.read_bytes())
                tech = proj / p["tech"]
                t = json.loads(tech.read_bytes())
                t["row_sites"] += 16*i
                tech.write_text(json.dumps(t))
                p["sha256"][p["tech"]] = digest(tech.read_bytes())
                file.write_text(json.dumps(p))
                steps.append(dict(id=name, project=name+"/project.json", sha256=digest(file.read_bytes()),
                                  fill=False, when=["W.1"] if i else [], allowed=["W.1", "S.1"]))
            plan = root / "plan.json"
            plan.write_text(json.dumps(dict(schema="siliconforge.counter-flow.v1", release_allowed=False,
                                            steps=steps)))
            trial = root / "baseline"
            trial.mkdir()
            build, head = handoff.compile_mcp(exe, root / steps[0]["project"], steps[0]["sha256"], trial / "build")
            _, _, path = synthetic_verify(trial, steps[0], build)
            rec = dict(trial=0, layout_sha256=build["layout_sha256"], result_sha256=digest(path.read_bytes()),
                       drc="FAIL", drc_count=2, lvs="PASS", lvs_count=0, erc="PASS", erc_count=0)
            orig = handoff.attach(exe, trial, head, path, rec)["head"]
            adapter = root / "synthetic.py"
            adapter.write_text("from test_sf_feedback import synthetic_verify as verify")
            args = SimpleNamespace(plan=plan, adapter=adapter, sha256=digest(adapter.read_bytes()),
                                   authorize_verify=True, trial=trial, exe=exe, out=root / "result")
            result = feedback.repair(args)
            self.assertEqual(result["status"], "IMPROVED")
            self.assertEqual(result["candidate"]["checks"]["sta"]["status"], "NOT_RUN")
            self.assertFalse(result["release_allowed"])
            self.assertEqual(handoff.db_command(exe, "status", trial / "db")["head"], orig)
            self.assertRaises(ValueError, feedback.repair, args)


if __name__ == "__main__":
    unittest.main()
