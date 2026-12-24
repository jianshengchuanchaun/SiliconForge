"""Exercise the desktop CLI and one-shot MCP grants on a synthetic counter."""
import argparse
import json
import tempfile
from pathlib import Path

from verify_counter import DEFAULT, ROOT, digest, require
from verify_db import invoke, session
from verify_rtl import prepare


def check(exe, root):
    project = prepare(root / "counter", "counter32")
    rtl = project.parent / "counter32.v"
    vectors = ROOT / "examples/rtl/counter-vectors.json"
    valid = invoke(exe, "db", "check-rtl", rtl)
    bad = root / "broken.v"
    bad.write_bytes(rtl.read_bytes().replace(b"q <=", b"q <= ;", 1))
    invalid = invoke(exe, "db", "check-rtl", bad)
    require(valid["status"] == "OK" and invalid["status"] == "ERROR" and
            invalid["diagnostic"]["line"] > 1, "syntax diagnostic missing")
    invoke(exe, "db", "build", project, root / "run")
    db = root / "run/db"
    head = invoke(exe, "db", "status", db)["head"]

    def run(op, target, dest, *args):
        report = invoke(exe, "db", op, target, dest, *args)
        require(not report["release_allowed"] and
                report == json.loads((dest / "manifest.json").read_bytes()), op)
        return report

    for stage, target in [("rtl", rtl), ("gate", db)]:
        out = root / stage
        sim = run("simulate-" + stage, target, out, "--vectors", vectors)
        require(sim["status"] == "PASS" and sim["cycles"] == 6 and not sim["mismatches"]
                and sim["files"]["wave.vcd"] == digest(out / "wave.vcd"), sim["status"])
    fail = root / "wrong.json"
    v = json.loads(vectors.read_bytes())
    v["vectors"][2]["expect"]["q"] = 100
    fail.write_text(json.dumps(v), encoding="utf8")
    different = run("simulate-rtl", rtl, root / "failed", "--vectors", fail)
    require(different["status"] == "FAIL" and different["mismatches"] == 1 and
            different["first_mismatch"] is not None, "wrong output was missed")
    invoke(exe, "db", "simulate-gate", db, root / "gate", reject=True)
    for stage, revision in [("synth", "r1"), ("route", "r3")]:
        proof = run("equiv-" + stage, db, root / stage)
        require(proof["status"] == "EQUIVALENT" and proof["proved"] == proof["comparisons"] > 0
                and proof["binding"]["stage_head"] == digest(db / revision / "manifest.json"),
                proof.get("reason", proof["status"]))
    config = root / "synth/state-map.json"
    for op, source, expected in [("equiv-synth", config, "EQUIVALENT"),
                                  ("simulate-gate", vectors, "PASS"),
                                  ("equiv-route", config, "EQUIVALENT")]:
        arg = {"expected_head": head}
        calls = [("run_analysis", arg, True), ("run_analysis", arg, False)]
        results, remaining = session(exe, db, calls, "--allow-analysis", op, source,
                                     digest(source), root / ("mcp-" + op))
        require("run_analysis" not in remaining and results[0]["status"] == expected and
                results[0]["input_sha256"] == digest(source) and not results[0]["release_allowed"],
                "invalid grant or result")
    require(invoke(exe, "db", "status", db)["head"] == head, "design changed")
    print("Logic checks passed: diagnostics, reference vectors, VCD, mismatch, r1/r3, MCP")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=DEFAULT)
    with tempfile.TemporaryDirectory() as directory:
        check(parser.parse_args().exe.resolve(), Path(directory))
