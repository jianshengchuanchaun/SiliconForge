"""Build a standalone release archive for the current x86-64 host."""
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]


def notices(folder):
    """Include available crate notices, license texts and attribution in the bundle."""
    locked = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf8"))
    src = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry" / "src"
    listing = subprocess.check_output(
        ["cargo", "tree", "--offline", "--locked", "--workspace", "--prefix", "none",
         "--edges", "normal", "--format", "{p}"], cwd=ROOT, text=True)
    deps = {tuple(line.split()[:2]) for line in listing.splitlines()}
    report = ["Third-party Rust libraries", ""]
    for pkg in locked["package"]:
        name, ver = pkg["name"], pkg["version"]
        if "source" not in pkg or (name, "v" + ver) not in deps:
            continue
        directory = next(src.glob(f"*/{name}-{ver}"))
        metadata = tomllib.loads((directory/"Cargo.toml").read_text(encoding="utf8"))["package"]
        report.extend(["", f"--- {name} {ver} ---", metadata.get("license", ""),
                       metadata.get("repository", f"https://crates.io/crates/{name}/{ver}"),
                       " / ".join(metadata.get("authors", []))])
        files = set()
        for pattern in ("LICENSE*", "COPYING*", "NOTICE*", "license*", "OFL*", "fonts/*LICENSE*"):
            files.update(f for f in directory.glob(pattern) if f.is_file())
        if "license-file" in metadata:
            files.add(directory/metadata["license-file"])
        for path in sorted(files):
            if path.is_file():
                report.extend([path.name, path.read_text(encoding="utf8", errors="replace")])
    (folder / "THIRD-PARTY.txt").write_text("\n".join(report), encoding="utf8")


def main():
    system = platform.system()
    if system not in ("Linux", "Windows") or platform.machine().lower() not in ("amd64", "x86_64"):
        raise SystemExit("Run this packager on Windows or Linux x86-64")
    windows = system == "Windows"
    exe = ".exe" if windows else ""
    version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf8"))["workspace"]["package"]["version"]
    title = f"SiliconForge-{version}-{system.lower()}-x86_64"
    dist = ROOT / "dist"
    dist.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dist) as tmp:
        folder = Path(tmp) / title
        folder.mkdir()
        for binary in ("siliconforge", "siliconforge-viewer", "rtl2gds-backend", "rtl2gds"):
            shutil.copy2(ROOT / "target" / "release" / (binary + exe), folder)
        for f in ["README.md", "README.zh-CN.md", "LICENSE", "Cargo.lock", "commands.json", "VALIDATION.md", "ARCHITECTURE.md", "ROADMAP.md", "DESIGN.md"]:
            shutil.copy2(ROOT / f, folder)
        # Allowlist public files. A developer's profiles and layouts stay private.
        (folder / "examples/roundtrip").mkdir(parents=True)
        for name in ("array-core", "angles", "matrix", "pair", "tagged"):
            for base in ("examples", "examples/roundtrip"):
                shutil.copy2(ROOT / base / (name + ".gds"), folder / base)
        for name in ("klayout-report.json", "ai.single.json", "ai.example.json", "ai.openai.json", "ai.cloud.json"):
            shutil.copy2(ROOT / "examples" / name, folder / "examples")
        (folder / "docs").mkdir()
        for name in ("viewer.png", "assistant.png", "studio.md", "logic.md", "verification.md", "closure.md", "backannotation.md", "extractor.md", "power.md", "analyses.md", "signoff.md", "implementation.md", "rows.md", "counter.md", "database.md", "rtl.md"):
            shutil.copy2(ROOT / "docs" / name, folder / "docs")
        (folder / "scripts").mkdir()
        shutil.copy2(ROOT / "docs" / "digital.md", folder / "docs")
        (folder / "crates/sf-physical").mkdir(parents=True)
        shutil.copy2(ROOT / "crates/sf-physical/PANELS.md", folder / "crates/sf-physical")
        shutil.copy2(ROOT / "scripts" / "verify_klayout.py", folder / "scripts")
        shutil.copy2(ROOT / "scripts" / "verify_ai.py", folder / "scripts")
        (folder / "scripts/sf_signoff").mkdir()
        # Agent Center uses only the public bridge and offline test fixtures.
        # Local executables, model weights and operator profiles stay outside the archive.
        for relative in ("docs/agent-center.md", "scripts/sf_signoff/codex_bridge.py",
                         "scripts/test_sf_codex_bridge.py", "scripts/sf_signoff/codex_turn.py",
                         "scripts/test_sf_codex_turn.py", "scripts/verify_agents.py"):
            source = ROOT / relative
            if source.resolve(strict=True) != source or not source.is_file():
                raise ValueError("Expected a regular public Agent Center file")
            shutil.copy2(source, folder / relative)
        # Do not recurse into an author's working copy or follow linked inputs.
        for group, entries in {
            "examples/rv32i": ("README.md", "rv32i.v", "rvmini-state-map.json", "state-map.json"),
            "scripts/rv32i": ("decode.py", "reference.py", "test_rv32i.py", "verify.py"),
            "examples/minisoc": ("README.md", "minisoc.v"),
            "scripts/minisoc": ("verify.py","test_minisoc.py"),
            "examples/rv32pipe": ("README.md", "rv32pipe.v", "state-map.json"),
            "scripts/rv32pipe": ("pipe_model.py", "test_rv32pipe.py", "verify.py"),
        }.items():
            (folder/group).mkdir()
            for name in entries:
                source = ROOT/group/name
                if source.resolve(strict=True) != source or not source.is_file():
                    raise ValueError("Expected a regular public sample")
                shutil.copy2(source, folder/group/name)
        for name in ("__init__", "memory", "bridge", "bind", "chip", "closure", "feedback", "formal", "stage_netlist", "stage_route", "stage_formal", "sim_logic", "simulate", "sim_four", "testbench", "sdf", "sdf_codec", "sdf_model", "sdf_events", "localize", "logic_repair", "hold_eco", "hold_loop", "portfolio", "pex_matrix", "power_eco", "access_eco", "pex", "parasitics", "xact", "quality", "monitor", "row_flow", "counter", "handoff", "gf_block", "sample", "compare", "executor", "flow", "profile", "reports", "transport"):
            shutil.copy2(ROOT / "scripts/sf_signoff" / (name + ".py"), folder / "scripts/sf_signoff")
        for name in ("test_sf_four.py", "test_sf_sdf.py", "test_sf_localize.py", "test_sf_stage_formal.py", "verify_logic.py", "verify_suite.py", "test_sf_simulate.py", "test_sf_memory.py", "test_sf_analysis.py", "test_sf_access_eco.py", "test_sf_power_eco.py", "test_sf_hold_eco.py", "test_sf_hold_loop.py", "test_sf_portfolio.py", "test_sf_pex_matrix.py", "test_sf_parasitics.py", "test_sf_monitor.py", "test_sf_feedback.py", "test_sf_counter.py", "test_sf_gf_block.py", "verify_counter.py", "verify_db.py", "verify_rtl.py", "test_sf_reports.py", "test_sf_flow.py", "test_sf_chip.py", "test_sf_block.py", "test_sf_compare.py", "test_sf_bind.py", "test_sf_closure.py", "test_sf_row.py", "test_sf_erc.py", "verify_row.py", "test_sf_sample.py", "verify_signoff.py", "verify_backend.py", "verify_physical.py"):
            shutil.copy2(ROOT / "scripts" / name, folder / "scripts")
        (folder/"examples"/"physical").mkdir()
        for filename in ("tiny.lef", "tiny.v", "tiny-cells.gds", "row.json", "row-cells.gds", "route.json", "stream.json", "project.json"):
            shutil.copy2(ROOT/"examples"/"physical"/filename, folder/"examples"/"physical")
        (folder/"examples"/"backend").mkdir()
        for filename in ("tiny.lef", "tiny.v", "route.json"):
            shutil.copy2(ROOT/"rtl2gds"/"backend"/"examples"/filename, folder/"examples"/"backend")
        subprocess.run([os.sys.executable, "-B", folder/"scripts"/"verify_backend.py"],check=True)
        subprocess.run([os.sys.executable, "-B", folder/"scripts"/"verify_row.py"],check=True)
        (folder/"examples"/"counter").mkdir()
        for filename in ("counter.v", "project.json", "cells.gds", "map.json", "tech.json"):
            shutil.copy2(ROOT/"examples"/"counter"/filename, folder/"examples"/"counter")
        subprocess.run([os.sys.executable, "-B", folder/"scripts"/"verify_counter.py"],check=True)
        subprocess.run([os.sys.executable, "-B", folder/"scripts"/"verify_db.py"],check=True)
        for group, files in (("rtl", ("README.md", "counter-vectors.json", "counter32.v", "alu8.v", "select4.v", "rf32.v", "fifo16.v", "rvmini.v")),
                             ("sta", ("demo.json", "counter8.sdc", "counter32.sdc", "alu8.sdc", "select4.sdc"))):
            dest = folder / "examples" / group
            dest.mkdir()
            for filename in files:
                shutil.copy2(ROOT / "examples" / group / filename, dest)
        (folder / "crates/sf-sta/tools").mkdir(parents=True)
        for name in ("README.md", "tools/import_nldm.py"):
            shutil.copy2(ROOT / "crates/sf-sta" / name, folder / "crates/sf-sta" / name)
        subprocess.run([os.sys.executable, "-B", folder/"scripts"/"verify_rtl.py"],check=True)
        # Only the synthetic, pinned examples are built into the desktop menu.
        from verify_rtl import TOPS, prepare
        for top in TOPS:
            prepare(folder / "examples/rtl" / top, top)
        from verify_digital import TOPS as new_tops, prepare as prepare_digital
        for top in new_tops:
            for group, suffix in (("rtl",".v"), ("sta",".sdc")):
                shutil.copy2(ROOT/"examples"/group/(top+suffix), folder/"examples"/group)
            prepare_digital(folder / "examples/rtl" / top, top)
        shutil.copy2(ROOT/"scripts/verify_digital.py", folder/"scripts")
        shutil.copy2(ROOT/"crates/sf-sta/tools/demo_corners.py", folder/"crates/sf-sta/tools")
        subprocess.run([os.sys.executable, "-B", folder/"scripts"/"verify_digital.py"],check=True)
        notices(folder)
        check = subprocess.check_output([folder/("siliconforge"+exe), "inspect", folder/"examples"/"array-core.gds"])
        if json.loads(check)["tool_version"] != version:
            raise RuntimeError("Build version mismatch")
        if windows:
            with zipfile.ZipFile(dist/(title+".zip"), "w", zipfile.ZIP_DEFLATED) as archive:
                for source in sorted(folder.rglob("*")):
                    if source.is_file():
                        archive.write(source, source.relative_to(tmp))
        else:
            with tarfile.open(dist/(title+".tar.gz"), "w:gz") as archive:
                def anonymous(member):
                    member.uid = member.gid = 0
                    member.uname = member.gname = ""
                    return member
                archive.add(folder, arcname=title, filter=anonymous)
    print("Packaged", title)


if __name__ == "__main__":
    main()
