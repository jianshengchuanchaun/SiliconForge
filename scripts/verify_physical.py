"""Independent GDS signal connectivity check for the public tiny example.

Usage: python -B scripts/verify_physical.py ROUTED_DIR [--gds-file PATH]
Exit 0 for agreement, 1 for differences, 2 for invalid/unsupported input.
No router database, route report, device extraction or foundry rules are used.
"""
import argparse
from collections import defaultdict
import hashlib
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
EXAMPLE = ROOT / "examples" / "physical"
sys.path.insert(0, str(ROOT / ".local" / "klayout"))
try:
    import klayout.db as db
except ImportError as exc:
    print(json.dumps({"status": "ERROR", "error": f"Requires klayout.db: {exc}"}))
    sys.exit(2)


def require(ok, message):
    if not ok:
        raise ValueError(message)


def parse_def(text):
    """Only the placed, signal-only DEF syntax emitted for tiny is accepted."""
    def field(pattern):
        matches = re.findall(pattern, text, re.MULTILINE)
        require(len(matches) == 1, f"Missing or ambiguous DEF field {pattern}")
        return matches[0]

    def section(name, pattern):
        count, body = field(rf"^{name}\s+(\d+)\s*;([\s\S]*?)^END {name}\s*$")
        records = body.strip().split(";")
        require(len(records) == int(count) + 1 and not records[-1] and int(count) > 0,
                f"Wrong DEF {name} count")
        seen = set()
        for record in records[:-1]:
            match = re.fullmatch(pattern, " ".join(record.split()))
            require(match is not None, f"Unsupported DEF {name} record: {record.strip()}")
            require(match[1] not in seen, f"Duplicate DEF {name} entry {match[1]}")
            seen.add(match[1])
            yield match.groups()

    require(field(r"^DESIGN (\w+) ;$") == "tiny", "Expected the public tiny design")
    require(text.rstrip().endswith("END DESIGN"), "Incomplete DEF design")
    units = int(field(r"^UNITS DISTANCE MICRONS (\d+) ;$"))
    x, y = field(r"^DIEAREA \( 0 0 \) \( (\d+) (\d+) \) ;$")
    die = db.Box(0, 0, int(x), int(y))
    instances, ports, nets, owner = {}, {}, {}, {}
    for name, master, x, y, orient in section(
            "COMPONENTS", r"- (\w+) (\w+) \+ PLACED \( (\d+) (\d+) \) (N|FS)"):
        require(name != "PIN", "Reserved DEF instance name")
        instances[name] = (master, int(x), int(y), orient)
    for pin, net, l, b, r, t, x, y in section(
            "PINS", r"- (\w+) \+ NET (\w+) \+ DIRECTION (?:INPUT|OUTPUT) \+ USE SIGNAL "
            r"\+ LAYER M1 \( (-?\d+) (-?\d+) \) \( (-?\d+) (-?\d+) \) "
            r"\+ FIXED \( (\d+) (\d+) \) N"):
        x, y = int(x), int(y)
        require(int(l) < int(r) and int(b) < int(t), f"Invalid port shape {pin}")
        ports["PIN/" + pin] = (net, db.Box(x + int(l), y + int(b), x + int(r), y + int(t)))
    for net, pins in section("NETS", r"- (\w+) ((?:\( \w+ \w+ \) ){2,})\+ USE SIGNAL"):
        nets[net] = []
        for inst, pin in re.findall(r"\( (\w+) (\w+) \)", pins):
            key = f"{inst}/{pin}"
            require(inst in instances or key in ports, f"Unknown DEF terminal {key}")
            require(key not in owner, f"Repeated DEF terminal {key}")
            owner[key] = net
            nets[net].append(key)
    for key, (net, _) in ports.items():
        require(owner.get(key) == net, f"DEF port/net mismatch at {key}")
    return units, die, instances, ports, nets, owner


def terminals(top, pin_layer, m1, expected, ports, errors):
    """Use actual SREF properties, placement transforms and text locations."""
    labels = {}

    def read_labels(cell, prefix, transform):
        for s in cell.shapes(pin_layer).each():
            require(s.is_text(), "Non-text shape on the pin label layer")
            key = f"{prefix}/{s.text.string}"
            point = db.Point(s.text.x, s.text.y)
            if key in labels:
                errors.append(f"Repeated GDS terminal {key}")
                continue
            if prefix != "PIN" and not any(
                    p.is_box() and p.box.contains(point) for p in cell.shapes(m1).each()):
                errors.append(f"Label without master M1 access: {key}")
            labels[key] = transform * point

    read_labels(top, "PIN", db.Trans())
    for key, (_, rect) in ports.items():
        if key not in labels or labels[key] != rect.center():
            errors.append(f"Wrong or missing GDS port label at {key}")
        if not any(s.is_box() and s.box == rect for s in top.shapes(m1).each()):
            errors.append(f"Missing GDS port rectangle at {key}")

    seen = set()
    for ref in top.each_inst():
        require(not ref.is_complex() and not ref.is_regular_array()
                and ref.cell.is_leaf(), "Expected simple SREFs to leaf cells")
        name = ref.property(61)
        if name not in expected or name in seen:
            errors.append(f"Unknown or duplicate SREF property 61: {name}")
            continue
        seen.add(name)
        orient = "FS" if ref.trans.is_mirror() else "N"
        actual = (ref.cell.name, ref.bbox().left, ref.bbox().bottom, orient)
        if ref.trans.angle != 0 or actual != expected[name]:
            errors.append(f"Placement or master mismatch at {name}")
        read_labels(ref.cell, name, ref.trans)
    for name in sorted(expected.keys() - seen):
        errors.append(f"Missing GDS instance {name}")
    return labels


def extract(top, layers, rules):
    """Same-metal area/edge contact conducts. Corner-only contact is separate."""
    def region(layer):
        return db.Region(top.begin_shapes_rec(layers[layer]))

    metals = rules["metals"]
    polygons, regions, parent = {}, {}, {}
    for layer in metals:
        regions[layer] = region(layer).merged(True, 1)
        polygons[layer] = {f"{layer}.{i}": p for i, p in enumerate(regions[layer].each())}
        parent.update((node, node) for node in polygons[layer])

    def root(node):
        while node != parent[node]:
            parent[node] = parent[parent[node]]
            node = parent[node]
        return node

    via_errors, vias = [], []
    for i, cut_layer in enumerate(rules["cuts"]):
        cuts = region(cut_layer)
        if cuts.size() != cuts.merged().size():
            via_errors.append(f"{cut_layer}: overlapping or touching cuts")
        for cut in cuts.each():
            box, opening = cut.bbox(), db.Region(cut)
            if not cut.is_box() or box.width() != box.height() or box.width() != rules["cut_size"]:
                via_errors.append(f"{cut_layer} {box}: unexpected cut shape")
            pad = db.Region(box.enlarged(rules["enclosure"]))
            contacts = {}
            for layer in metals[i:i+2]:
                # Positive-area overlap is needed on each side of a real cut.
                hits = [node for node, p in polygons[layer].items()
                        if not (db.Region(p) & opening).is_empty()]
                if len(hits) != 1 or not (pad - regions[layer]).is_empty():
                    via_errors.append(f"{cut_layer} {box}: {layer} contact/enclosure, hits={hits}")
                contacts[layer] = hits
            vias.append({"cut": cut_layer, "bbox_dbu": str(box), "contacts": contacts})
            lower, upper = contacts.values()
            for bottom in lower:
                for upper_node in upper:
                    parent[root(upper_node)] = root(bottom)
    return polygons, {node: root(node) for node in parent}, vias, via_errors


def verify(report, gds_file, def_file):
    mapping = json.loads((EXAMPLE / "stream.json").read_text(encoding="utf8"))
    rules = json.loads((EXAMPLE / "route.json").read_text(encoding="utf8"))
    gds_data, def_data = gds_file.read_bytes(), def_file.read_bytes()
    report.update(gds_sha256=hashlib.sha256(gds_data).hexdigest(),
                  def_sha256=hashlib.sha256(def_data).hexdigest())
    require(gds_data.startswith(b"\x00\x06\x00\x02"), "Expected a GDSII HEADER record")
    require(rules["metals"] == ["M1", "M2", "M3"] and rules["cuts"] == ["V1", "V2"]
            and mapping["purpose"] == "demo", "Expected the public tiny layer stack")
    units, die, instances, ports, nets, owner = parse_def(
        def_data.decode("utf-8-sig").replace("\r\n", "\n"))
    layout = db.Layout()
    layout.read_bytes(gds_data)
    top = layout.top_cell()
    require(top is not None and top.name == "tiny", "Expected one tiny GDS top")
    require(units == rules["dbu_per_micron"] and abs(layout.dbu * units - 1) < 1e-12,
            "GDS/DEF/example unit mismatch")
    layers = {name: layout.layer(*pair) for name, pair in mapping["layers"].items()}
    pin_layer = layout.layer(*mapping["pin_text"])
    errors = []
    if not die.contains(top.bbox().p1) or not die.contains(top.bbox().p2):
        errors.append("Geometry outside DEF die")
    labels = terminals(top, pin_layer, layers["M1"], instances, ports, errors)
    polygons, components, vias, via_errors = extract(top, layers, rules)
    assigned, net_names = {}, defaultdict(set)
    for key, point in labels.items():
        if key not in owner:
            errors.append(f"Unexpected GDS label {key}")
            continue
        hits = [node for node, p in polygons["M1"].items() if p.inside(point)]
        if len(hits) != 1:
            errors.append(f"{key} at {point} touches {len(hits)} M1 components")
            continue
        component = components[hits[0]]
        assigned[key] = component
        net_names[component].add(owner[key])

    per_net, opens = {}, []
    for net, pins in nets.items():
        links = {pin: assigned.get(pin) for pin in pins}
        per_net[net] = links
        if None in links.values() or len(set(links.values())) != 1:
            opens.append(net)
    shorts = [{"component": c, "nets": sorted(names)}
              for c, names in sorted(net_names.items()) if len(names) > 1]
    floating = sorted(set(components.values()) - net_names.keys())
    missing = sorted(owner.keys() - labels.keys())
    ok = not any((opens, shorts, missing, floating, via_errors, errors))
    report.update(status="PASS" if ok else "FAIL", top=top.name, dbu_per_micron=units,
                  instances=top.child_instances(), ports=len(ports), nets=len(nets),
                  def_terminals=len(owner), gds_labels=len(labels), mapped_terminals=len(assigned),
                  merged_metal_polygons={name: len(ps) for name, ps in polygons.items()},
                  via_count=len(vias), components=len(set(components.values())),
                  opens=opens, shorts=shorts, missing_labels=missing, floating_components=floating,
                  via_errors=via_errors, errors=errors, terminal_components=per_net,
                  via_connections=vias)
    return 0 if ok else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("routed_dir", type=Path)
    parser.add_argument("--gds-file", type=Path)
    args = parser.parse_args()
    report = dict(scope="tiny_signal_connectivity_gds_vs_def", klayout=db.__version__,
                  drc="NOT_RUN", lvs="NOT_RUN", release_allowed=False)
    try:
        code = verify(report, args.gds_file or args.routed_dir / "layout.gds",
                      args.routed_dir / "placed.def")
    except (OSError, ValueError, RuntimeError, OverflowError, KeyError) as exc:
        report.update(status="ERROR", error=str(exc))
        code = 2
    print(json.dumps(report, indent=2))
    return code


if __name__ == "__main__":
    sys.exit(main())
