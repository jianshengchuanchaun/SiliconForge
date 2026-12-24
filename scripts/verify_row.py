"""Offline CLI regression for a synthetic 64-site row. No PDK or EDA server needed."""
import argparse
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
EXAMPLE = ROOT / "examples" / "physical"
BINARY = "siliconforge.exe" if sys.platform == "win32" else "siliconforge"
DEFAULT = ROOT / BINARY if (ROOT / BINARY).is_file() else ROOT / "target/debug" / BINARY


def fingerprint(path):
    return sha256(path.read_bytes()).hexdigest()


def require(condition, reason):
    if not condition:
        raise AssertionError(reason)


def verify_stream(report, source, result):
    masters = {c["name"]: c["details"] for c in source["cells"]}
    cells = {c["name"]: c["details"] for c in result["cells"]}
    top_name = report["top"]
    require([c["name"] for c in result["cells"] if c["top"]] == [top_name], "wrong top")
    top = cells.pop(top_name)
    require(cells.keys() == {i["master"] for i in report["instances"]}, "unused or missing master")
    require(all(detail == masters[key] for key, detail in cells.items()), "master geometry changed")
    require(len(top["instances"]) == 15, "missing GDS references")

    x = 512
    pins = {}
    for spec, ref in zip(report["instances"], top["instances"]):
        name = spec["name"]
        require(spec["x"] == x and spec["y"] == 512 and spec["orient"] == "FS", "bad site")
        require(ref["target"] == spec["master"] and ref["properties"] == [[61, name]], "bad SREF")
        require(ref["origin"] == [x, 1792] and ref["array"] is None and
                ref["transform"] == {"reflected": True, "degrees": 0, "scale": 1}, "wrong FS transform")
        for text in cells[ref["target"]]["texts"]:
            u, v = text["origin"]
            pins[name, text["string"]] = (x + u, 1792 - v)
        require(pins[name, "VDD"][1] == 512 and pins[name, "VSS"][1] == 1792, "supply swap")
        x += spec["width"]
    require(x == 8704, "row extent changed")

    rectangles = [(item["layer"], item["corners"][0] + item["corners"][1])
                  for item in top["rectangles"]]
    require(rectangles == [(item["layer"], item["rect"]) for item in report["boxes"]],
            "planned and actual rectangles differ")
    require([(t["layer"], t["origin"], t["string"]) for t in top["texts"]] ==
            [(t["layer"], t["at"], t["text"]) for t in report["labels"]], "unexpected GDS labels")
    layers = Counter(tuple(layer) for layer, _ in rectangles)
    require(layers == {(40, 0): 11, (41, 0): 4, (42, 0): 2, (70, 0): 32}, "array or metal count")
    for y in (512, 1792):
        require(([40, 0], [512, y - 64, 8704, y + 64]) in rectangles, "incomplete supply band")
    labels = {text["string"]: text["origin"] for text in top["texts"] if text["layer"] == [40, 3]}
    require(labels == {"VDD": [4608, 512], "VSS": [4608, 1792],
                       "IN": [96, 1152], "OUT": [9120, 1152]}, "wrong supply or signal port")

    # Explicit wires connect adjacent buffer pin centers in this example only.
    drivers = [labels["IN"]] + [pins[f"U{i}", "Y"] for i in range(6)]
    sinks = [pins[f"U{i}", "A"] for i in range(6)] + [labels["OUT"]]
    for (x1, y1), (x2, y2) in zip(drivers, sinks):
        require(x1 < x2 and y1 == y2 and ([40, 0], [x1, y1 - 32, x2, y2 + 32]) in rectangles,
                "wire no longer meets the expected transformed pins")


def test(exe, root):
    def invoke(*args, reject=False):
        cp = subprocess.run([exe, *args], input=b"", capture_output=True, timeout=90)
        require((cp.returncode != 0) == reject, (args, cp.stderr[:400]))
        reply = json.loads(cp.stderr if reject else cp.stdout)
        if reject:
            require(reply.get("error") == "Row", "expected structured row rejection")
        return reply

    db = root / "公开单元 row"
    db.mkdir()
    plan, library = db / "row.json", db / "row-cells.gds"
    for path in (plan, library):
        shutil.copyfile(EXAMPLE / path.name, path)
    original = plan.read_bytes()
    source = json.loads(original)
    require(fingerprint(library) == source["library_sha256"], "fixture hash mismatch")
    preview = invoke("row-plan", plan)
    require(preview["stage"] == "planned" and not preview["library_verified"], "invalid preview")
    require(preview["gaps"] == [] and preview["counts"] ==
            {"active": 6, "tap": 3, "endcap_left": 1, "endcap_right": 1, "filler": 4},
            "wrong row occupancy")
    require([i["x"] for i in preview["instances"] if i["role"] == "tap"] ==
            [2304, 4864, 7424], "tap locations")
    require([i["width"] for i in preview["instances"] if i["role"] == "filler"] ==
            [640, 640, 256, 256], "wrong filler choice")
    out = db / "row.gds"
    cmd = ("row-assemble", plan, library)
    result = invoke(*cmd, out)
    for key in ("instances", "boxes", "labels", "gaps", "plan_sha256", "counts"):
        require(result[key] == preview[key], f"preview mismatch: {key}")
    require(result["stage"] == "assembled" and result["library_verified"]
            and result["layout_sha256"] == fingerprint(out)
            and result["plan_sha256"] == fingerprint(plan)
            and result["library_sha256"] == fingerprint(library), "unbound stream")
    require(result["verification"] == {"drc": "NOT_RUN", "lvs": "NOT_RUN"}
            and result["release_allowed"] is False, "unexpected signoff claim")
    verify_stream(result, invoke("inspect", "--details", library), invoke("inspect", "--details", out))

    repeat = db / "repeat.gds"
    require(invoke(*cmd, repeat) == result and out.read_bytes() == repeat.read_bytes(),
            "non-deterministic output")
    for existing in (out, plan, library):
        before = fingerprint(existing)
        invoke(*cmd, existing, reject=True)
        require(fingerprint(existing) == before, "overwrote an existing file")

    bad = db / "rejected.gds"
    def mutate(edit, planning_error=True):
        value = json.loads(original)
        edit(value)
        plan.write_text(json.dumps(value), encoding="utf8")
        if planning_error:
            invoke("row-plan", plan, reject=True)
        invoke(*cmd, bad, reject=True)
        require(not bad.exists(), "published a rejected layout")

    mutate(lambda p: p.update(extra_field=True))
    mutate(lambda p: p["tap"].update(pitch=128))
    mutate(lambda p: p["cells"][0].update(x=2304))
    mutate(lambda p: p["cells"][1].update(name="U0"))
    mutate(lambda p: p.update(fillers=["DEMO_SPACE_5"]))
    mutate(lambda p: p["ports"][0].update(at=[400, 200]))
    mutate(lambda p: p["density"][0].update(min_tiles=33))
    mutate(lambda p: p.update(dbu_per_micron=2048), False)
    mutate(lambda p: p["rails"][0].update(net="NO_LABEL"), False)
    mutate(lambda p: p["rails"][0].update(y=[1215, 1344]), False)
    mutate(lambda p: p.update(library_sha256="0" * 64), False)
    plan.write_bytes(original)
    require(fingerprint(library) == source["library_sha256"] and fingerprint(out) == result["layout_sha256"],
            "input library or successful output changed")
    print("PASS synthetic row: 64 sites, 6 buffers, 2 endcaps, 3 taps, 4 fillers, "
          "49 rectangles, 5 labels. Placement, hierarchy, mirrored rails, pins, arrays, "
          "hashes, rejected plans and exclusive output verified. DRC/LVS not run.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=DEFAULT)
    with tempfile.TemporaryDirectory(prefix="sf-row-") as tmp:
        test(parser.parse_args().cli.resolve(strict=True), Path(tmp))
