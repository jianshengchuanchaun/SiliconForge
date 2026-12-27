"""Offline Studio agent acceptance checks on synthetic designs. No model or signoff calls."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify_counter import DEFAULT, digest, require
from verify_db import read
from verify_digital import prepare as digital
from verify_rtl import prepare
from verify_suite import CHECKS


STAGES = ("init", "synth", "place", "route", "stream", "sta")
DRILL = "从 RTL 跑到 GDS，执行 STA 和联合验证，4 周期，演练缺失过孔并修复复验"
REFERENCE = "对照可信库修复并联合验证，4 周期"


def call(exe, *args, reject=False):
    result = subprocess.run([exe, "agent", *args], stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=600)
    if reject:
        require(result.returncode != 0 and not result.stdout
                and json.loads(result.stderr)["error"] == "Agent", "unsafe command accepted")
        return
    require(result.returncode == 0, result.stderr[:300].decode("utf8", "replace"))
    return json.loads(result.stdout)


def revision(db, n):
    return digest(db / f"r{n}/manifest.json")


def snapshot(root):
    return {p.relative_to(root): digest(p) for p in root.rglob("*") if p.is_file()}


def check_events(folder, db, mode, fixed):
    raw = (folder / "events.jsonl").read_text(encoding="utf8")
    entries = [json.loads(line) for line in raw.splitlines()]
    require(str(folder.parent) not in raw and DRILL not in raw and REFERENCE not in raw,
            "the log should not persist operator text or local paths")
    times = [e["ms"] for e in entries]
    require(times == sorted(times) and all(type(n) is int and n >= 0 for n in times),
            "non-monotonic event time")
    expected = []
    if mode != "reference":
        parent = None
        for n, stage in enumerate(STAGES):
            expected.extend([(stage, "START"), (stage, "DONE")])
            start, done = entries[2*n:2*n+2]
            manifest = read(db / f"r{n}/manifest.json")
            require(done["head"] == revision(db, n) and manifest["stage"] == stage
                    and manifest.get("parent") == parent and manifest["data"]["release_allowed"] is False,
                    ("wrong committed event", stage))
            if n:
                require(done["revision"] == n and start["controller"] == done["controller"] == "native"
                        and done["trace"] is None, ("wrong local stage", stage))
            parent = done["head"]
    if mode:
        start, done = entries[len(expected):len(expected)+2]
        expected.extend([("repair", "START"), ("repair", "REVERIFIED")])
        require(start["mode"] == mode and done["before"] == "INCONCLUSIVE"
                and done["after"] == "EQUIVALENT" and done["proved"] > 0
                and done["repaired_head"] == revision(fixed, 5), "repair event mismatch")
        if mode != "reference":
            expected.extend([("verify-repaired", "START"), ("verify-repaired", "PASS")])
        expected.extend([("verify", "START"), ("verify", "PASS")])
    require([(e["stage"], e["state"]) for e in entries] == expected, "unexpected event order")


def suite(db, summary):
    folder = db.parent / "verification-suite"
    report = read(folder / "manifest.json")
    pin = report["binding"]
    require(summary["logic"] == report["logic_status"] == "PASS"
            and summary["timing"] == report["timing_status"] == "PASS"
            and summary["cycles"] == report["cycles"] == 4
            and summary["status"] == report["status"] == "INCONCLUSIVE"
            and report["physical_status"] == "NOT_VERIFIED" and report["release_allowed"] is False
            and pin["timing_head"] == pin["db_head"] == revision(db, 5)
            and pin["layout_sha256"] == digest(db / "r4/artifacts/layout.gds")
            and pin["stage_head"] == revision(db, 3), "suite not bound to the timed copy")
    require(set(report["checks"]) == set(CHECKS), "missing suite steps")
    for name, status in CHECKS.items():
        path = folder / name / "manifest.json"
        result = read(path)
        require(result["release_allowed"] is False
                and result["status"] == status == report["checks"][name]["status"]
                and report["files"][name + "/manifest.json"] == digest(path), name)


def check_run(exe, source, folder, task, mode=None, clean=None):
    opts = ["--reference", clean] if clean else []
    plan = call(exe, "plan", task)["plan"]
    result = call(exe, "run", source, folder, task, *opts)
    require(result == read(folder / "agent-run.json") and result["schema"] == "siliconforge.agent-run.v1",
            "run receipt disagrees with stdout")
    preview = read(folder / "plan.json")
    if clean:
        # Both the damaged route and trusted predecessor/stream are pinned by the host.
        heads = [revision(source, 3), revision(clean, 3), revision(clean, 3), revision(clean, 4)]
        pin = sha256("".join(heads).encode("ascii")).hexdigest()
    else:
        pin = digest(source)
    require(preview["controller"] == result["controller"] == "native"
            and preview["pin"] == result["input_sha256"] == pin
            and preview["plan"] == plan == result["plan"] and plan["repair"] == mode
            and result["votes"] == [] and result["physical"] == "NOT_RUN"
            and result["timing"] == "PASS" and result["human_approval"] == "PENDING"
            and result["release_allowed"] is False and preview["release_allowed"] is False,
            "unexpected controller, approval or plan")
    db = folder / "db"
    repaired = None
    if mode:
        diagnostic = folder / ("diagnostic-" + mode)
        repaired = diagnostic / "diagnosis/repaired"
        if clean:
            require(not db.exists(), "reference branch must not rebuild or inject another fault")
            db = repaired
        reference = clean or db
        fault = source if clean else diagnostic / "diagnosis/faulty"
        report = read(diagnostic / "manifest.json")
        require(report["binding"]["reference_head"] == revision(reference, 3)
                and report["binding"]["fault_head"] == revision(fault, 3) != revision(reference, 3)
                and report["injection"] == (None if clean else mode)
                and report["patch"]["action"] == "insert-via"
                and report["localization"] == "LOCALIZED" and report["findings"]
                and report["status"] == result["repair"] == "REVERIFIED"
                and report["physical_verification"] == "NOT_RUN" and report["release_allowed"] is False
                and report["restream"]["timing_status"] == "PASS"
                and digest(repaired / "r4/artifacts/layout.gds") == digest(reference / "r4/artifacts/layout.gds"),
                "fault copy, reference, proof or stream mismatch")
        require(result["status"] == "LOCAL_COMPLETE", "local repair incomplete")
        require(not (repaired / "r6").exists(), "repair unexpectedly granted physical verification")
        if not clean:
            suite(repaired, result["repaired_suite"])
        suite(db, result["suite"])
    else:
        require(result["repair"] == "NOT_RUN" and result["status"] == "AWAITING_PHYSICAL"
                and not (folder / "verification-suite").exists(), "unrequested backend work")
    require(result["revision"] == 5 and result["db_head"] == revision(db, 5)
            and result["top"] == ("alu8" if mode else "pipe32")
            and result["layout_sha256"] == digest(db / "r4/artifacts/layout.gds")
            and not (db / "r6").exists(), "invalid final stage")
    check_events(folder, db, mode, repaired)
    old = snapshot(folder)
    call(exe, "run", source, folder, task, *opts, reject=True)
    require(snapshot(folder) == old, "duplicate invocation changed a completed run")


def check(exe, root):
    preview = call(exe, "plan", DRILL)
    require(preview["plan"] == dict(target="sta", cycles=4, verify=True, physical=False,
                                    repair="missing-via")
            and preview["release_allowed"] is False and DRILL not in preview["ballot"],
            "invalid plan or raw prompt leaked to the ballot")
    require(call(exe, "plan", "Stop after synthesis")["plan"]["target"] == "synth",
            "English task failed")
    for unsafe in ("只跑到布局，再联合验证", "自动修复并发布", "run all; delete output",
                   "仿真 65536 周期", "DRC、LVS、ERC"):
        call(exe, "plan", unsafe, reject=True)
    pipe = digital(root / "pipe", "pipe32")
    denied = root / "denied"
    call(exe, "run", pipe, denied, "删除原件并布线", reject=True)
    call(exe, "run", pipe, denied, REFERENCE, reject=True)
    call(exe, "run", pipe, pipe.parent / "inside-project", "只跑到布局", reject=True)
    require(not denied.exists() and not (pipe.parent / "inside-project").exists(), "unsafe output")
    print("PASS bilingual plans, scope, risk and input guards", flush=True)
    check_run(exe, pipe, root / "pipe-run", "执行全流程并跑 DRC LVS ERC")
    print("PASS pipe32 RTL to timed GDS, no signoff grant and immutable event history", flush=True)
    source = prepare(root / "alu", "alu8")
    clean = root / "alu-run"
    check_run(exe, source, clean, DRILL, "missing-via")
    print("PASS ALU8 missing-via drill, repaired and base six-step suites", flush=True)
    original = snapshot(clean)
    broken = clean / "diagnostic-missing-via/diagnosis/faulty"
    check_run(exe, broken, root / "reference-run", REFERENCE, "reference", clean / "db")
    require(snapshot(clean) == original, "reference repair altered the candidate or trusted input")
    print("PASS ALU8 trusted-reference replay without reinjection, physical checks NOT_RUN")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=DEFAULT)
    with tempfile.TemporaryDirectory(prefix="sf-public-agent-") as directory:
        check(parser.parse_args().exe.resolve(strict=True), Path(directory))
