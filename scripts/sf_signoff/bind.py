"""Bind a layout to an existing full-chip adapter without submitting a job."""
import argparse
import json
import math
from pathlib import Path
import re
import shutil
import sys
import tempfile

if __package__:
    from . import chip
else:
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from sf_signoff import chip

PROFILE_LIMIT = 1024**2


class BindingError(ValueError):
    """Only fixed, non-sensitive messages of this type may reach stderr."""


def check(condition, message):
    if not condition:
        raise BindingError(message)


def read_file(path, limit=PROFILE_LIMIT):
    check(not path.is_symlink() and path.is_file() and 0 < path.stat().st_size <= limit,
          "Expected a regular, nonempty input within the size limit.")
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    check(0 < len(data) <= limit, "Input size changed.")
    return data


def unique_object(items):
    obj = dict(items)
    check(len(obj) == len(items), "Duplicate JSON fields are not supported.")
    return obj


def parse(raw):
    return json.loads(raw.decode("utf-8-sig"), object_pairs_hook=unique_object)


def metadata(p, needs_lvs):
    # Copy only adapter identifiers. Do not carry over a run, decision, source,
    # host selection, repair, or any arbitrary paths from the old manifest.
    check(p["schema"] == chip.SCHEMA and p["release_allowed"] is False,
          "A non-release full-chip template is required.")
    check(all(isinstance(s, str) and s.strip() for s in
              (p["kit"], p["stack"], p["deck_versions"]["drc"], p["deck_versions"]["lvs"])),
          "Incomplete process or deck metadata.")
    hashes = p.get("deck_hashes", {})
    check(isinstance(hashes, dict) and "drc" in hashes and set(hashes) <= {"drc", "lvs"}
          and all(isinstance(h, str) and re.fullmatch(chip.HEX, h)
                  for h in [p["runner_sha256"], *hashes.values()]),
          "Missing or invalid runner or deck fingerprint.")
    check(not needs_lvs or "lvs" in hashes, "An LVS deck fingerprint is required with a new CDL.")
    names = [p["layout"], p["layermap"]]
    if p.get("source"):
        names.append(p["source"])
    check(len(set(names)) == len(names), "The template has conflicting file roles.")
    return {k: p[k] for k in ("schema", "kit", "stack", "stack_confirmed", "cell",
                               "deck_versions", "deck_hashes", "runner_sha256", "release_allowed")}


def check_build(layout, layout_hash, cell):
    # A standalone GDS may come from another flow. SiliconForge build outputs
    # must match their adjacent physical build manifest exactly.
    manifest = layout.parent / "build.json"
    if manifest.exists() or manifest.is_symlink():
        doc = parse(read_file(manifest))
        check(doc.get("schema") == "siliconforge.build.v1" and doc.get("stage") == "streamed"
              and doc.get("purpose") == "physical" and doc.get("release_allowed") is False
              and doc.get("layout_sha256") == layout_hash and doc.get("top") == cell,
              "Demo, unverified or mismatched backend build.")


def pairs(rows):
    check(isinstance(rows, list) and all(
        isinstance(row, list) and len(row) == 2 and
        all(type(n) is int and 0 <= n <= 65535 for n in row) for row in rows),
        "Invalid numeric layer-pair evidence.")
    result = set(map(tuple, rows))
    check(len(result) == len(rows), "Duplicate numeric layer-pair evidence.")
    return result


def coverage(profile, exe, ambiguous_map):
    info = profile.info
    used, covered, missing, ambiguous = (info[k] for k in
        ("used_pairs", "covered_pairs", "missing_count", "ambiguous_pairs"))
    gaps = pairs(info["missing_pairs"])
    check(all(type(v) is int and v >= 0 for v in (used, covered, missing, ambiguous))
          and used > 0 and missing == len(gaps) and used == covered + missing and ambiguous <= covered,
          "Incomplete layer coverage evidence.")
    if not ambiguous:
        return gaps, set()
    # check-layers exposes only an ambiguity count. Reconstruct the actual
    # ambiguous pairs from the pinned four-column map and inspect's used set.
    layout = chip.local_file(profile.root, profile.p["layout"])
    seen = pairs(chip.cli(exe, "inspect", layout)["layers"])
    conflicts = seen & ambiguous_map
    check(len(seen) == used and gaps <= seen and len(conflicts) == ambiguous,
          "Cannot establish the exact ambiguous layer pairs.")
    return gaps, conflicts


def check_coverage(old, new, exe, layer_map):
    ambiguous = set()
    if old.info["ambiguous_pairs"] or new.info["ambiguous_pairs"]:
        first = {}
        for line in layer_map.decode("utf-8-sig").splitlines():
            fields = re.split(r"#|;|//", line, maxsplit=1)[0].split()
            if not fields:
                continue
            name, purpose, layer, kind = fields
            pair = (int(layer), int(kind))
            binding = (name, purpose)
            if first.setdefault(pair, binding) != binding:
                ambiguous.add(pair)
    gaps, conflicts = coverage(old, exe, ambiguous)
    new_gaps, new_conflicts = coverage(new, exe, ambiguous)
    check(new_gaps <= gaps, "The new layout introduces unmapped layer pairs.")
    check(new_conflicts <= conflicts, "The new layout introduces ambiguous layer pairs.")
    if new_gaps or new_conflicts:
        new.info["warnings"] = [
            "Existing layer mapping gaps or ambiguities remain. Review before verification."
        ]


def bind(cli, layout, template, output, source=None, fingerprint=None, expected_layout=None):
    raw = read_file(template)
    check(fingerprint is None or fingerprint == chip.digest(raw), "Template fingerprint changed.")
    template_data = parse(raw)
    config = metadata(template_data, source is not None)
    if "context_layers" in template_data:
        config["context_layers"] = template_data["context_layers"]
    check(not output.exists() and not output.is_symlink(), "Choose a new output directory.")
    check(not layout.is_symlink() and layout.is_file() and 0 < layout.stat().st_size <= chip.MAX_LAYOUT,
          "Expected a regular GDS file up to 512 MiB.")
    layout = layout.resolve(strict=True)
    layout_hash = chip.hash_file(layout)
    check(expected_layout is None or expected_layout == layout_hash, "Selected layout changed.")
    check_build(layout, layout_hash, config["cell"])
    old = chip.Chip(template, raw, cli)
    map_name = old.p["layermap"]
    layer_map = read_file(chip.local_file(old.root, map_name), 16 * 1024**2)
    hashes = {"layout.gds": layout_hash, "layers.layermap": old.p["asset_hashes"][map_name]}
    config.update(layout="layout.gds", layermap="layers.layermap", asset_hashes=hashes)

    # Publish a complete, independently re-checked directory in one rename.
    # Nothing from a failed attempt becomes an available profile.
    with tempfile.TemporaryDirectory(dir=output.parent, prefix=".sf-bind-") as temp:
        staging = Path(temp) / "copy"
        staging.mkdir(mode=0o700)
        shutil.copyfile(layout, staging / config["layout"])
        (staging / config["layermap"]).write_bytes(layer_map)
        if source is not None:
            check(not source.is_symlink(), "Select a regular, self-contained CDL.")
            data = chip.netlist(source, config["cell"])
            config["source"] = "source.cdl"
            hashes["source.cdl"] = chip.digest(data)
            (staging / "source.cdl").write_bytes(data)
        profile = staging / "profile.json"
        payload = json.dumps(config, indent=2, allow_nan=False).encode() + b"\n"
        profile.write_bytes(payload)
        new = chip.Chip(profile, read_file(profile), cli)
        dbu = old.info["dbu_m"]
        check(type(dbu) in (int, float) and math.isfinite(dbu) and dbu > 0
              and new.info["dbu_m"] == dbu, "The GDS database units differ.")
        check_coverage(old, new, cli, layer_map)
        check(read_file(template) == raw and read_file(profile) == payload
              and chip.hash_file(layout) == layout_hash
              and all(chip.hash_file(staging / name) == h for name, h in hashes.items())
              and all(chip.hash_file(chip.local_file(old.root, name)) == h
                      for name, h in old.p["asset_hashes"].items())
              and (source is None or chip.hash_file(source) == hashes["source.cdl"]),
              "An input or staged asset changed during validation.")
        check_build(layout, layout_hash, config["cell"])
        check(not output.exists() and not output.is_symlink(), "Output directory already exists.")
        staging.rename(output)
    return new.info


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise BindingError("Invalid arguments. See --help.")


def main(argv=None):
    parser = Parser(allow_abbrev=False)
    for name in ("cli", "layout", "template", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--source", type=Path)
    parser.add_argument("--fingerprint")
    parser.add_argument("--expected-layout")
    try:
        result = bind(**vars(parser.parse_args(argv)))
        print(json.dumps(result, allow_nan=False))
        return 0
    except BindingError as exc:
        message = str(exc)
    except Exception:
        # Do not echo paths, netlist fragments, map names or subprocess output.
        message = "Cannot bind the profile. Check the template, assets, top, CDL and local inspector."
    print(message, file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
