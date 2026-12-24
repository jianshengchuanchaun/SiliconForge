"""Private, host-configured bridge. Invoked with python -I by SiliconForge."""
import argparse
import json
import os
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from sf_signoff.flow import Run, validate_design
from sf_signoff.profile import LAYOUT_LIMIT, Profile, require, digest
from sf_signoff.chip import Chip, MAX_LAYOUT, SCHEMA


def main():
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--profile", type=Path, required=True)
    parser.add_argument("--mode", choices=("pdk", "both", "drc", "lvs", "repair"), required=True)
    parser.add_argument("--eda-host")
    parser.add_argument("--fingerprint")
    parser.add_argument("--source",type=Path)
    args = parser.parse_args()
    raw = args.profile.read_bytes()
    require(len(raw) <= 1024*1024, "Profile file is too large")
    expected = os.getenv("SF_EXPECT_PROFILE_SHA256")
    require(not expected or expected == digest(raw), "Selected profile changed")
    if json.loads(raw.decode("utf-8-sig")).get("schema") == SCHEMA:
        chip = Chip(args.profile, raw, args.cli, args.source)
        require(not args.fingerprint or args.fingerprint == chip.fingerprint, "Profile changed since startup")
        if args.mode == "pdk":
            result = chip.info
        else:
            expected = os.getenv("SF_EXPECT_GDS_SHA256")
            require(not expected or expected == chip.info["reference_sha256"], "Open GDS does not match the kit")
            result = chip.run(sys.stdin.buffer.read(MAX_LAYOUT+1), args.mode, args.eda_host)
        print(json.dumps(result, allow_nan=False))
        return
    require(not args.source, "Cell and block profiles use their pinned source")
    pdk = Profile.read(args.profile)
    require(pdk.fingerprint == digest(raw) and (not args.fingerprint or args.fingerprint == pdk.fingerprint),
            "Profile changed since startup")
    if pdk.is_block:
        require(args.mode != "repair", "Block profiles prohibit repair")
        for key, asset in (("SF_EXPECT_GDS_SHA256", "layout"), ("SF_EXPECT_SOURCE_SHA256", "source")):
            expected = os.getenv(key)
            require(not expected or expected == pdk.values["asset_hashes"][pdk.values[asset]],
                    "Selected block input differs from the pinned asset")
    if args.mode == "pdk":
        result = pdk.info()
        result.update(validate_design(args.cli, pdk, pdk.root / pdk.values["layout"]))
    else:
        layout = sys.stdin.buffer.read(LAYOUT_LIMIT+1)
        require(0 < len(layout) <= LAYOUT_LIMIT, "Cell or block layout size limit exceeded")
        pdk.check_layout(layout)
        result = Run(args.cli, pdk, args.eda_host).run(layout, args.mode)
    print(json.dumps(result, allow_nan=False))


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        print(str(exc) if type(exc) == ValueError else "Cannot validate kit or start checks", file=sys.stderr)
        sys.exit(1)
