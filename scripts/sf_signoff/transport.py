"""The host chooses the EDA machine. No endpoint or shell command comes from an agent."""
import base64
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
from .executor import OUTPUTS, LIMIT

EXECUTOR = Path(__file__).with_name("executor.py")


def launch(files, checks, host=None, timeout=300):
    if not 1 <= timeout <= 1800:
        raise ValueError("Check timeout outside the supported range")
    if sum(len(data) for data in files.values()) > 128 * 1024 * 1024:
        raise ValueError("Job inputs exceed 128 MiB")
    packet = {"files": {k: base64.b64encode(v).decode("ascii") for k, v in files.items()},
              "checks": checks, "timeout": timeout}
    body = gzip.compress(json.dumps(packet).encode())
    if host is not None:
        if not re.fullmatch(r"(?:[A-Za-z0-9_][A-Za-z0-9_.-]*@)?[A-Za-z0-9][A-Za-z0-9_.-]*", host):
            raise ValueError("Invalid EDA host")
        # Only the fixed, bundled Python runner is in the remote command. Data travels via stdin.
        code = base64.b64encode(gzip.compress(EXECUTOR.read_bytes())).decode("ascii")
        snippet = 'import base64,gzip;exec(gzip.decompress(base64.b64decode("' + code + '")))'
        inner = "exec /usr/bin/python3 -I -c " + shlex.quote(snippet)
        cmd = ["ssh", "-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes",
               "-o", "UpdateHostKeys=no", "-o", "ConnectTimeout=12", "-o", "ForwardAgent=no",
               "-o", "ClearAllForwardings=yes", host, "bash -ic " + shlex.quote(inner)]
    else:
        cmd = [sys.executable, "-I", str(EXECUTOR)]
    env = {k: v for k, v in os.environ.items() if not k.endswith("_KEY") and k not in ("GH_TOKEN", "GITHUB_TOKEN")}
    proc = subprocess.run(cmd, input=body, capture_output=True, env=env, timeout=timeout*len(checks)+60)
    if proc.returncode or b"\nSF_CALIBRE_RESULT " not in proc.stdout:
        raise RuntimeError("EDA runner unavailable. Check the selected host, SSH and Python 3.")
    raw = proc.stdout.rsplit(b"\nSF_CALIBRE_RESULT ", 1)[1].splitlines()[0]
    reply = json.loads(gzip.decompress(base64.b64decode(raw, validate=True)))
    if reply.get("input_digest") != hashlib.sha256(body).hexdigest():
        raise RuntimeError("Mismatched runner response")
    if reply.get("error"):
        raise RuntimeError("Calibre execution could not start. Check installation and job files.")
    if set(reply["jobs"]) != set(checks):
        raise RuntimeError("Missing job result")
    outputs = {}
    for name, value in reply["products"].items():
        if name not in OUTPUTS:
            raise RuntimeError("Unexpected report file")
        outputs[name] = base64.b64decode(value, validate=True)
        if len(outputs[name]) > LIMIT:
            raise RuntimeError("Oversize report")
    return reply["jobs"], outputs
