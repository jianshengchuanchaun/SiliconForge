"""One explicit, read-only SSH snapshot. Never starts, stops or approves checks.

python -I -B scripts/sf_signoff/monitor.py HOST OUTPUT_ROOT chip:sf-example block:sf-dig-demo
"""
import base64
import inspect
import json
import math
import os
from pathlib import Path
import re
import secrets
import shlex
import stat
import subprocess
import sys
import tempfile
import zlib


def probe(tasks, home, proc):
    """Runs unchanged on the selected Linux host. Return measurements only."""
    import json
    import os
    from pathlib import Path
    import re
    import stat
    import time

    def safe_dir(path):
        for part in reversed((path,) + tuple(path.parents)):
            if not stat.S_ISDIR(part.lstat().st_mode):
                return False
        return path.stat().st_uid == os.getuid()

    def regular(path):
        try:
            info = path.lstat()
            if stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid():
                return info
        except FileNotFoundError:
            pass

    def read(path, limit, tail=False):
        fd = os.open(str(path), os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as f:
            info = os.fstat(fd)
            if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid():
                raise ValueError("invalid task file")
            if tail:
                f.seek(max(0, info.st_size - limit))
            elif info.st_size > limit:
                raise ValueError("oversize task file")
            return f.read(limit)

    work = {}
    stages = []
    root = Path(home) / ".local/share/siliconforge"
    for spec in tasks:
        if not re.fullmatch(r"(chip|block):sf-[a-z0-9_-]{1,72}", spec):
            raise ValueError("invalid task")
        scope, ident = spec.split(":")
        folders = {}
        for kind in (("drc",) if scope == "chip" else ("drc", "lvs")):
            path = (root / "runs" / (ident + "-drc") if scope == "chip"
                    else root / "blocks11" / ident / kind)
            try:
                if safe_dir(path):
                    folders[kind] = path
                    work[str(path)] = kind
            except FileNotFoundError:
                pass
        stages.append((scope, ident, folders))

    # Inspect argv and counters only for processes owned by this user whose
    # working directory is one of the exact, requested task directories.
    processes = {}
    proc = Path(proc)
    with (proc / "uptime").open() as f:
        uptime = float(f.read(64).split()[0])
    ticks, pages = os.sysconf("SC_CLK_TCK"), os.sysconf("SC_PAGE_SIZE")
    for item in proc.iterdir():
        if not item.name.isdigit():
            continue
        try:
            if item.lstat().st_uid != os.getuid():
                continue
            cwd = os.readlink(str(item / "cwd"))
            if cwd not in work:
                continue
            argv = read(item / "cmdline", 16384).split(b"\0")
            exe = os.path.basename(argv[0]).lower()
            if not re.fullmatch(rb"calibre(?:64|32|\.exe|\.lnx64)?", exe) or (
                    "-" + work[cwd]).encode() not in argv:
                continue
            fields = read(item / "stat", 8192).rsplit(b") ", 1)[1].split()
            if fields[0] in (b"Z", b"X") or os.readlink(str(item / "cwd")) != cwd:
                continue
            # Field 3 starts at index 0. CPU is the process lifetime average,
            # like ps %CPU, and can exceed 100% for parallel jobs.
            age = max(0.01, uptime - int(fields[19]) / ticks)
            cpu = (int(fields[11]) + int(fields[12])) * 100 / ticks / age
            data = dict(pid=int(item.name), elapsed_s=int(age), cpu_percent=round(cpu, 1),
                        rss_kb=max(0, int(fields[21])) * pages // 1024)
            data["paused"] = fields[0] == b"T"
            if (cwd not in processes or
                    (not data["paused"], data["rss_kb"]) >
                    (not processes[cwd]["paused"], processes[cwd]["rss_kb"])):
                processes[cwd] = data
        except (OSError, ValueError, IndexError):
            continue  # The checker may exit while its counters are sampled.

    results = []
    for scope, ident, folders in stages:
        ordered = [k for k in ("lvs", "drc") if k in folders]
        kind = next((k for k in ordered if str(folders[k]) in processes),
                    ordered[0] if ordered else "drc")
        directory = folders.get(kind)
        row = dict(run_id=ident, kind=kind, state="NO_CONTACT", timestamp=int(time.time()))
        results.append(row)
        if directory is None:
            continue
        log = directory / (kind + ".log")
        meta = regular(log)
        if meta:
            row["log_age_s"] = max(0, row["timestamp"] - int(meta.st_mtime))
            tail = read(log, 131072, tail=True)
            ops = re.findall(rb"OPS COMPLETE\s*=\s*(\d{1,12}) OF (\d{1,12})\s+ELAPSED TIME\s*=\s*(\d{1,12})", tail)
            if ops:
                done, total, elapsed = map(int, ops[-1])
                if done <= total and total:
                    row.update(ops=done, total=total, log_elapsed_s=elapsed)
            # Only the short operation identifier and operator leave the host.
            labels = re.findall(rb"(?m)^([a-zA-Z0-9_.:<>-]{1,80})[ \t]+=[ \t]+([A-Z_]{2,20})\b", tail)
            if labels:
                row["last_operation"] = b" ".join(labels[-1]).decode("ascii")
        if "drc" in folders:
            rdb = regular(folders["drc"] / "drc.results")
            if rdb:
                row["rdb_bytes"] = rdb.st_size
        if str(directory) in processes:
            row.update(processes[str(directory)])
            row["state"] = ("PAUSED" if row.pop("paused") else
                            "LOG_STALE" if row.get("log_age_s", 0) >= 300 else "RUNNING")
            continue
        receipt = directory / "job.json"
        if regular(receipt):
            row["state"] = "RECEIPT_ERROR"
            try:
                job = json.loads(read(receipt, 1024 ** 2))
                schema = "siliconforge.gf22-job.v1" if scope == "chip" else "siliconforge.gf22-block-job.v1"
                report = "drc.summary" if kind == "drc" else "lvs.report"
                report_info = regular(directory / report)
                if (job.get("schema") == schema and job.get("mode") == kind
                        and job.get("run_id", ident) == ident and job.get("inputs_unchanged") is True
                        and job.get("release_allowed") is False and type(job.get("exit_code")) is int
                        and job["exit_code"] == 0 and report_info and report_info.st_size > 0
                        and re.fullmatch("[0-9a-f]{64}", job["report_sha256"][report])):
                    row["state"] = "RECEIPT_READY"
                    if type(job.get("elapsed_ms")) is int and job["elapsed_ms"] >= 0:
                        row["elapsed_s"] = job["elapsed_ms"] // 1000
            except (ValueError, KeyError, TypeError, AttributeError):
                pass
    return results


def validate(host, tasks):
    if len(host) > 253 or not re.fullmatch(r"(?:[a-zA-Z0-9_][\w.-]*@)?[a-zA-Z0-9][a-zA-Z0-9.-]*", host, re.ASCII):
        raise ValueError("invalid_host")
    if not 1 <= len(tasks) <= 16 or any(not re.fullmatch(r"(chip|block):sf-[a-z0-9_-]{1,72}", s) for s in tasks):
        raise ValueError("invalid_tasks")
    if len({s.split(":")[1] for s in tasks}) != len(tasks):
        raise ValueError("duplicate_task")


def fetch(host, tasks):
    validate(host, tasks)
    # A fixed program is supplied by this installation. Only data is read
    # from stdin. Do not run a command supplied by a project or a receipt.
    worker = inspect.getsource(probe) + """
import json, os, sys
query=json.loads(sys.stdin.buffer.read(8192))
rows=probe(query["tasks"],os.path.expanduser("~"),"/proc")
print("SF_MONITOR "+query["token"]+" "+json.dumps(rows,allow_nan=False))
"""
    code = base64.b64encode(zlib.compress(worker.encode())).decode("ascii")
    bootstrap = 'import base64,zlib;exec(zlib.decompress(base64.b64decode("' + code + '")))'
    cmd = ["ssh", "-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes",
           "-o", "UpdateHostKeys=no", "-o", "ConnectTimeout=12", "-o", "ForwardAgent=no",
           "-o", "ClearAllForwardings=yes", "-o", "ForwardX11=no", host,
           "/usr/bin/python3 -I -B -c " + shlex.quote(bootstrap)]
    token = secrets.token_hex(16)
    reply = subprocess.run(cmd, input=json.dumps(dict(tasks=tasks, token=token)).encode(),
                           capture_output=True, timeout=35)
    if reply.returncode or len(reply.stdout) > 65536:
        raise ValueError("ssh_snapshot_failed")
    tag = ("SF_MONITOR " + token + " ").encode()
    lines = [s[len(tag):] for s in reply.stdout.splitlines() if s.startswith(tag)]
    if len(lines) != 1:
        raise ValueError("invalid_response")
    return json.loads(lines[0])


def check_rows(tasks, rows):
    integers = {"timestamp", "pid", "ops", "total", "elapsed_s", "log_elapsed_s", "log_age_s", "rss_kb", "rdb_bytes"}
    allowed = integers | {"last_operation", "cpu_percent", "run_id", "kind", "state"}
    if not isinstance(rows, list) or len(rows) != len(tasks):
        raise ValueError("missing_rows")
    for task, row in zip(tasks, rows):
        scope, run_id = task.split(":")
        if (not isinstance(row, dict) or set(row) - allowed or row.get("run_id") != run_id
                or row.get("kind") not in (("drc",) if scope == "chip" else ("drc", "lvs"))
                or row.get("state") not in ("RUNNING", "LOG_STALE", "PAUSED", "RECEIPT_READY", "RECEIPT_ERROR", "NO_CONTACT")
                or "timestamp" not in row or any(type(row[k]) is not int or not 0 <= row[k] < 2**63
                                                  for k in integers.intersection(row))):
            raise ValueError("invalid_snapshot")
        cpu = row.get("cpu_percent", 0)
        if (type(cpu) not in (int, float) or not math.isfinite(cpu) or cpu < 0
                or ("last_operation" in row and not re.fullmatch(r"[a-zA-Z0-9_.:<>-]{1,80} [A-Z_]{2,20}", row["last_operation"]))
                or ("ops" in row) != ("total" in row) or row.get("ops", 0) > row.get("total", 1)
                or row.get("total") == 0 or (row["state"] in ("RUNNING", "LOG_STALE", "PAUSED") and not row.get("pid"))):
            raise ValueError("invalid_metrics")


def destination(root, run_id):
    if (not root or root.startswith(("//", "\\\\", "\\/", "/\\")) or ".." in Path(root).parts
            or any(":" in part for part in Path(root).parts if part != Path(root).anchor)):
        raise ValueError("invalid_output_directory")
    folder = Path(root).absolute() / run_id
    for part in reversed((folder,) + tuple(folder.parents)):
        try:
            info = part.lstat()
        except FileNotFoundError:
            continue
        if not stat.S_ISDIR(info.st_mode) or getattr(info, "st_file_attributes", 0) & 0x400:
            raise ValueError("invalid_output_directory")
    target = folder / "progress.json"
    try:
        info = target.lstat()
    except FileNotFoundError:
        return target
    if (not stat.S_ISREG(info.st_mode) or getattr(info, "st_file_attributes", 0) & 0x400
            or info.st_size > 1024**2 or json.loads(target.read_bytes()).get("run_id") != run_id):
        raise ValueError("wrong_output_file")
    return target


def snapshot(host, root, tasks):
    validate(host, tasks)
    paths = [destination(root, spec.split(":")[1]) for spec in tasks]
    rows = fetch(host, tasks)
    check_rows(tasks, rows)
    for path, row in zip(paths, rows):
        row.update(schema="siliconforge.monitor-progress.v1", release_allowed=False,
                   source="ssh", host=host.split("@")[-1])
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        destination(root, row["run_id"])
        stream = tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, delete=False)
        try:
            with stream:
                json.dump(row, stream, allow_nan=False)
            os.replace(stream.name, path)
        finally:
            if os.path.exists(stream.name):
                os.unlink(stream.name)
    return rows


def main(args):
    reply = dict(schema="siliconforge.monitor.v1", release_allowed=False, ok=False, tasks=[])
    try:
        if len(args) < 3:
            raise ValueError("expected_host_output_and_tasks")
        reply["tasks"] = snapshot(args[0], args[1], args[2:])
        reply["ok"] = True
    except subprocess.TimeoutExpired:
        reply["error"] = "ssh_timeout"
    except (OSError, AttributeError, TypeError, OverflowError, RecursionError):
        reply["error"] = "snapshot_unavailable"
    except ValueError as exc:
        reply["error"] = str(exc) if re.fullmatch("[a-z_]{1,64}", str(exc)) else "invalid_response"
    print(json.dumps(reply, allow_nan=False))
    return 0 if reply["ok"] else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
