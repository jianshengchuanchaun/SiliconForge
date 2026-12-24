"""Closed-loop checks on separate revisions, with the PDK selected by the host."""
from collections import Counter
import json
import math
from pathlib import Path
import re
import subprocess
import tempfile

from .profile import LAYOUT_LIMIT, digest, require
from .reports import parse_drc, parse_erc, parse_lvs
from .transport import launch


def write_json(path, value):
    with path.open("x", encoding="utf8") as f:
        json.dump(value, f, ensure_ascii=False, indent=2)


def cli(exe, *args, stdin=b""):
    cp = subprocess.run([exe, *args], input=stdin, capture_output=True, timeout=60)
    if cp.returncode and args[0] == "propose-metal":
        error = json.loads(cp.stderr)
        if error.get("error") == "Repair":
            raise ValueError(error["message"])
    require(cp.returncode == 0, "SiliconForge rejected the input, layer map or proposed edit")
    return json.loads(cp.stdout)


def validate_design(exe, pdk, path):
    report = cli(exe, "inspect", path)
    cells = report["cells"]
    if pdk.is_block:
        tops = [cell for cell in cells if cell["top"]]
        require(len(cells) > 1 and len(tops) == 1 and tops[0]["name"] == pdk.values["cell"]
                and type(tops[0]["local_instances"]) is int and tops[0]["local_instances"] > 0,
                "Expected one matching block top referencing lower-level cells")
    else:
        require(len(cells) == 1 and cells[0]["top"] and cells[0]["name"] == pdk.values["cell"]
                and cells[0]["local_instances"] == 0, "Expected the isolated profile cell")
    layers = cli(exe, "check-layers", path, "-", stdin=pdk.assets[pdk.values["layermap"]])
    require(layers["missing_count"] == layers["ambiguous_pairs"] == 0, "Unresolved layer mapping")
    info = {"dbu_m": report["dbu_m"], "covered_pairs": layers["covered_pairs"],
            "used_pairs": layers.get("used_pairs", layers["covered_pairs"]),
            "missing_count": layers["missing_count"], "ambiguous_pairs": layers["ambiguous_pairs"]}
    if pdk.is_block:
        # Inspect and check-layers read a path. Confirm the inspected file is
        # still the pinned byte stream, even during preflight without a job.
        with path.open("rb") as stream:
            pdk.check_layout(stream.read(LAYOUT_LIMIT + 1))
        info.update(cells=len(cells), top_instances=tops[0]["local_instances"], scope=pdk.scope,
                    layout_sha256=pdk.values["asset_hashes"][pdk.values["layout"]])
    return info


def bound_verdict(kind, jobs, outputs, cell, expected_rules=None):
    def text(name):
        return outputs.get(name, b"").decode("latin1")
    if kind == "erc":
        job = jobs.get("lvs", {})
        files = ("lvs.log", "lvs.report", "lvs.report.ext", "lvs.report.shorts")
        result = parse_erc(text("erc.db"), text(files[0]), text(files[1]), text(files[2]),
                           shorts=text(files[3]), expected_top=cell, expected_rules=expected_rules)
        evidence = result["evidence"]
        evidence["context_sha256"] = {name:digest(outputs[name]) for name in files if name in outputs}
        if "erc.db" in outputs:
            evidence["database_sha256"] = digest(outputs["erc.db"])
        version = re.search(r"^CALIBRE VERSION:\s*(\S+)", text("lvs.report"), re.I | re.M)
        result["tool_version"] = version[1] if version else None
        result.update({k: job[k] for k in ("exit_code", "elapsed_ms", "oversized") if k in job})
        if type(job.get("exit_code")) is not int or job["exit_code"] != 0 or job.get("oversized"):
            result.update(status="UNKNOWN",count=None,violations=[])
            evidence.update(reason="execution_or_report_limit",checks_complete=False)
        elif "report_sha256" in job:
            pins = job["report_sha256"]
            if not isinstance(pins, dict) or any(
                    name not in outputs or pins.get(name) != digest(outputs[name])
                    for name in ("erc.db", *files)
                    if name != "lvs.report.shorts" or name in pins or name in outputs):
                result.update(status="UNKNOWN", count=None, violations=[])
                evidence.update(reason="erc_report_digest_mismatch", checks_complete=False)
        return result
    job = jobs[kind]
    drc = kind == "drc"
    report = text("drc.summary" if drc else "lvs.report")
    result = parse_drc(report, text("drc.results")) if drc else parse_lvs(report)
    ev = result["evidence"]
    names = [ev.get("primary")] if drc else [ev.get("layout_primary"), ev.get("source_primary")]
    version = re.search(r"^CALIBRE VERSION:\s*(\S+)", report, re.I|re.M)
    problem = None
    if not version:
        problem = "missing_calibre_version"
    elif job["exit_code"] or job.get("oversized"):
        problem = "execution_or_report_limit"
    elif not all(n == cell for n in names):
        problem = "wrong_design_or_incomplete_report"
    elif drc and (ev.get("checks_executed") or 0) <= 0:
        problem = "no_rules_executed"
    if problem:
        result.update(status="UNKNOWN",count=None,violations=[])
        ev["reason"] = problem
    result.update({k: job[k] for k in ("exit_code", "elapsed_ms", "oversized") if k in job})
    result["tool_version"] = version[1] if version else None
    return result


def known(stage):
    return all(stage[k]["status"] in ("PASS","FAIL") for k in ("drc","lvs"))


def markers(stage):
    result = Counter()
    for v in stage["drc"]["violations"]:
        result[v["rule"], tuple(v["bbox_dbu"] or ())] += v.get("count", 1)
    return result


def same_baseline(base, post):
    return (known(base) and known(post) and post["lvs"]["status"] == base["lvs"]["status"] == "PASS"
            and post["drc"]["count"] == base["drc"]["count"] and markers(base) == markers(post)
            and post["drc"]["evidence"]["checks_executed"] == base["drc"]["evidence"]["checks_executed"]
            and bool(base["drc"]["evidence"].get("executed_rules_sha256"))
            and post["drc"]["evidence"].get("executed_rules_sha256") == base["drc"]["evidence"]["executed_rules_sha256"]
            and post["drc"]["evidence"].get("unlocated_count",0) == 0
            and post["layout_sha256"] == base["layout_sha256"]
            and not base["drc"]["evidence"].get("unlocated_count")
            and base["drc"]["evidence"].get("rdb_units_per_um") == post["drc"]["evidence"].get("rdb_units_per_um")
            and all(base[k]["tool_version"] and base[k]["tool_version"] == post[k]["tool_version"] for k in ("drc","lvs")))


def repair_evidence(before, base, dbu_m):
    require(known(before) and known(base), "Missing check evidence")
    require(base["lvs"]["status"] == "PASS", "Reference failed LVS")
    require(all(base[k]["tool_version"] and base[k]["tool_version"] == before[k]["tool_version"] for k in ("drc","lvs")),
            "Tool versions changed")
    a,b = before["drc"]["evidence"],base["drc"]["evidence"]
    require(a["checks_executed"] == b["checks_executed"] and a.get("executed_rules_sha256")
            and a["executed_rules_sha256"] == b.get("executed_rules_sha256"), "Rule scope changed")
    require(not a.get("unlocated_count") and not b.get("unlocated_count"), "Unlocated DRC results")
    current, reference = markers(before), markers(base)
    new, lost = current - reference, reference - current
    require(not lost, "Reference markers missing or displaced")
    for hits, evidence in ((current, a), (reference, b)):
        if hits:
            scale = (evidence.get("rdb_units_per_um") or 0) * dbu_m * 1e6
            require(math.isclose(scale, 1, rel_tol=1e-9), "Marker grid differs from GDS grid")
    require(sum(new.values()) <= 4096, "Too many markers for a single edit")
    return [{"rule":rule,"bbox_dbu":list(box)} for (rule,box) in new.elements() if box]


def compact(stage):
    result = {k:stage[k] for k in ("layout_sha256","report_sha256")}
    for k in ("drc","lvs"):
        result[k] = {key:v for key,v in stage[k].items() if key != "violations"}
        counts = Counter()
        for v in stage[k].get("violations",[]):
            counts[v["rule"]] += v.get("count",1)
        result[k]["rules"] = dict(counts.most_common(48))
    # ERC zero-hit blocks are evidence of coverage. Never truncate or rebuild
    # their counts from the positive markers. Legacy stages remain byte-compatible.
    if "erc" in stage:
        result["erc"] = {key:v for key,v in stage["erc"].items() if key != "violations"}
    return result


class Run:
    def __init__(self, exe, profile, host):
        self.exe, self.pdk, self.host = exe, profile, host
        self.p = profile.values
        out = profile.root/"runs"
        require(not out.is_symlink() and out.resolve().parent==profile.root, "Invalid run directory")
        out.mkdir(exist_ok=True,mode=0o700)
        self.root = Path(tempfile.mkdtemp(prefix="sf-",dir=out))

    def check(self, name, path, kinds):
        dest = self.root/name
        dest.mkdir(mode=0o700)
        data = path.read_bytes()
        checks = {k:self.p[k+"_deck"] for k in kinds}
        jobs, outputs = launch(self.pdk.inputs(data), checks, self.host)
        for filename, content in outputs.items():
            (dest / filename).write_bytes(content)
        stage = {"layout_sha256":digest(data),"report_sha256":{key:digest(data) for key,data in outputs.items()}}
        for k in ("drc","lvs"):
            stage[k] = bound_verdict(k,jobs,outputs,self.p["cell"]) if k in kinds else {"status":"NOT_RUN","count":None}
        if "lvs" in kinds:
            stage["erc"] = bound_verdict("erc",jobs,outputs,self.p["cell"],
                                         expected_rules=self.p.get("erc_checks"))
        write_json(dest/"evidence.json",stage)
        return stage

    def run(self, design, mode):
        q = {"schema":"siliconforge.signoff.v1","run_id":self.root.name,"cell":self.p["cell"],
             "kit":self.pdk.info(),"outcome":"CHECKED","mode":mode,"release_allowed":False,
             "human_approval":"PENDING","scope":self.pdk.scope,"repair_accepted":False}
        if self.pdk.is_block:
            q.update(layout_sha256=digest(design), source_sha256=q["kit"]["source_sha256"],
                     reference_sha256=q["kit"]["reference_sha256"])
        try:
            self.cycle(q,design,mode)
        except (ValueError,RuntimeError,OSError,subprocess.SubprocessError,KeyError) as exc:
            q.update(outcome="BLOCKED",reason=str(exc) if type(exc) in (ValueError,RuntimeError)
                     else "Tool invocation or report failed")
        write_json(self.root/"result.json",q)
        return q

    def cycle(self, q, design, mode):
        if self.pdk.is_block:
            require(mode in ("drc", "lvs", "both"), "Block profiles prohibit repair")
            self.pdk.check_layout(design)
        target = self.root/"input.gds"
        target.write_bytes(design)
        info = validate_design(self.exe,self.pdk,target)
        q["input"]=info
        both=("drc","lvs")
        stage=self.check("checked",target,both if mode in ("both","repair") else (mode,))
        q["checked"]=compact(stage)
        if any(stage[k]["status"]=="UNKNOWN" for k in both):
            q["outcome"]="INCONCLUSIVE"
            return
        if mode!="repair":
            return
        if all(stage[k]["status"]=="PASS" for k in both):
            q["outcome"]="ALREADY_CLEAN"
            return
        approved=self.root/"reference.gds"
        approved.write_bytes(self.pdk.assets[self.p["layout"]])
        ref=self.root/"normalized.gds"
        cli(self.exe,"roundtrip",approved,ref)
        if ref.read_bytes()==design:
            q["outcome"]="NO_REFERENCE_DELTA"
            return
        require(validate_design(self.exe, self.pdk, ref)["dbu_m"] == info["dbu_m"],
                "Reference and input units differ")
        base=self.check("baseline",ref,both)
        q["baseline"]=compact(base)
        added=repair_evidence(stage,base,info["dbu_m"])
        mismatch=stage["lvs"]["status"]=="FAIL"
        if not added and not mismatch:
            q["outcome"]="NO_LOCALIZED_REGRESSION"
            return
        q["new_marker_count"] = len(added)
        q["new_markers"]=added[:64]
        proposal={"cell":self.p["cell"],"allowed":self.p["repair_layers"],
                  "markers":[m["bbox_dbu"] for m in added],"lvs_mismatch":mismatch}
        require(digest(target.read_bytes()) == stage["layout_sha256"]
                and digest(ref.read_bytes()) == base["layout_sha256"], "Layout changed during verification")
        candidate=self.root/"candidate.gds"
        q["edit"]=cli(self.exe,"propose-metal",target,ref,candidate,stdin=json.dumps(proposal).encode())
        require(candidate.read_bytes()==ref.read_bytes(),"Unexpected edit delta")
        validate_design(self.exe,self.pdk,candidate)
        post=self.check("recheck",candidate,both)
        q["recheck"]=compact(post)
        improved = known(post) and (post["drc"]["count"] < stage["drc"]["count"] or mismatch)
        if improved and same_baseline(base,post):
            q["outcome"]="CHECKS_CLEAN" if post["drc"]["status"]=="PASS" else "BASELINE_RESTORED"
            q["repair_accepted"]=True
        else:
            q["outcome"]="REJECTED"
