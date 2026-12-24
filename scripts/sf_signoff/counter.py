"""Host-side counter agent. The caller provides a trusted process adapter.
Projects are data. No program, SSH target or checker option comes from an RPC.
"""
import json
from pathlib import Path
import re
import sys

if not __package__:
    sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
    __package__="sf_signoff"

from .bind import parse, read_file
from .profile import digest, require, local_file
from .flow import write_json
from .handoff import compile_mcp, attach


def action(stage, options, done):
    """Only exact, preconfigured rule sets may select an alternate build."""
    if any(stage[k]["status"] not in ("PASS","FAIL") for k in ("drc","lvs","erc")):
        return None
    if stage["lvs"]["status"]!="PASS":
        return None
    hits={r for r,n in stage["drc"]["rules"].items() if n}
    timing=stage.get("timing")
    for variant in options:
        if variant["id"] in done or not hits<=set(variant["allowed"]):
            continue
        needs=set(variant["when"])
        timing_hit=timing and timing["status"] in ("FAIL","INCONCLUSIVE")
        if "STA_FAILURE" in needs and timing_hit and needs-{"STA_FAILURE"}<=hits:
            return variant
        if stage["drc"]["status"]=="FAIL" and needs<=hits:
            return variant
    return None


def accept(prior, candidate):
    """No physical regression, and never trade away a passing timing check."""
    if candidate["lvs"]!="PASS" or any(candidate[k]>prior[k] for k in ("drc_count","erc_count")):
        return False
    better=any(candidate[k]<prior[k] for k in ("drc_count","erc_count"))
    a,z=prior.get("timing"),candidate.get("timing")
    if not a or not z:
        return better and not a and not z
    if a["status"]=="PASS" and z["status"]!="PASS":
        return False
    if z["status"]=="PASS" and a["status"]!="PASS":
        return True
    if any((z[k]["violations"] or 0)>(a[k]["violations"] or 0) for k in ("setup","hold")):
        return False
    return better or any((z[k]["wns_ns"] or 0)>(a[k]["wns_ns"] or 0)
                         and (a[k]["wns_ns"] or 0)<0 for k in ("setup","hold"))


def check_scope(q, layout, source, directory, build):
    v=q["checked"]
    require(q["outcome"]=="CHECKED" and not q["release_allowed"] and q["mode"]=="both"
            and q["cell"]==q["source_primary"]==build["top"] and v["layout_sha256"]==digest(layout)
            and q["kit"]["source_sha256"]==digest(source)
            and read_file(directory/"input.gds",512<<20)==layout and read_file(directory/"source.cdl",32<<20)==source,
            "Wrong input or incomplete run")
    reports=v["report_sha256"]
    require({"drc.log","drc.summary","drc.results","lvs.log","lvs.report","ERC_results.rep",
             "ERC_results.asc"} <= reports.keys(),"Missing physical evidence")
    for name,pin in reports.items():
        require(digest(read_file(local_file(directory/"checked",name),128<<20))==pin,"Report changed")
    for k in ("drc","lvs","erc"):
        require(v[k]["status"] in ("PASS","FAIL") and type(v[k]["count"]) is int and v[k]["count"]>=0
                and (v[k]["status"]=="PASS")== (v[k]["count"]==0),"Unconfirmed physical result")
    require(sum(v["drc"]["rules"].values())==v["drc"]["count"] and v["erc"]["evidence"]["checks_complete"],
            "Incomplete rule details")
    keys=[v[k]["evidence"]["executed_rules_sha256"] for k in ("drc","erc")]
    require(all(isinstance(key,str) and re.fullmatch("[a-f0-9]{64}",key) for key in keys)
            and all(v[k]["evidence"]["checks_executed"]>0 for k in ("drc","erc"))
            and all(type(n) is int and n>=0 for n in v["drc"]["rules"].values()),
            "Unpinned rules")
    return [q["kit"]["stack"], q["kit"]["deck_hashes"],q["kit"]["runner_sha256"],
            q["external_voltage_assumptions"],build["mapped_sha256"],keys,v["drc"]["tool_version"],
            v["lvs"]["tool_version"]]


def qualified_mapping(trial, build):
    """Only compiler-proven counter reset distribution may change across retries."""
    inputs=trial.resolve(strict=True)/"db"/"r0"/"inputs"
    proj=parse(read_file(inputs/"project.json"))
    synth=parse(read_file(trial/"build"/"synth.json",32<<20))
    proof=synth["verification"]
    width=synth["width"]
    require(proof["status"]=="PASS" and proof["method"]=="symbolic_counter_and_directed_transitions"
            and type(width) is int and 1<=width<=32 and proof["symbolic_transitions"]==2**(width+1)
            and synth["mapped_sha256"]==build["mapped_sha256"]
            and synth["rtl_sha256"]==proj["sha256"][proj["rtl"]],"Remap needs proved counter equivalence")
    raw=read_file(local_file(inputs,proj["map"]))
    mapping=parse(raw)
    require(digest(raw)==synth["map_sha256"],"Unbound technology map")
    limit=mapping.pop("reset_fanout",None)
    require(limit is None or type(limit) is int and 1<=limit<=width,"Invalid reset fanout")
    return [synth["rtl_sha256"],synth["ports"],width,mapping,proj["sha256"][proj["library"]]]


def restore_drives(synth, mapping, tech, size):
    """Check each replacement against the pinned technology before mapping recovery."""
    gates = synth["instances"]
    if "electrical_eco" not in synth:
        return gates
    eco = synth["electrical_eco"]
    require(isinstance(tech, dict) and eco["schema"] == "siliconforge.electrical-eco.v1"
            and eco["release_allowed"] is False and eco["data_polarity_verified"] is True
            and re.fullmatch("[0-9a-f]{64}", eco["input_mapped_sha256"]), "Unbound drive ECO")
    old, new, split = eco["original_masters"], eco["resize"], eco["split"]
    count = eco["inverters"]
    require(old.keys() == new.keys() and (new or split) and type(count) is int
            and 0 <= count <= synth["cts"]["signal_inverters"] and count % 2 == 0
            and bool(count) == bool(split) and count >= 4 * len(split)
            and all(type(n) is int and 1 <= n <= 64 for n in split.values()), "Invalid drive plan")
    result, seen = [], set()
    for i, gate in enumerate(gates):
        name, kind = gate["name"], gate["kind"]
        if name in new:
            base = old[name]
            family = tech["drive_cells"].get(kind, {})
            spec = mapping["cells"][kind]
            output = spec["pins"]["Q" if kind == "DFF" else "Y"]
            require(i >= count and name not in seen and gate["master"] == new[name]
                    and tech["drive_outputs"].get(kind) == output
                    and (i < size or base == spec["master"])
                    and type(family.get(base)) is int and type(family.get(new[name])) is int
                    and 1 <= family[base] < family[new[name]] <= 1024, "Invalid drive replacement")
            seen.add(name)
            gate = dict(gate, master=base)
        result.append(gate)
    require(seen == new.keys(), "Unmatched drive changes")
    return result


def recover_mapping(synth, mapping, tech=None):
    """Undo only even, acyclic inverter paths and recover every pre-CTS pin."""
    tree = synth["cts"]
    size = sum(tree.get(k, 0) for k in ("buffers", "signal_inverters", "hold_inverters"))
    cells = mapping["cells"]
    gates = restore_drives(synth, mapping, tech, size)
    require(0 < size < len(gates), "Invalid insertion count")
    inv = cells["INV"]["pins"]
    wires = set(synth["wires"])
    edges = {}
    for gate in gates[:size]:
        p = gate["pins"]
        require(gate["kind"] == "INV" and set(p) == set(inv.values()) and
                p[inv["Y"]] not in edges and p[inv["Y"]] in wires, "Invalid buffer gate")
        edges[p[inv["Y"]]] = p[inv["A"]]
    visited, clocks = set(), set()
    lines = [f"module {synth['top']}(input wire {', '.join(synth['inputs'])}, output wire {', '.join(synth['outputs'])});"]
    lines.extend(f"  wire {w};" for w in sorted(wires - edges.keys()))
    for gate in gates[size:]:
        pins = []
        spec = cells[gate["kind"]]
        require(gate["master"] == spec["master"] and set(gate["pins"]) == set(spec["pins"].values()),
                "Changed original master or pin set")
        output = spec["pins"]["Q" if gate["kind"] == "DFF" else "Y"]
        for pin, net in sorted(gate["pins"].items()):
            chain = set()
            while net in edges:
                require(pin != output and net not in chain and len(chain) < 128, "Invalid inserted path")
                chain.add(net)
                net = edges[net]
            clock = gate["kind"] == "DFF" and pin == spec["pins"]["CLK"]
            require(len(chain) % 2 == 0 and (net == tree["root"]) == clock, "Inverted or misrouted pin")
            if clock:
                require(len(chain) == tree["depth"], "Unbalanced clock path")
                clocks.update(chain)
            visited.update(chain)
            pins.append(f".{pin}({net})")
        lines.append(f"  {gate['master']} {gate['name']} ({', '.join(pins)});")
    original = digest(("\n".join(lines) + "\nendmodule\n").encode())
    require(visited == edges.keys() and len(clocks) == tree["buffers"] and
            original == tree["input_mapped_sha256"], "Failed to recover pre-CTS mapped logic")
    return original


def timing_mapping(trial, build, source):
    """Allow only checked CTS and non-inverting input delays on the same logic."""
    inputs = trial.resolve(strict=True)/"db"/"r0"/"inputs"
    proj = parse(read_file(inputs/"project.json"))
    synth = parse(read_file(trial/"build"/"synth.json", 32<<20))
    logic = parse(read_file(trial/"logic.json"))
    tree = synth["cts"]
    require(tree["schema"] == "siliconforge.cts.v1" and tree["clock_polarity_verified"] is True
            and tree["sinks"] == logic["registers"] and tree["buffers"] == logic["clock_inverters"]
            and tree["depth"] == logic["clock_depth"] and tree["depth"] in range(2, 33, 2)
            and synth["design_kind"] == "sequential" and synth["verification"]["status"] == "PASS"
            and synth["rtl_sha256"] == proj["sha256"][proj["rtl"]]
            and synth["map_sha256"] == proj["sha256"][proj["map"]]
            and synth["mapped_sha256"] == build["mapped_sha256"] == logic["mapped_sha256"]
            and re.fullmatch("[a-f0-9]{64}",tree["input_mapped_sha256"]), "Unbound clock repair")
    if "signal_fanout" in tree:
        raw = read_file(local_file(inputs, proj["map"]))
        require(digest(raw) == synth["map_sha256"] and tree["data_polarity_verified"] is True,
                "Missing polarity or map evidence")
        tech = None
        if "electrical_eco" in synth:
            tech_raw = read_file(local_file(inputs, proj["tech"]), 2 << 20)
            require(digest(tech_raw) == proj["sha256"][proj["tech"]], "Changed drive technology")
            tech = parse(tech_raw)
            plan = proj["electrical_eco"]
            eco = synth["electrical_eco"]
            require(plan["mapped_sha256"] == eco["input_mapped_sha256"] and
                    all(plan.get(k, {}) == eco[k] for k in ("resize", "split")), "Changed drive plan")
        recover_mapping(synth, parse(raw), tech)
        require(re.fullmatch("[a-f0-9]{64}", logic["output_vector_sha256"]), "Missing functional replay")
    else:
        require(tree["depth"] == 2 and logic["symbolic_method"] == "canonical ROBDD roots per bit"
                and logic["symbolic_bits"] == len(synth["inputs"]) - 1 + tree["sinks"]
                and str(1 << logic["symbolic_bits"]) == logic["symbolic_assignments"],
                "Missing symbolic proof")
    require(logic["status"] == "PASS" and logic["mismatches"] == 0
            and logic["cdl_binding_checked"] is True and logic["reference_sha256"] == digest(read_file(source,32<<20))
            and logic["top"] == build["top"],
            "CTS changes require independent logic and reference verification")
    return [tree["input_mapped_sha256"], synth["rtl_sha256"], synth["map_sha256"], synth["ports"],
            proj["sha256"][proj["library"]], logic["cdl_library_sha256"], logic["liberty_sha256"],
            logic["output_vector_sha256"]]


def load_plan(plan):
    plan=plan.resolve(strict=True)
    raw=read_file(plan)
    spec=parse(raw)
    require(spec["schema"]=="siliconforge.counter-flow.v1" and spec["release_allowed"] is False
            and 1<=len(spec["steps"])<=4,"Invalid counter flow")
    options=spec["steps"]
    for v in options:
        require(re.fullmatch("[a-z][a-z0-9_-]{0,31}",v["id"]) and isinstance(v["fill"],bool)
                and all(isinstance(v[k],list) and all(isinstance(r,str) and r for r in v[k])
                        for k in ("when","allowed")) and (v is options[0] or v["when"]),
                "Expected a named variant with explicit trigger rules")
        require(digest(read_file(local_file(plan.parent,v["project"])))==v["sha256"],"Project changed")
    require(len({v["id"] for v in options})==len(options),"Duplicate variant")
    return plan, raw, spec


def load_adapter(driver, pin):
    """Only operator arguments can select code. No path from a project or report."""
    import types
    code=read_file(driver)
    require(digest(code)==pin,"Adapter changed")
    module=types.ModuleType("counter_adapter")
    module.__file__=str(driver.resolve(strict=True))
    exec(compile(code,module.__file__,"exec"),module.__dict__)
    return module


def run(exe, plan, out, adapter):
    plan,raw,spec=load_plan(plan)
    options=spec["steps"]
    out.mkdir(mode=0o700)
    history=[]
    value=dict(schema="siliconforge.counter-history.v1",plan_sha256=digest(raw),steps=history,
               status="REVIEW",preferred=None,human_approval="PENDING",release_allowed=False,waivers_applied=0)
    seen=set()
    current=options[0]
    while current:
        i=len(history)
        seen.add(current["id"])
        d=out/f"trial-{i}"
        d.mkdir()
        b,head=compile_mcp(exe,local_file(plan.parent,current["project"]),current["sha256"],d/"build")
        source,layout,report=adapter.verify(d,current,b)
        directory=report.resolve(strict=True).parent
        q=parse(read_file(report))
        require(directory.parent==d.resolve() and directory.name==q["run_id"]
                and re.fullmatch("sf-[a-zA-Z0-9_-]+",q["run_id"]) and report.name=="result.json",
                "Expected a new local trial")
        actual=check_scope(q,read_file(layout,512<<20),read_file(source,32<<20),directory,b)
        if spec.get("allow_verified_reset_distribution") is True:
            actual[4]=qualified_mapping(d,b)
        if spec.get("allow_verified_clock_repair") is True:
            require(spec.get("allow_verified_reset_distribution") is not True,"Conflicting remap policies")
            actual[4]=timing_mapping(d,b,source)
        if not i: scope=actual
        require(scope==actual,"Changed rules, tools, power assumptions or logic")
        stage=q["checked"]
        rec=dict(action=current["id"],fill=current["fill"],run_id=q["run_id"],trial=i,
                 layout_sha256=stage["layout_sha256"],source_sha256=q["kit"]["source_sha256"],
                 result_sha256=digest(read_file(report)),report=report.resolve().relative_to(out.resolve()).as_posix(),
                 drc_rules=stage["drc"]["rules"],drc_checks=stage["drc"]["evidence"]["checks_executed"],
                 erc_checks=stage["erc"]["evidence"]["checks_executed"],counts=b["counts"],functional=b["functional"])
        for k in ("drc","lvs","erc"):
            rec[k]=stage[k]["status"]
            rec[k+"_count"]=stage[k]["count"]
        if "global_route" in b:
            rec["global_route"]={k:v for k,v in b["global_route"].items() if k!="channels"}
        if "cts" in b:
            rec["cts"]={k:v for k,v in b["cts"].items() if k not in ("groups","branches","signal_groups")}
        committed=attach(exe,d,head,report,rec)
        if committed.get("timing"):
            timing=committed["timing"]
            require(timing["binding"]["mapped_sha256"]==b["mapped_sha256"] and
                    timing["binding"]["layout_sha256"]==b["layout_sha256"],"Timing scope mismatch")
            rec["timing"]=timing
        if history:
            prev=history[-1]
            a, z=prev.get("timing"), rec.get("timing")
            require(bool(a)==bool(z) and (not a or all(a["binding"][k]==z["binding"][k]
                    for k in ("sdc_sha256","library_sha256"))),"Changed timing constraints")
            rec["accepted"]=accept(prev,rec)
        else:
            rec["accepted"]=True
        write_json(d/"decision.json",rec)
        history.append(rec)
        if not rec["accepted"]:
            value["status"]="REJECTED"
            break
        value["preferred"]=i
        if all(rec[k]=="PASS" for k in ("drc","lvs","erc")) and (
                not rec.get("timing") or rec["timing"]["status"]=="PASS"):
            value["status"]="CHECKS_PASSED"
            break
        evidence=committed["verification"]
        require(evidence["drc_rules"]==stage["drc"]["rules"],"Stale repair context")
        context={k:{"status":evidence[k]} for k in ("drc","lvs","erc")}
        context["drc"]["rules"]=evidence["drc_rules"]
        context["timing"]=committed.get("timing")
        current=action(context,options,seen)
    write_json(out/"history.json",value)
    return value


if __name__=="__main__":
    try:
        exe,plan,out,driver=map(Path,sys.argv[1:5])
        module=load_adapter(driver,sys.argv[5])
        print(json.dumps(run(exe,plan,out,module)))
    except Exception as exc:
        print(str(exc)[:320] if type(exc) is ValueError else "Counter flow stopped. Inspect the trial folder.",file=sys.stderr)
        sys.exit(1)
