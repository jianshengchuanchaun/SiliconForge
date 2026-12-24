"""Build a pinned row and recheck only the host's tap and density alternatives."""
from pathlib import Path
import json
import os
import re
import sys

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    __package__ = "sf_signoff"

from .bind import parse, read_file
from .closure import stage
from .flow import cli, write_json
from .profile import Profile, digest, local_file, require, LAYOUT_LIMIT

SCHEMA = "siliconforge.row-project.v1"
CHECKS = ("drc", "lvs", "erc")


def validate(project):
    require(set(project) == {"schema","profile","profile_sha256","library","row","tap","density",
                             "well_rules","path_rules","density_rules"} and project["schema"] == SCHEMA,
            "Invalid row project")
    row = project["row"]
    require(row["schema"] == "siliconforge.row.v1" and "tap" not in row and "density" not in row
            and row["fillers"] and row["rails"] and all(r.get("check_masters") is True for r in row["rails"])
            and all("x" in gate for gate in row["cells"]), "Expected fixed active sites, fillers and checked rails")
    require(isinstance(project["tap"],dict) and set(project["tap"])=={"master","offset","pitch"}
            and isinstance(project["density"],list) and project["density"], "Missing tap or fill recipe")
    for k in ("well_rules","path_rules","density_rules"):
        v = project[k]
        require(isinstance(v,list) and 0<len(v)<=256 and all(isinstance(r,str)
                and re.fullmatch(r"[A-Za-z0-9_.$+-]{1,128}",r) for r in v) and len(set(v))==len(v),
                "Require exact, distinct trigger rules")
    require(set(project["well_rules"]).isdisjoint(project["density_rules"]), "Ambiguous rule action")


def clean(record):
    return all(record[k]=="PASS" for k in CHECKS) and record["count"]==record["erc_count"]==record["lvs_count"]==0


def action(project, done, record):
    # A path marker alone does not establish a missing well tie.
    if any(record[k] not in ("PASS","FAIL") for k in CHECKS):
        return None
    hits = {r for r,n in record["drc_rules"].items() if n}
    wells, density = set(project["well_rules"]), set(project["density_rules"])
    if hits - wells - density:
        return None
    if hits & wells:
        paths = {r for r,n in record["erc_rules"].items() if n}
        if "tap" not in done and paths and paths <= set(project["path_rules"]):
            return "tap"
        return None
    if hits & density and "density" not in done and record["lvs"]==record["erc"]=="PASS":
        return "density"
    return None


def comparable(old, new):
    invariant = ("source_sha256","deck_hashes","checks_sha256","erc_checks_sha256",
                 "drc_tool","lvs_tool","drc_checks","erc_checks")
    if not all(old[k] and old[k]==new[k] for k in invariant) or old["layout_sha256"]==new["layout_sha256"]:
        return False
    if any(new[k] not in ("PASS","FAIL") for k in CHECKS):
        return False
    return True


def density_retry(project, old, new):
    """Allow one isolated combined candidate. A new density hit never passes acceptance."""
    return (comparable(old,new) and new["lvs"]==new["erc"]=="PASS" and new["erc_count"]==0
            and new["count"]<old["count"] and new["erc_count"]<old["erc_count"]
            and bool(set(old["drc_rules"]) & set(project["well_rules"]))
            and action(project,["tap"],new)=="density")


def improves(old, new, step):
    if not comparable(old,new):
        return False
    for table in ("drc_rules","erc_rules"):
        if any(n>old[table].get(k,0) for k,n in new[table].items()):
            return False
    if new["lvs"]!="PASS" or new["erc"]!="PASS" or new["count"]>=old["count"]:
        return False
    return step=="density" or (step=="tap" and new["erc_count"]<old["erc_count"])


def build(exe, folder, row, library):
    plan = folder/"row.json"
    cells = folder/"cells.gds"
    layout = folder/"layout.gds"
    write_json(plan,row)
    with cells.open("xb") as f:
        f.write(library)
    expected = digest(read_file(plan))
    data = cli(exe,"row-assemble",plan,cells,layout)
    raw = read_file(layout,LAYOUT_LIMIT)
    require(data["schema"]=="siliconforge.row-report.v1" and data["stage"]=="assembled"
            and data["library_verified"] and data["library_sha256"]==digest(library)
            and data["plan_sha256"]==expected and data["layout_sha256"]==digest(raw)
            and data["top"]==row["top"] and not data["gaps"]
            and data["counts"]["active"]==len(row["cells"]), "Row assembly mismatch")
    write_json(folder/"build.json",data)
    fixed = [i for i in data["instances"] if i["role"] not in ("tap","filler")]
    return raw,data["counts"],fixed


def run(exe, path, out, host):
    path = path.resolve(strict=True)
    raw = read_file(path)
    require(os.environ.get("SF_EXPECT_ROW_PROJECT")==digest(raw), "Row project changed after selection")
    project = parse(raw)
    validate(project)
    kit = Profile.read(local_file(path.parent,project["profile"]))
    row = project["row"].copy()
    require(kit.is_block and kit.fingerprint==project["profile_sha256"] and kit.values["cell"]==row["top"]
            and kit.values.get("erc_checks") and set(project["path_rules"])<=set(kit.values["erc_checks"]),
            "Expected a pinned block with an explicit ERC scope")
    library = read_file(local_file(path.parent,project["library"]),512*1024**2)
    require(digest(library)==row["library_sha256"], "Library changed")
    out.mkdir(mode=0o700)
    runs, done = [], []
    result = dict(schema="siliconforge.row-result.v1",plan_sha256=digest(raw),top=row["top"],
                  steps=runs,preferred=None,human_approval="PENDING",release_allowed=False,
                  waivers_applied=0,stack=kit.values["stack"],stack_confirmed=kit.values["stack_confirmed"],
                  status="REVIEW")
    for index in range(3):
        folder = out/f"trial-{index}"
        folder.mkdir(mode=0o700)
        layout,counts,fixed = build(exe,folder,row,library)
        if not index:
            require(layout==kit.assets[kit.values["layout"]], "Row differs from the pinned baseline")
            original = fixed
        else:
            require(fixed==original and digest(layout)!=runs[-1]["layout_sha256"], "Fixed sites changed or no edit")
        record,_ = stage(exe,kit,folder,layout,host)
        record.update(action=done[-1] if done else "baseline", trial=index, counts=counts)
        valid = bool(record["checks_sha256"] and record.get("erc_checks_sha256")
                     and record["erc"] in ("PASS","FAIL") and record["erc_checks"]==len(kit.values["erc_checks"]))
        record["against"] = result["preferred"]
        record["accepted"] = valid and (not index or improves(runs[result["preferred"]],record,done[-1]))
        retry = (not record["accepted"] and valid and done==["tap"]
                 and density_retry(project,runs[0],record))
        if retry:
            record["reason"]="NEW_DENSITY_MARKER"
        if index==2 and not runs[-1]["accepted"]:
            record["action"]="tap+density"
            record["accepted"] = record["accepted"] and clean(record)
        runs.append(record)
        write_json(folder/"decision.json",record)
        if retry:
            done.append("density")
            row["density"]=project["density"]
            continue
        if not record["accepted"]:
            result["status"] = "REJECTED" if valid else "INCONCLUSIVE"
            break
        result["preferred"] = index
        if clean(record):
            result["status"] = "CHECKS_PASSED"
            break
        step = action(project,done,record)
        if not step:
            break
        done.append(step)
        row[step] = project[step]
    write_json(out/"row-result.json",result)
    return result


if __name__=="__main__":
    try:
        exe,path,out = map(Path,sys.argv[1:4])
        print(json.dumps(run(exe,path,out,sys.argv[4] if len(sys.argv)==5 else None)))
    except Exception as exc:
        print(str(exc) if type(exc) is ValueError else "Row flow stopped. Review the local project and trial reports.",file=sys.stderr)
        sys.exit(1)
