"""Synthetic kit, report binding and repair-loop regressions. No PDK or EDA tools needed."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

if __package__:
    from .sf_signoff import flow
    from .sf_signoff.profile import Profile, digest
    from .test_sf_reports import ASCII, drc, lvs
else:
    from sf_signoff import flow
    from sf_signoff.profile import Profile, digest
    from test_sf_reports import ASCII, drc, lvs


GRID_M = 0.5e-9  # 2000 RDB units/um
REFERENCE = b"synthetic reference layout"
INPUT = b"synthetic layout with extra metal"
NORMALIZED = b"normalized reference layout"
KINDS = ("drc", "lvs")
W_ONLY = ASCII.split("S.1\n")[0]
EMPTY = ASCII.split("W.1\n")[0]


def reports(count=0, mismatch=False, *, rdb=None, version="v1"):
    """Build output bytes for zero, one or two localized markers."""
    summary = drc(int(count >= 1), int(count >= 2))
    comparison = lvs("INCORRECT" if mismatch else "CORRECT")
    comparison = comparison.replace("'SOURCE'", "'DEMO'").replace("DEMO SOURCE", "DEMO DEMO")
    return {
        "drc.summary": summary.replace("v1", version).encode(),
        "drc.results": ((EMPTY, W_ONLY, ASCII)[count] if rdb is None else rdb).encode(),
        "lvs.report": comparison.replace("v1", version).encode(),
    }


def jobs(**extra):
    return {k: dict(exit_code=0, elapsed_ms=1, **extra) for k in KINDS}


def stage(*args, **kwargs):
    outputs = reports(*args, **kwargs)
    return {"layout_sha256": digest(NORMALIZED),
            **{k: flow.bound_verdict(k, jobs(), outputs, "DEMO") for k in KINDS}}


class SyntheticKit(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.manifest = self.root / "kit.json"
        self.config = {
            "schema": "siliconforge.pdk.v1", "cell": "DEMO", "stack": "SYNTHETIC",
            "stack_confirmed": False, "deck_versions": {"drc": "test", "lvs": "test"},
            "isolated_cell": True, "release_allowed": False, "repair_layers": [[7, 0]],
            "layout": "ref.gds", "source": "ref.cdl", "layermap": "layers.map",
            "drc_deck": "decks/check.drc", "lvs_deck": "decks/check.lvs", "asset_hashes": {},
        }
        (self.root / "decks").mkdir()
        self.asset("ref.gds", REFERENCE)
        self.asset("ref.cdl", b".SUBCKT DEMO A B\n.ENDS DEMO\n")
        self.asset("layers.map", b"SYNTHETIC drawing 7 0")
        self.asset("decks/check.drc", b"test rules")
        self.asset("decks/check.lvs", b"test comparison")
        self.asset("decks/shared.inc", b"test include")

    def asset(self, name, data):
        (self.root / name).write_bytes(data)
        self.config["asset_hashes"][name] = digest(data)

    def read(self, **changes):
        self.manifest.write_text(json.dumps({**self.config, **changes}), encoding="utf8")
        return Profile.read(self.manifest)


class ProfileTests(SyntheticKit):
    def test_verified_inputs_and_fingerprint(self):
        (self.root / "decks/unused").write_bytes(b"not listed")
        profile = self.read()
        self.assertEqual(profile.fingerprint, digest(self.manifest.read_bytes()))
        info = profile.info()
        self.assertEqual(info["reference_sha256"], digest(REFERENCE))
        self.assertEqual(info["assets_verified"], 6)
        self.assertFalse(info["release_allowed"])
        self.assertNotIn(str(self.root), json.dumps(info))
        # Changes on disk cannot change an already-verified job.
        (self.root / "decks/shared.inc").write_bytes(b"changed")
        files = profile.inputs(INPUT)
        self.assertEqual(set(files), {"input.gds", "source.cdl", "decks/check.drc",
                                      "decks/check.lvs", "decks/shared.inc"})
        self.assertEqual(files["input.gds"], INPUT)
        self.assertEqual(files["decks/shared.inc"], b"test include")
        with self.assertRaises(ValueError):
            self.read()

    def test_scope_and_permissions(self):
        for changes in (dict(schema="unknown"), dict(cell="DEMO/OTHER"), dict(release_allowed=True),
                        dict(isolated_cell=False), dict(stack_confirmed="yes"),
                        dict(deck_versions={"drc": "", "lvs": "test"}),
                        dict(repair_layers=[[True, 0]]), dict(repair_layers=[[-1, 0]]),
                        dict(repair_layers=[[7, 65536]]), dict(repair_layers=[[7]]),
                        dict(lvs_deck="decks/check.drc"), dict(drc_deck="outside.drc")):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.read(**changes)

    def test_unapproved_or_aliased_assets(self):
        hashes = self.config["asset_hashes"].copy()
        del hashes["layers.map"]
        with self.assertRaises(ValueError):
            self.read(asset_hashes=hashes)
        (self.root / "unrelated").write_bytes(REFERENCE)
        for name in ("unrelated", "decks/../ref.gds", "decks//check.drc", "decks/./check.drc"):
            value = (self.root / name).read_bytes()
            with self.subTest(name=name), self.assertRaises(ValueError):
                self.read(asset_hashes={**self.config["asset_hashes"], name: digest(value)})

    def test_non_decks_cannot_be_exported_as_decks(self):
        for key in ("layout", "layermap", "source"):
            original = self.config[key]
            name = "decks/" + original
            data = (self.root / original).read_bytes()
            (self.root / name).write_bytes(data)
            hashes = self.config["asset_hashes"].copy()
            hashes[name] = hashes.pop(original)
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.read(asset_hashes=hashes, **{key: name})

    def test_cdl_requires_exactly_the_selected_top(self):
        for source in (b"", b".subckt OTHER A B\n.ends\n",
                       b".subckt DEMO A B\n.ends\n.subckt CHILD C\n.ends\n"):
            self.asset("ref.cdl", source)
            with self.subTest(source=source), self.assertRaises(ValueError):
                self.read()


class EvidenceTests(unittest.TestCase):
    def assert_unknown(self, result):
        self.assertEqual(result["status"], "UNKNOWN")
        self.assertIsNone(result["count"])
        self.assertEqual(result["violations"], [])
        self.assertTrue(result["evidence"]["reason"])

    def test_binding_requires_both_names_and_successful_job(self):
        for kind in KINDS:
            with self.subTest(kind=kind):
                ok = flow.bound_verdict(kind, jobs(), reports(), "DEMO")
                self.assertEqual((ok["status"], ok["count"]), ("PASS", 0))
                self.assertTrue(ok["tool_version"])
                self.assert_unknown(flow.bound_verdict(kind, jobs(), {}, "DEMO"))
                self.assert_unknown(flow.bound_verdict(kind, jobs(), reports(1, True), "OTHER"))
                for job in ({"exit_code": 1}, {"exit_code": 0, "oversized": True}):
                    self.assert_unknown(flow.bound_verdict(kind, {kind: job}, reports(), "DEMO"))
        # The layout name agrees, but the source belongs to a different cell.
        self.assert_unknown(flow.bound_verdict("lvs", jobs(), {"lvs.report": lvs().encode()}, "DEMO"))

    def test_job_metadata_cannot_override_missing_reports(self):
        forged = jobs(status="PASS", count=0, violations=[], evidence={"primary": "DEMO"})
        for kind in KINDS:
            with self.subTest(kind=kind):
                self.assert_unknown(flow.bound_verdict(kind, forged, {}, "DEMO"))

    def test_added_markers_require_complete_registered_evidence(self):
        before, base = stage(2, True), stage(1)
        self.assertEqual(flow.repair_evidence(before, base, GRID_M),
                         [{"rule": "S.1", "bbox_dbu": [2, -6, 4, 9]}])
        self.assertEqual(flow.repair_evidence(stage(1, True), base, GRID_M), [])
        no_lvs, fewer_rules = stage(2), stage(1)
        no_lvs["lvs"] = {"status": "NOT_RUN"}
        fewer_rules["drc"]["evidence"]["checks_executed"] = 1
        for reason, first, ref, grid in (
                ("unknown", no_lvs, base, GRID_M), ("bad baseline", before, stage(1, True), GRID_M),
                ("scope", before, fewer_rules, GRID_M), ("version", before, stage(1, version="v2"), GRID_M),
                ("no locations", stage(2, rdb=""), base, GRID_M),
                ("partial reference", before, stage(1, rdb=EMPTY), GRID_M),
                ("lost marker", stage(), base, GRID_M),
                ("moved marker", stage(2, rdb=ASCII.replace("-10", "-11")), base, GRID_M),
                ("wrong grid", before, base, GRID_M * 2),
                ("wrong grid on LVS-only change", stage(1, True), base, GRID_M * 2)):
            with self.subTest(reason=reason), self.assertRaises(ValueError):
                flow.repair_evidence(first, ref, grid)

    def test_executed_rules_must_match_even_at_equal_count(self):
        ref = stage()
        fingerprint = "executed_rules_sha256"
        self.assertEqual(ref["drc"]["evidence"][fingerprint], digest(b"S.1\nW.1"))
        self.assertEqual(ref["drc"]["evidence"][fingerprint], stage(2)["drc"]["evidence"][fingerprint])

        def with_summary(data):
            item = stage()
            outputs = {**reports(), "drc.summary": data.encode()}
            item["drc"] = flow.bound_verdict("drc", jobs(), outputs, "DEMO")
            self.assertEqual(item["drc"]["status"], "PASS")
            self.assertEqual(item["drc"]["evidence"]["checks_executed"], 2)
            return item

        rows = drc().splitlines(keepends=True)
        first = next(i for i, line in enumerate(rows) if line.startswith("RULECHECK W.1"))
        rows[first], rows[first + 1] = rows[first + 1], rows[first]
        self.assertTrue(flow.same_baseline(ref, with_summary("".join(rows))))
        different = with_summary(drc().replace("S.1", "S.2"))
        self.assertFalse(flow.same_baseline(ref, different))
        with self.assertRaises(ValueError):
            flow.repair_evidence(stage(1), different, GRID_M)
        for item in (ref, different):
            del item["drc"]["evidence"][fingerprint]
        self.assertFalse(flow.same_baseline(ref, different))
        with self.assertRaises(ValueError):
            flow.repair_evidence(different, ref, GRID_M)

    def test_missing_versions_cannot_compare_equal(self):
        for kind in KINDS:
            first, ref, last = stage(2), stage(1), stage(1)
            for item in (first, ref, last):
                item[kind]["tool_version"] = None
            with self.subTest(kind=kind):
                self.assertFalse(flow.same_baseline(ref, last))
                with self.assertRaises(ValueError):
                    flow.repair_evidence(first, ref, GRID_M)

    def test_same_baseline_needs_exact_markers_counts_layout_and_context(self):
        ref = stage(1)
        self.assertTrue(flow.same_baseline(ref, stage(1)))
        self.assertTrue(flow.same_baseline(stage(), stage()))
        changed_count, changed_scope, changed_layout = stage(1), stage(1), stage(1)
        changed_count["drc"]["count"] += 1
        changed_scope["drc"]["evidence"]["checks_executed"] += 1
        changed_layout["layout_sha256"] = digest(INPUT)
        for reason, post in (
                ("count", changed_count), ("scope", changed_scope), ("layout", changed_layout),
                ("more markers", stage(2)), ("LVS failure", stage(1, True)),
                ("missing markers", stage(1, rdb="")),
                ("different marker", stage(1, rdb=W_ONLY.replace("-10", "-12"))),
                ("version", stage(1, version="v2")),
                ("scale", stage(1, rdb=W_ONLY.replace("2000", "1000")))):
            with self.subTest(reason=reason):
                self.assertFalse(flow.same_baseline(ref, post))

    def test_repeated_locations_have_multiplicity_and_a_work_limit(self):
        def repeated(n):
            outputs = reports()
            outputs["drc.summary"] = drc(n).encode()
            rdb = EMPTY + f"W.1\n{n} {n} 0\n"
            rdb += "".join(f"e {i} 1\n-10 5 20 12\n" for i in range(1, n + 1))
            outputs["drc.results"] = rdb.encode()
            return {k: flow.bound_verdict(k, jobs(), outputs, "DEMO") for k in KINDS}

        added = flow.repair_evidence(repeated(2), repeated(1), GRID_M)
        self.assertEqual(added, [{"rule": "W.1", "bbox_dbu": [-10, 5, 20, 12]}])
        many = repeated(4097)
        self.assertEqual(many["drc"]["count"], 4097)
        with self.assertRaises(ValueError):
            flow.repair_evidence(many, stage(), GRID_M)


class RepairLoopTests(SyntheticKit):
    """Exercise real orchestration, parsing, evidence files and policy, with both tools stubbed."""

    def simulate(self, *outputs, design=INPUT, candidate=NORMALIZED, mode="repair"):
        run = flow.Run("synthetic-tool", self.read(), None)
        checks, proposals = [], []

        def launch(files, decks, host):
            self.assertIsNone(host)
            self.assertEqual(set(decks), set(KINDS))
            checks.append(files["input.gds"])
            return jobs(), outputs[len(checks) - 1]

        def cli(exe, command, *args, stdin=b""):
            if command == "inspect":
                return {"dbu_m": GRID_M, "cells": [{"top": True, "name": "DEMO", "local_instances": 0}]}
            if command == "check-layers":
                self.assertEqual(stdin, b"SYNTHETIC drawing 7 0")
                return {"missing_count": 0, "ambiguous_pairs": 0, "covered_pairs": 1}
            if command == "roundtrip":
                self.assertEqual(args[0].read_bytes(), REFERENCE)
                args[1].write_bytes(NORMALIZED)
                return {}
            if command == "propose-metal":
                self.assertEqual(args[0].read_bytes(), design)
                self.assertEqual(args[1].read_bytes(), NORMALIZED)
                proposals.append(json.loads(stdin))
                args[2].write_bytes(candidate)
                return {"action": "synthetic"}
            self.fail(f"Unexpected CLI operation {command}")

        with patch.object(flow, "launch", launch), patch.object(flow, "cli", cli):
            result = run.run(design, mode)
        self.assertEqual(checks, [design] + [NORMALIZED] * (len(outputs) - 1))
        self.assertEqual(result, json.loads((run.root / "result.json").read_text(encoding="utf8")))
        self.assertIs(result["release_allowed"], False)
        self.assertEqual(result["human_approval"], "PENDING")
        self.assertEqual((run.root / "input.gds").read_bytes(), design)
        self.assertEqual((self.root / "ref.gds").read_bytes(), REFERENCE)
        for name, payload in zip(("checked", "baseline", "recheck"), outputs):
            evidence = json.loads((run.root / name / "evidence.json").read_text(encoding="utf8"))
            self.assertEqual(evidence["report_sha256"], {k: digest(v) for k, v in payload.items()})
            self.assertEqual(evidence["layout_sha256"], result[name]["layout_sha256"])
            self.assertNotIn("violations", result[name]["drc"])
        return result, proposals

    def test_restored_baseline_is_not_clean(self):
        result, edits = self.simulate(reports(2, True), reports(1), reports(1))
        self.assertEqual(result["outcome"], "BASELINE_RESTORED")
        self.assertTrue(result["repair_accepted"])
        self.assertEqual(result["recheck"]["drc"]["status"], "FAIL")
        self.assertEqual(result["recheck"]["drc"]["rules"], {"W.1": 1})
        self.assertEqual(result["recheck"]["lvs"]["status"], "PASS")
        self.assertEqual(edits, [{"cell": "DEMO", "allowed": [[7, 0]],
                                  "markers": [[2, -6, 4, 9]], "lvs_mismatch": True}])

    def test_clean_recheck_after_drc_only_or_lvs_only_change(self):
        for n, mismatch in ((1, False), (0, True)):
            with self.subTest(n=n):
                result, edits = self.simulate(reports(n, mismatch), reports(), reports())
                self.assertEqual(result["outcome"], "CHECKS_CLEAN")
                self.assertTrue(result["repair_accepted"])
                self.assertEqual(edits[0]["lvs_mismatch"], mismatch)
                self.assertEqual(edits[0]["markers"], [[-10, 5, 20, 12]] if n else [])

    def test_no_edit_without_actionable_regression(self):
        for expected, outputs, options in (
                ("CHECKED", [reports(1)], {"mode": "both"}),
                ("ALREADY_CLEAN", [reports()], {}),
                ("INCONCLUSIVE", [{}], {}),
                ("NO_REFERENCE_DELTA", [reports(1)], {"design": NORMALIZED}),
                ("NO_LOCALIZED_REGRESSION", [reports(1), reports(1)], {}),
                ("BLOCKED", [reports(1, rdb=""), reports()], {}),
                ("BLOCKED", [reports(1), reports(mismatch=True)], {})):
            with self.subTest(expected=expected):
                result, edits = self.simulate(*outputs, **options)
                self.assertEqual(result["outcome"], expected)
                self.assertFalse(result["repair_accepted"])
                self.assertEqual(edits, [])

    def test_unexpected_edit_or_changed_recheck_rejected(self):
        result, _ = self.simulate(reports(1), reports(), candidate=b"unrelated edit")
        self.assertEqual(result["outcome"], "BLOCKED")
        self.assertFalse(result["repair_accepted"])
        for last in ({}, reports(1), reports(mismatch=True), reports(version="v2")):
            with self.subTest(outputs=list(last)):
                result, _ = self.simulate(reports(1), reports(), last)
                self.assertEqual(result["outcome"], "REJECTED")
                self.assertFalse(result["repair_accepted"])


if __name__ == "__main__":
    unittest.main()
