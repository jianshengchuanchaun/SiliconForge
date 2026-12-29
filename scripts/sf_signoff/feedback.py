"""Observe sealed GF22 trials, or explicitly authorize one isolated re-check.

inspect and compare are read-only with respect to both trials. repair and auto take
a host-selected adapter + SHA256 and never reads executable options from data.
"""
import argparse
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    __package__ = "sf_signoff"

from . import counter, gf_block, handoff, quality, reports
from .bind import parse, read_file
from .flow import write_json
from .profile import digest, local_file, require

SCHEMA = "siliconforge.verification-feedback.v1"
BOUNDS = dict(release_allowed=False, human_approval="PENDING", waivers_applied=0)


def fingerprint(item):
    return digest(json.dumps(item, sort_keys=True, allow_nan=False,
                             separators=(",", ":")).encode())


def escape_floor(project):
    data = parse(read_file(project))
    tech = parse(read_file(local_file(project.parent, data["tech"]), 2 << 20))
    area = tech.get("escape_min_area_dbu2", 0)
    require(type(area) is int and 0 <= area <= 2**63-1, "Invalid escape area floor")
    return area


def check_route_floor(baseline, candidate_floor):
    require(candidate_floor >= baseline.get("escape_min_area_dbu2", 0),
            "Refusing to lower a minimum escape area")


def project_scope(project):
    data = parse(read_file(project))
    root = project.parent
    tech = parse(read_file(local_file(root, data["tech"]), 2 << 20))
    # Placement budgets and a monotone router padding floor may change.
    # The actual process, rule decks, RTL and cell inputs stay fixed.
    layout = ("rows", "row_sites", "panel_heights", "panel_rows", "register_panels", "timing_sweeps",
              "register_span_pct", "region_sweeps", "stretch_weight", "clock_weight", "net_weights",
              "congestion_effort", "hold_min_span_dbu", "hold_wire_dbu", "sink_weights", "escape_min_area_dbu2")
    for k in layout:
        tech.pop(k, None)
    t = data.get("timing", {})
    return dict(rtl=data["sha256"][data["rtl"]], cells=data["sha256"][data["library"]],
                process=fingerprint(tech), sdc=t.get("sdc_sha256"), liberty=t.get("library_sha256"))


def raw_checks(folder, q):
    """Recheck the ASCII evidence, including the ERC invocation shared with LVS."""
    root = folder / "checked"
    v = q["checked"]
    pins = v["report_sha256"]

    def raw(name):
        data = read_file(local_file(root, name), 128 << 20)
        require(digest(data) == pins[name], "Changed physical evidence")
        return data

    jobs = {}
    for kind in ("drc", "lvs"):
        job = parse(raw(kind + ".job.json"))
        expected = {"input.gds": v["layout_sha256"]}
        if kind == "lvs":
            expected["source.cdl"] = q["kit"]["source_sha256"]
        require(job["cell"] == q["cell"] == job["source_primary"]
                and job["mode"] == kind and job["input_sha256"] == expected
                and job["runner_sha256"] == q["kit"]["runner_sha256"]
                and job["layout_sha256"] == expected["input.gds"]
                and job["deck_sha256"] == v[kind]["deck_sha256"]
                and job["exit_code"] == 0 and job["inputs_unchanged"] is True
                and job["release_allowed"] is False
                and job["elapsed_ms"] == v[kind]["elapsed_ms"]
                and quality.count(job["start_unix"]) <= quality.count(job["end_unix"]),
                "Checker job and evidence disagree")
        jobs[kind] = job
    parsed = reports.parse_drc(raw("drc.summary").decode("latin1"), raw("drc.results").decode("latin1"))
    require(parsed == parse(read_file(folder / "markers.json", 32 << 20))["parsed"],
            "DRC markers differ from raw evidence")
    files = {k: raw(k) for k in (gf_block.DB, *gf_block.CONTEXT, "lvs.report.shorts") if k in pins}
    lvs = reports.parse_lvs(files["lvs.report"].decode("latin1"))
    erc = gf_block.parse_block_erc(files, jobs["lvs"], q["cell"], stack=q["kit"]["stack"],
                                   expected_rules_sha256=v["erc"]["evidence"]["expected_rules_sha256"])
    for k, r in (("drc", parsed), ("lvs", lvs), ("erc", erc)):
        require(r["status"] == v[k]["status"] and r["count"] == v[k]["count"],
                "Raw evidence disagrees with the reported verdict")
    require(erc["rules"] == v["erc"]["rules"]
            and erc["elapsed_ms"] == v["erc"]["elapsed_ms"], "Unbound ERC markers")
    return dict(start_unix=min(j["start_unix"] for j in jobs.values()),
                end_unix=max(j["end_unix"] for j in jobs.values()),
                drc_ms=jobs["drc"]["elapsed_ms"], lvs_including_erc_ms=jobs["lvs"]["elapsed_ms"])


def evidence(exe, trial, spec=None):
    """Re-read the sealed DB and its physical evidence, never a GUI or history verdict."""
    trial = trial.resolve(strict=True)
    db = trial / "db"
    s = handoff.db_command(exe, "status", db)
    require(s["stage"] == "verify" and s["human_approval"] == "PENDING"
            and s["revision"] == (6 if s["timing_enabled"] else 5), "Expected a verified trial")
    folder = db / f"r{s['revision']}"
    manifest = read_file(folder / "manifest.json")
    require(digest(manifest) == s["head"], "Database advanced while reading evidence")
    project = db / "r0/inputs/project.json"
    root = db / "r4/artifacts"
    b = parse(read_file(root / "result.json", 16 << 20))
    require(b["project_sha256"] == s["project_sha256"] == digest(read_file(project))
            and b["layout_sha256"] == s["layout_sha256"]
            and b["top"] == s["top"] and b["functional"]["status"] == "PASS"
            and b["release_allowed"] is False, "Build and verification are not bound")
    raw = read_file(folder / "result.json")
    q = parse(raw)
    source = folder / "source.cdl"
    v = q["checked"]
    require(s["checked_sha256"] == v["layout_sha256"]
            and s["verification"]["run_id"] == q["run_id"]
            and q["scope"] == "hierarchical_block", "Unbound physical verification")
    scope = counter.check_scope(q, read_file(folder / "input.gds", 512 << 20),
                                read_file(source, 32 << 20), folder, b)
    recorded = raw_checks(folder, q)
    # Permit remapping only with the same independent proof as counter.run.
    clock = spec.get("allow_verified_clock_repair") if spec else (trial / "logic.json").is_file()
    reset = spec and spec.get("allow_verified_reset_distribution")
    require(not (clock and reset), "Conflicting remap policies")
    proof = None
    if clock or reset:
        require(read_file(root / "synth.json", 32 << 20)
                == read_file(trial / "build/synth.json", 32 << 20), "Unbound synthesis proof")
        if clock:
            scope[4] = counter.timing_mapping(trial, b, source)
            proof = digest(read_file(trial / "logic.json"))
        else:
            scope[4] = counter.qualified_mapping(trial, b)
    settings = project_scope(project)
    checks = {}
    for k in quality.PHYSICAL:
        item = v[k]
        require(item["status"] == s["verification"][k]
                and item["count"] == s["verification"][k + "_count"]
                and item["exit_code"] == 0, "Physical result differs from the committed revision")
        rules = item["rules"] if k != "lvs" else {}
        if k != "lvs":
            require(sum(quality.count(n) for n in rules.values()) == item["count"],
                    "Incorrect physical rule totals")
        checks[k] = dict(status=item["status"], count=item["count"],
                         elapsed_ms=quality.count(item["elapsed_ms"]),
                         active_rules={r: n for r, n in rules.items() if n},
                         checks=item["evidence"].get("checks_executed"))
    checks["sta"] = quality.timing(s["timing"])
    spef_pin = None
    if s["timing_enabled"]:
        t = s["timing"]
        binding = t["binding"]
        require(binding["layout_sha256"] == b["layout_sha256"]
                and binding["mapped_sha256"] == b["mapped_sha256"]
                and binding["project_sha256"] == s["project_sha256"]
                and binding["stream_head"] == s["history"][4]["head"]
                and binding["sdc_sha256"] == settings["sdc"]
                and binding["library_sha256"] == settings["liberty"]
                and parse(read_file(db / "r5/timing.json", 32 << 20))["binding"] == binding,
                "Unbound timing estimate")
        if t.get("parasitics"):
            spef_pin = digest(read_file(db / "r5/routing.spef", 32 << 20))
            require(spef_pin == t["parasitics"]["spef_sha256"], "SPEF has changed")
    skipped = quality.count(s["verification"]["checks_not_executed"])
    execution = fingerprint([scope, s["top"], skipped, q["kit"]["stack_confirmed"],
                             v["erc"]["tool_version"], checks["drc"]["checks"], checks["erc"]["checks"]])
    scope.extend([s["top"], settings, skipped, q["kit"]["stack_confirmed"],
                  v["erc"]["tool_version"], checks["drc"]["checks"], checks["erc"]["checks"]])
    floor = escape_floor(project)
    return dict(**({"escape_min_area_dbu2": floor} if floor else {}),
                top=s["top"], db_head=s["head"], project_sha256=s["project_sha256"], jobs=recorded,
                run_id=q["run_id"], result_sha256=digest(raw),
                layout_sha256=b["layout_sha256"], checked_sha256=s["checked_sha256"],
                source_sha256=q["kit"]["source_sha256"], logic_proof_sha256=proof,
                filled=s["layout_sha256"] != s["checked_sha256"], spef_sha256=spef_pin,
                scope_sha256=fingerprint(scope), execution_scope_sha256=execution,
                project_scope=settings, scope=q["scope"],
                stack_confirmed=q["kit"]["stack_confirmed"], drc_not_executed=skipped,
                checks=checks, issues=quality.diagnose(checks))


def select(base, spec):
    """Existing plans use exact DRC allowlists and STA_FAILURE.

    An LVS/ERC retry additionally requires the digest of that specific result,
    an explicit failure trigger and an allowlist for every active ERC rule.
    """
    steps = spec["steps"]
    match = [i for i, s in enumerate(steps)
             if s["sha256"] == base["project_sha256"] and s["fill"] == base["filled"]]
    require(len(match) == 1, "Expected exactly one matching baseline in plan")
    checks = base["checks"]
    hits = set(checks["drc"]["active_rules"])
    needs = {k.upper() + "_FAILURE" for k in ("lvs", "erc") if checks[k]["status"] == "FAIL"}
    if checks["sta"]["status"] in ("FAIL", "INCONCLUSIVE"):
        hits.add("STA_FAILURE")
    for step in steps[match[0]+1:]:
        if not set(checks["drc"]["active_rules"]) <= set(step["allowed"]):
            continue
        when = set(step["when"])
        erc_rules = step.get("allowed_erc", [])
        if needs and (step.get("require_result_sha256") != base["result_sha256"]
                      or not needs <= when or not isinstance(erc_rules, list)
                      or not all(isinstance(r, str) and r for r in erc_rules)
                      or not set(checks["erc"]["active_rules"]) <= set(erc_rules)):
            continue
        if when and when <= hits | needs:
            return {k: step[k] for k in ("id", "project", "sha256", "fill")}
    return None


def compare(a, b, step=None):
    require(a["db_head"] != b["db_head"] and a["run_id"] != b["run_id"]
            and a["result_sha256"] != b["result_sha256"]
            and a["jobs"]["end_unix"] <= b["jobs"]["start_unix"],
            "Independent re-verification after the baseline is required")
    check_route_floor(a, b.get("escape_min_area_dbu2", 0))
    require(a["scope_sha256"] == b["scope_sha256"], "Changed logic, rules, tools or timing scope")
    if step is not None:
        require(b["project_sha256"] == step["sha256"] and b["filled"] == step["fill"],
                "Candidate does not match the selected repair")
    return quality.evaluate(a["checks"], b["checks"])


def compare_access(a, b, base_trial, policy):
    """Reproduce the sole permitted pin change from the verified marker set."""
    from . import access_eco
    with tempfile.TemporaryDirectory(prefix="sf-access-") as tmp:
        proof = access_eco.run(base_trial/"db", policy, Path(tmp)/"candidate")
    require(proof["scope"] == "verified_markers" and proof["project_sha256"] == a["project_sha256"]
            and proof["candidate_sha256"] == b["project_sha256"]
            and proof["binding"]["layout_sha256"] == a["layout_sha256"]
            and a["layout_sha256"] != b["layout_sha256"] and a["checked_sha256"] != b["checked_sha256"]
            and a["source_sha256"] == b["source_sha256"] and a["filled"] == b["filled"]
            and a["checks"]["sta"]["binding"]["mapped_sha256"] ==
                b["checks"]["sta"]["binding"]["mapped_sha256"], "Unexpected change outside the selected pin repair")
    # The approved point is part of the physical configuration. Require the full
    # project digest above, and compare tool, deck and effective rule sets here.
    require(a["execution_scope_sha256"] == b["execution_scope_sha256"]
            and all(a["project_scope"][k] == b["project_scope"][k] for k in ("rtl","cells","liberty","sdc")),
            "Different rule or timing context")
    require(a["jobs"]["end_unix"] <= b["jobs"]["start_unix"] and a["run_id"] != b["run_id"]
            and a["db_head"] != b["db_head"] and a["result_sha256"] != b["result_sha256"],
            "An independent physical retry is required")
    check_route_floor(a, b.get("escape_min_area_dbu2", 0))
    return dict(quality.evaluate(a["checks"], b["checks"]), access_recipe=proof)


def prepare(exe, trial, plan):
    plan, raw, spec = counter.load_plan(plan) if plan else (None, None, None)
    a = evidence(exe, trial, spec)
    step = select(a, spec) if spec else None
    result = dict(schema=SCHEMA, **BOUNDS, baseline=a, next=step,
                  plan_sha256=digest(raw) if raw else None,
                  status="READY" if step else "REVIEW" if a["issues"] else "CHECKS_PASSED")
    return result, spec


def output_ok(path, *protected):
    path = path.resolve()
    require(not path.exists() and not any(path.is_relative_to(p.resolve()) for p in protected)
            and not any((p / "r0/manifest.json").exists() for p in path.parents),
            "Choose a new output outside the source trials and databases")


def repair(args):
    """One authorized attempt. A fresh db, a new run id, no release or waiver."""
    require(args.authorize_verify, "Explicit --authorize-verify required")
    plan = args.plan.resolve(strict=True)
    output_ok(args.out, args.trial)
    value, spec = prepare(args.exe, args.trial, plan)
    step = value["next"]
    require(step, "No supported repair for this baseline")
    project = local_file(plan.parent, step["project"])
    output_ok(args.out, project.parent)
    check_route_floor(value["baseline"], escape_floor(project))
    require(project_scope(project) == value["baseline"]["project_scope"],
            "Refusing to change process, cells, RTL or timing inputs")
    require(digest(read_file(args.adapter)) == args.sha256, "Adapter changed")
    args.out.mkdir(mode=0o700)
    return attempt(args, value, spec, project)


def stop(args, value, status, reason):
    """A no-submit outcome is usable feedback, not a checker verdict."""
    value.update(status=status, reason=reason, accepted=False, preferred="baseline",
                 next=None, reverified=False)
    write_json(args.out / "feedback.json", value)
    return value


def fill_search(base):
    # Recompute from r6 if conventional routing was clean. No sidecar or
    # caller-provided violation list can select a net for modification.
    return base.get("filled") is True and base["checks"]["sta"]["status"] == "PASS"


def bound_after(binding, rec):
    before = rec["checks"]["sta"]["binding"]
    return (binding["stage"] == "post_fill_estimate" and binding["verify_head"] == rec["db_head"]
            and binding["run_id"] == rec["run_id"] and binding["checked_sha256"] == rec["checked_sha256"]
            and all(binding.get(k) == before[k] for k in before if k != "stage")
            and all(re.fullmatch("[a-f0-9]{64}", binding[k]) for k in ("pex_sha256", "fill_sha256")))


def check_clean_postfill(rec, timing):
    """A PASS must include clean metrics at every original corner, even for a search summary."""
    if timing["status"] != "PASS":
        return
    pre = rec["checks"]["sta"]
    rows = timing["corners"]
    require(rows and len(rows) == len(pre["corners"])
            and {c["corner"] for c in rows} == set(pre["corners"]), "Changed post-fill corners")
    for c in (timing, *rows):
        require(c["status"] == "PASS" and c["period_ns"] == pre["period_ns"]
                and all(quality.count(c[k]) == 0 for k in quality.LIMITS),
                "Post-fill PASS conflicts with corner or limit metrics")
        for k in ("setup", "hold"):
            path = c[k]
            require(quality.count(path["endpoints"]) == pre[k]["endpoints"]
                    and quality.count(path["violations"]) == 0
                    and quality.finite(path["wns_ns"]) >= 0 and quality.finite(path["tns_ns"]) == 0,
                    "Post-fill PASS conflicts with path coverage or slack")


def search(exe, db, folder, n, base):
    filled = fill_search(base)
    op = "tune-postfill" if filled else "tune-timing"
    result = subprocess.run([exe, "db", op, db, folder, str(n)], stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=3600)
    require(result.returncode == 0, "Local timing search failed")
    raw = read_file(folder / "feedback.json", 16 << 20)
    report = parse(raw)
    require(report == parse(result.stdout) and report["schema"] == "siliconforge.timing-tuning.v1"
            and report["scope"] == ("post_fill_driven_search" if filled else "pre_fill_timing_only")
            and report["release_allowed"] is False
            and report["base_head"] == base["db_head"]
            and (bound_after(report["base_binding"], base) and report["requires_postfill_recheck"] is True
                 if filled else report["base_binding"] == base["checks"]["sta"]["binding"])
            and isinstance(report["candidates"], list) and len(report["candidates"]) <= n,
            "Unbound timing search")
    i = report["selected"]
    summary = dict(status=report["status"], selected=i, candidates=len(report["candidates"]),
                   report_sha256=digest(raw), path="search/feedback.json")
    if filled:
        check_clean_postfill(base, report["base"])
        summary.update(postfill_base=report["base"], binding=report["base_binding"])
    if report["accepted"] is False:
        require(i is None and report["status"] in ("NO_ELIGIBLE_PLAN", "UNIMPLEMENTABLE", "REJECTED"),
                "Conflicting timing selection")
        return summary, None
    require(report["accepted"] is True and type(i) is int and 0 <= i < len(report["candidates"])
            and report["project"] == "best/project.json", "Expected a bounded selection")
    row = report["candidates"][i]
    require(row["accepted"] is True and row["top"] == base["top"]
            and row["status"] in ("PASS", "FAIL", "INCONCLUSIVE")
            and report["status"] == ("CLOSED" if not filled and row["status"] == "PASS" else "IMPROVED")
            and (not filled or (row["status"] == "PASS" and row["timing_stage"] == "pre_fill_routing"
                 and report["base"]["status"] == "INCONCLUSIVE"
                 and any(report["base"][key] > 0 for key in quality.LIMITS)))
            and digest(read_file(local_file(folder, "best/project.json"))) == row["project_sha256"]
            and digest(read_file(local_file(folder, f"probe/case-{i}/timing.json"), 64 << 20))
            == row["timing_sha256"], "Selected timing candidate changed")
    return summary, row


def automatic(args):
    """Tune an existing clean physical baseline. No executable is loaded during search."""
    require(args.authorize_verify, "Explicit --authorize-verify required")
    require(type(args.n) is int and 1 <= args.n <= 8, "Expected 1..8 timing candidates")
    output_ok(args.out, args.trial)
    value, _ = prepare(args.exe, args.trial, None)
    args.out.mkdir(mode=0o700)
    base = value["baseline"]
    checks = base["checks"]
    if any(checks[k]["status"] != "PASS" for k in quality.PHYSICAL):
        return stop(args, value, "BLOCKED", "原版 DRC、LVS 或 ERC 未通过，请先处理物理报错。")
    if checks["sta"]["status"] not in ("FAIL", "INCONCLUSIVE") and not fill_search(base):
        return stop(args, value, "BLOCKED", "仅在已有 STA 违规或时序结论不确定时启动搜索。")
    db = args.trial.resolve() / "db"
    folder = args.out.resolve() / "search"
    value["search"], row = search(args.exe, db, folder, args.n, base)
    if row is None:
        if value["search"].get("postfill_base", {}).get("status") == "PASS":
            return stop(args, value, "CHECKS_PASSED", "已复算填充后时序，各项通过，保留当前工程。")
        reasons = {"NO_ELIGIBLE_PLAN": "当前设计没有适用的布局或缓冲调整方案。",
                   "UNIMPLEMENTABLE": "本轮候选均无法完成实现。",
                   "REJECTED": "没有候选能在所有工况下保持各项指标不退化并取得改善。"}
        return stop(args, value, "NO_SAFE_CANDIDATE", reasons[value["search"]["status"]])
    project = local_file(folder, "best/project.json")
    check_route_floor(base, escape_floor(project))
    settings = project_scope(project)
    p = parse(read_file(project))
    prior = parse(read_file(db / "r0/inputs/project.json"))
    if (settings != base["project_scope"] or p["sha256"][p["map"]] != prior["sha256"][prior["map"]]
            or (not base["logic_proof_sha256"] and
                row["mapped_sha256"] != checks["sta"]["binding"]["mapped_sha256"])):
        return stop(args, value, "NO_SAFE_CANDIDATE", "候选输入不同或缺少可核对的逻辑等效证据。")
    value.update(status="READY", next=dict(id="auto-timing", project="search/best/project.json",
                                           sha256=row["project_sha256"], fill=base["filled"]))
    spec = dict(allow_verified_clock_repair=bool(base["logic_proof_sha256"]))
    return attempt(args, value, spec, project, row)


def replay_safe(base, sta):
    before = base["checks"]
    replay = quality.evaluate(before, dict(before, sta=sta))
    if fill_search(base):
        return sta["status"] == "PASS" and not replay["regressions"]
    return replay["accepted"]


def measure_postfill(exe, trial, dest, rec):
    """Use the same freshly generated evidence for inspection, comparison and repair."""
    process = subprocess.run([exe, "db", "postfill", trial / "db", dest],
                             stdin=subprocess.DEVNULL, capture_output=True, timeout=1800)
    require(process.returncode == 0, "Post-fill extraction unavailable")
    report = parse(read_file(dest / "manifest.json"))
    binding = report["binding"]
    require(report == parse(process.stdout) and report["schema"] == "siliconforge.postfill.v1"
            and report["estimated"] is True and report["release_allowed"] is False
            and report["human_approval"] == "PENDING" and report["waivers_applied"] == 0
            and bound_after(binding, rec)
            and report["pre"]["status"] == rec["checks"]["sta"]["status"]
            and all(report["physical"][k] == rec["checks"][k]["status"] for k in quality.PHYSICAL),
            "Unbound post-fill analysis")
    def verified_file(name):
        raw = read_file(dest / name, 64 << 20)
        require(digest(raw) == report["files"][name], "Changed post-fill result")
        return raw

    verified_file("extraction.json")
    verified_file("postfill.spef")
    after = parse(verified_file("timing.json"))
    require(after["binding"] == binding and after["status"] == report["post"]["status"]
            and after["estimated"] is True and after["release_allowed"] is False
            and after["synthetic"] == rec["checks"]["sta"]["synthetic"]
            and binding["pex_sha256"] == report["files"]["extraction.json"]
            and after["parasitics"]["spef_sha256"] == report["files"]["postfill.spef"],
            "Post-fill timing identity mismatch")
    check_clean_postfill(rec, after)
    return report, after


def skip_postfill(value):
    """Density repair can introduce fill. Removing it must never bypass the final check."""
    rec = value["candidate"]
    if value.get("baseline", {}).get("filled") and not rec["filled"]:
        value.update(status="REVIEW", accepted=False, preferred="baseline",
                     reason="候选未保留原版填充，无法比较填充后时序。")
        return True
    return not rec["filled"] or rec["checks"]["sta"]["status"] == "NOT_RUN"


def postfill_passed(report):
    return report["status"] == "CHECKS_PASSED" and report["post"]["status"] == "PASS"


def postfill_gate(exe, trial, value):
    """Recompute from the actual checked copy. Never promote on missing evidence."""
    if skip_postfill(value):
        return
    rec = value["candidate"]
    try:
        report, after = measure_postfill(exe, trial, trial / "postfill", rec)
        value["postfill"] = report
        if "postfill_base" in value.get("search", {}):
            require(not value["regressions"], "Unexpected pre-fill regression")
            old = value["search"]["postfill_base"]
            decision = compare_postfill(value["baseline"], rec, old, after)
            value.update(decision, reason="填充后时序与物理检查已复核。")
        if postfill_passed(report):
            return
        reason = "填充后的估算或物理检查仍有问题，保留原版。"
    except (ValueError, KeyError, OSError, TypeError, subprocess.SubprocessError):
        value["postfill"] = dict(status="INCONCLUSIVE", **BOUNDS)
        reason = "无法核对填充后提取结果，保留物理回执和原版。"
    if value["status"] != "REJECTED":
        value.update(status="REVIEW", accepted=False, preferred="baseline", reason=reason)


def compare_postfill(base, candidate, old, new):
    """Use identical endpoint counts, corner identities and the original period."""
    def metrics(rec, raw):
        r5 = rec["checks"]["sta"]
        corners = {}
        for item in raw["corners"]:
            name = item["corner"]
            require(name in r5["corners"] and name not in corners, "Changed post-fill corner")
            row = {k: quality.count(item[k]) for k in quality.LIMITS}
            for key in ("setup", "hold"):
                require(item[key]["endpoints"] == r5[key]["endpoints"], "Changed endpoints")
                row[key + "_ns"] = quality.finite(item[key]["wns_ns"])
            corners[name] = row
        require(set(corners) == set(r5["corners"]) and raw["period_ns"] == r5["period_ns"],
                "Changed post-fill coverage")
        sta = dict(r5, corners=corners, status=raw["status"], setup=raw["setup"], hold=raw["hold"],
                   **{k: quality.count(raw[k]) for k in quality.LIMITS})
        return dict(rec["checks"], sta=sta)
    return quality.evaluate(metrics(base, old), metrics(candidate, new))


def attempt(args, value, spec, project, selected=None):
    step = value["next"]
    require(args.authorize_verify and digest(read_file(args.adapter)) == args.sha256,
            "Missing operator authorization or changed adapter")
    value["adapter_sha256"] = args.sha256
    write_json(args.out / "selection.json", value)
    trial = args.out.resolve() / "trial-1"
    trial.mkdir(mode=0o700)
    b, head = handoff.compile_mcp(args.exe, project, step["sha256"], trial / "build")
    require(b["top"] == value["baseline"]["top"], "Unexpected top cell")
    if selected is not None:
        # Reproduce the selected project in a fresh DB. No adapter code runs
        # until the independent build matches and the STA gate passes again.
        stage = handoff.db_command(args.exe, "status", trial / "db")
        sta = quality.timing(stage["timing"])
        if (stage["stage"] != "sta" or stage["head"] != head
                or b["layout_sha256"] != selected["layout_sha256"]
                or b["mapped_sha256"] != selected["mapped_sha256"]
                or digest(read_file(trial / "build/routing.spef", 32 << 20)) != selected["spef_sha256"]
                or sta["status"] != selected["status"]
                or not replay_safe(value["baseline"], sta)):
            return stop(args, value, "NO_SAFE_CANDIDATE", "独立复编译未能复现安全的时序改善。")
    adapter = counter.load_adapter(args.adapter, args.sha256)
    source, layout, report = adapter.verify(trial, dict(step), b)
    report = report.resolve(strict=True)
    raw = read_file(report)
    q = parse(raw)
    require(report.parent.parent == trial and report.parent.name == q["run_id"]
            and re.fullmatch("sf-[a-zA-Z0-9_-]+", q["run_id"]) and report.name == "result.json"
            and q["run_id"] != value["baseline"]["run_id"], "Expected a fresh isolated result")
    counter.check_scope(q, read_file(layout, 512 << 20), read_file(source, 32 << 20), report.parent, b)
    rec = dict(trial=1, layout_sha256=q["checked"]["layout_sha256"], result_sha256=digest(raw))
    for k in quality.PHYSICAL:
        rec[k] = q["checked"][k]["status"]
        rec[k + "_count"] = q["checked"][k]["count"]
    handoff.attach(args.exe, trial, head, report, rec)
    value["candidate"] = evidence(args.exe, trial, spec)
    value.update(compare(value["baseline"], value["candidate"], step))
    value["action"] = value.pop("next")
    value["reverified"] = True
    value["reason"] = {"CHECKS_PASSED": "四项检查通过，仍需人工复核。",
                       "IMPROVED": "候选有改善，仍有待处理的检查项。",
                       "REJECTED": "候选未通过防退化检查，保留原版。"}[value["status"]]
    postfill_gate(args.exe, trial, value)
    write_json(args.out / "feedback.json", value)
    return value


def inspect_filled(exe, trial, record):
    """Read-only recomputation. Never take a verdict from a supplied sidecar."""
    if not record["filled"] or record["checks"]["sta"]["status"] == "NOT_RUN":
        return None, None
    with tempfile.TemporaryDirectory(prefix="sf-fill-read-") as temp:
        return measure_postfill(exe, trial, Path(temp) / "estimate", record)


def review_filled(exe, trial, result, candidate=None):
    base = result["baseline"]
    if candidate is not None and skip_postfill(result):
        return
    try:
        if base["filled"]:
            original, old = inspect_filled(exe, trial, base)
            if base["checks"]["sta"]["status"] == "NOT_RUN":
                require(candidate is None, "Changed timing scope")
                return
            require(old is not None, "Missing post-fill baseline evidence")
            result["baseline_postfill"] = original
            if candidate is None:
                result["postfill"] = original
                if result["status"] == "CHECKS_PASSED" and not postfill_passed(original):
                    result.update(status="REVIEW", reason="填充后仍存在时序或物理检查问题。")
        if candidate is None:
            return
        other = result["candidate"]
        current, new = inspect_filled(exe, candidate, other)
        require(new is not None, "Missing post-fill candidate evidence")
        result["postfill"] = current
        if base["filled"]:
            decision = compare_postfill(base, other, old, new)
            if not result["regressions"]:
                result.update(decision)
        if not postfill_passed(current) and result["status"] != "REJECTED":
            result.update(status="REVIEW", accepted=False, preferred="baseline",
                          reason="填充后仍有未通过的检查，保留原版。")
    except (ValueError, KeyError, OSError, TypeError, subprocess.SubprocessError):
        result.update(status="REVIEW", accepted=False, preferred="baseline",
                      reason="无法重新核对填充后时序，物理回执仍可独立复核。")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("inspect", "compare", "repair", "auto"):
        sub = commands.add_parser(name, allow_abbrev=False)
        sub.add_argument("exe", type=Path)
        sub.add_argument("trial", type=Path)
        if name == "compare":
            sub.add_argument("candidate", type=Path)
            sub.add_argument("--access-policy", type=Path)
        if name == "repair":
            sub.add_argument("plan", type=Path)
        elif name != "auto":
            sub.add_argument("--plan", type=Path)
        sub.add_argument("out", type=Path)
        if name == "auto":
            sub.add_argument("n", type=int, choices=range(1, 9))
        if name in ("repair", "auto"):
            sub.add_argument("adapter", type=Path)
            sub.add_argument("sha256")
            sub.add_argument("--authorize-verify", action="store_true")
    args = parser.parse_args(argv)
    try:
        if args.command == "auto":
            result = automatic(args)
        elif args.command == "repair":
            result = repair(args)
        else:
            candidate = getattr(args, "candidate", None)
            output_ok(args.out, args.trial, candidate or args.trial)
            result, spec = prepare(args.exe, args.trial, args.plan)
            if candidate:
                require(not spec or result["next"], "No supported repair in plan")
                result["candidate"] = evidence(args.exe, candidate, spec)
                result["action"] = result.pop("next")
                if args.access_policy:
                    require(not args.plan, "Choose only one recipe")
                    result.update(compare_access(result["baseline"], result["candidate"],
                                                 args.trial, args.access_policy))
                else:
                    result.update(compare(result["baseline"], result["candidate"], result["action"]))
            review_filled(args.exe, args.trial, result, candidate)
            write_json(args.out, result)
        print(json.dumps(result, ensure_ascii=True, allow_nan=False))
        return 0
    except (ValueError, KeyError, OSError, TypeError, IndexError, OverflowError,
            subprocess.SubprocessError) as error:
        print(str(error)[:240] if type(error) is ValueError else
              "Cannot establish verification evidence. Inspect the selected trial.", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
