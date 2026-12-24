"""Synthetic offline comparisons. No design files or EDA programs required."""
from contextlib import redirect_stderr
import io
import json
from pathlib import Path
import tempfile
import unittest

if __package__:
    from .sf_signoff import compare as cmp
    from .sf_signoff.flow import compact, bound_verdict
    from .sf_signoff.profile import digest
else:
    from sf_signoff import compare as cmp
    from sf_signoff.flow import compact, bound_verdict
    from sf_signoff.profile import digest


SQUARE = "p 1 4\n0 0\n20 0\n20 20\n0 20\n"
REVERSED = "p 1 5\n20 20\n20 0\n0 0\n0 20\n20 20\n"
TRIANGLE = "p 1 3\n0 0\n20 0\n20 20\n"
EDGES = "e 1 2\n-1 -1 0 20\n10 2 11 7\n"
PERMUTED = "e 1 2\n11 7 10 2\n0 20 -1 -1\n"


def write(path, value):
    path.write_text(json.dumps(value), encoding="utf8")


def fixture(root, records, *, multiplier=3, markers=True, custom=None, remote_only=False,
            version="v1", stack="test", deck="deck", setting="on",
            skipped="SKIP", cell="TOP", scale=1000, other_rule="S",
            summary_edit=None, legacy=False):
    """Produce the same evidence envelope as the full-chip runner."""
    checked = root/"checked"
    checked.mkdir(parents=True)
    layout = b"synthetic-" + root.name.encode()
    (root/"input.gds").write_bytes(layout)
    layout_hash = digest(layout)
    blocks = {rule: records.get(rule, []) for rule in ("W", other_rule)}
    counts = {rule: len(values) for rule, values in blocks.items()}
    def row(label, n):
        return f"{label} ... TOTAL Result Count = {n} ({n*multiplier})\n"
    table = "".join(row("RULECHECK " + rule, n) for rule, n in counts.items())
    n = sum(counts.values())
    summary = (f"=== CALIBRE::DRC-H SUMMARY REPORT\nCalibre Version: {version}\n"
               f"Layout Primary Cell: {cell}\n--- RULECHECK RESULTS STATISTICS\n---\n"
               f"{table}RULECHECK {skipped} ... NOT EXECUTED\n"
               f"--- RULECHECK RESULTS STATISTICS (BY CELL)\n---\n"
               f"{row('CELL ' + cell, n)}{table}--- SUMMARY\n---\n"
               "TOTAL Original Layer Geometries: 4 (20)\n"
               "TOTAL DRC RuleChecks Executed: 2\n"
               f"TOTAL DRC Results Generated: {n} ({n*multiplier})\n").encode()
    if summary_edit:
        summary = summary_edit(summary)
    (checked/"drc.summary").write_bytes(summary)
    hashes = {"drc.summary": digest(summary)}
    rdb = f"{cell} {scale}\nMETA\n0 0 1\nTest metadata\n"
    for rule, rows in records.items():
        rdb += f"{rule}\n{len(rows)} {len(rows)} 1 time\nTest description\n"
        for j, shape in enumerate(rows, 1):
            rdb += shape.replace(" 1 ", f" {j} ", 1)
    if markers and not remote_only:
        raw = (custom or rdb).encode()
        (checked/"drc.results").write_bytes(raw)
        hashes["drc.results"] = digest(raw)
    runner = digest(b"runner")
    deck_hash = digest(deck.encode())
    kit = dict(schema="siliconforge.pdk-check.v1", scope="full_chip", release_allowed=False,
               stack=stack, stack_confirmed=False, kit="TEST", cell=cell,
               runner_sha256=runner, profile_sha256=digest(layout+b"test"),
               reference_sha256=layout_hash, dbu_m=1e-9, deck_hashes={"drc":deck_hash},
               deck_versions={"drc":"A"})
    settings = dict(BEOL_STACK=stack, LAYOUT_PRIMARY=cell, TEST=setting,
                    LAYOUT_PATH=f"/work/{root.name}-drc/input.gds")
    job = dict(schema="siliconforge.fixture.v1", mode="drc", layout_sha256=layout_hash,
               input_sha256={"input.gds":layout_hash}, stack=stack, stack_confirmed=False,
               kit="TEST", command=["check", "-drc"], cell=cell, rule_selection="all",
               report_sha256=hashes, settings=settings, release_allowed=False,
               exit_code=0, inputs_unchanged=True, runner_sha256=runner, deck_sha256=deck_hash)
    job["bytes"] = {k: (checked/k).stat().st_size for k in hashes}
    if remote_only:
        hashes["drc.results"] = digest(b"host only")
        job["bytes"]["drc.results"] = 80 * cmp.MIB
    if legacy:
        del kit["deck_hashes"]
    write(checked/"drc.job.json", job)
    verdict = bound_verdict("drc", {"drc":job}, {"drc.summary":summary}, cell)
    pins = {k:v for k,v in hashes.items() if (checked/k).exists()}
    pins["drc.job.json"] = cmp.hash_file(checked/"drc.job.json")
    if not legacy:
        verdict["deck_sha256"] = deck_hash
        transfers = {k: dict(local=k in pins, bytes=job["bytes"][k], sha256=v)
                     for k,v in hashes.items()}
        transfers["job.json"] = dict(local=True, bytes=(checked/"drc.job.json").stat().st_size,
                                     sha256=pins["drc.job.json"])
        write(checked/"drc.artifacts.json", transfers)
        pins["drc.artifacts.json"] = cmp.hash_file(checked/"drc.artifacts.json")
    stage = dict(layout_sha256=layout_hash, drc=verdict, lvs={"status":"NOT_RUN"},
                 report_sha256=pins)
    if not legacy:
        write(checked/"evidence.json", stage)
    q = dict(schema="siliconforge.signoff.v1", scope="full_chip", cell=cell,
             mode="drc", kit=kit, release_allowed=False, run_id=root.name)
    write(root/"request.json", dict(q, outcome="SUBMITTED"))
    write(root/"result.json", dict(q, checked=compact(stage), outcome="CHECKED"))
    return root


class ComparisonTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.left = fixture(self.root/"sf-old", {"W":[SQUARE, SQUARE], "S":[EDGES]})

    def test_rotated_reversed_and_repeated_shapes(self):
        other = fixture(self.root/"sf-new", {"S":[PERMUTED], "W":[REVERSED, TRIANGLE]},
                        multiplier=5)
        delta = cmp.compare(self.left/"result.json", other)
        self.assertEqual(delta["marker_comparison"], "EXACT")
        self.assertFalse(delta["release_allowed"])
        self.assertEqual(delta["totals"], dict(before=3, after=3, delta=0,
                         before_expanded=9, after_expanded=15, delta_expanded=6,
                         added=1, removed=1, retained=2))
        self.assertEqual(delta["rules"]["S"]["retained"], 1)
        self.assertEqual(delta["rules"]["W"]["removed"], 1)
        self.assertNotIn("Test description", json.dumps(delta))

    def test_removed_added_and_empty(self):
        other = fixture(self.root/"sf-new", {})
        d = cmp.compare(self.left, other)
        self.assertEqual(d["totals"]["removed"], 3)
        self.assertEqual(d["totals"]["delta"], -3)
        self.assertEqual(d["after"]["status"], "PASS")
        self.assertEqual(cmp.compare(other, self.left)["totals"]["added"], 3)
        self.assertEqual(cmp.compare(other, other)["rules"], {})

    def test_rule_changes_do_not_match_across_rules(self):
        other = fixture(self.root/"sf-new", {"S":[SQUARE], "W":[EDGES]})
        delta = cmp.compare(self.left, other)
        self.assertEqual(delta["totals"]["retained"], 0)
        self.assertEqual(delta["totals"]["removed"], 3)
        self.assertEqual(delta["totals"]["added"], 2)

    def test_no_rdb_has_no_geometry_claim(self):
        other = fixture(self.root/"sf-new", {"W":[SQUARE]}, markers=False)
        delta = cmp.compare(self.left, other)
        self.assertEqual(delta["marker_comparison"], "UNAVAILABLE")
        self.assertEqual(delta["totals"]["delta"], -2)
        for row in (delta["totals"], *delta["rules"].values()):
            for key in ("added", "removed", "retained"):
                self.assertIsNone(row[key])

    def test_host_only_and_legacy_manifests(self):
        old = fixture(self.root/"sf-legacy", {"S":[PERMUTED]}, legacy=True)
        remote = fixture(self.root/"sf-host", {"S":[PERMUTED]}, remote_only=True)
        self.assertEqual(cmp.compare(old, self.left)["totals"]["retained"], 1)
        delta = cmp.compare(old, remote)
        self.assertIsNone(delta["rules"]["S"]["retained"])
        self.assertEqual(delta["after"]["rdb_sha256"], digest(b"host only"))
        self.assertFalse(delta["after"]["rdb_local"])

    def test_inconsistent_remote_claim_rejected_even_with_fresh_pins(self):
        transfer = self.left/"checked"/"drc.artifacts.json"
        info = json.loads(transfer.read_bytes())
        info["drc.results"]["local"] = False
        write(transfer, info)
        for path in (self.left/"checked"/"evidence.json", self.left/"result.json"):
            q = json.loads(path.read_bytes())
            q.get("checked", q)["report_sha256"][transfer.name] = cmp.hash_file(transfer)
            write(path, q)
        with self.assertRaisesRegex(ValueError, "report transfer"):
            cmp.compare(self.left, self.left)

    def test_conflicting_expanded_counts(self):
        edits = [lambda s: s.replace(b"Generated: 1 (3)", b"Generated: 1 (5)"),
                 lambda s: s.replace(b"CELL TOP ... TOTAL Result Count = 1 (3)",
                                     b"CELL TOP ... TOTAL Result Count = 1 (9)"),
                 lambda s: s.replace(b"Count = 1 (3)", b"Count = 1 (2)", 1)]
        for i, edit in enumerate(edits):
            run = fixture(self.root/f"sf-{i}", {"W":[SQUARE]}, summary_edit=edit)
            with self.subTest(i=i), self.assertRaises(ValueError):
                cmp.compare(self.left, run)

    def test_incomparable_scopes_are_rejected(self):
        cases = [dict(stack="other"), dict(deck="new"), dict(version="v9"), dict(setting="off"),
                 dict(skipped="SKIP2"), dict(cell="OTHER"), dict(scale=500), dict(other_rule="X")]
        for i, overrides in enumerate(cases):
            with self.subTest(case=overrides), self.assertRaises(ValueError):
                cmp.compare(self.left, fixture(self.root/f"sf-{i}", {"W":[SQUARE]}, **overrides))

    def test_tamper_rejected(self):
        for i, target in enumerate(("input.gds", "checked/drc.job.json", "checked/drc.artifacts.json",
                                    "checked/drc.summary", "checked/drc.results")):
            run = fixture(self.root/f"sf-test{i}", {"W":[SQUARE]})
            with (run/target).open("ab") as f:
                f.write(b"\n")
            with self.subTest(target=target), self.assertRaises(ValueError):
                cmp.compare(self.left, run)

    def test_detailed_evidence_rechecked(self):
        path = self.left/"checked"/"evidence.json"
        data = json.loads(path.read_bytes())
        data["drc"]["violations"][0]["kind"] = "polygon"
        write(path, data)
        with self.assertRaisesRegex(ValueError, "Detailed run evidence"):
            cmp.compare(self.left, self.left)

    def test_incomplete_run_is_no_verdict(self):
        p = self.left/"result.json"
        data = json.loads(p.read_bytes())
        data["outcome"] = "BLOCKED"
        write(p, data)
        errors = io.StringIO()
        with redirect_stderr(errors):
            self.assertEqual(cmp.main([str(self.left), str(self.left)]), 1)
        failure = json.loads(errors.getvalue())
        self.assertFalse(failure["release_allowed"])
        self.assertEqual(failure["error"], "ComparisonRejected")

    def test_claims_cannot_replace_a_report(self):
        for i, key in enumerate(("status", "count", "rules", "evidence", "tool_version",
                                 "deck_sha256", "exit_code")):
            run = fixture(self.root/f"sf-test{i}", {"W":[SQUARE]})
            p = run/"result.json"
            q = json.loads(p.read_bytes())
            q["checked"]["drc"][key] = {"status":"PASS","count":0,"exit_code":False}.get(key)
            write(p, q)
            with self.subTest(key=key), self.assertRaises(ValueError):
                cmp.compare(self.left, run)

    def test_partial_or_unsupported_database_is_no_verdict(self):
        valid = "TOP 1000\nW\n1 1 0\n" + SQUARE
        cases = [valid[:-6], valid.replace("TOP", "OTHER"), valid.replace("1 1 0", "1 2 0"),
                 valid.replace("p 1 4", "p 1 4\nCN SUB c 1 0 0 1 0 0 0"),
                 valid.replace("p 1", "p 2"), valid.replace("p 1", "x 1"),
                 valid.replace("20 0", "10.5 0"), valid.replace("\nW\n", "\nS\n"),
                 valid + "W\n0 0 0\n", "TOP 1000\n"]
        for i, invalid in enumerate(cases):
            run = fixture(self.root/f"sf-{i}", {"W":[SQUARE]}, custom=invalid)
            with self.subTest(i=i), self.assertRaises(ValueError):
                cmp.compare(self.left, run)

    def test_output_is_exclusive_and_serializable(self):
        dest = self.root/"report.json"
        args = [str(self.left),str(self.left),"--output",str(dest)]
        self.assertEqual(cmp.main(args), 0)
        first = dest.read_bytes()
        self.assertEqual(json.loads(first)["totals"]["retained"], 3)
        with redirect_stderr(io.StringIO()):
            self.assertEqual(cmp.main(args), 1)
        self.assertEqual(first, dest.read_bytes())


if __name__ == "__main__":
    unittest.main()
