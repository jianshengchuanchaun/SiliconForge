"""Check the v0.22 CLI, bounded MCP grant, and copy-only repair on synthetic examples."""

import argparse
import json
from pathlib import Path
import tempfile

from verify_counter import DEFAULT, ROOT, digest, require
from verify_db import invoke, read, session
from verify_rtl import prepare


CHECKS = {
    "testbench": "GENERATED",
    "four-rtl": "PASS",
    "equiv-synth": "EQUIVALENT",
    "four-gate": "PASS",
    "equiv-route": "EQUIVALENT",
    "simulate-sdf": "PASS",
}


def check_suite(folder, vectors, db, head):
    result = read(folder / "manifest.json")
    require(result["schema"] == "siliconforge.verification-suite.v1"
            and result["top"] == "counter32" and result["cycles"] == 6
            and result["logic_status"] == result["timing_status"] == "PASS"
            and result["physical_status"] == "NOT_VERIFIED"
            and result["status"] == "INCONCLUSIVE" and result["human_approval"] == "PENDING"
            and result["release_allowed"] is False, "unexpected verification decision")
    binding = result["binding"]
    replay = digest(folder / "testbench/vectors.json")
    require(binding["db_head"] == head and binding["vectors_sha256"] == digest(vectors)
            and binding["replay_vectors_sha256"] == replay
            and binding["stage_head"] == digest(db / "r3/manifest.json")
            and binding["timing_head"] == digest(db / "r5/manifest.json")
            and binding["layout_sha256"] == digest(db / "r4/artifacts/layout.gds"),
            "stale implementation or stimulus")
    require(set(result["checks"]) == set(CHECKS), "expected six checks")
    for op, status in CHECKS.items():
        report = folder / op / "manifest.json"
        local = read(report)
        require(result["files"][op + "/manifest.json"] == digest(report)
                and local["binding"]["rtl_sha256"] == binding["rtl_sha256"]
                and result["checks"][op]["status"] == local["status"] == status
                and local["release_allowed"] is False, ("unexpected stage", op))
        if op == "testbench":
            require(local["expected_samples"] == 6 and not local["simulated"]
                    and local["files"]["tb.v"] == digest(folder / op / "tb.v"),
                    "missing self-checks or false execution claim")
        elif op.startswith("equiv-"):
            require(local["proved"] == local["comparisons"] == 64, "incomplete counter proof")
        else:
            require(local["cycles"] == 6 and local["mismatches"] == 0
                    and local["comparisons"] == (6 if op == "four-rtl" else 12)
                    and local["binding"]["vectors_sha256"] == replay
                    and local["files"]["wave.vcd"] == digest(folder / op / "wave.vcd"),
                    ("bad waveform or replay", op))
            if op == "simulate-sdf":
                require(local["coverage_pct"] == 100 and local["timing_violations"] == 0
                        and local["iopaths"] > 0 and local["setupholds"] > 0
                        and local["files"]["design.sdf"] == digest(folder / op / "design.sdf"),
                        "missing or incomplete delay annotation")
            else:
                require(local["unknown_samples"] == 0, "unexpected unknown counter output")
    return result


def check_repair(exe, root):
    project = prepare(root / "alu", "alu8")
    invoke(exe, "db", "build", project, root / "flow")
    db, out = root / "flow/db", root / "repair"
    before = invoke(exe, "db", "status", db)
    gds = digest(db / "r4/artifacts/layout.gds")
    result = invoke(exe, "db", "repair-logic", db, out, "--fault", "swap-outputs")
    require(result == read(out / "manifest.json") and result["status"] == "REVERIFIED"
            and result["localization"] == "LOCALIZED" and result["before_status"] == "DIFFERENT"
            and result["after_status"] == "EQUIVALENT"
            and result["proved"] == result["comparisons"] > 0
            and result["release_allowed"] is False, "repair not independently rechecked")
    require({f["net"] for f in result["findings"]} == {"y0", "y1"}, "wrong output diagnosis")
    for finding in result["findings"]:
        x, y, right, top = finding["bbox_dbu"]
        require(finding["rtl_file"] == "alu8.v" and finding["rtl_signal"] == "y"
                and finding["rtl_line"] == 8 and finding["rtl_column"] > 0
                and x < right and y < top and finding["instance"], "incomplete cross-probe")
    copy = out / "diagnosis/repaired"
    stream = result["restream"]
    require(stream["reference_gds_match"] is True and stream["timing_status"] == "PASS"
            and stream["layout_sha256"] == gds == digest(copy / "r4/artifacts/layout.gds")
            and stream["release_allowed"] is False and before == invoke(exe, "db", "status", db)
            and digest(db / "r4/artifacts/layout.gds") == gds, "unmatched GDS or modified original")
    print("PASS ALU fault, RTL and layout localization, isolated repair, proof, GDS and STA")


def check(exe, root):
    design = root / "xz.v"
    design.write_text("module xz(input d, output y, z); assign y=d; assign z=1'bz; endmodule",
                      encoding="ascii")
    stim = root / "xz.json"
    stim.write_text(json.dumps({"vectors":[{"inputs":{"d":"x"},"expect":{"y":"x","z":"z"}}]}),
                    encoding="ascii")
    unknown = invoke(exe, "db", "four-rtl", design, root / "xz", "--vectors", stim)
    require(unknown == read(root / "xz/manifest.json") and unknown["status"] == "INCONCLUSIVE"
            and unknown["unknown_samples"] == 2 and unknown["mismatches"] == 0
            and unknown["binding"]["rtl_sha256"] == digest(design)
            and unknown["files"]["wave.vcd"] == digest(root / "xz/wave.vcd"),
            "X/Z results should retain their bound waveform without passing")
    print("PASS X/Z evidence retained in the CLI, status INCONCLUSIVE", flush=True)
    project = prepare(root / "counter", "counter32")
    vectors = ROOT / "examples/rtl/counter-vectors.json"
    invoke(exe, "db", "build", project, root / "run")
    db, dest = root / "run/db", root / "suite"
    head = invoke(exe, "db", "status", db)["head"]
    result = invoke(exe, "db", "verify-suite", db, dest, "--vectors", vectors)
    require(result == check_suite(dest, vectors, db, head), "CLI summary mismatch")
    invoke(exe, "db", "verify-suite", db, dest, "--vectors", vectors, reject=True)
    wrong = read(vectors)
    wrong["vectors"][2]["expect"]["q"] = 100
    bad = root / "wrong.json"
    bad.write_text(json.dumps(wrong), encoding="utf8")
    mismatch = invoke(exe, "db", "four-rtl", project.parent / "counter32.v",
                      root / "negative", "--vectors", bad)
    require(mismatch["status"] == "FAIL" and mismatch["mismatches"] == 1
            and mismatch["first_mismatch"]["cycle"] == 3
            and mismatch["first_mismatch"]["signal"] == "q", "incorrect vector went unnoticed")
    print("PASS six CLI checks, bound evidence, wrong expectation and overwrite guard", flush=True)
    grant = ("--allow-analysis", "verify-suite", vectors)
    invoke(exe, "mcp", "--design-db", db, *grant, digest(bad), root / "bad-pin", reject=True)
    arg = {"expected_head": head}
    calls = [("run_analysis", arg, True), ("run_analysis", arg, False)]
    summary, left = session(exe, db, calls, *grant, digest(vectors), root / "mcp")
    report = check_suite(root / "mcp", vectors, db, head)
    mcp, = summary
    require("run_analysis" not in left and mcp["input_sha256"] == digest(vectors)
            and mcp["manifest_sha256"] == digest(root / "mcp/manifest.json")
            and mcp["status"] == report["status"] and not mcp["release_allowed"]
            and all(mcp["metrics"][key] == report[key] for key in
                    ("logic_status", "timing_status", "physical_status", "cycles"))
            and invoke(exe, "db", "status", db)["head"] == head, "MCP grant or binding mismatch")
    print("PASS one-shot MCP suite. Physical signoff remains NOT_VERIFIED.", flush=True)
    check_repair(exe, root)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=DEFAULT)
    with tempfile.TemporaryDirectory() as directory:
        check(parser.parse_args().exe.resolve(), Path(directory))
