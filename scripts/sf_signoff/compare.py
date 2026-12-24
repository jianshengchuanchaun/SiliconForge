"""Compare two local, completed full-chip DRC runs. No checker or network calls.

Usage: python -B scripts/sf_signoff/compare.py OLD_RUN NEW_RUN [--output FILE]
Counts are scoped to the same top, tool, settings, deck and check set. A marker
match means equal rule, kind and normalized integer geometry in the same RDB
frame. It does not identify a physical defect across changed hierarchies.
"""
import argparse
from collections import Counter
from contextlib import ExitStack
from dataclasses import dataclass
import json
import math
from pathlib import Path
import re
import struct
import sys

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    __package__ = "sf_signoff"

from .chip import HEX, MAX_LAYOUT, confirm_job, hash_file
from .flow import bound_verdict, compact, write_json
from .profile import digest, local_file, require
from .reports import _RULE, _TOTAL

SCHEMA = "siliconforge.drc-comparison.v1"
MIB = 1024 * 1024
# Only these run-specific paths may vary across otherwise identical settings.
_JOB_FILES = {"LAYOUT_PATH": "input.gds", "SUMMARY_REPORT": "drc.summary",
              "RESULTS_DATABASE": "drc.results", "ANTENNA_RESULTS": "antenna.results",
              "DENSITY_RESULTS": "density.results"}


def _json(path):
    def unique(pairs):
        result = dict(pairs)
        require(len(pairs) == len(result), "Duplicate JSON field")
        return result
    def invalid(_):
        raise ValueError("Non-finite JSON value")
    data = json.loads(path.read_bytes(), object_pairs_hook=unique, parse_constant=invalid)
    require(isinstance(data, dict), "Invalid run metadata")
    return data


def _fingerprint(value):
    return digest(json.dumps(value, sort_keys=True, allow_nan=False).encode())


def _file(root, name, limit, expected=None):
    path = local_file(root, name)
    require(0 < path.stat().st_size <= limit, "Empty or oversized comparison input")
    if expected is not None:
        require(hash_file(path) == expected, f"Digest mismatch for {name}")
    return path


_CELL = re.compile(rf"CELL\s+(\S+)\s+(?:\.+\s*)?TOTAL Result Count\s*=\s*{_TOTAL}", re.I)


def _verify_cells(rows, rules):
    """If exported, the optional cell breakdown must balance in both columns."""
    seen, current = set(), set()
    raw, expanded = Counter(), Counter()
    left = right = 0
    for row in rows.splitlines():
        if not row.strip(" -\t"):
            continue
        match = _CELL.fullmatch(row.strip())
        if match:
            require(left == right == 0 and match[1] not in seen, "Inconsistent cell subtotal")
            seen.add(match[1])
            current.clear()
            left, right = int(match[2]), int(match[3] or match[2])
            continue
        match = _RULE.fullmatch(row.strip())
        require(seen and match and match[1] in rules and match[1] not in current,
                "Invalid rule in DRC cell breakdown")
        key, n, m = match[1], int(match[2]), int(match[3] or match[2])
        require(m >= n and bool(m) == bool(n), "Invalid expanded cell count")
        current.add(key)
        raw[key] += n
        expanded[key] += m
        left -= n
        right -= m
    require(left == right == 0 and all((raw[r], expanded[r]) == rules[r] for r in rules),
            "Cell counts disagree with rule counts")


def _table(summary):
    """Recover both count columns after bound_verdict validates the report."""
    rules, skipped = {}, set()
    data = summary.decode("latin1").replace("\r\n", "\n").replace("\r", "\n")
    section = re.split(r"^---[ \t]+RULECHECK RESULTS STATISTICS[ \t]*$", data,
                       maxsplit=1, flags=re.I | re.M)[1]
    section = re.split(r"^---[ \t]+SUMMARY[ \t]*$", section, maxsplit=1, flags=re.I | re.M)[0]
    parts = re.split(r"^---[ \t]+RULECHECK RESULTS STATISTICS \(BY CELL\)[ \t]*$",
                     section, maxsplit=1, flags=re.I | re.M)
    for row in parts[0].splitlines():
        if not row.strip(" -\t"):
            continue
        match = _RULE.fullmatch(row.strip())
        if match:
            n, m = int(match[2]), int(match[3] or match[2])
            require(m >= n, "Invalid expanded rule count")
            rules[match[1]] = (n, m)
        else:
            # The shared parser only accepts NOT EXECUTED rows here.
            skipped.add(row.split()[1])
    total = re.search(rf"^TOTAL DRC Results Generated:[ \t]*{_TOTAL}[ \t]*$", data, re.I | re.M)
    require(total and sum(n for n, _ in rules.values()) == int(total[1])
            and sum(m for _, m in rules.values()) == int(total[2] or total[1]),
            "DRC totals disagree with rule counts")
    if len(parts) == 2:
        _verify_cells(parts[1], rules)
    return rules, skipped


def _scope(job, kit, run_id):
    options = job["settings"].copy()
    require(isinstance(options, dict) and options and job["rule_selection"] and job["schema"]
            and isinstance(job["command"], list) and job["command"]
            and all(isinstance(c, str) and c for c in job["command"]), "Missing checker settings")
    require(options.get("LAYOUT_PRIMARY", job["cell"]) == job["cell"]
            and options.get("BEOL_STACK", job["stack"]) == job["stack"]
            and options.get("LAYOUT_SYSTEM", "GDS") == "GDS", "Unbound DRC settings")
    for key, filename in _JOB_FILES.items():
        if key in options:
            path = options[key]
            require(path == filename or path.endswith(f"/{run_id}-drc/{filename}"),
                    "Unexpected path in job settings")
            options[key] = filename
    return _fingerprint([options, job["command"], job["rule_selection"],
                         kit["deck_versions"]["drc"], job["schema"]])


@dataclass
class _Run:
    info: dict
    rules: dict
    markers: Path | None


def _verify_transfers(dest, pins, job):
    """Check the fetch record without requiring host-only databases or reading logs."""
    manifest = "drc.artifacts.json"
    if manifest in pins or (dest / manifest).exists():
        require(re.fullmatch(HEX, pins[manifest]), "Unbound transfer manifest")
        entries = _json(_file(dest, manifest, MIB, pins[manifest]))
    else:
        entries = None
    for source, name in (("job.json", "drc.job.json"), ("drc.summary", "drc.summary"),
                         ("drc.results", "drc.results")):
        local = name in pins
        expected = pins[name] if source == "job.json" else job["report_sha256"].get(source)
        if not local and not expected and (not entries or source not in entries):
            continue
        require(re.fullmatch(HEX, expected) and (not local or pins[name] == expected),
                "Job and local report digest disagree")
        size = (dest / name).stat().st_size if local else None
        if entries is not None:
            item = entries[source]
            require(item["local"] is local and item["sha256"] == expected
                    and type(item["bytes"]) is int and item["bytes"] > 0
                    and (not local or item["bytes"] == size), "Invalid report transfer")
            size = item["bytes"]
        if "bytes" in job and source != "job.json" and size is not None:
            require(job["bytes"][source] == size, "Unexpected checker output size")


def _load(value):
    root = Path(value)
    if root.name == "result.json":
        root = root.parent
    root = root.resolve(strict=True)
    entry = _file(root, "result.json", MIB)
    result = _json(entry)
    run_id, kit, stage = result["run_id"], result["kit"], result["checked"]
    require(result["schema"] == "siliconforge.signoff.v1" and result["scope"] == "full_chip"
            and result["mode"] in ("drc", "both") and result["outcome"] == "CHECKED"
            and result["release_allowed"] is False and re.fullmatch(r"sf-[a-z0-9_-]+", run_id),
            "Expected a completed full-chip DRC run")
    require(kit["scope"] == "full_chip" and kit["schema"] == "siliconforge.pdk-check.v1"
            and kit["release_allowed"] is False and kit["cell"] == result["cell"]
            and kit["reference_sha256"] == stage["layout_sha256"]
            and type(kit["stack_confirmed"]) is bool and kit["stack"] and kit["kit"]
            and kit["deck_versions"]["drc"] and type(kit["dbu_m"]) in (float, int)
            and math.isfinite(kit["dbu_m"]) and kit["dbu_m"] > 0
            and all(re.fullmatch(HEX, kit[k]) for k in
                ("profile_sha256", "reference_sha256", "runner_sha256")), "Invalid kit binding")
    if (root / "request.json").exists():
        request = _json(_file(root, "request.json", MIB))
        require(request.get("outcome") == "SUBMITTED" and all(
            request[k] == result[k] for k in ("run_id", "kit", "mode", "cell", "scope", "release_allowed")),
            "Run does not match its request")
    _file(root, "input.gds", MAX_LAYOUT, stage["layout_sha256"])
    dest = root / "checked"
    require(dest.is_dir() and dest.resolve() == dest, "Invalid evidence directory")
    pins, drc = stage["report_sha256"], stage["drc"]
    for name in ("drc.summary", "drc.job.json"):
        require(re.fullmatch(HEX, pins[name]), "Unbound report or job")
    receipt = _file(dest, "drc.job.json", MIB, pins["drc.job.json"])
    summary = _file(dest, "drc.summary", 64*MIB).read_bytes()
    require(digest(summary) == pins["drc.summary"], "Summary digest mismatch")
    job = confirm_job(dest, "drc", kit, drc["exit_code"])
    require(job == _json(receipt) and job["input_sha256"]["input.gds"] == stage["layout_sha256"]
            and job["stack_confirmed"] is kit["stack_confirmed"]
            and re.fullmatch(HEX, job["deck_sha256"])
            and drc.get("deck_sha256", job["deck_sha256"]) == job["deck_sha256"],
            "Unexpected layout, deck or job metadata")
    if "remote_run" in drc:
        require(drc["remote_run"].endswith(f"/{run_id}-drc"), "Unexpected DRC run ID")
    # Older run manifests pin the deck only through the verified job receipt.
    verdict = bound_verdict("drc", {"drc": job}, {"drc.summary": summary}, kit["cell"])
    require(verdict["status"] in ("PASS", "FAIL") and type(drc["count"]) is int
            and all(drc[k] == verdict[k] for k in ("status", "count", "tool_version", "evidence")),
            "Final DRC status or evidence disagrees with the summary")
    expected = compact({**stage, "drc": verdict})["drc"]["rules"]
    require(drc["rules"] == expected, "Published rule counts disagree with the summary")
    if (dest / "evidence.json").exists():
        evidence = _json(_file(dest, "evidence.json", 64*MIB))
        require(compact(evidence) == stage and evidence["drc"]["violations"] == verdict["violations"],
                "Detailed run evidence disagrees with the summary or result")
    rules, skipped = _table(summary)
    ev = verdict["evidence"]
    require(len(rules) == ev["checks_executed"] and len(skipped) == ev["checks_not_executed"],
            "Incomplete DRC rule table")
    rdb = None
    name = "drc.results"
    report_hash = job["report_sha256"].get(name)
    if name in pins:
        require(re.fullmatch(HEX, pins[name]) and pins[name] == report_hash, "Unbound marker database")
        rdb = _file(dest, name, 64*MIB, pins[name])
    elif (dest / name).exists():
        raise ValueError("Local marker database absent from the run manifest")
    _verify_transfers(dest, pins, job)
    info = dict(run_id=run_id, result_sha256=hash_file(entry), profile_sha256=kit["profile_sha256"],
                job_sha256=pins["drc.job.json"], summary_sha256=pins["drc.summary"],
                rdb_sha256=report_hash, rdb_local=rdb is not None, cell=kit["cell"],
                layout_sha256=stage["layout_sha256"], dbu_m=kit["dbu_m"], kit=kit["kit"],
                stack=kit["stack"], stack_confirmed=kit["stack_confirmed"],
                deck_version=kit["deck_versions"]["drc"], deck_sha256=job["deck_sha256"],
                runner_sha256=job["runner_sha256"], tool_version=verdict["tool_version"],
                settings_sha256=_scope(job, kit, run_id), status=verdict["status"],
                checks_executed=ev["checks_executed"], checks_not_executed=len(skipped),
                executed_rules_sha256=ev["executed_rules_sha256"],
                skipped_rules_sha256=_fingerprint(sorted(skipped)),
                count=verdict["count"], expanded=sum(m for _, m in rules.values()))
    return _Run(info, rules, rdb)


def _rotation(points):
    """Least cyclic rotation, including repeated minima, in linear time."""
    n = len(points)
    seq = points + points
    i, j, k = 0, 1, 0
    while i < n and j < n and k < n:
        if seq[i+k] == seq[j+k]:
            k += 1
            continue
        if seq[i+k] > seq[j+k]:
            i += k+1
            if i == j:
                i += 1
        else:
            j += k+1
            if j == i:
                j += 1
        k = 0
    start = min(i, j)
    return seq[start:start+n]


# Store normalized, packed coordinate sequences rather than bounding boxes or
# probabilistic fingerprints. This preserves multiplicity and concave geometry.
_POINT = struct.Struct(">qq")
_COORD = rb"(-?[0-9]{1,16})"
_ROWS = {k: re.compile(rb"[ \t]+".join([_COORD]*n)) for k, n in ((b"p", 2), (b"e", 4))}
_HEADER = re.compile(rb"([pe])[ \t]+([0-9]{1,12})[ \t]+([0-9]{1,8})")
_MAX_LINE = 65536


def _line(f):
    line = f.readline(_MAX_LINE+1)
    require(line and len(line) <= _MAX_LINE and b"\0" not in line, "Short or invalid marker database")
    return line.strip()


def _shape_header(f, expected):
    m = _HEADER.fullmatch(_line(f))
    require(m and int(m[2]) == expected, "Invalid marker type or sequence")
    kind, size = m[1], int(m[3])
    require((3 if kind == b"p" else 1) <= size <= 65536, "Invalid marker vertex count")
    return kind, size


def _geometry(f, kind, size):
    points = []
    row = _ROWS[kind]
    for _ in range(size):
        line = _line(f)
        m = row.fullmatch(line)
        if not m:
            if line.startswith(b"CN"):
                raise ValueError("Unsupported cell transform in marker database")
            raise ValueError("Unsupported marker coordinates")
        a = _POINT.pack(int(m[1]), int(m[2]))
        if kind == b"p":
            points.append(a)
        else:
            b = _POINT.pack(int(m[3]), int(m[4]))
            points.append(a+b if a < b else b+a)
    if kind == b"p":
        if points[0] == points[-1]:
            points.pop()
        require(len(points) >= 3, "Short marker polygon")
        points = min(_rotation(points), _rotation(points[::-1]))
    else:
        points.sort()
    return kind + b"".join(points)


class _Index:
    """Seekable offsets let the two RDB files use different rule orders."""

    def __init__(self, stream, run):
        self.stream = stream
        header = _line(stream).removeprefix(b"\xef\xbb\xbf").split()
        require(len(header) == 2 and header[0] == run.info["cell"].encode()
                and header[1].isdigit() and 0 < int(header[1]) < 2**53,
                "Invalid marker top or scale")
        self.units = int(header[1])
        self.blocks = {}
        seen = set()
        while raw := stream.readline(_MAX_LINE+1):
            require(len(raw) <= _MAX_LINE, "Oversized marker rule name")
            if not raw.strip():
                continue
            name = raw.strip().decode("ascii")
            require(re.fullmatch(r"[!-~]{1,512}", name) and name not in seen and len(seen) < 65536,
                    "Invalid or duplicate marker rule")
            seen.add(name)
            fields = _line(stream).split(maxsplit=3)
            require(len(fields) >= 3 and all(x.isdigit() and len(x) <= 12 for x in fields[:3]),
                    "Bad marker block header")
            stored, total, descriptions = map(int, fields[:3])
            require(stored == total == run.rules.get(name, (0, 0))[0] and descriptions <= 65536,
                    "Incomplete or inconsistent marker database")
            for _ in range(descriptions):
                _line(stream)
            if not total:
                continue
            self.blocks[name] = (stream.tell(), total)
            for ordinal in range(1, total+1):
                _, size = _shape_header(stream, ordinal)
                for _ in range(size):
                    line = _line(stream)
                    if line.startswith(b"CN"):
                        raise ValueError("Unsupported cell transform in marker database")
        require(sum(n for _, n in self.blocks.values()) == run.info["count"],
                "Missing rule markers")

    def records(self, name):
        if name not in self.blocks:
            return
        offset, n = self.blocks[name]
        self.stream.seek(offset)
        for ordinal in range(1, n+1):
            yield _geometry(self.stream, *_shape_header(self.stream, ordinal))


def _counts(before, after, retained):
    n, m = before
    j, k = after
    return dict(before=n, after=j, delta=j-n, before_expanded=m, after_expanded=k,
                delta_expanded=k-m, retained=retained,
                added=None if retained is None else j-retained,
                removed=None if retained is None else n-retained)


def _compare(before, after):
    for field in ("cell", "dbu_m", "kit", "stack", "stack_confirmed", "deck_version", "deck_sha256",
                  "runner_sha256", "tool_version", "settings_sha256", "executed_rules_sha256",
                  "skipped_rules_sha256"):
        require(before.info[field] == after.info[field], f"Incomparable DRC runs: {field} differs")
    require(before.rules.keys() == after.rules.keys(), "Different rule sets")
    runs = [before, after]
    matched = 0 if all(r.markers for r in runs) else None
    changes = {}
    with ExitStack() as stack:
        indices = [_Index(stack.enter_context(r.markers.open("rb")), r) if r.markers else None
                   for r in runs]
        if matched is not None:
            require(indices[0].units == indices[1].units, "Different RDB grids")
        for name in sorted(before.rules):
            old, new = before.rules[name], after.rules[name]
            if old[0] == new[0] == 0:
                continue
            retained = None
            if matched is None:
                for index in indices:
                    if index:
                        for _ in index.records(name):
                            pass
            else:
                # Bound working memory to one rule on the smaller side. The
                # larger side streams directly past the remaining occurrences.
                small, big = indices if old[0] <= new[0] else indices[::-1]
                remaining = Counter(small.records(name))
                retained = 0
                for shape in big.records(name):
                    if remaining[shape]:
                        remaining[shape] -= 1
                        retained += 1
                matched += retained
                del remaining
            changes[name] = _counts(old, new, retained)
        for run, index in zip(runs, indices):
            run.info["rdb_units_per_um"] = index.units if index else None
            if run.markers:
                require(hash_file(run.markers) == run.info["rdb_sha256"], "Marker file changed")
    old, new = [(r.info["count"], r.info["expanded"]) for r in runs]
    return dict(schema=SCHEMA, before=before.info, after=after.info,
                marker_comparison="EXACT" if matched is not None else "UNAVAILABLE",
                totals=_counts(old, new, matched), rules=changes, release_allowed=False)


def compare(before, after):
    """Return raw, pre-waiver differences. Reject unverifiable or incompatible inputs."""
    try:
        return _compare(_load(before), _load(after))
    except (KeyError, AttributeError, TypeError, IndexError, UnicodeError, OSError,
            ArithmeticError, RecursionError, json.JSONDecodeError) as exc:
        raise ValueError("Invalid or missing full-chip run evidence") from exc


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--output", type=Path, help="Write an exclusive new JSON file")
    args = parser.parse_args(argv)
    try:
        data = compare(args.before, args.after)
        if args.output:
            write_json(args.output, data)
        else:
            print(json.dumps(data, indent=2))
    except (OSError, ValueError) as exc:
        message = str(exc) if type(exc) is ValueError else "Cannot create output file"
        print(json.dumps(dict(error="ComparisonRejected", message=message, release_allowed=False)),
              file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
