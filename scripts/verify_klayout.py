"""Independent local, hierarchical, and record-level checks for the public fixtures."""
from collections import Counter
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / ".local" / "klayout"))
import klayout.db as db

EXE = ROOT / "target" / "debug" / ("siliconforge.exe" if sys.platform == "win32" else "siliconforge")
if not EXE.is_file():
    EXE = ROOT / EXE.name
# Top name, bbox and expected hierarchical occurrences by primitive.
CASES = {
    "array-core": ("ARRAY_CORE", [-800, 0, 14000, 9600], [807, 0, 17, 6]),
    "tagged": ("PINS", [-80, -200, 830, 160], [5, 5, 5, 5]),
    "pair": ("TOP", [-2000, 0, 3200, 800], [3, 0, 0, 0]),
    "matrix": ("CHIP", [-3482, -500, 6590, 14100], [54, 108, 216, 55]),
    "angles": ("ANGLES", [-3400, -1820, 2820, 1600], [0, 8, 8, 8]),
}
KINDS = ("rectangle", "polygon", "path", "text")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def cli(*args):
    return json.loads(subprocess.check_output([EXE, *args]))


def read(path):
    layout = db.Layout()
    layout.read(str(path))
    return layout


def records(path):
    """Compare whole element payloads including otherwise normalized REAL8 fields."""
    raw = path.read_bytes()
    pos = 0
    cell = b""
    result = Counter()
    element = None
    while pos < len(raw):
        size, tag = struct.unpack_from(">HH", raw, pos)
        require(4 <= size <= len(raw)-pos and size % 2 == 0, "bad record")
        data = raw[pos+4:pos+size]
        if tag == 0x0606:
            cell = data
            result[(cell, dates)] += 1
        elif tag == 0x0502:
            dates = data
        elif tag in (0x0002, 0x0102, 0x0206, 0x0305):
            result[(tag, data)] += 1
        elif tag in (0x0800, 0x0900, 0x0a00, 0x0b00, 0x0c00):
            element = []
        if element is not None:
            if element and element[0][0] == 0x0800 and tag == 0x1003:
                # Normalize only vertex order and the duplicate closing vertex.
                pts = list(struct.iter_unpack(">ii", data))
                require(pts[0] == pts[-1], "open boundary")
                data = ring(pts[:-1])
            element.append((tag, data))
            if tag == 0x1100:
                result[(cell, tuple(element))] += 1
                element = None
        pos += size
    return result


def xy(point):
    return point.x, point.y


def bbox(box):
    return [box.left, box.bottom, box.right, box.top]


def ring(vertices):
    vertices = list(map(tuple, vertices))
    return min(tuple(seq[i:] + seq[:i]) for seq in (vertices, vertices[::-1])
               for i in range(len(seq)))


def kl_shape(layer, shape):
    if shape.is_box():
        return ("rectangle", layer, tuple(bbox(shape.box)))
    if shape.is_polygon():
        return ("polygon", layer, ring(map(xy, shape.polygon.each_point_hull())))
    if shape.is_path():
        p = shape.path
        return ("path", layer, tuple(map(xy, p.each_point())), p.width, p.bgn_ext, p.end_ext, p.round)
    if shape.is_text():
        t = shape.text
        return ("text", layer, t.string, xy(t.trans.disp), t.trans.angle*90, t.trans.is_mirror(),
                int(t.halign), int(t.valign), t.size)
    raise ValueError(f"unclassified shape {shape}")


def kl_instance(inst):
    tr = inst.cplx_trans
    pitches = ()
    if inst.is_regular_array():
        pitches = tuple(sorted(((inst.na, xy(inst.a)), (inst.nb, xy(inst.b)))))
    return ("instance", inst.cell.name, xy(tr.disp), round(tr.angle % 360, 9),
            tr.is_mirror(), round(tr.mag, 12), pitches)


def attrs(obj):
    return tuple(sorted(map(tuple, obj["properties"])))


def sf_inventory(details, dbu):
    objects = Counter()
    for r in details["rectangles"]:
        objects[("rectangle", tuple(r["layer"]), tuple(sum(r["corners"], [])), attrs(r))] += 1
    for p in details["polygons"]:
        objects[("polygon", tuple(p["layer"]), ring(p["vertices"]), attrs(p))] += 1
    for p in details["paths"]:
        width = abs(p["width"] or 0)
        kind = p["path_type"] or 0
        ext = p["extensions"] or ([width // 2] * 2 if kind in (1, 2) else [0, 0])
        objects[("path", tuple(p["layer"]), tuple(map(tuple, p["points"])), width,
                 *ext, kind == 1, attrs(p))] += 1
    for t in details["texts"]:
        tr = t["transform"]
        align = t["presentation"]
        h, v = (-1, -1) if align is None else (align & 3, (align >> 2) & 3)
        size = round(tr["scale"] / dbu) if tr["scale"] != 1 else 0
        objects[("text", tuple(t["layer"]), t["string"], tuple(t["origin"]),
                 tr["degrees"] % 360, tr["reflected"], h, v, size, attrs(t))] += 1
    for ref in details["instances"]:
        tr = ref["transform"]
        origin = tuple(ref["origin"])
        a = ref["array"]
        pitches = []
        if a:
            for count, endpoint in (("columns", "column_end"), ("rows", "row_end")):
                span = [b-x for x, b in zip(origin, a[endpoint])]
                require(all(d % a[count] == 0 for d in span), "fixture needs integer pitches")
                pitches.append((a[count], tuple(d // a[count] for d in span)))
        objects[("instance", ref["target"], origin, round(tr["degrees"] % 360, 9),
                 tr["reflected"], round(tr["scale"], 12), tuple(sorted(pitches)), attrs(ref))] += 1
    return objects

def layers(layout):
    return {(layout.get_info(i).layer, layout.get_info(i).datatype): i
            for i in layout.layer_indexes()}


def inventory(cell, layer_map):
    objs = Counter((*kl_instance(i),tuple(sorted(i.properties().items()))) for i in cell.each_inst())
    for layer, index in layer_map.items():
        objs.update((*kl_shape(layer, s),tuple(sorted(s.properties().items()))) for s in cell.shapes(index).each())
    return objs


def hierarchical_counts(cell, layer_map):
    counts = Counter()
    for layer, index in layer_map.items():
        it = cell.begin_shapes_rec(index)
        while not it.at_end():
            counts[kl_shape(layer, it.shape())[0]] += 1
            it.next()
    return [counts[k] for k in KINDS]


def verify(name, copy):
    source = ROOT / "examples" / f"{name}.gds"
    expected_top, expected_bbox, expected_counts = CASES[name]
    summary = cli("inspect", source)
    detail = cli("inspect", "--details", source)
    exported = cli("roundtrip", source, copy)
    require(summary == cli("inspect", copy), f"{name} CLI summaries differ")
    require(detail == cli("inspect", "--details", copy), f"{name} detailed snapshots differ")
    require(records(source) == records(copy), f"{name} GDS fields differ")
    left, right = read(source), read(copy)
    la, lb = layers(left), layers(right)
    require(left.dbu == right.dbu == 0.001 and summary["dbu_m"] == 1e-9, "DBU mismatch")
    require(la.keys() == lb.keys() == set(map(tuple, summary["layers"])), "layer mismatch")
    require(left.top_cell().name == right.top_cell().name == expected_top, "top mismatch")
    require(bbox(left.top_cell().bbox()) == expected_bbox, "unexpected top bbox")
    require({c.name for c in left.each_cell()} == {c.name for c in right.each_cell()}
            == {c["name"] for c in detail["cells"]}, "cell names")
    xor = {}
    cells = {}
    text_layers = {tuple(t["layer"]) for c in detail["cells"] for t in c["details"]["texts"]}
    geom_layers = {tuple(o["layer"]) for c in detail["cells"]
                   for kind in ("rectangles", "polygons", "paths") for o in c["details"][kind]}
    require(geom_layers | text_layers == set(la), "unclassified layer")
    for c in detail["cells"]:
        key = c["name"]
        lhs, rhs = left.cell(key), right.cell(key)
        original, rewritten = inventory(lhs, la), inventory(rhs, lb)
        require(original == rewritten, f"{key}: KLayout inventory changed")
        parsed = sf_inventory(c["details"], left.dbu)
        require(original == parsed, f"{key}: KLayout only {original-parsed}, Rust only {parsed-original}")
        require(bbox(lhs.bbox()) == c["bbox_dbu"] == bbox(rhs.bbox()), f"{key}: bbox")
        require(c["top"] == (key == expected_top), f"{key}: top flag")
        counts = hierarchical_counts(lhs, la)
        require(counts == hierarchical_counts(rhs, lb)
                == [c[k+"_occurrences"] for k in KINDS], f"{key}: recursive counts")
        if key == expected_top:
            require(counts == expected_counts, f"{key}: unexpected test coverage")
        require([c["local_"+k+"s"] for k in KINDS] ==
                [len(c["details"][k+"s"]) for k in KINDS], f"{key}: local counts")
        refs = list(lhs.each_inst())
        require(c["local_instances"] == len(refs) and
                c["local_arrays"] == sum(i.is_regular_array() for i in refs) and
                c["local_placements"] == sum(max(1, i.na*i.nb) for i in refs),
                f"{key}: array count")
        property_count = sum(len(obj[-1])*n for obj,n in original.items())
        if name == "tagged":
            require(property_count == {"MARK": 5, "PINS": 2}[key], "missing fixture properties")
        cells[key] = {"properties_checked": property_count, "bbox_dbu": c["bbox_dbu"], "bbox_estimated": c["bbox_estimated"],
                      "occurrences": dict(zip(KINDS, counts)),
                      "instances": c["details"]["instances"], "texts": c["details"]["texts"],
                      "path_types": [p["path_type"] for p in c["details"]["paths"]],
                      "local_objects_checked": sum(original.values())}
        for layer in sorted(geom_layers):
            a = db.Region(lhs.begin_shapes_rec(la[layer]))
            b = db.Region(rhs.begin_shapes_rec(lb[layer]))
            diff = a ^ b
            group = f"{key} {layer[0]}/{layer[1]}"
            require(diff.is_empty(), f"nonempty XOR on {group}")
            xor[group] = {"input_area_dbu2": a.area(), "xor_area_dbu2": diff.area()}
    return {
        "input_sha256": hashlib.sha256(source.read_bytes()).hexdigest(),
        "output_sha256": hashlib.sha256(copy.read_bytes()).hexdigest(),
        "roundtrip": exported,
        "dbu_um": left.dbu,
        "gds_fields_equal_after_normalization": True,
        "top": expected_top,
        "cells": cells,
        "geometry": xor,
        "version": summary["tool_version"],
        "verification": summary["verification"],
    }


def verify_edit(tmp):
    source = ROOT / "examples" / "tagged.gds"
    out = tmp / "edited.gds"
    cli("add-box", source, out, "MARK", "44", "8", "-10", "-15", "50", "65")
    before = read(source)
    after = read(out)
    layer = after.find_layer(44, 8)
    require(layer is not None, "new layer")
    require(after.cell("MARK").shapes(layer).size() == 1, "local edit count")
    box = after.cell("MARK").shapes(layer).each().__next__().box
    require(box == db.Box(-10, -15, 50, 65), "edit coordinates")
    require(hierarchical_counts(after.top_cell(), {(44,8):layer}) == [5,0,0,0],
            "edits should propagate across the array and instance")
    for name in ("PINS", "MARK"):
        a = inventory(before.cell(name), layers(before))
        b = inventory(after.cell(name), {k:v for k,v in layers(after).items() if k!=(44,8)})
        require(a==b, f"{name}: existing objects changed during edit")
    return {"layer": [44,8], "local_rectangles": 1, "hierarchical_rectangles": 5,
            "original_objects_preserved": True}


def run():
    with tempfile.TemporaryDirectory() as tmp:
        results = {name: verify(name, Path(tmp)/f"{name}.gds") for name in CASES}
        edited = verify_edit(Path(tmp))
    return {"reference": f"klayout.db {db.__version__}", "fixtures": results, "edit": edited}


if __name__ == "__main__":
    print(json.dumps(run(), indent=2, sort_keys=True))
