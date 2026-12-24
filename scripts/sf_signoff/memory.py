"""Read-only capacity probes and a bounded Linux child-session monitor.

No host names, environment values, other users' commands or PDK paths are
included in the diagnostic. A zero tool exit never establishes signoff.
"""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import threading
import time

MIB = 1024 ** 2
_FIELDS = {
    "peak_mib": (1, 1 << 30),
    "ram_reserve_mib": (1, 1 << 30),
    "swap_reserve_mib": (0, 1 << 30),
    "work_mib": (1, 1 << 30),
    "disk_reserve_mib": (1, 1 << 30),
    "poll_ms": (100, 10000),
    "timeout_s": (1, 86400),
    "grace_s": (1, 30),
}
_DEFAULTS = dict(poll_ms=500, timeout_s=86400, grace_s=3)


def budget(raw):
    if not isinstance(raw, dict) or raw.keys() - _FIELDS.keys():
        raise ValueError("Unexpected resource budget")
    limits = {**_DEFAULTS, **raw}
    for key, (lo, hi) in _FIELDS.items():
        n = limits.get(key)
        if type(n) is not int or not lo <= n <= hi:
            raise ValueError(f"Invalid resource budget field {key}")
    if limits["poll_ms"] >= limits["timeout_s"] * 1000:
        raise ValueError("Poll interval must be shorter than timeout")
    return limits


def _text(path):
    with path.open("rb") as fp:
        raw = fp.read(MIB + 1)
    if len(raw) > MIB:
        raise ValueError("Probe exceeded read limit")
    return raw.decode("ascii")


def _count(raw):
    if not re.fullmatch(r"[0-9]{1,20}", raw):
        raise ValueError("Incomplete counter")
    return int(raw)


def _meminfo(proc):
    found = {}
    for line in _text(proc/"meminfo").splitlines():
        key, _, raw = line.partition(":")
        if key in ("MemAvailable", "SwapFree"):
            fields = raw.split()
            if key in found or len(fields) != 2 or fields[1] != "kB":
                raise ValueError("Malformed counter")
            found[key] = _count(fields[0]) * 1024
    if len(found) != 2:
        raise ValueError("Incomplete memory sample")
    return found["MemAvailable"], found["SwapFree"]


def _absolute(raw):
    raw = re.sub(r"\\(040|011|012|134)", lambda m: chr(int(m[1], 8)), raw)
    p = PurePosixPath(raw)
    if not p.is_absolute() or ".." in p.parts:
        raise ValueError("Invalid cgroup path")
    return p


def _controller(proc):
    # Prefer the v1 memory controller on a hybrid host. The membership path
    # can be relative to a container's cgroup namespace.
    membership = {}
    for line in _text(proc/"self"/"cgroup").splitlines():
        ident, controllers, path = line.split(":", 2)
        version = 1 if "memory" in controllers.split(",") else 2 if ident == "0" and controllers == "" else None
        if version:
            if version in membership:
                raise ValueError("Ambiguous controller")
            membership[version] = _absolute(path)
    if not membership:
        raise ValueError("Cannot establish cgroup limits")
    version = min(membership)
    group = membership[version]
    candidates = []
    for line in _text(proc/"self"/"mountinfo").splitlines():
        left, _, right = line.partition(" - ")
        fields, info = left.split(), right.split()
        if len(fields) < 6 or len(info) < 3:
            raise ValueError("Unreadable cgroup mount")
        if version == 2 and info[0] != "cgroup2":
            continue
        if version == 1 and (info[0] != "cgroup" or "memory" not in info[2].split(",")):
            continue
        origin, mount = _absolute(fields[3]), _absolute(fields[4])
        try:
            relative = group.relative_to(origin)
        except ValueError:
            if group != PurePosixPath("/"):
                continue
            relative = PurePosixPath(".")
        candidates.append((mount, relative))
    if len(candidates) != 1:
        raise ValueError("Missing or ambiguous cgroup mount")
    return (version, *candidates[0])


def _room(folder, limit, current):
    value = _text(folder/limit).strip()
    used = _count(_text(folder/current).strip())
    if value == "max" and limit.startswith("memory.") and not limit.endswith("in_bytes"):
        return None
    return max(0, _count(value) - used)


def _limits(proc, fs):
    version, mount, rel = _controller(proc)
    if len(rel.parts) > 128:
        raise ValueError("Excessive cgroup depth")
    root = fs.joinpath(*mount.parts[1:])
    folder = root.joinpath(*rel.parts)
    available = {"memory": [], "swap": [], "combined": []}
    while True:
        if not folder.is_dir() or folder.is_symlink():
            raise ValueError("Cannot read cgroup")
        if version == 2:
            # The actual cgroup2 hierarchy root has no memory.max. Never
            # interpret an unreadable or incomplete delegated limit as "max".
            if folder == root and not (folder/"memory.max").exists():
                if not (folder/"cgroup.controllers").is_file() or (folder/"memory.current").exists():
                    raise ValueError("Missing root memory counters")
                break
            fields = [("memory", "memory.max", "memory.current"),
                      ("swap", "memory.swap.max", "memory.swap.current")]
            if (folder/"memory.high").exists():
                fields.append(("memory", "memory.high", "memory.current"))
        else:
            fields = [("memory", "memory.limit_in_bytes", "memory.usage_in_bytes")]
            if (folder/"memory.memsw.limit_in_bytes").exists() or (folder/"memory.memsw.usage_in_bytes").exists():
                fields.append(("combined", "memory.memsw.limit_in_bytes", "memory.memsw.usage_in_bytes"))
        for key, limit, current in fields:
            value = _room(folder, limit, current)
            if value is not None:
                available[key].append(value)
        if folder == root:
            break
        folder = folder.parent
    return version, {k: min(v, default=None) for k, v in available.items()}


def _snapshot(work, proc=Path("/proc"), fs=Path("/")):
    ram, swap = _meminfo(proc)
    host = dict(mem_available_bytes=ram, swap_free_bytes=swap)
    version, limits = _limits(proc, fs)
    free = shutil.disk_usage(str(work)).free
    if limits["memory"] is not None:
        ram = min(ram, limits["memory"])
    if limits["swap"] is not None:
        swap = min(swap, limits["swap"])
    # v1 memsw is a joint ceiling. Keep the combined check separate to
    # avoid treating swap as usable physical memory.
    return dict(host=host, ram_bytes=ram, swap_bytes=swap, disk_bytes=free,
                cgroup_version=version, cgroup_free_bytes=limits)


def sample(work):
    if not sys.platform.startswith("linux"):
        raise ValueError("Linux resource counters required")
    return _snapshot(work)


def _shortages(probe, limits, staging=0, *, initial):
    ram = (limits["ram_reserve_mib"] + (limits["peak_mib"] if initial else 0)) * MIB
    swap = limits["swap_reserve_mib"] * MIB
    disk = (limits["disk_reserve_mib"] + (limits["work_mib"] if initial else 0)) * MIB + staging
    both = probe["cgroup_free_bytes"]["combined"]
    issues = []
    if probe["ram_bytes"] < ram:
        issues.append("RAM")
    if probe["swap_bytes"] < swap:
        issues.append("SWAP")
    if both is not None and both < ram + swap:
        issues.append("MEMSW")
    if probe["disk_bytes"] < disk:
        issues.append("DISK")
    return issues


def preflight(work, limits, staging=0):
    limits = budget(limits)
    if type(staging) is not int or staging < 0:
        raise ValueError("Invalid staging size")
    info = dict(schema="siliconforge.capacity.v1", budget=limits, staging_bytes=staging,
                release_allowed=False)
    try:
        initial = sample(work)
        reasons = _shortages(initial, limits, staging, initial=True)
    except (OSError, ValueError):
        return dict(info, status="INSUFFICIENT_SAMPLE", reasons=["COUNTERS"])
    return dict(info, initial=initial, reasons=reasons, status="BUDGET_REFUSED" if reasons else "PRECHECK_OK")


def save(path, record):
    """Keep one bounded snapshot even if the process is interrupted."""
    temp = None
    try:
        with tempfile.NamedTemporaryFile(dir=str(path.parent), mode="w", encoding="utf8", delete=False) as f:
            temp = Path(f.name)
            json.dump(record, f, sort_keys=True, indent=2)
            f.flush()
            os.fsync(f.fileno())
        os.replace(str(temp), str(path))
        temp = None
    finally:
        if temp is not None:
            try:
                temp.unlink()
            except FileNotFoundError:
                pass

def _members(pgid, proc=Path("/proc")):
    # Read only transient RSS numbers. The session leader remains unreaped,
    # so its process-group ID cannot have been reused while we send signals.
    n = pages = 0
    for node in proc.iterdir():
        if not node.name.isdigit():
            continue
        try:
            if node.stat().st_uid != os.geteuid():
                continue
            with (node/"stat").open("rb") as f:
                fields = f.read(8192).rsplit(b") ", 1)[-1].split()
        except (FileNotFoundError, ProcessLookupError):
            continue
        if len(fields) < 22:
            raise ValueError("Incomplete task counters")
        if int(fields[2]) == pgid and int(fields[3]) == pgid and fields[0] not in (b"Z", b"X"):
            n += 1
            pages += int(fields[21])
    return n, pages * os.sysconf("SC_PAGE_SIZE")


class _Child:
    """Own exactly the new group created below. Never take an external PID."""

    def __init__(self, argv, work, env, log):
        if sys.platform.startswith("linux") and not all(
                hasattr(os, key) for key in ("waitid", "WEXITED", "WNOHANG", "WNOWAIT", "P_PID", "killpg")):
            raise ValueError("Linux group ownership primitives unavailable")
        self.child = subprocess.Popen(argv, cwd=str(work), env=env, stdin=subprocess.DEVNULL,
                                      stdout=log, stderr=subprocess.STDOUT, start_new_session=True)

    def exited(self):
        # With WNOHANG a running child can produce either None or a waitid
        # result whose si_pid is zero on older Python/Linux combinations.
        info = os.waitid(os.P_PID, self.child.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT)
        if info is None or info.si_pid == 0:
            return False
        if info.si_pid != self.child.pid:
            raise ChildProcessError("Unexpected session leader")
        return True

    def members(self):
        return _members(self.child.pid)

    def finish(self):
        return self.child.wait(timeout=2)

    def _signal(self, sig):
        # Only a direct, unreaped session leader can authorize this operation.
        if self.child.returncode is not None:
            raise RuntimeError("Session leader already reaped")
        self.exited()
        if self.child.pid <= 1 or self.child.pid == os.getpgrp():
            raise RuntimeError("Invalid isolated session")
        try:
            os.killpg(self.child.pid, sig)
        except ProcessLookupError:
            pass

    def stop(self, grace):
        self._signal(signal.SIGTERM)
        deadline = time.monotonic() + grace
        while time.monotonic() < deadline:
            try:
                if self.exited() and not self.members()[0]:
                    return self.finish()
            except (ValueError, OSError):
                break
            time.sleep(0.05)
        self._signal(signal.SIGKILL)
        return self.finish()


@contextmanager
def _interrupts():
    previous = {}

    def interrupt(number, _frame):
        raise KeyboardInterrupt

    try:
        if threading.current_thread() == threading.main_thread():
            for sig in (signal.SIGTERM, getattr(signal, "SIGHUP", None)):
                if sig is not None:
                    previous[sig] = signal.signal(sig, interrupt)
        yield
    finally:
        for sig, handler in previous.items():
            signal.signal(sig, handler)


def _observe(child, work, limits, report):
    n, rss = child.members()
    probe = sample(work)
    report["samples"] += 1
    report["peak_group_rss_bytes"] = max(report["peak_group_rss_bytes"], rss)
    report["last"] = probe
    for k in ("ram_bytes", "swap_bytes", "disk_bytes"):
        report["minimum"][k] = min(report["minimum"][k], probe[k])
    reasons = _shortages(probe, limits, initial=False)
    if rss > limits["peak_mib"] * MIB:
        reasons.append("GROUP_RSS")
    if reasons:
        report["reasons"] = reasons
        return "DISK_PRESSURE" if reasons == ["DISK"] else "MEMORY_WARNING"
    if child.exited():
        # Recheck after waitid to distinguish a leader exiting during the
        # sample from a job that actually left a background worker behind.
        if n and child.members()[0]:
            report["reasons"] = ["LIVE_WORKER_AFTER_EXIT"]
            return "FAILED"
        return "EXITED"
    if not n:
        report["reasons"] = ["NO_GROUP_SAMPLE"]
        return "INSUFFICIENT_SAMPLE"
    report["live_samples"] += 1
    return "RUNNING"


def _memory_warning(log):
    # Scan bounded chunks, retaining no raw messages or tool paths.
    tail = b""
    log.flush()
    original = os.fstat(log.fileno())
    path = Path(log.name)
    if path.is_symlink() or not stat.S_ISREG(original.st_mode) or original.st_size > 32 << 30:
        raise ValueError("Invalid execution log")
    with path.open("rb") as source:
        if not os.path.samestat(original, os.fstat(source.fileno())):
            raise ValueError("Replaced execution log")
        remaining = original.st_size
        while remaining:
            block = source.read(min(65536, remaining))
            if not block:
                raise ValueError("Truncated execution log")
            remaining -= len(block)
            current = tail + block.lower()
            if b"less than 10% of physical memory" in current or b"about to use swap space" in current:
                return True
            tail = current[-64:]
        if source.read(1):
            raise ValueError("Changed execution log")
    return False


def supervise(stage, argv, work, env, log, raw_budget, path):
    limits = budget(raw_budget)
    initial = preflight(work, limits)
    report = dict(initial, schema="siliconforge.resource-monitor.v1", stage=stage, samples=0,
                  live_samples=0, peak_group_rss_bytes=0, exit_code=None)
    save(path, report)
    if report["status"] != "PRECHECK_OK":
        return report
    report["minimum"] = {k: initial["initial"][k] for k in ("ram_bytes", "swap_bytes", "disk_bytes")}
    start = time.monotonic()
    child = None
    with _interrupts():
        try:
            child = _Child(argv, work, env, log)
            while True:
                if time.monotonic() - start >= limits["timeout_s"]:
                    report.update(status="TIMEOUT", reasons=["WALL_CLOCK"])
                    break
                report["status"] = status = _observe(child, work, limits, report)
                if status == "EXITED":
                    rc = child.finish()
                    child = None
                    report["exit_code"] = rc
                    if rc != 0:
                        report.update(status="FAILED", reasons=["NONZERO_EXIT"])
                    elif not report["live_samples"]:
                        report.update(status="INSUFFICIENT_SAMPLE", reasons=["NO_LIVE_SAMPLE"])
                    elif _memory_warning(log):
                        report.update(status="MEMORY_WARNING", reasons=["EXTRACTOR_WARNING"])
                    else:
                        report.update(status="SUCCESS")
                    break
                if status != "RUNNING":
                    break
                report["elapsed_ms"] = int((time.monotonic() - start) * 1000)
                save(path, report)
                time.sleep(min(limits["poll_ms"]/1000, max(0, limits["timeout_s"] - time.monotonic() + start)))
        except (OSError, ValueError, subprocess.SubprocessError):
            if child is None and report["exit_code"] is None:
                report.update(status="FAILED", reasons=["LAUNCH_FAILED"])
            else:
                report.update(status="INSUFFICIENT_SAMPLE", reasons=["MONITOR_ERROR"])
        except BaseException:
            report.update(status="INTERRUPTED", reasons=["CANCELLED"])
            raise
        finally:
            if child is not None:
                try:
                    report["exit_code"] = child.stop(limits["grace_s"])
                except (OSError, ValueError, RuntimeError, subprocess.SubprocessError):
                    report["reasons"].append("CLEANUP_UNCONFIRMED")
            report["elapsed_ms"] = int((time.monotonic() - start) * 1000)
            save(path, report)
    return report


def main():
    parser = argparse.ArgumentParser(description="Inspect Linux extraction capacity without launching a tool.")
    parser.add_argument("budget", type=Path)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    try:
        if not args.directory.is_dir():
            raise ValueError("Choose an existing working directory")
        raw = json.loads(_text(args.budget))
        report = preflight(args.directory, raw)
    except (ValueError, OSError):
        print("Invalid resource budget or directory", file=sys.stderr)
        return 2
    print(json.dumps(report, sort_keys=True))
    return 0 if report["status"] == "PRECHECK_OK" else 2


if __name__ == "__main__":
    sys.exit(main())
