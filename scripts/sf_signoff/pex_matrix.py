"""Bound r6 external extraction and MCMM. No replay data or route fallback."""
import argparse
import json
import math
from pathlib import Path
import re
import shutil
import subprocess
import sys

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    __package__ = "sf_signoff"

from . import memory, pex, xact
from .pex import check, digest, obj, safe


def write(path, value):
    with path.open("x", encoding="utf8") as f:
        json.dump(value, f, allow_nan=False, indent=2)


def unique(fields):
    out = dict(fields)
    check(len(out) == len(fields), "Duplicate metadata field")
    return out


def checked_json(path, pin):
    check(path.is_file() and not path.is_symlink() and 0 < path.stat().st_size <= 4 << 20
          and re.fullmatch("[0-9a-f]{64}", pin) and digest(path) == pin,
          "Stale or oversized extraction input")
    value = json.loads(path.read_bytes(), object_pairs_hook=unique)
    check(type(value) is dict and digest(path) == pin, "Changed extraction input")
    return value


def library(db):
    root = db.resolve(strict=True) / "r0"
    pin = obj(root / "manifest.json", 16 << 20)["files"]["timing-library.json"]
    lib = obj(safe(root, "timing-library.json", pin), 32 << 20)
    names = [c["corner"] for c in lib["corners"]]
    check(lib["schema"] == "siliconforge.sta-corners.v1" and 2 <= len(names) <= 16
          and all(type(n) is str and n.strip() for n in names) and len(set(names)) == len(names),
          "Require two or more distinct PVT corners in the bound timing library")
    return names, pin


def inputs(request, pin, binding, authorized):
    root = request.parent.resolve(strict=True)
    data = checked_json(request, pin)
    check(set(data) == {"schema", "binding", "jobs", "action", "target", "release_allowed"}
          and data["schema"] == "siliconforge.pex-matrix-plan.v1" and data["release_allowed"] is False
          and data["binding"] == binding and data["binding"]["stack_confirmed"] is binding["stack_confirmed"],
          "Wrong matrix schema, release setting or r6 binding")
    check(data["action"] in ("import", "xact") and authorized is (data["action"] == "xact"),
          "Use --authorize-extract only for a reviewed xACT matrix")
    target = data["target"]
    check(set(target) == {"hold_ps", "setup_ns"} and
          all(type(v) in (int, float) and math.isfinite(v) and v >= 0 for v in target.values()),
          "Expected a finite, nonnegative Hold and Setup objective")
    jobs = data["jobs"]
    check(type(jobs) is list and 1 <= len(jobs) <= 16, "Expected 1-16 RC jobs")
    checked, names = [], set()
    for job in jobs:
        check(set(job) == {"file", "sha256", "corner"} and
              re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.+-]{0,95}", job["corner"])
              and job["corner"].casefold() not in names, "Invalid or duplicate RC job")
        names.add(job["corner"].casefold())
        path = root
        for name in job["file"].split("/"):
            check(re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.-]{0,120}", name), "Unsafe RC input")
            path = path / name
            check(not path.is_symlink() and pex.is_within(path.resolve(strict=True), root),
                  "Unexpected RC file link")
        current = checked_json(path, job["sha256"])
        schema = "siliconforge.xact-plan.v1" if authorized else "siliconforge.pex-run.v1"
        check(current["schema"] == schema and current["binding"] == binding
              and current["binding"]["stack_confirmed"] is binding["stack_confirmed"]
              and current["corner"] == job["corner"] and current["format"] == "SPEF"
              and current["release_allowed"] is False, "Wrong extractor, layout, RC corner or format")
        if authorized:
            memory.budget(current["resource_budget"])
        else:
            check(current["steps"] and current["lvs_report_sha256"], "Missing extraction steps")
        checked.append((job, path))
    return target, checked


def materialize(db, root, checked, authorized, binding):
    """LVS, extractor and imports are serialized. Preserve failed job directories."""
    files, hashes = [], set()
    for i, (job, path) in enumerate(checked):
        current = checked_json(path, job["sha256"])
        base = root / f"rc-{i}"
        if authorized:
            evidence = xact.run(db, path, base, job["sha256"], True)
            receipt = base / "run" / "receipt.json"
        else:
            base.mkdir(mode=0o700)
            evidence = pex.run(db, path, base / "pex")
            receipt = path
        check(evidence["binding"] == binding and evidence["corner"] == job["corner"]
              and evidence["status"] == "EXTRACTED" and evidence["format"] == "SPEF"
              and evidence["extraction_stage"] == "r6" and evidence["scope"] == "external_rc_inventory"
              and evidence["excluded_nets"] == [] and evidence["extracted_layout_sha256"] == binding["checked_sha256"]
              and evidence["netlist_sha256"] not in hashes,
              "Partial, identical, routed-only or unverified extraction")
        hashes.add(evidence["netlist_sha256"])
        source = checked_json(receipt, evidence["receipt_sha256"])
        if authorized:
            check(source["plan_sha256"] == job["sha256"], "Unbound extraction plan")
        else:
            check(source == current and evidence["receipt_sha256"] == job["sha256"], "Receipt changed")
        original = safe(receipt.parent.resolve(), source["netlist"], evidence["netlist_sha256"])
        check(original.stat().st_size <= 128 << 20, "SPEF exceeds the STA input bound")
        with original.open("rb") as f:
            header = f.read(1 << 20).split(b"*D_NET", 1)[0]
        design = re.findall(rb'(?m)^\*DESIGN\s+"([^"]+)"\s*$', header)
        check(design == [binding["top"].encode("ascii")], "Wrong SPEF design")
        check(not re.search(rb'(?mi)^\*(?:VENDOR|PROGRAM)\s+"(?:SiliconForge|sf-sta)"', header),
              "Internal exports cannot be used as external evidence")
        copy = base / "input.spef"
        shutil.copyfile(original, copy)
        check(digest(copy) == evidence["netlist_sha256"], "SPEF changed while staged")
        inv = base / "pex" / "manifest.json"
        check(obj(inv) == evidence, "Stale inventory")
        files.append(dict(rc_corner=job["corner"],
                          spef=dict(file=copy.relative_to(root).as_posix(), sha256=digest(copy)),
                          inventory=dict(file=inv.relative_to(root).as_posix(), sha256=digest(inv))))
    return files


def assignments(pvts, files):
    """Each PVT sees every configured RC corner exactly once."""
    for offset in range(len(files)):
        yield [dict(corner=name, **files[(i + offset) % len(files)]) for i, name in enumerate(pvts)]


def analyze(exe, db, root, binding, assigned, index, target):
    ticket = dict(schema="siliconforge.spef-plan.v1", mode="external", corners=assigned,
                  **{k: binding[k] for k in ("verify_head", "checked_sha256", "source_sha256")})
    plan = root / f"assignment-{index}.json"
    write(plan, ticket)
    pin = digest(plan)
    out = root / f"analysis-{index}"
    result = subprocess.run([exe, "db", "backannotate-mcmm", db, plan, out,
                             str(target["hold_ps"]), str(target["setup_ns"])],
                            capture_output=True, stdin=subprocess.DEVNULL, timeout=3600)
    if result.returncode:
        # Keep the tool's diagnostic private and outside the machine-readable summary.
        with (root / f"analysis-{index}.err").open("xb") as f:
            f.write(result.stderr[:65536])
        raise ValueError("External SPEF STA rejected the input. Inspect the local analysis log.")
    m = obj(out / "manifest.json")
    check(m == json.loads(result.stdout) and m["schema"] == "siliconforge.backannotate-mcmm.v1"
          and m["external"] is True and m["sta_backannotated"] is True and m["coverage_pct"] == 100
          and m["files"]["plan.json"] == pin == digest(plan) and m["release_allowed"] is False
          and m["signoff"] is False and m["binding"]["profile_sha256"] == pin
          and all(m["binding"][k] == v for k, v in binding.items()),
          "Inconsistent or unbound STA manifest")
    for name in ("plan.json", "timing.json", "mcmm.json"):
        safe(out, name, m["files"][name])
    v = obj(out / "mcmm.json", 32 << 20)
    check(v["binding"] == m["binding"] and v["status"] == m["status"]
          and v["review_reasons"] == m["review_reasons"] and v["target"] == target
          and v["scenario_count"] == 2 * len(assigned) == len(v["scenarios"]),
          "MCMM report disagrees with the run plan")
    return v, digest(out / "manifest.json")


def summarize(pvts, files, runs, target):
    expected = {(mode, p, f["rc_corner"]): (f["spef"]["sha256"], f["inventory"]["sha256"])
                for p in pvts for f in files for mode in ("functional", "stress")}
    rows, review, shapes = [], set(), {}
    for run in runs:
        review.update(run["review_reasons"])
        if run["status"] == "INCONCLUSIVE":
            review.add("INCONCLUSIVE_RUN")
        for s in run["scenarios"]:
            rc = s["rc_corner"]
            check(expected.pop((s["mode"], s["corner"], rc), None) ==
                  (s["spef_sha256"], s["inventory_sha256"]), "Duplicated or unbound scenario")
            check(all(type(s[k]) in (int, float) and math.isfinite(s[k]) for k in ("hold_ps", "setup_ns")),
                  "Nonfinite timing metric")
            net = s["network_sha256"]
            check(re.fullmatch("[0-9a-f]{64}", net), "Missing RC topology digest")
            if shapes.setdefault(net, rc) != rc:
                review.add("REUSED_RC_NETWORK")
            if s["status"] == "INCONCLUSIVE":
                review.add("INCONCLUSIVE_SCENARIO")
            rows.append(s)
    check(not expected, "Incomplete PVT/RC/mode coverage")
    h = min(rows, key=lambda s: s["hold_ps"])
    t = min(rows, key=lambda s: s["setup_ns"])
    ok = (not review and h["hold_ps"] >= target["hold_ps"] and t["setup_ns"] >= target["setup_ns"]
          and all(s["status"] == "PASS" and s["target_met"] is True for s in rows)
          and all(r["status"] == "TARGET_MET" and r["target_met"] is True for r in runs))
    return dict(schema="siliconforge.pex-matrix.v1", target=target, target_met=ok,
                status="INCONCLUSIVE" if review else "TARGET_MET" if ok else "BELOW_TARGET",
                external=True, estimated=True, sta_backannotated=True, scenario_count=len(rows),
                distinct_rc_networks=len(shapes), review_reasons=sorted(review),
                worst_hold=h, worst_setup=t, scenarios=rows, signoff=False,
                release_allowed=False, human_approval="PENDING")


def run(exe, db, request, out, pin, authorized=False):
    check(exe.is_file() and not exe.is_symlink(), "Expected a trusted local executable")
    exe = exe.resolve(strict=True)
    db = db.resolve(strict=True)
    executable_sha = digest(exe)
    binding = pex.verified(db)
    pvts, lib_pin = library(db)
    target, checked = inputs(request, pin, binding, authorized)
    check(not pex.is_within(out.resolve(), db.resolve()), "Keep results outside the verified database")
    out.mkdir(mode=0o700, parents=True)
    root = out.resolve(strict=True)
    files = materialize(db, root, checked, authorized, binding)
    runs, manifests = [], []
    for i, assigned in enumerate(assignments(pvts, files)):
        check(digest(exe) == executable_sha, "Changed timing executable")
        report, head = analyze(exe, db, root, binding, assigned, i, target)
        runs.append(report)
        manifests.append(head)
    summary = summarize(pvts, files, runs, target)
    check(digest(exe) == executable_sha and digest(request) == pin and binding == pex.verified(db)
          and library(db) == (pvts, lib_pin), "Design or configuration changed during extraction")
    for (job, path), f in zip(checked, files):
        check(digest(path) == job["sha256"] and all(digest(root / f[k]["file"]) == f[k]["sha256"]
              for k in ("spef", "inventory")), "RC input changed during STA")
    summary.update(binding=binding, sources=files, library_sha256=lib_pin, request_sha256=pin,
                   executable_sha256=executable_sha, analysis_sha256=manifests)
    write(root / "manifest.json", summary)
    return summary


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for key in ("exe", "db", "request", "out"):
        parser.add_argument(key, type=Path)
    parser.add_argument("sha256")
    parser.add_argument("--authorize-extract", action="store_true")
    args = parser.parse_args()
    try:
        print(json.dumps(run(args.exe, args.db, args.request, args.out, args.sha256, args.authorize_extract),
                         allow_nan=False))
    except (ValueError, KeyError, TypeError, OSError, UnicodeError, OverflowError, subprocess.SubprocessError) as exc:
        sys.exit("External matrix incomplete: " + str(exc)[:220])

