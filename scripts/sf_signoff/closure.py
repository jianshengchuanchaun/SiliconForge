"""Bounded, host-configured grid and supply-port trials on a physical block."""
import json
import os
from pathlib import Path
import re
import sys
import tempfile

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    __package__ = "sf_signoff"

from .bind import parse, read_file
from .flow import Run, cli, validate_design, write_json
from .profile import Profile, digest, local_file, require
from .reports import parse_drc, parse_lvs

SCHEMA = "siliconforge.closure.v1"
LIMIT = 1024*1024
PORT = re.compile(r"^\s*\d+\s+\*\*\s+missing port\s+\*\*\s+(\S+)\s+on net:\s+(\S+)\s*$", re.I)


def plan_checks(plan):
    require(set(plan)=={"schema","project","profile","profile_sha256","offgrid_rule","grid_dbu","supply_ports"}
            and plan["schema"]==SCHEMA, "Invalid closure plan")
    require(isinstance(plan["offgrid_rule"],str) and re.fullmatch(r"[A-Za-z0-9_.+-]{1,128}",plan["offgrid_rule"])
            and type(plan["grid_dbu"]) is int and 1<plan["grid_dbu"]<=1000000, "Invalid grid action")
    ports=plan["supply_ports"]
    require(isinstance(ports,list) and len(ports)<=128 and all(isinstance(p,dict)
            and set(p)=={"instance","pin"} and all(isinstance(v,str) and re.fullmatch(r"[!-~]{1,128}",v)
            for v in p.values()) for p in ports) and len({p["pin"] for p in ports})==len(ports),
            "Use unique, explicit supply pins")


def action(plan, done, record, lvs):
    if record["drc_rules"].get(plan["offgrid_rule"],0)>0:
        return None if "align_grid" in done else "align_grid"
    if record["lvs"]!="FAIL" or "promote_supplies" in done or not plan["supply_ports"]:
        return None
    rows=[line for line in lvs.splitlines() if "missing port" in line.lower()]
    names=set()
    for line in rows:
        m=PORT.fullmatch(line)
        if not m or m[1]!=m[2] or m[1] in names:
            return None
        names.add(m[1])
    if names=={p["pin"] for p in plan["supply_ports"]}:
        return "promote_supplies"
    return None


def improves(plan, step, old, new):
    if any(old[k]!=new[k] for k in ("checks_sha256","drc_tool","lvs_tool","source_sha256","deck_hashes")):
        return False
    if any(v>old["drc_rules"].get(k,0) for k,v in new["drc_rules"].items()):
        return False
    if old["lvs"]=="PASS" and new["lvs"]!="PASS":
        return False
    if step=="align_grid":
        return not new["drc_rules"].get(plan["offgrid_rule"],0) and new["count"]<old["count"]
    return step=="promote_supplies" and old["lvs"]=="FAIL" and new["lvs"]=="PASS"


def load_project(path):
    project=parse(read_file(path))
    require(set(project)=={"schema","lef","netlist","route","stream","library","utilization"}
            and project["schema"]=="siliconforge.implementation.v1","Unsupported implementation project")
    assets={}
    for key,size in (("netlist",64),("lef",64),("library",512),("route",1),("stream",1)):
        assets[key]=read_file(local_file(path.parent,project[key]),size*LIMIT)
    stream=parse(assets["stream"])
    require(stream["purpose"]=="physical" and stream["library_sha256"]==digest(assets["library"])
            and stream["route_sha256"]==digest(assets["route"]),"Expected a pinned physical project")
    return project,assets


def implement(exe, folder, project, assets, plan, actions):
    inputs=folder/"inputs"
    inputs.mkdir(mode=0o700)
    project=project.copy()
    data=assets.copy()
    if actions:
        stream=parse(data["stream"])
        if "align_grid" in actions:
            rules=parse(data["route"])
            rules["manufacturing_grid"]=plan["grid_dbu"]
            data["route"]=json.dumps(rules,sort_keys=True).encode()
            stream["route_sha256"]=digest(data["route"])
        if "promote_supplies" in actions:
            require(not stream.get("supply_ports"),"Existing supply promotion cannot be replaced")
            stream["supply_ports"]=plan["supply_ports"]
        data["stream"]=json.dumps(stream,sort_keys=True).encode()
    for key,name in (("lef","cells.lef"),("netlist","design.v"),("library","cells.gds"),
                     ("route","route.json"),("stream","stream.json")):
        with (inputs/name).open("xb") as f:
            f.write(data[key])
        project[key]=name
    write_json(inputs/"project.json",project)
    build=cli(exe,"implement",inputs/"project.json",folder/"build")
    layout=read_file(folder/"build/layout.gds",32*LIMIT)
    require(build["purpose"]=="physical" and build["layout_sha256"]==digest(layout)
            and all(build["input_sha256"][k]==digest(v) for k,v in data.items()),
            "Implementation inputs or layout changed")
    return layout,build


def stage(exe, template, folder, layout, host):
    root=folder/"verification"
    root.mkdir(mode=0o700)
    p=template.values.copy()
    hashes=p["asset_hashes"].copy()
    hashes[p["layout"]]=digest(layout)
    p["asset_hashes"]=hashes
    for key,original in template.assets.items():
        target=root/key
        target.parent.mkdir(parents=True,exist_ok=True)
        with target.open("xb") as f:
            f.write(layout if key==p["layout"] else original)
    write_json(root/"profile.json",p)
    kit=Profile.read(root/"profile.json")
    require(kit.is_block and kit.values==p,"Derived profile changed")
    validate_design(exe,kit,root/p["layout"])
    run=Run(exe,kit,host)
    q=run.run(layout,"both")
    require(q.get("outcome")=="CHECKED" and q["scope"]=="hierarchical_block" and not q["release_allowed"]
            and q["checked"]["layout_sha256"]==digest(layout),"Inconclusive checks. Inspect local evidence")
    checked=run.root/"checked"
    stage=q["checked"]
    for filename,sha in stage["report_sha256"].items():
        require(digest(read_file(local_file(checked,filename),16*LIMIT))==sha,"Verification artifacts changed")
    lvs=read_file(checked/"lvs.report",16*LIMIT).decode("latin1")
    drc=read_file(checked/"drc.summary",16*LIMIT).decode("latin1")
    d=stage["drc"]
    l=stage["lvs"]
    require(all(v["status"] in ("PASS","FAIL") and v["exit_code"]==0 for v in (d,l))
            and parse_drc(drc)["count"]==d["count"] and parse_lvs(lvs)["status"]==l["status"],
            "Incomplete check evidence")
    require(sum(d["rules"].values())==d["count"],"Incomplete rule breakdown")
    result = dict(run_id=q["run_id"],layout_sha256=digest(layout),source_sha256=q["kit"]["source_sha256"],
                deck_hashes=q["kit"]["deck_hashes"],drc=d["status"],lvs=l["status"],count=d["count"],
                drc_rules=d["rules"],checks_sha256=d["evidence"]["executed_rules_sha256"],
                drc_tool=d["tool_version"],lvs_tool=l["tool_version"],
                erc="REVIEW_SEPARATELY" if "erc.db" in stage["report_sha256"] else "NOT_REPORTED")
    if "erc" in stage:
        e=stage["erc"]
        result.update(erc=e["status"], erc_count=e["count"], erc_rules=e["rules"],
                      erc_checks_sha256=e["evidence"].get("executed_rules_sha256"),
                      erc_checks=e["evidence"].get("checks_executed"))
    result.update(drc_checks=d["evidence"]["checks_executed"], lvs_count=l["count"],
                  report_sha256=stage["report_sha256"],profile_sha256=kit.fingerprint)
    return result,lvs


def run(exe, path, out, host):
    path=path.resolve(strict=True)
    raw=read_file(path)
    plan=parse(raw)
    plan_checks(plan)
    template=Profile.read(local_file(path.parent,plan["profile"]))
    require(template.is_block and template.fingerprint==plan["profile_sha256"],
            "A pinned hierarchical-block profile is required")
    project,assets=load_project(local_file(path.parent,plan["project"]))
    out.mkdir(mode=0o700)
    runs=[]
    done=[]
    result=dict(schema="siliconforge.closure-result.v1",plan_sha256=digest(raw),steps=runs,
                preferred=None,human_approval="PENDING",release_allowed=False,waivers_applied=0)
    for number in range(3):
        folder=out/f"trial-{number}"
        folder.mkdir(mode=0o700)
        layout,build=implement(exe,folder,project,assets,plan,done)
        if number==0:
            require(layout==template.assets[template.values["layout"]],"Baseline differs from the trusted block")
            baseline=build
        else:
            require(build["top"]==baseline["top"] and all(build["input_sha256"][k]==baseline["input_sha256"][k]
                    for k in ("def","library","netlist","lef","backend")),"Placement or input changed")
            if build["layout_sha256"]==runs[-1]["layout_sha256"]:
                break
        record,lvs=stage(exe,template,folder,layout,host)
        record.update(action=done[-1] if done else "baseline",trial=number)
        better=number==0 or improves(plan,done[-1],runs[-1],record)
        runs.append(record)
        if not better:
            record["rejected"]=True
            break
        result["preferred"]=number
        next_step=action(plan,done,record,lvs)
        if not next_step:
            break
        done.append(next_step)
    write_json(out/"closure.json",result)
    return result

if __name__=="__main__":
    try:
        exe,path,out=map(Path,sys.argv[1:4])
        host=sys.argv[4] if len(sys.argv)==5 else None
        print(json.dumps(run(exe,path,out,host)))
    except Exception as exc:
        print(str(exc) if type(exc) is ValueError else "Closure stopped. Review project and private evidence.",file=sys.stderr)
        sys.exit(1)
