"""Build a three-corner synthetic regression input for the public demo fabric.
No foundry parameters or timing data are included.
"""
import argparse
from copy import deepcopy
from hashlib import sha256
import json
from pathlib import Path


def tables(node, factor):
    if isinstance(node, list):
        for item in node:
            tables(item, factor)
    elif isinstance(node, dict):
        if set(node) == {"x", "y", "values"}:
            node["values"] = [round(value * factor, 9) for value in node["values"]]
        else:
            for item in node.values():
                tables(item, factor)


def demo():
    examples = Path(__file__).resolve().parents[3] / "examples"
    tech = json.loads((examples / "counter/tech.json").read_bytes())
    model = json.loads((examples / "sta/demo.json").read_bytes())
    if model.get("synthetic") is not True:
        raise ValueError("This fixture requires the synthetic demo NLDM model")
    corners = []
    for label, factor in [("SLOW", 1.2), ("BASE", 1.0), ("FAST", 0.8)]:
        corner = deepcopy(model)
        corner.update(corner=f"SYNTHETIC_{label}", wire_ff_per_um=0)
        tables(corner["cells"], factor)
        corners.append(corner)
    source = sha256(Path(__file__).read_bytes()).hexdigest()
    rc = dict(
        metals=[layer for layer, _ in tech["metals"]],
        vias=[layer for layer, _ in tech["vias"]],
        via_ohm=[3, 2, 1],
        sheet_ohm=[0.2, 0.1, 0.1],
        wire_ff_per_um=[0.12, 0.10, 0.08],
        source_sha256=source,
        capacitance_sha256=source,
        capacitance_source="Synthetic regression coefficients",
    )
    return dict(schema="siliconforge.sta-corners.v1", corners=corners, rc=rc)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    with args.output.open("xb") as out:
        out.write((json.dumps(demo(), sort_keys=True, allow_nan=False) + "\n").encode())
