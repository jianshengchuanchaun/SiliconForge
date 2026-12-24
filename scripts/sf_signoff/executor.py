"""Standalone trusted runner. Works with Python 3.8 on the EDA host."""
import base64
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

LIMIT = 16 * 1024 * 1024
OUTPUTS = ("drc.summary", "drc.results", "lvs.report", "lvs.report.ext",
           "lvs.report.shorts", "erc.db", "extracted.sp", "drc.log", "lvs.log")


def write_inputs(work, files):
    for name, encoded in files.items():
        if (not re.fullmatch(r"[A-Za-z0-9_./+-]+", name)
                or name.startswith("/") or ".." in name.split("/")
                or not (name in ("input.gds", "source.cdl") or name.startswith("decks/"))):
            raise ValueError("Unexpected job input")
        path = work / name
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        with path.open("xb") as f:
            f.write(base64.b64decode(encoded, validate=True))


def command(exe, check, deck):
    if not deck.startswith("decks/") or ".." in deck or not re.fullmatch(r"[a-zA-Z0-9_./+-]+", deck):
        raise ValueError("Invalid deck name")
    if check == "drc":
        return [exe, "-drc", "-hier", deck]
    if check == "lvs":
        return [exe, "-lvs", "-hier", "-spice", "extracted.sp", deck]
    raise ValueError("Unknown check")


def execute(job):
    exe = shutil.which("calibre")
    if not exe:
        raise RuntimeError("Calibre unavailable on the selected host")
    if os.name == "posix":
        os.umask(0o077)
    replies, products = {}, {}
    with tempfile.TemporaryDirectory(prefix="sf-calibre-") as tmp:
        root = Path(tmp)
        for check, deck in job["checks"].items():
            work = root / check
            args = command(exe, check, deck)
            work.mkdir(mode=0o700)
            write_inputs(work, job["files"])
            started = time.monotonic()
            with (work / (check + ".log")).open("xb") as log:
                proc = subprocess.Popen(args, cwd=work, stdin=subprocess.DEVNULL, stdout=log,
                                        stderr=subprocess.STDOUT, start_new_session=True)
                try:
                    rc = proc.wait(timeout=job["timeout"])
                except subprocess.TimeoutExpired:
                    if os.name == "posix":
                        os.killpg(proc.pid, signal.SIGKILL)
                    else:
                        proc.kill()
                    proc.wait()
                    rc = -1000
            replies[check] = {"exit_code": rc, "elapsed_ms": round((time.monotonic()-started)*1000)}
            for name in OUTPUTS:
                if check == "drc" and not name.startswith("drc."):
                    continue
                if check == "lvs" and name.startswith("drc."):
                    continue
                path = work / name
                if not path.is_file() or path.is_symlink():
                    continue
                if path.stat().st_size > LIMIT:
                    replies[check]["oversized"] = True
                    continue
                products[name] = base64.b64encode(path.read_bytes()).decode("ascii")
    return {"jobs": replies, "products": products}


def main():
    body = sys.stdin.buffer.read()
    job = json.loads(gzip.decompress(body))
    try:
        result = execute(job)
    except Exception as exc:
        result = {"error": type(exc).__name__}
    result["input_digest"] = hashlib.sha256(body).hexdigest()
    data = gzip.compress(json.dumps(result).encode())
    sys.stdout.buffer.write(b"\nSF_CALIBRE_RESULT " + base64.b64encode(data) + b"\n")


if __name__ == "__main__":
    main()
