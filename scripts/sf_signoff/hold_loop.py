"""Three isolated routing ECO trials. Only the operator can select the verification adapter."""
import argparse
import concurrent.futures
import json
from pathlib import Path
import subprocess
import sys
import tempfile

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    __package__ = "sf_signoff"

from . import counter, feedback, handoff, quality, portfolio
from .bind import parse, read_file
from .flow import write_json
from .profile import digest, require

IDS = ("a", "b", "c")
SCHEMA = "siliconforge.hold-loop.v1"
BOUNDS = dict(feedback.BOUNDS, signoff=False, estimated=True)


def invoke(exe, *args):
    job = subprocess.run([exe, "db", *args], capture_output=True, timeout=3600)
    if job.returncode:
        raise ValueError(parse(job.stderr).get("message", "Failed local ECO step")[:300])
    return parse(job.stdout)


def spec(plan, base):
    require(plan["schema"] == "siliconforge.hold-plan.v1" and plan["release_allowed"] is False
            and plan["head"] == base["db_head"] and 0 < quality.finite(plan["target_ps"]) <= 1000,
            "Invalid target or stale design")
    portfolio.enabled(plan)
    items = plan["candidates"]
    require(tuple(c["id"] for c in items) == IDS and len(set(c["sha256"] for c in items)) == 3,
            "Three distinct candidates required")
    return items


def run_one(exe, source, root, adapter, pin, ident):
    """Runs in a separate interpreter so adapters cannot share state, logs or stdout."""
    plan = parse(read_file(root / "designs/manifest.json"))
    item = spec(plan, dict(db_head=digest(read_file(source / "db/r6/manifest.json"))))[IDS.index(ident)]
    folder = root / ident
    project = root / "designs" / ident / "project.json"
    require(digest(read_file(adapter)) == pin, "Operator adapter changed")
    require(feedback.project_scope(project) == feedback.project_scope(source / "db/r0/inputs/project.json"),
            "Candidate changed process, timing library, RTL or SDC")
    folder.mkdir(mode=0o700)
    step = dict(id=ident, fill=True, project=str(project), sha256=item["sha256"])
    write_json(folder / "selection.json", step)
    trial = folder / "trial-1"
    trial.mkdir(mode=0o700)
    b, head = handoff.compile_mcp(exe, project, item["sha256"], trial / "build")
    old = parse(read_file(source / "db/r4/artifacts/result.json", 16 << 20))
    portfolio.mapping(source, trial, item, old, b)
    require(digest(read_file(source / "db/r6/manifest.json")) == plan["head"], "Baseline changed")
    routed = handoff.db_command(exe, "status", trial / "db")
    require(routed["head"] == head and routed["stage"] == "sta", "Unbound STA stage")
    timing = quality.timing(routed["timing"])
    write_json(folder / "routed.json", dict(timing=timing, head=head, **BOUNDS))
    # No checker call can be inferred from the design. Pin the adapter again at execution.
    module = counter.load_adapter(adapter, pin)
    cdl, gds, report = module.verify(trial, step.copy(), b)
    report = report.resolve(strict=True)
    raw = read_file(report)
    q = parse(raw)
    require(report.parent.parent == trial and report.parent.name == q["run_id"]
            and report.name == "result.json" and q["run_id"] != parse(
                read_file(source / "db/r6/result.json"))["run_id"], "Unbound physical report")
    counter.check_scope(q, read_file(gds, 512 << 20), read_file(cdl, 32 << 20), report.parent, b)
    rec = dict(trial=1, layout_sha256=q["checked"]["layout_sha256"], result_sha256=digest(raw))
    for k in quality.PHYSICAL:
        rec[k], rec[k + "_count"] = q["checked"][k]["status"], q["checked"][k]["count"]
    handoff.attach(exe, trial, head, report, rec)
    ev = feedback.evidence(exe, trial)
    write_json(folder / "evidence.json", ev)
    feedback.measure_postfill(exe, trial, trial / "postfill", ev)


def brief(ev, t):
    """Compute minima from every corner, without rounding for the decision."""
    corners = [dict(corner=c["corner"], setup_ns=quality.finite(c["setup"]["wns_ns"]),
                    hold_ps=1000 * quality.finite(c["hold"]["wns_ns"]), status=c["status"],
                    hold_endpoint=c["hold"]["endpoint"]) for c in t["corners"]]
    require(corners and len({c["corner"] for c in corners}) == len(corners), "Incomplete corner coverage")
    hold = min(c["hold_ps"] for c in corners)
    setup = min(c["setup_ns"] for c in corners)
    require(abs(hold - t["hold"]["wns_ns"] * 1000) < 1e-7 and
            abs(setup - t["setup"]["wns_ns"]) < 1e-9, "Corner aggregate mismatch")
    checks = {k: ev["checks"][k]["status"] for k in quality.PHYSICAL}
    return dict(run_id=ev["run_id"], head=ev["db_head"], checked_sha256=ev["checked_sha256"],
                project_sha256=ev["project_sha256"], spef_sha256=t["parasitics"]["spef_sha256"],
                layout_sha256=ev["layout_sha256"], setup_ns=setup, hold_ps=hold, corners=corners,
                sta=t["status"], endpoints=t["hold"]["endpoints"], period_ns=t["period_ns"],
                pre_hold_ps=1000 * ev["checks"]["sta"]["hold"]["wns_ns"],
                cap_ff=t["parasitics"]["total_cap_ff"], **checks,
                counts={k: ev["checks"][k]["count"] for k in quality.PHYSICAL},
                drc_not_executed=ev["drc_not_executed"], stack_confirmed=ev["stack_confirmed"],
                drc_executed=ev["checks"]["drc"]["checks"], erc_executed=ev["checks"]["erc"]["checks"],
                limits={k: t[k] for k in quality.LIMITS})


def rank(base, rows, target, multi=False):
    verified = [r for r in rows if r["status"] != "INCOMPLETE"]
    for k in ("checked_sha256", "run_id", "layout_sha256", "head", "project_sha256"):
        require(len({r[k] for r in [base] + verified}) == len(verified) + 1, "Duplicated " + k)
    eligible = []
    for row in verified:
        clean = (not row.get("pre_regressions") and not row.get("regressions") and all(row[k] == "PASS" and row["counts"].get(k) == 0 for k in quality.PHYSICAL)
                 and row["sta"] == "PASS" and row["setup_ns"] >= 0
                 and bool(row["corners"]) and all(c.get("status") == "PASS" for c in row["corners"])
                 and all(row["limits"].get(k) == 0 for k in quality.LIMITS))
        improved = row["hold_ps"] > base["hold_ps"]
        row["target_met"] = (clean and improved and row["hold_ps"] >= target
                             and (not multi or portfolio.qualify(row, target)))
        row["status"] = ("TARGET_MET" if row["target_met"] else "BELOW_TARGET" if clean else "REJECTED")
        if row["target_met"]:
            eligible.append(row)
    if multi:
        return next(iter(portfolio.leaderboard(rows)), None)
    # Resolve ties by setup and then smaller total capacitance.
    return max(eligible, key=lambda r: (r["hold_ps"], r["setup_ns"], -r["cap_ff"]))["id"] if eligible else None


def temporary_measure(exe, source, ev):
    with tempfile.TemporaryDirectory() as tmp:
        return feedback.measure_postfill(exe, source, Path(tmp) / "measure", ev)[1]


def review(exe, source, root, plan, base, old):
    first = brief(base, old)
    multi = portfolio.enabled(plan)
    if multi:
        # Recreate the exact three recipes in isolation before trusting any trial label.
        with tempfile.TemporaryDirectory() as tmp:
            check = invoke(exe, "plan-eco", source / "db", Path(tmp) / "expected", str(plan["target_ps"]))
            require(check == plan, "Portfolio no longer matches its source design")
        portfolio.matrix(invoke, exe, source, first, plan["target_ps"])
    rows = []
    for item in spec(plan, base):
        ident = item["id"]
        row = dict(id=ident, strategy=item["strategy"], status="INCOMPLETE", target_met=False)
        trial = root / ident / "trial-1"
        try:
            candidate = feedback.evidence(exe, trial)
            pre = feedback.compare(base, candidate, dict(sha256=item["sha256"], fill=True))
            row["pre_regressions"] = pre["regressions"]
            require(candidate["layout_sha256"] != base["layout_sha256"], "Unchanged physical design")
            new = temporary_measure(exe, trial, candidate)
            post = feedback.compare_postfill(base, candidate, old, new)
            row["regressions"] = post["regressions"]
            for name in ("postfill.spef", "timing.json", "extraction.json"):
                path = trial / "postfill" / name
                manifest = parse(read_file(trial / "postfill/manifest.json"))
                require(digest(read_file(path, 64 << 20)) == manifest["files"][name], "Changed post-fill file")
                if name == "extraction.json":
                    require(manifest["files"][name] == new["binding"]["pex_sha256"],
                            "Fresh extraction differs from stored results")
            require(parse(read_file(trial / "postfill/timing.json", 32 << 20)) == new,
                    "Fresh post-fill extraction differs from the stored run")
            require(digest(read_file(trial / "postfill/postfill.spef", 64 << 20))
                    == new["parasitics"]["spef_sha256"], "Fresh SPEF differs from stored run")
            row.update(brief(candidate, new))
            if multi:
                portfolio.mapping(source, trial, item, *[
                    parse(read_file(folder / "db/r4/artifacts/result.json", 16 << 20))
                    for folder in (source, trial)])
                portfolio.annotate(invoke, exe, source, trial, first, row, plan["target_ps"])
                row["details"] = {k: item[k] for k in ("net_count", "extra_rows", "added_wire_dbu", "upstream_nets", "resize")}
            row["status"] = "CHECKED"
        except (ValueError, KeyError, OSError, TypeError, subprocess.SubprocessError) as exc:
            row["reason"] = str(exc)[:200]
        rows.append(row)
    best = rank(first, rows, plan["target_ps"], multi)
    complete = all(r["status"] != "INCOMPLETE" for r in rows)
    require(digest(read_file(source / "db/r6/manifest.json")) == base["db_head"], "Baseline advanced")
    extra = dict(policy=portfolio.POLICY, ranking=portfolio.leaderboard(rows) if complete else [],
                 min_setup_ns=1.8, max_area_pct=1.0) if multi else {}
    return dict(**extra, schema=SCHEMA, baseline=first, target_ps=plan["target_ps"], candidates=rows,
                recommended=best if complete else None, status="INCOMPLETE" if not complete else
                "TARGET_MET" if best else "NO_QUALIFIED_CANDIDATE", **BOUNDS)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["hold", "hold-review", "eco"])
    for key in ("exe", "source", "out"):
        parser.add_argument(key, type=Path)
    parser.add_argument("target", type=int, nargs="?")
    parser.add_argument("adapter", type=Path, nargs="?")
    parser.add_argument("pin", nargs="?")
    parser.add_argument("--authorize-verify", action="store_true")
    parser.add_argument("--jobs", type=int, choices=[1, 2, 3], default=1)
    parser.add_argument("--trial", choices=IDS)
    args = parser.parse_args()
    exe, source, root = args.exe.resolve(strict=True), args.source.resolve(strict=True), args.out.resolve()
    preview = args.action == "hold-review"
    if not preview:
        require(args.authorize_verify and args.adapter and args.pin and 0 < args.target <= 1000
                and digest(read_file(args.adapter)) == args.pin, "Missing or stale physical authorization")
        if args.trial:
            return run_one(exe, source, root, args.adapter, args.pin, args.trial)
        feedback.output_ok(args.out, source)
        root.mkdir(mode=0o700)
    else:
        require(not args.authorize_verify and not args.trial, "Review is read-only")
    base = feedback.evidence(exe, source)
    require(base["filled"] and base["checks"]["sta"]["status"] == "PASS", "Expected verified filled trial")
    if not preview:
        plan = invoke(exe, "plan-eco" if args.action == "eco" else "plan-hold", source / "db", root / "designs", str(args.target))
        require(plan == parse(read_file(root / "designs/manifest.json"))
                and plan["target_ps"] == args.target, "Plan not reproducible")
        spec(plan, base)

        def execute(ident):
            with (root / (ident + ".log")).open("xb") as log:
                proc = subprocess.run([sys.executable, "-I", "-B", __file__, *sys.argv[1:],
                                       "--trial", ident], stdout=log, stderr=subprocess.STDOUT)
            write_json(root / (ident + ".exit.json"), dict(exit_code=proc.returncode, **BOUNDS))

        with concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool:
            work = [pool.submit(execute, i) for i in IDS]
            _, old = feedback.measure_postfill(exe, source, root / "baseline", base)
            for f in work:
                f.result()
    else:
        plan = parse(read_file(root / "designs/manifest.json"))
        old = temporary_measure(exe, source, base)
    report = review(exe, source, root, plan, base, old)
    if not preview:
        write_json(root / "summary.json", report)
    print(json.dumps(report, allow_nan=False, ensure_ascii=True))


if __name__ == "__main__":
    main()
