"""Build the public RTL/STA projects. No licensed assets or external EDA tools."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

from verify_counter import DEFAULT, DEMO, digest, require
from verify_db import invoke, read


EXAMPLES = DEMO.parent
TOPS = ("counter32", "alu8", "select4")


def prepare(root, top):
    """Copy synthetic collateral into a standalone project with relative, pinned inputs."""
    root.mkdir()
    rtl = top + ".v"
    sdc = top + ".sdc"
    for source in (EXAMPLES/"rtl"/rtl, DEMO/"cells.gds", DEMO/"map.json",
                   EXAMPLES/"sta"/"demo.json", EXAMPLES/"sta"/sdc):
        shutil.copyfile(source, root/source.name)
    tech = read(DEMO/"tech.json")
    # Reserve space for signal escape columns and both routing channels.
    tech.update(origin=[2400, 16384], row_sites=560)
    (root/"tech.json").write_text(json.dumps(tech, indent=2) + "\n", encoding="utf8")
    assets = dict(rtl=rtl, tech="tech.json", map="map.json", library="cells.gds")
    timing = dict(library="demo.json", library_sha256=digest(root/"demo.json"),
                  sdc=sdc, sdc_sha256=digest(root/sdc))
    project = dict(schema="siliconforge.rtl-project.v1", **assets, timing=timing,
                   sha256={name: digest(root/name) for name in assets.values()})
    path = root/"project.json"
    path.write_text(json.dumps(project, indent=2) + "\n", encoding="utf8")
    return path


def check_paths(exe, db, status, timing):
    routed = read(db/"r4"/"index.json")["objects"]
    expected_endpoints = {"counter32":64, "alu8":8, "select4":5}[timing["top"]]
    for mode in ("setup", "hold"):
        node = invoke(exe, "db", "query", db, "timing:" + mode, "5")
        row = timing[mode]
        path = row["critical_path"]
        ids = [step["id"] for step in path]
        require(node["id"] == "timing:" + mode and node["revision"] == 5
                and node["head"] == status["head"] and not node["truncated"]
                and node["stage"] == "sta" and node["geometry_source"] == "timing_report"
                and node["links"] == ids and node["endpoint"] == row["endpoint"] == ids[-1],
                f"broken {mode} object link")
        require(row["endpoints"] == expected_endpoints and ids[0].startswith("port:")
                and len(ids) >= 3 and all(v in routed for v in ids)
                and all(routed[v]["kind"] == "pin" and len(routed[v]["at"]) == 2
                        for v in ids[1:-1]), f"missing physical {mode} vertex")
        for item, before in zip(path[1:], path[:-1]):
            require(abs(item["arrival_ns"] - before["arrival_ns"] - item["increment_ns"]) < 1e-9,
                    f"bad {mode} arrival propagation")
        slack = row["required_ns"] - row["arrival_ns"]
        if mode == "hold":
            slack = -slack
        require(abs(row["arrival_ns"] - path[-1]["arrival_ns"]) < 1e-9
                and abs(row["wns_ns"] - slack) < 1e-9
                and abs(node["wns_ns"] - slack) < 1e-9
                and row["violations"] == 0 and row["tns_ns"] == 0 and slack >= 0,
                f"inconsistent {mode} result")
    # The routed predecessor cannot expose later timing evidence.
    invoke(exe, "db", "query", db, "timing:setup", "4", reject=True)


def check_select4(synth):
    """Re-evaluate actual mapped pins against the two output functions."""
    require(synth["outputs"] == ["y0","y1","y2","y3","equal"], "wrong output order")
    for vector in range(512):
        a, b, sel = vector & 15, (vector >> 4) & 15, vector >> 8
        nets = {f"{name}{i}": (value >> i) & 1
                for name, value in (("a",a), ("b",b)) for i in range(4)}
        nets["sel"] = sel
        for inst in synth["instances"]:
            p = inst["pins"]
            lhs = nets[p["A"]]
            if inst["master"] == "INV_X1":
                result = 1 - lhs
            else:
                rhs = nets[p["B"]]
                result = {"AND2_X1":lhs & rhs, "XOR2_X1":lhs ^ rhs}[inst["master"]]
            require(p["Y"] not in nets, "multiple drivers")
            nets[p["Y"]] = result
        actual = sum(nets[f"y{i}"] << i for i in range(4))
        require(actual == ((a + b) & 15 if sel else a ^ b)
                and nets["equal"] == (a == b), f"select4 mismatch on {vector}")


def exercise(exe, directory, top):
    project = prepare(directory, top)
    run = directory/"run"
    build, db = run/"build", run/"db"
    result = invoke(exe, "db", "build", project, run)
    status = invoke(exe, "db", "status", db)
    stages = ["init", "synth", "place", "route", "stream", "sta"]
    require(status["revision"] == 5 and status["stage"] == "sta" and status["next"] == "verify"
            and [r["stage"] for r in status["history"]] == stages and status["timing_enabled"]
            and status["top"] == result["top"] == top and status["release_allowed"] is False
            and status["verification"] == {"drc": "NOT_RUN", "lvs": "NOT_RUN", "erc": "NOT_RUN"},
            f"unexpected {top} handoff")
    proof = result["functional"]
    if top == "counter32":
        require(proof["method"] == "symbolic_counter_and_directed_transitions"
                and proof["symbolic_transitions"] == 2**33 and proof["transitions"] == 248
                and result["counts"]["active"] == 127, "counter proof or gate count changed")
    elif top == "select4":
        require(proof["method"] == "exhaustive_mapped_combinational"
                and proof["transitions"] == 512, "incomplete multi-output coverage")
        check_select4(read(build/"synth.json"))
    else:
        require(proof["method"] == "exhaustive_mapped_combinational"
                and proof["transitions"] == 2**18 and result["counts"]["active"] == 109,
                "incomplete ALU coverage")
    require(proof["status"] == "PASS", "unverified logic")
    timing = read(build/"timing.json")
    require(digest(build/"timing.json") == digest(db/"r5"/"timing.json")
            and status["timing"] == result["timing"]
            and timing["schema"] == "siliconforge.sta.v1" and timing["top"] == top
            and timing["status"] == "PASS" and timing["corner"] == "DEMO_SYNTHETIC"
            and timing["estimated"] and timing["synthetic"] and timing["release_allowed"] is False
            and timing["clock"] == ("clk" if top == "counter32" else "virtual")
            and timing["period_ns"] == 2.0 and timing["timed_nets"] == result["signals"],
            f"unexpected {top} timing scope")
    binding = timing["binding"]
    require(binding == result["timing"]["binding"] and binding["stage"] == "pre_fill_routing"
            and binding["stream_head"] == digest(db/"r4"/"manifest.json")
            and binding["project_sha256"] == digest(project)
            and binding["layout_sha256"] == digest(build/"layout.gds") == result["layout_sha256"]
            and binding["mapped_sha256"] == digest(build/"mapped.v") == result["mapped_sha256"]
            and binding["library_sha256"] == digest(directory/"demo.json")
            and binding["sdc_sha256"] == digest(directory/(top + ".sdc")),
            f"unbound {top} timing evidence")
    check_paths(exe, db, status, timing)
    print(f"PASS {top}  {result['counts']['active']} gates  "
          f"setup WNS {timing['setup']['wns_ns']:.6f} ns  hold WNS {timing['hold']['wns_ns']:.6f} ns")
    return result


def check_constraints(exe, result):
    # Isolate negative cases from the two reusable examples.
    with tempfile.TemporaryDirectory(prefix="sf-sdc-") as tmp:
        base = Path(tmp)
        project = prepare(base/"fixture", "alu8")
        sdc = project.parent/"alu8.sdc"
        legacy = subprocess.run([exe, "compile", project, base/"untimed"],
                                capture_output=True, timeout=90)
        require(legacy.returncode != 0 and json.loads(legacy.stderr)["error"] == "Fabric"
                and b"db build" in legacy.stderr, "expected feedback on timed projects")
        require(not (base/"untimed").exists(), "legacy compile silently dropped timing")
        altered = sdc.read_bytes().replace(b"-period 2.000", b"-period 0.500")
        require(altered != sdc.read_bytes(), "period not found")
        sdc.write_bytes(altered)
        invoke(exe, "db", "init", project, base/"untrusted", reject=True)
        require(not (base/"untrusted/r0").exists(), "changed SDC was published")
        # Correctly pinning the tighter clock must change slack, never the layout.
        revised = read(project)
        revised["timing"]["sdc_sha256"] = digest(sdc)
        project.write_text(json.dumps(revised), encoding="utf8")
        tight = invoke(exe, "db", "build", project, base/"tight")
        report = tight["timing"]
        require(tight["layout_sha256"] == result["layout_sha256"]
                and tight["mapped_sha256"] == result["mapped_sha256"]
                and report["status"] == "FAIL" and report["setup"]["violations"] > 0
                and abs(report["setup"]["wns_ns"] - result["timing"]["setup"]["wns_ns"] + 1.5) < 1e-9,
                "tighter clock did not produce the expected negative slack")
        db = base/"tight/db"
        (db/"r0/constraints.sdc").write_bytes(altered + b"\n")
        invoke(exe, "db", "status", db, reject=True)


def test(exe, root):
    results = {top: exercise(exe, root/top, top) for top in TOPS}
    check_constraints(exe, results["alu8"])
    print("PASS public RTL to GDS, synthetic estimated STA, historical paths, "
          "tight-clock failure and SDC tampering. DRC/LVS/ERC not run.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=DEFAULT)
    parser.add_argument("--out", type=Path, help="Keep all projects and builds in a new directory")
    args = parser.parse_args()
    binary = args.cli.resolve(strict=True)
    if args.out is None:
        with tempfile.TemporaryDirectory(prefix="sf-rtl-") as tmp:
            test(binary, Path(tmp))
    else:
        args.out.mkdir()
        test(binary, args.out)
        print("Projects and results:", args.out.resolve())
