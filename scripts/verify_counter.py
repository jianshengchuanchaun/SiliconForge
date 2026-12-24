"""Offline regression of the synthetic counter. Uses Python's standard library and SiliconForge."""
import argparse
from collections import Counter, defaultdict
from hashlib import sha256
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
DEMO = ROOT / "examples/counter"
BINARY = "siliconforge.exe" if sys.platform == "win32" else "siliconforge"
DEFAULT = ROOT / BINARY if (ROOT / BINARY).is_file() else ROOT / "target/debug" / BINARY


def require(ok, message):
    if not ok:
        raise AssertionError(message)


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def check_netlist(synth, verilog):
    """Simulate the named connections printed in mapped.v, independently of the Rust evaluator."""
    gates = {}
    for line in verilog.splitlines():
        if line.startswith(("module ", "  wire ", "endmodule")):
            continue
        master, name, contacts = line.split(maxsplit=2)
        pins = re.findall(r"\.(\w+)\((\w+)\)", contacts)
        require(name not in gates and len(dict(pins)) == len(pins), "duplicate instance or pin")
        gates[name] = (master, dict(pins))
    require(gates == {i["name"]: (i["master"], i["pins"]) for i in synth["instances"]},
            "mapped.v disagrees with synthesized connections")
    require(Counter(cell for cell, _ in gates.values()) ==
            {"INV_X1": 2, "AND2_X1": 14, "XOR2_X1": 7, "DFF_X1": 8}, "gate counts")
    registers = {p["Q"]: p for cell, p in gates.values() if cell == "DFF_X1"}
    require(set(registers) == {f"q{i}" for i in range(8)}
            and all(p["CK"] == "clk" for p in registers.values()), "wrong clock or state map")
    for state in range(256):
        for reset in (0, 1):
            nets = {f"q{i}": (state >> i) & 1 for i in range(8)}
            nets.update(clk=1, rst=reset)
            for master, p in gates.values():
                if master == "DFF_X1":
                    continue
                require(p["Y"] not in nets, "duplicate logical driver")
                a = nets[p["A"]]
                if master == "INV_X1":
                    value = 1 - a
                elif master == "AND2_X1":
                    value = a & nets[p["B"]]
                else:
                    value = a ^ nets[p["B"]]
                nets[p["Y"]] = value
            actual = sum(nets[registers[f"q{i}"]["D"]] << i for i in range(8))
            require(actual == (0 if reset else (state + 1) % 256), f"bad state {state}, rst={reset}")
    return gates


def check_layout(tech, build, gates, library, layout):
    """Rebuild connectivity using the rectangle-only example and transformed text in GDS."""
    require([c["name"] for c in layout["cells"] if c["top"]] == [build["top"]], "top cell")
    source = {c["name"]: c["details"] for c in library["cells"]}
    cells = {c["name"]: c["details"] for c in layout["cells"]}
    top = cells.pop(build["top"])
    require(cells.keys() == {i["master"] for i in build["instances"]}
            and all(cells[name] == source[name] for name in cells), "master usage or geometry")
    require(all(not c["paths"] and not c["polygons"] and not c["instances"] for c in cells.values()),
            "expected flat rectangular public masters")
    require(not top["paths"] and not top["polygons"], "unexpected route geometry")
    metals = [tuple(p) for p in tech["metals"]]
    cuts = [tuple(p) for p in tech["vias"]]
    supplies = set(tech["supply"]) | set(tech["bodies"])
    labels = []
    shapes = defaultdict(list)
    parents = []

    def add(layer, rect):
        key = len(parents)
        if layer in metals or layer in cuts:
            parents.append(key)
            shapes[layer].append((key, rect))
            return key
        return None

    def find(i):
        while parents[i] != i:
            parents[i] = parents[parents[i]]
            i = parents[i]
        return i

    def join(i, j):
        parents[find(i)] = find(j)

    def points(layer, x, y):
        return {find(i) for i, (a, b, c, d) in shapes[layer] if a < x < c and b < y < d}

    def rectangle(r):
        return r["corners"][0] + r["corners"][1]

    rows = defaultdict(list)
    instances = build["instances"]
    require(len(top["instances"]) == len(instances), "wrong GDS reference count")
    require(Counter(i["name"] for i in instances if i["role"] == "active") == Counter(gates.keys()),
            "wrong logic instances")
    for rec, ref in zip(instances, top["instances"]):
        master, name = rec["master"], rec["name"]
        reflected = rec["orient"] == "FS"
        x, y = rec["x"], rec["y"]
        require(ref["array"] is None and ref["properties"] == [[61, name]]
                and ref["target"] == master and ref["origin"] == [x, y + reflected * tech["height"]]
                and ref["transform"] == {"reflected": reflected, "degrees": 0, "scale": 1},
                f"bad GDS placement for {name}")
        require(rec["width"] == tech["masters"][master]["width"], "unexpected master width")
        rows[y].append((x, rec["width"]))
        if name in gates:
            require(gates[name][0] == master, f"wrong mapped master for {name}")
        child = cells[master]
        local = gates[name][1] if name in gates else {}
        required = set(local) | set(tech["supply"])
        if rec["role"] == "tap":
            required.update(tech["bodies"])
        require(Counter(t["string"] for t in child["texts"]) == Counter(required),
                f"wrong master pins for {master}")
        ox, oy = ref["origin"]
        sign = -1 if reflected else 1
        for r in child["rectangles"]:
            x0, y0, x1, y1 = rectangle(r)
            a, b = sorted([oy + sign * y0, oy + sign * y1])
            add(tuple(r["layer"]), [ox + x0, a, ox + x1, b])
        for text in child["texts"]:
            pin = text["string"]
            u, v = text["origin"]
            labels.append((local.get(pin, pin), (text["layer"][0], 0), ox + u, oy + sign * v, name))
    require(len(rows) == tech["rows"] + 2, "missing core or boundary row")
    for y, row in rows.items():
        x = tech["origin"][0]
        for left, width in sorted(row):
            require(left == x, f"row gap or overlap at {x},{y}")
            x += width
        require(x == tech["origin"][0] + tech["site"] * tech["row_sites"], "wrong extent")
    require(Counter(t["string"] for t in top["texts"]) == Counter(set(build["ports"]) | supplies),
            "wrong top ports")
    for t in top["texts"]:
        labels.append((t["string"], (t["layer"][0], 0), *t["origin"], "top"))
    require(len(top["rectangles"]) == len(build["wires"]), "route count")
    routes = []
    for r, expected in zip(top["rectangles"], build["wires"]):
        require(r["layer"] == expected["layer"] and rectangle(r) == expected["rect"], "route mismatch")
        key = add(tuple(r["layer"]), rectangle(r))
        if expected["net"]:
            require(key is not None, "unknown routing layer")
            routes.append((key, expected["net"]))

    # Same-layer overlap or edge sharing. A corner alone is insufficient.
    for layer in metals:
        rects = sorted(shapes[layer], key=lambda item: item[1][0])
        for pos, (i, (x0, y0, x1, y1)) in enumerate(rects):
            for j, (a, b, c, d) in rects[pos + 1:]:
                if a > x1:
                    break
                dy = min(d, y1) - max(b, y0)
                if dy > 0 or (dy == 0 and a < x1):
                    join(i, j)
    for index, cut in enumerate(cuts):
        for i, (x0, y0, x1, y1) in shapes[cut]:
            for layer in metals[index:index+2]:
                contacts = {find(j) for j, (a, b, c, d) in shapes[layer]
                            if a <= x0 < x1 <= c and b <= y0 < y1 <= d}
                require(len(contacts) == 1, f"unsupported via on {layer} near {x0},{y0}")
                join(i, contacts.pop())
    nets, owners = {}, {}
    for net, layer, x, y, source_name in labels:
        hits = points(layer, x, y)
        require(len(hits) == 1, f"floating pin {source_name}/{net} at {x},{y}")
        node = hits.pop()
        require(nets.setdefault(net, node) == node, f"open on {net} at {x},{y}")
        require(owners.setdefault(node, net) == net, f"short on {net} at {x},{y}")
    require(len(nets) == 37 and len(owners) == 37, "wrong number of independent nets")
    for key, net in routes:
        require(nets[net] == find(key), f"mismatched conductor on {net}")
    require(all(find(i) in owners for i in range(len(parents))), "floating metal")


def test(exe, root):
    def invoke(*args, reject=None):
        proc = subprocess.run([exe, *args], input=b"", capture_output=True, timeout=90)
        require((proc.returncode != 0) == bool(reject), (args, proc.stderr[:400]))
        reply = json.loads(proc.stderr if reject else proc.stdout)
        if reject:
            require(reply.get("error") == reject, f"expected {reject} rejection")
        return reply

    db = root / "计数器 demo"
    db.mkdir()
    project = db / "project.json"
    shutil.copyfile(DEMO / project.name, project)
    original = json.loads(project.read_bytes())
    for name, sha in original["sha256"].items():
        require(Path(name).name == name and digest(DEMO / name) == sha, "fixture mismatch")
        shutil.copyfile(DEMO / name, db / name)
    rtl, mapping, tech, cells = (db / original[k] for k in ("rtl", "map", "tech", "library"))
    out = db / "compiled"
    synth = invoke("synth", rtl, mapping)
    require(synth["verification"]["transitions"] == 512 and synth["verification"]["status"] == "PASS"
            and synth["release_allowed"] is False, "bad transition proof")
    report = invoke("compile", project, out)
    build = json.loads((out / "build.json").read_bytes())
    require(all(build[k] == v for k, v in report.items()), "run report mismatch")
    require(json.loads((out / "result.json").read_bytes()) == report
            and json.loads((out / "synth.json").read_bytes()) == synth, "saved report mismatch")
    require(report["input_sha256"] == original["sha256"] and report["project_sha256"] == digest(project)
            and report["layout_sha256"] == digest(out / "layout.gds")
            and report["mapped_sha256"] == synth["mapped_sha256"] == digest(out / "mapped.v"),
            "disconnected file provenance")
    require(report["release_allowed"] is False and report["verification"] ==
            {"drc": "NOT_RUN", "lvs": "NOT_RUN", "erc": "NOT_RUN"}, "unexpected signoff")
    require(report["counts"]["active"] == 31 and report["counts"]["corner"] == 4
            and report["signals"] == 33 and report["geometry"]["trunk"] == 33, "physical counts")
    gates = check_netlist(synth, (out / "mapped.v").read_text(encoding="utf8"))
    check_layout(json.loads(tech.read_bytes()), build, gates, invoke("inspect", "--details", cells),
                 invoke("inspect", "--details", out / "layout.gds"))
    repeat = db / "repeat"
    require(invoke("compile", project, repeat) == report
            and digest(repeat / "layout.gds") == report["layout_sha256"], "unstable build")
    invoke("compile", project, out, reject="Fabric")
    rejected = db / "bad"

    def reject(path, data, pin=True):
        before = path.read_bytes()
        path.write_bytes(data)
        config = json.loads((DEMO / project.name).read_bytes())
        if pin:
            config["sha256"][path.name] = digest(path)
        project.write_bytes(json.dumps(config).encode())
        invoke("compile", project, rejected, reject="Fabric")
        require(not rejected.exists(), "published a rejected layout")
        path.write_bytes(before)
        shutil.copyfile(DEMO / project.name, project)

    reject(cells, cells.read_bytes() + b"\x00\x00", pin=False)
    bad_rtl = rtl.read_bytes().replace(b"posedge clk", b"posedge clk or posedge rst")
    reject(rtl, bad_rtl)
    async_file = db / "async.v"
    async_file.write_bytes(bad_rtl)
    invoke("synth", async_file, mapping, reject="Synthesis")
    bad_map = json.loads(mapping.read_bytes())
    bad_map["cells"]["DFF"]["pins"]["CLK"] = "Q"
    reject(mapping, json.dumps(bad_map).encode())
    bad_pin = json.loads(tech.read_bytes())
    pin = next(iter(bad_pin["masters"]["DFF_X1"]["pins"].values()))
    pin.update(level=2, column=pin["pin"][0] + 4)
    reject(tech, json.dumps(bad_pin).encode())
    for edit in ({"row_sites": 8}, {"library_sha256": "0" * 64}, {"dbu_per_micron": 1000},
                 {"supply": ["clk", "VSS"]}, {"outline": bad_pin["metals"][0]}):
        changed = json.loads(tech.read_bytes())
        changed.update(edit)
        reject(tech, json.dumps(changed).encode())
    require(digest(out / "layout.gds") == report["layout_sha256"]
            and all(digest(db / k) == v for k, v in original["sha256"].items()), "changed original")
    print("PASS synthetic counter, 512 transitions, 31 gates, 33 signals and 4 supply nets. "
          "Checked mapped Verilog, GDS hierarchy, mirrored pins, metal continuity, vias, "
          "reproducibility and invalid inputs. DRC/LVS/ERC not run.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=DEFAULT)
    with tempfile.TemporaryDirectory(prefix="sf-counter-") as tmp:
        test(parser.parse_args().cli.resolve(strict=True), Path(tmp))
