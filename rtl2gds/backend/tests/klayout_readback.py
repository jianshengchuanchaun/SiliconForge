"""Optional independent LEF/DEF readback test. Requires klayout.db."""
import argparse
import json
import math
from pathlib import Path

import klayout.db as kdb


def read_def(folder, lef, dbu):
    config = kdb.LEFDEFReaderConfiguration()
    config.lef_files = [str(lef.resolve()), str(folder / "upper_layers.lef")]
    config.read_lef_with_def = False
    config.produce_routing = True
    config.produce_via_geometry = True
    config.produce_pins = True
    config.produce_lef_pins = True
    config.dbu = dbu
    opts = kdb.LoadLayoutOptions()
    opts.lefdef_config = config
    layout = kdb.Layout()
    layout.read(str(folder / "routed.def"), opts)
    return layout


def compare_demo_gds(folder, stream_map, reference, top_name, dbu):
    # In the synthetic fixture all master metal on the mapped signal planes
    # consists of access pins. A real cell library may also contain internal
    # wires and devices, so the same comparison is not valid for production.
    stream = json.loads(stream_map.read_text(encoding="utf-8"))
    if stream["schema"] != "siliconforge.stream.v1" or stream["purpose"] != "demo":
        raise ValueError("GDS comparison requires the synthetic demo map")
    layout = kdb.Layout()
    layout.read(str(folder / "layout.gds"))
    top = layout.top_cell()
    if top.name != top_name or not math.isclose(layout.dbu, dbu):
        raise ValueError("GDS top cell or DBU mismatch")
    planes = {name.removesuffix(".PIN") for name in reference}
    if not planes.issubset(stream["layers"]):
        raise ValueError("Stream map is missing a signal plane")
    areas = {}
    for name, pair in stream["layers"].items():
        layer = layout.find_layer(*pair)
        actual = kdb.Region() if layer is None else kdb.Region(top.begin_shapes_rec(layer))
        wires = reference.get(name, kdb.Region())
        pads = reference.get(name + ".PIN", kdb.Region())
        areas[name] = (actual ^ (wires | pads)).area()
    print(json.dumps({"top": top_name, "gds_to_def_xor_dbu2": areas}))
    if any(areas.values()):
        raise ValueError("Demo GDS differs from the DEF signal and pin layers")


def compare(folder, lef, stream_map):
    source = json.loads((folder / "physical.json").read_text(encoding="utf-8"))
    if source["schema"] != "siliconforge.physical.v1" or source["routed"] is not True:
        raise ValueError("Expected routed siliconforge.physical.v1 input")
    dbu = 1.0 / source["dbu_per_micron"]
    layout = read_def(folder, lef, dbu)
    top = layout.top_cell()
    if top.name != source["top"] or not math.isclose(layout.dbu, dbu):
        raise ValueError("DEF top cell or DBU mismatch")

    # The LEF reader separates pin purposes from wire/via geometry. Include
    # both the transformed macro pins and the eight IO pads of the fixture.
    expected = {}
    for net in source["nets"]:
        for field, suffix in (("shapes", ""), ("terminals", ".PIN")):
            for shape in net[field]:
                key = shape["layer"] + suffix
                region = expected.setdefault(key, kdb.Region())
                region.insert(kdb.Box(*shape["rect"]))
    actual = {}
    for index in layout.layer_indices():
        name = layout.get_info(index).name
        if name == "OUTLINE" or name.endswith(".LABEL"):
            continue
        region = kdb.Region(top.begin_shapes_rec(index))
        if not region.is_empty():
            if name in actual:
                raise ValueError(f"Multiple physical layers named {name}")
            actual[name] = region
    if not expected or expected.keys() != actual.keys():
        raise ValueError(f"Layer mismatch {sorted(expected)} vs {sorted(actual)}")

    # Area equality alone would miss a translated shape or a wrong FS mirror.
    areas = {key: (actual[key] ^ expected[key]).area() for key in sorted(expected)}
    print(json.dumps({"klayout": kdb.__version__, "top": top.name, "xor_dbu2": areas}))
    if any(areas.values()):
        raise ValueError("Nonempty geometric XOR after DEF round trip")
    if stream_map:
        compare_demo_gds(folder, stream_map, actual, top.name, dbu)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="Output directory from --routed-def")
    parser.add_argument("--lef", type=Path, default=Path(__file__).resolve().parents[1] / "examples/tiny.lef")
    parser.add_argument("--demo-stream", type=Path, help="Also compare layout.gds using the demo stream.json")
    args = parser.parse_args()
    compare(args.folder.resolve(), args.lef, args.demo_stream)
