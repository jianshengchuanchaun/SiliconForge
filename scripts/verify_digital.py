"""Offline regression of synthesis, global placement, CTS, routing, RC and three corners."""
from pathlib import Path
import argparse
import json
import shutil
import subprocess
import sys
import tempfile

from verify_counter import DEFAULT, DEMO, digest, require
from verify_db import invoke, read

ROOT = DEMO.parents[1]
TOPS = {"alu32":(1800, 0, 0), "regfile":(768, 4, 3), "fifo":(1024, 5, 7), "pipe32":(2200, 6, 0)}

def prepare(root, top):
    root.mkdir()
    width, fanout, pairs = TOPS[top]
    sdc, rtl = top + ".sdc", top + ".v"
    for p in [DEMO/"map.json", DEMO/"cells.gds", DEMO.parent/"rtl"/rtl, DEMO.parent/"sta"/sdc]:
        shutil.copyfile(p, root/p.name)
    subprocess.run([sys.executable,"-B",ROOT/"crates/sf-sta/tools/demo_corners.py",root/"corners.json"],
                   check=True,timeout=60)
    tech = read(DEMO/"tech.json")
    tech.update(global_route=True, local_ports=True, center_ports=True, refine_placement=True,
                channel_margin=4096, row_sites=width, origin=[2400,65536])
    if top=="pipe32":
        tech.update(refine_placement=False,rows=60,panel_rows=20)
    (root/"tech.json").write_text(json.dumps(tech, indent=2), encoding="utf8")
    assets = dict(rtl=rtl,map="map.json",library="cells.gds",tech="tech.json")
    timing = dict(library="corners.json", sdc=sdc, sdc_sha256=digest(root/sdc),
                  library_sha256=digest(root/"corners.json"))
    project = dict(schema="siliconforge.rtl-project.v1",**assets,timing=timing,
                   sha256={f:digest(root/f) for f in assets.values()})
    if top=="pipe32":
        project.update(cts_fanout=fanout,signal_fanout=6)
    elif fanout:
        prefix = "wdata" if top=="regfile" else "din"
        project.update(cts_fanout=fanout, hold_pairs={f"{prefix}{i}":pairs for i in range(4)})
    p = root/"project.json"
    p.write_text(json.dumps(project,indent=2),encoding="utf8")
    return p

def check(exe, dest, top):
    p = prepare(dest,top)
    out = dest/"run"
    result = invoke(exe,"db","build",p,out)
    g = result["global_route"]
    require(g["overflow"]==0 and len(g["channels"])==result["signals"],"routing plan incomplete")
    db = out/"db"
    status = invoke(exe,"db","status",db)
    report = read(out/"build/timing.json")
    require(status["stage"]=="sta" and status["timing"]==result["timing"]
            and status["verification"]==dict(drc="NOT_RUN",erc="NOT_RUN",lvs="NOT_RUN")
            and result["functional"]["status"]=="PASS" and result["release_allowed"] is False,
            "stage validation failed")
    corners = report["corners"]
    require(len(corners)==3 and report["status"]=="PASS"
            and all(c["synthetic"] and c["status"]=="PASS" for c in corners)
            and report["parasitics"]["nets"]==result["signals"]
            and digest(db/"r5/routing.spef")==digest(out/"build/routing.spef")
            ==report["parasitics"]["spef_sha256"],"RC or corner mismatch")
    for path in ("setup","hold"):
        worst = min(c[path]["wns_ns"] for c in corners)
        require(worst==report[path]["wns_ns"] and
                abs(invoke(exe,"db","query",db,"timing:"+path)["wns_ns"]-worst)<1e-12,
                "worst corner or database path mismatch")
    if top=="pipe32":
        from sf_signoff.counter import recover_mapping
        synth = read(out/"build/synth.json")
        recover_mapping(synth,read(dest/"map.json"))
        require(status["summary"]["hierarchy"]==dict(depth=3,definitions=3,instances=3) and
                invoke(exe,"db","query",db,"rtl:pipe32.execute.math")["module"]=="pipe_arithmetic" and
                result["cts"]["sinks"]==98 and result["cts"]["depth"]==4 and g["panel_tracks"]>0,
                "lost hierarchical or routed object")
        skipped=invoke(exe,"db","tune-hold",db,dest/"hold","2")
        require(skipped["status"]=="NO_ELIGIBLE_PORTS" and not skipped["accepted"]
                and not skipped["release_allowed"] and skipped["ports_by_deficit_ns"]==[]
                and invoke(exe,"db","status",db)["head"]==status["head"],"unexpected hold edit")
        invoke(exe,"db","tune-hold",db,dest/"over-budget","65",reject=True)
        variant=read(p)
        variant["cts_fanout"]=8
        other=dest/"other.json"
        other.write_text(json.dumps(variant),encoding="utf8")
        sweep=invoke(exe,"db","explore",dest/"explore",p,other)
        require(sweep["preferred"] in (0,1) and sweep["release_allowed"] is False
                and sweep["candidates"][0]["layout_sha256"]==result["layout_sha256"]
                and all(t.get("input_mapped_sha256")==synth["cts"]["input_mapped_sha256"] for t in sweep["candidates"]),
                "exploration does not match database replay")
        changed=dest/"changed.sdc"
        changed.write_bytes((dest/"pipe32.sdc").read_bytes()+b"\n")
        variant["timing"].update(sdc=changed.name,sdc_sha256=digest(changed))
        other.write_text(json.dumps(variant),encoding="utf8")
        invoke(exe,"db","explore",dest/"invalid",other,p,reject=True)
    elif top!="alu32":
        tree = result["cts"]
        require(tree["sinks"]==(16 if top=="regfile" else 22) and tree["clock_polarity_verified"]
                and tree["hold_inverters"]==8*TOPS[top][2]
                and all(c["clock_tree"]["sinks"]==tree["sinks"] for c in corners)
                and len(invoke(exe,"db","query",db,"clock:0")["links"])>=6, "broken clock handoff")
    print(top, result["counts"]["active"], "gates", report["parasitics"]["sections"],
          "RC sections", report["status"], flush=True)
    return result

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli",type=Path,default=DEFAULT)
    parser.add_argument("--out",type=Path)
    a=parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        root=a.out or Path(tmp)/"digital"
        root.mkdir()
        for top in TOPS:
            check(a.cli.resolve(strict=True),root/top,top)
    print("PASS four digital designs, hierarchy, variant search, global routing, CTS, SPEF and synthetic timing. No physical checks.")
if __name__=="__main__":
    main()
