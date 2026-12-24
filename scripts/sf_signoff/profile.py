"""Content-pinned local/SSH kits for isolated cells and hierarchical blocks."""
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path, PurePosixPath
import re

BLOCK_SCHEMA = "siliconforge.block.v1"
BLOCK_SCOPE = "hierarchical_block"
LAYOUT_LIMIT = 32 * 1024**2
DEVICE_CDL = "decks/empty.cdl"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def local_file(root, name):
    require(isinstance(name, str) and re.fullmatch(r"[A-Za-z0-9_./+-]+", name)
            and not name.startswith("/") and ".." not in name.split("/")
            and name == str(PurePosixPath(name)), "Invalid kit asset name")
    path = root / name
    require(path.resolve().is_relative_to(root) and not path.is_symlink() and path.is_file(),
            "Missing or external asset")
    return path


def validate_device_stubs(data, top):
    """Accept only paired, empty device declarations in the pinned CDL."""
    require(b"\0" not in data, "Binary device declarations are not supported")
    token = re.compile(r"[A-Za-z0-9_$][A-Za-z0-9_.$!:+/\[\]<>-]*")
    names, opened = set(), None
    for line in data.decode("latin1").splitlines():
        line = line.strip()
        if not line or line.startswith(("*", "$", ";")):
            continue
        fields = line.split()
        op = fields[0].lower()
        if op == ".subckt":
            require(opened is None and len(fields) >= 2 and all(token.fullmatch(s) for s in fields[1:]),
                    "Invalid device declaration")
            opened = fields[1].casefold()
            require(opened != top.casefold() and opened not in names,
                    "Repeated device or conflicting top declaration")
            names.add(opened)
        elif op == "+":
            require(opened is not None and len(fields) > 1 and all(token.fullmatch(s) for s in fields[1:]),
                    "Invalid device port continuation")
        elif op == ".ends":
            require(opened is not None and (len(fields) == 1 or
                    (len(fields) == 2 and fields[1].casefold() == opened)),
                    "Mismatched device declaration")
            opened = None
        else:
            raise ValueError("Only empty device declarations are allowed in the pinned include")
    require(names and opened is None, "Empty or unclosed device declarations")


def validate_block_source(source, p, assets):
    require("\0" not in source, "Binary block source is not supported")
    included = after_include = False
    for line in source.splitlines():
        line = line.strip()
        if not line or line.startswith(("*", "$", ";")):
            continue
        require(not (after_include and line.startswith("+")), "Unexpected include continuation")
        after_include = False
        if not line.startswith("."):
            continue
        op = line.split(maxsplit=1)[0].lower()
        if op == ".include":
            require(not included and line.split(maxsplit=1)[1:] == [f'"{DEVICE_CDL}"']
                    and DEVICE_CDL in assets and DEVICE_CDL not in (p["drc_deck"], p["lvs_deck"]),
                    "The only permitted block include is the pinned device declaration file")
            validate_device_stubs(assets[DEVICE_CDL], p["cell"])
            included = after_include = True
        else:
            require(op in (".subckt", ".ends", ".end", ".global"),
                    "Unsupported directive or external dependency in block source")


@dataclass
class Profile:
    root: Path
    fingerprint: str
    values: dict
    assets: dict

    @classmethod
    def read(cls, path):
        path = Path(path).resolve(strict=True)
        raw = path.read_bytes()
        require(len(raw) <= 1024*1024, "Oversized kit profile")
        p = json.loads(raw.decode("utf-8-sig"))
        block = p["schema"] == BLOCK_SCHEMA
        require(block or p["schema"] in ("siliconforge.pdk55.private.v1", "siliconforge.pdk.v1"),
                "Unknown kit schema")
        require(re.fullmatch(r"[A-Za-z0-9_.$+-]{1,128}", p["cell"]), "Invalid cell name")
        require(p.get("release_allowed") is False, "Release-enabled kits are not supported")
        if block:
            require(p.get("scope") == BLOCK_SCOPE and p.get("isolated_cell") is False
                    and p.get("repair_layers") == [], "Invalid hierarchical block scope or permissions")
        else:
            require(p.get("isolated_cell") is True, "Expected an isolated cell profile")
        require(isinstance(p["stack_confirmed"], bool) and p["stack"]
                and p["deck_versions"]["drc"] and p["deck_versions"]["lvs"], "Kit metadata missing")
        require(isinstance(p["repair_layers"], list) and all(
            isinstance(pair, list) and len(pair) == 2 and
            all(type(n) is int and 0 <= n <= 65535 for n in pair) for pair in p["repair_layers"]),
            "Invalid permitted metal layers")
        required = [p[k] for k in ("layout", "source", "layermap", "drc_deck", "lvs_deck")]
        require(len(set(required)) == 5 and all(n.startswith("decks/") for n in required[-2:]),
                "Invalid deck entries")
        require(not any(n.startswith("decks/") for n in required[:3]), "Unexpected deck alias")
        assets = {}
        total = 0
        for name, expected in p["asset_hashes"].items():
            require(name in required[:3] or name.startswith("decks/"), "Unexpected kit file")
            f = local_file(path.parent, name)
            if block and name == p["layout"]:
                require(f.stat().st_size <= LAYOUT_LIMIT, "Block layout exceeds 32 MiB")
            total += f.stat().st_size
            require(total <= 128*1024*1024, "Kit exceeds 128 MiB")
            data = f.read_bytes()
            require(data and digest(data) == expected, "Missing or changed kit asset")
            assets[name] = data
        require(all(n in assets for n in required), "Required asset missing from manifest")
        source = assets[p["source"]].decode("latin1")
        if block:
            require(len(assets[p["layout"]]) <= LAYOUT_LIMIT, "Block layout exceeds 32 MiB")
            validate_block_source(source, p, assets)
        tops = re.findall(r"(?im)^\s*\.subckt\s+(\S+)", source)
        require(tops == [p["cell"]], "Expected exactly the selected top in the reference CDL")
        return cls(path.parent, digest(raw), p, assets)

    @property
    def is_block(self):
        return self.values["schema"] == BLOCK_SCHEMA

    @property
    def scope(self):
        return BLOCK_SCOPE if self.is_block else "isolated_cell"

    def check_layout(self, design):
        if self.is_block:
            require(0 < len(design) <= LAYOUT_LIMIT
                    and digest(design) == self.values["asset_hashes"][self.values["layout"]],
                    "Block GDS differs from the pinned original byte stream")

    def info(self):
        p = self.values
        result = {"schema": "siliconforge.pdk-check.v1", "cell": p["cell"], "stack": p["stack"],
                "stack_confirmed": p["stack_confirmed"], "deck_versions": p["deck_versions"],
                "assets_verified": len(self.assets), "profile_sha256": self.fingerprint,
                "reference_sha256": digest(self.assets[p["layout"]]),
                "source_sha256": digest(self.assets[p["source"]]),
                "release_allowed": False}
        if self.is_block:
            result.update(scope=self.scope, isolated_cell=False, repair_allowed=False,
                          layout_sha256=result["reference_sha256"], lvs_ready=True,
                          deck_hashes={k: p["asset_hashes"][p[k + "_deck"]] for k in ("drc", "lvs")})
        return result

    def inputs(self, design):
        self.check_layout(design)
        return {"input.gds": design, "source.cdl": self.assets[self.values["source"]],
                **{name:data for name,data in self.assets.items() if name.startswith("decks/")}}
