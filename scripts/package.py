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
        for binary in ("siliconforge", "siliconforge-viewer"):
            shutil.copy2(ROOT / "target" / "release" / (binary + exe), folder)
        for f in ["README.md", "README.zh-CN.md", "LICENSE", "Cargo.lock", "commands.json", "VALIDATION.md", "ARCHITECTURE.md", "ROADMAP.md"]:
            shutil.copy2(ROOT / f, folder)
        # Allowlist public files. A developer's profiles and layouts stay private.
        (folder / "examples/roundtrip").mkdir(parents=True)
        for name in ("array-core", "angles", "matrix", "pair", "tagged"):
            for base in ("examples", "examples/roundtrip"):
                shutil.copy2(ROOT / base / (name + ".gds"), folder / base)
        for name in ("klayout-report.json", "ai.single.json", "ai.example.json", "ai.openai.json", "ai.cloud.json"):
            shutil.copy2(ROOT / "examples" / name, folder / "examples")
        (folder / "docs").mkdir()
        for name in ("viewer.png", "assistant.png"):
            shutil.copy2(ROOT / "docs" / name, folder / "docs")
        (folder / "scripts").mkdir()
        shutil.copy2(ROOT / "scripts" / "verify_klayout.py", folder / "scripts")
        shutil.copy2(ROOT / "scripts" / "verify_ai.py", folder / "scripts")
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
                archive.add(folder, arcname=title)
    print("Packaged", title)


if __name__ == "__main__":
    main()
