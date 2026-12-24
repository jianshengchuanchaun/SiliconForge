"""Offline CLI/MCP checks. No license, SSH, private input or Calibre invocation."""
from hashlib import sha256
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BINARY = "siliconforge.exe" if sys.platform == "win32" else "siliconforge"
EXE = ROOT / BINARY if (ROOT / BINARY).is_file() else ROOT / "target/debug" / BINARY


def single_cell():
    """Keep only the leaf of the public tagged fixture."""
    stream = (ROOT / "examples/tagged.gds").read_bytes()
    pos, output, active = 0, bytearray(), True
    while pos < len(stream):
        n, kind, _ = struct.unpack_from(">HBB", stream, pos)
        assert n >= 4
        record = stream[pos:pos+n]
        if kind == 5:
            start, active = record, False
        if kind == 6 and record[4:].rstrip(b"\0") == b"MARK":
            active = True
            output += start
        if kind == 4:
            active = True
        if active:
            output += record
        pos += n
    return bytes(output)


def cli(*args, stdin=b"", success=True):
    p = subprocess.run([EXE, *map(str, args)], input=stdin, capture_output=True, timeout=30)
    assert (p.returncode == 0) == success, p.stderr[:300]
    return json.loads(p.stdout if success else p.stderr)


def exercise(folder):
    layout = folder/"ref.gds"
    profile = folder/"profile.json"
    (folder/"decks").mkdir()
    layout.write_bytes(single_cell())
    info = cli("inspect", layout)
    assert [c["name"] for c in info["cells"]] == ["MARK"]
    layers = "".join(f"L{n} drawing {a} {b}\n" for n,(a,b) in enumerate(info["layers"]))
    kit = dict(schema="siliconforge.pdk.v1", cell="MARK", stack="Demo", stack_confirmed=False,
               deck_versions={"drc": "test", "lvs": "test"}, isolated_cell=True, release_allowed=False,
               layout=layout.name, source="source.cdl", layermap="layers.map",
               drc_deck="decks/drc", lvs_deck="decks/lvs", repair_layers=[[12, 3]], asset_hashes={})
    for file, content in [(kit["source"], ".SUBCKT MARK A B\n.ENDS\n"), (kit["layermap"], layers),
                          (kit["drc_deck"], "fixture"), (kit["lvs_deck"], "fixture")]:
        (folder/file).write_text(content, encoding="utf8")
    for key in ["source", "layermap", "layout", "drc_deck", "lvs_deck"]:
        name = kit[key]
        kit["asset_hashes"][name] = sha256((folder/name).read_bytes()).hexdigest()
    profile.write_text(json.dumps(kit), encoding="utf8")
    assert cli("pdk-check", profile)["assets_verified"] == 5
    cli("mcp", layout, "--allow-repair", success=False)
    cli("mcp", layout, "--eda-host", "unbound", success=False)
    for enabled in (False, True):
        flags = ["--allow-repair"] if enabled else []
        proc = subprocess.Popen([EXE, "mcp", layout, "--signoff-profile", profile, *flags],
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE)

        def rpc(method, **params):
            request = dict(jsonrpc="2.0", id=1, method=method, params=params)
            proc.stdin.write((json.dumps(request)+"\n").encode())
            proc.stdin.flush()
            return json.loads(proc.stdout.readline())

        try:
            assert "result" in rpc("initialize")
            names = {t["name"] for t in rpc("tools/list")["result"]["tools"]}
            assert ("repair_and_verify" in names) == enabled
            assert {"run_drc", "run_lvs", "run_signoff", "pdk_check"} <= names
            assert not rpc("tools/call", name="pdk_check")["result"]["isError"]
            for tool in ("run_drc", "run_lvs", "run_signoff", "repair_and_verify"):
                reply = rpc("tools/call", name=tool, arguments={"host": "untrusted"})
                assert "error" in reply or reply["result"]["isError"]
            assert "error" in rpc("tools/call", name="approve")
            original = profile.read_bytes()
            profile.write_bytes(original+b"\n")
            assert rpc("tools/call", name="pdk_check")["result"]["isError"]
            profile.write_bytes(original)
        finally:
            proc.stdin.close()
            assert proc.wait(timeout=20) == 0
            proc.stdout.close()
    assert not (folder/"runs").exists()
    bad, fixed = folder/"bad.gds", folder/"fixed.gds"
    cli("add-box", layout, bad, "MARK", 12, 3, -8, 5, 25, 7)
    request = dict(cell="MARK", markers=[[-1,4,6,9]], allowed=[[12,3]], lvs_mismatch=False)
    edit = cli("propose-metal", bad, layout, fixed, stdin=json.dumps(request).encode())
    assert edit["reference_equal"] and not edit["release_allowed"]
    assert cli("inspect", fixed) == info
    (folder/kit["source"]).write_bytes(b"modified")
    cli("pdk-check", profile, success=False)
    print("PASS profile pinning, opt-in MCP, rejected overrides and single-copy metal repair")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        exercise(Path(temp))
