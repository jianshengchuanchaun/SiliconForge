"""Read a bounded marker preview from a completed, remote-only full-chip DRC.

python -I -B scripts/sf_signoff/sample.py RUN_DIR --eda-host USER@HOST [--per-rule 32]

The first markers in each rule are for navigation only. Never replace a report
or infer a verdict from the preview. The remote worker needs Python 3.8 and
GNU grep, and opens only the selected run's drc.results for reading.
"""
import argparse
import base64
import gzip
import hashlib
import inspect
import io
import json
import os
from pathlib import Path
import re
import shlex
import stat
import subprocess
import sys
import tempfile

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    __package__ = "sf_signoff"

from . import chip, compare
from .profile import digest, require

SCHEMA = "siliconforge.drc-sample.v1"
LIMIT = 64 * 1024**2


# The following functions are also shipped to an isolated Python 3.8 worker.
# No input-derived text is interpolated into executable code or shell arguments.
def _need(ok, reason):
    if not ok:
        raise ValueError(reason)


def _grep(stream, rules):
    # One C-locale scan for all rule names. Include both LF and CRLF forms.
    # Use the already-open file descriptor so a changed path cannot redirect grep.
    fd = stream.fileno()
    patterns = b"".join(name.encode("ascii") + suffix for name in rules
                        for suffix in (b"\n", b"\r\n"))
    result = subprocess.run(
        ["/usr/bin/grep", "-a", "-b", "-x", "-F", "-m", str(len(rules) + 1),
         "-f", "-", "--", "/proc/self/fd/" + str(fd)],
        input=patterns, capture_output=True, pass_fds=(fd,), env={"LC_ALL": "C"}, timeout=1800)
    _need(result.returncode == 0, "rule_scan_failed")
    offsets = {}
    for row in result.stdout.splitlines():
        pos, sep, raw = row.partition(b":")
        key = raw.decode("ascii")
        _need(sep and pos.isdigit() and key in rules and key not in offsets, "ambiguous_rule_offset")
        offsets[key] = int(pos)
    _need(offsets.keys() == rules.keys(), "missing_rule_offset")
    return offsets


def _extract(stream, job, offsets=None):
    """Seek to the sampled prefixes, or revalidate a compact local stream."""
    def line():
        raw = stream.readline(65537)
        _need(raw and len(raw) <= 65536 and b"\0" not in raw, "invalid_rdb_line")
        return raw.strip()

    def number(token):
        _need(token.isdigit() and len(token) <= 16, "invalid_unsigned_number")
        return int(token)

    data = bytearray()

    def emit(fields):
        data.extend(b" ".join(fields) + b"\n")
        _need(len(data) <= LIMIT, "preview_byte_limit")

    stream.seek(0)
    first = line()
    if first.startswith(b"\xef\xbb\xbf"):
        first = first[3:]
    header = first.split()
    top = job["cell"].encode("ascii")
    _need(len(header) == 2 and header[0] == top and 0 < number(header[1]) < 2**53,
          "rdb_top_or_scale_mismatch")
    emit(header)
    rules = job["rules"]
    left = set(rules)
    remaining = 8_000_000  # coordinate pairs, matching the viewer's memory budget
    for offset in (sorted(offsets.values()) if offsets is not None else [None] * len(rules)):
        if offset is not None:
            _need(offset >= stream.tell(), "overlapping_rule_blocks")
            stream.seek(offset)
        name = line().decode("ascii")
        _need(name in left and (offset is None or offsets[name] == offset), "invalid_rule_header")
        left.remove(name)
        fields = line().split(maxsplit=3)
        _need(len(fields) >= 3, "short_rule_header")
        stored, total, notes = map(number, fields[:3])
        take = min(job["per_rule"], rules[name])
        expected = rules[name] if offset is not None else take
        _need(stored == total == expected and notes <= 65536, "rule_count_mismatch")
        for _ in range(notes):
            line()
        emit([name.encode("ascii")])
        n = str(take).encode("ascii")
        emit([n, n, b"0"])
        for index in range(1, take + 1):
            fields = line().split()
            _need(len(fields) == 3 and number(fields[1]) == index, "marker_sequence_mismatch")
            kind, rows = fields[0].lower(), number(fields[2])
            _need(kind in (b"e", b"p") and (3 if kind == b"p" else 1) <= rows <= 65536,
                  "unsupported_marker")
            width = 2 if kind == b"p" else 4
            remaining -= rows * (width // 2)
            _need(remaining >= 0, "preview_coordinate_limit")
            emit([kind, str(index).encode("ascii"), str(rows).encode("ascii")])
            for row in range(rows):
                coords = line().split()
                if not row and coords[:1] == [b"CN"]:
                    _need(coords == [b"CN", top, b"c", b"1", b"0", b"0", b"1", b"0", b"0", b"0"],
                          "unsupported_cell_transform")
                    coords = line().split()
                _need(len(coords) == width and all(re.fullmatch(rb"-?[0-9]{1,16}", c)
                                                   and abs(int(c)) < 2**53 for c in coords),
                      "invalid_marker_coordinates")
                emit(coords)
    _need(not left and (offsets is not None or not stream.read(1)), "incomplete_or_extra_rules")
    return bytes(data)


def _read_source(path, job, scan=_grep):
    def stamp(s):
        return (s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns)

    before = os.stat(path, follow_symlinks=False)
    _need(stat.S_ISREG(before.st_mode) and before.st_size == job["bytes"], "unexpected_source_file")
    fd = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0))
    with os.fdopen(fd, "rb") as stream:
        opened = os.fstat(fd)
        # Windows can expose different ctime semantics through stat and fstat.
        # Check each timestamp against the same interface after extraction.
        _need(os.path.samestat(opened, before) and opened.st_size == before.st_size
              and opened.st_mtime_ns == before.st_mtime_ns, "changed_source_file")
        h = hashlib.sha256()
        for block in iter(lambda: stream.read(4 * 1024**2), b""):
            h.update(block)
        _need(h.hexdigest() == job["source_sha256"], "source_digest_mismatch")
        stream.seek(0)
        offsets = scan(stream, job["rules"])
        sample = _extract(stream, job, offsets)
        _need(stamp(opened) == stamp(os.fstat(fd))
              and stamp(before) == stamp(os.stat(path, follow_symlinks=False)),
              "changed_source_file")
    return sample


def _remote():
    body = sys.stdin.buffer.read()
    job = json.loads(body)
    _need(re.fullmatch(r"sf-[a-z0-9_-]+", job["run_id"]), "invalid_run")
    folder = os.path.join(os.path.expanduser("~"), ".local/share/siliconforge/runs",
                          job["run_id"] + "-drc")
    _need(not os.path.islink(folder), "invalid_run_directory")
    marker = b"\nSF_SAMPLE " + hashlib.sha256(body).hexdigest().encode("ascii") + b" "
    try:
        data = _read_source(os.path.join(folder, "drc.results"), job)
    except ValueError as exc:
        reason = str(exc)
        if re.fullmatch("[a-z_]{1,64}", reason):
            sys.stdout.buffer.write(marker + b"ERROR " + reason.encode("ascii"))
            return
        raise
    sys.stdout.buffer.write(marker + hashlib.sha256(data).hexdigest().encode("ascii") + b"\n" + data)


def _worker_source():
    code = "import hashlib, json, os, re, stat, subprocess, sys\nLIMIT = %d\n" % LIMIT
    return code + "\n".join(inspect.getsource(f) for f in
                           (_need, _grep, _extract, _read_source, _remote)) + "\n_remote()\n"


def _fetch(host, job):
    encoded = base64.b64encode(gzip.compress(_worker_source().encode())).decode("ascii")
    code = 'import base64,gzip;exec(gzip.decompress(base64.b64decode("' + encoded + '")))'
    command = chip.ssh(host) + ["/usr/bin/python3 -I -B -c " + shlex.quote(code)]
    body = json.dumps(job, allow_nan=False).encode()
    reply = subprocess.run(command, input=body, capture_output=True, timeout=3600)
    require(reply.returncode == 0 and len(reply.stdout) <= LIMIT + 8192, "Remote worker failed")
    _, tag, payload = reply.stdout.partition(b"\nSF_SAMPLE " + digest(body).encode("ascii") + b" ")
    require(tag, "Unexpected worker response")
    if re.fullmatch(rb"ERROR [a-z_]{1,64}", payload):
        raise ValueError("Remote sampling rejected: " + payload[6:].decode("ascii"))
    expected, _, data = payload.partition(b"\n")
    require(0 < len(data) <= LIMIT and expected == digest(data).encode("ascii"),
            "Invalid or incomplete sample transfer")
    return data


def _request(root, per_rule):
    run = compare._load(root)
    info = run.info
    require(run.markers is None and not (root / "checked" / "drc.results").is_symlink()
            and info["count"] > 0, "Expected remote-only, nonempty DRC results")
    result = compare._json(compare._file(root, "result.json", compare.MIB, info["result_sha256"]))
    stage = result["checked"]
    require(stage["drc"].get("remote_run") == f'{chip.HOME}/runs/{info["run_id"]}-drc',
            "Unexpected remote DRC run")
    manifest = "drc.artifacts.json"
    require(manifest in stage["report_sha256"], "Missing remote transfer manifest")
    transfers = compare._json(compare._file(root / "checked", manifest, compare.MIB,
                                            stage["report_sha256"][manifest]))
    require("drc.results" in transfers, "No remote marker transfer record")
    item = transfers["drc.results"]
    require(item["local"] is False and item["sha256"] == info["rdb_sha256"],
            "Missing or mismatched remote results digest")
    rules = {name: count for name, (count, _) in run.rules.items() if count}
    count = sum(min(per_rule, n) for n in rules.values())
    require(0 < count <= 1_500_000 and len(rules) <= 65536 and sum(rules.values()) == info["count"]
            and all(re.fullmatch(r"[!-~]{1,512}", key) for key in rules),
            "Invalid rule names or excessive preview size")
    index = {k: info[k] for k in ("run_id", "cell", "layout_sha256", "result_sha256", "summary_sha256")}
    index.update(schema=SCHEMA, source_sha256=item["sha256"], source_count=info["count"],
                 sample_count=count, per_rule=per_rule, release_allowed=False)
    job = dict(run_id=info["run_id"], cell=info["cell"], bytes=item["bytes"],
               source_sha256=item["sha256"], rules=rules, per_rule=per_rule)
    return index, job


def sample(run_dir, host, per_rule=32):
    require(type(per_rule) is int and 0 < per_rule < 2**64, "Expected a positive per-rule limit")
    root = Path(run_dir).resolve(strict=True)
    index, job = _request(root, per_rule)
    preview = root / "preview"
    require(not preview.exists() and not preview.is_symlink(), "Preview already exists")
    data = _fetch(host, job)
    require(_extract(io.BytesIO(data), job) == data, "Invalid preview geometry or counts")
    require(_request(root, per_rule) == (index, job), "DRC evidence changed during sampling")
    index["sample_sha256"] = digest(data)
    with tempfile.TemporaryDirectory(dir=root, prefix=".sf-sample-") as tmp:
        stage = Path(tmp) / "preview"
        stage.mkdir(mode=0o700)
        (stage / "sample.rdb").write_bytes(data)
        compare.write_json(stage / "index.json", index)
        require(not preview.exists() and not preview.is_symlink(), "Preview already exists")
        stage.rename(preview)
    return index


def main():
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("run_dir", type=Path)
    parser.add_argument("--eda-host", required=True)
    parser.add_argument("--per-rule", type=int, default=32)
    args = parser.parse_args()
    try:
        print(json.dumps(sample(args.run_dir, args.eda_host, args.per_rule), allow_nan=False))
        return 0
    except Exception as exc:
        # Do not echo paths, raw records, private rule names or SSH diagnostic output.
        message = "Cannot sample. Check run evidence, host access and the remote marker database."
        if type(exc) is ValueError and re.fullmatch(r"Remote sampling rejected: [a-z_]+", str(exc)):
            message = str(exc)
        print(message, file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
