"""Conservative Calibre report readers. The runner must bind each file to its run.

No natural-language pass hints, file paths, tool log fragments or model votes are
accepted as verdicts. A syntactically valid report cannot authenticate itself.
"""
from collections import Counter
import hashlib
import re


class _Invalid(ValueError):
    pass


def _require(condition, reason):
    if not condition:
        raise _Invalid(reason)


def _one(pattern, text, reason):
    matches = re.finditer(pattern, text, re.M | re.I)
    first = next(matches, None)
    _require(first and next(matches, None) is None, reason)
    return first


def _text(data):
    _require(isinstance(data, str) and data.strip(), "empty_report")
    _require("\0" not in data, "binary_report")
    return data.lstrip("\ufeff").replace("\r\n", "\n").replace("\r", "\n")


def _unknown(evidence, reason):
    return {"status": "UNKNOWN", "count": None, "violations": [],
            "evidence": dict(evidence, reason=reason)}


_NUM = r"[0-9]{1,16}"
_ID = r"""[^\s'"\\/]{1,256}"""
_TOTAL = rf"({_NUM})(?:[ \t]*\(({_NUM})\))?"
_RULE = re.compile(rf"RULECHECK[ \t]+(\S+)[ \t]+(?:\.+[ \t]*)?TOTAL Result Count[ \t]*=[ \t]*{_TOTAL}",
                   re.I)


def _primary(line, expected):
    """Only identity-transformed primary markers have directly usable coordinates."""
    parts = line.split()
    return (len(parts) == 10 and parts[1] == expected
            and parts[2:] == ["c", "1", "0", "0", "1", "0", "0", "0"])


def _rdb(text, primary, rules, *, discover=False):
    """Parse ASCII polygon and edge markers. Never guess a child transformation."""
    lines = _text(text).strip().split("\n")
    header = lines[0].split()
    _require(len(header) == 2 and header[0] == primary, "rdb_primary_mismatch")
    _require(re.fullmatch(_NUM, header[1]) and int(header[1]) > 0, "bad_rdb_scale")
    units = int(header[1])
    markers = []
    index = 1
    remaining = rules.copy()
    while index < len(lines):
        rule = lines[index].strip()
        index += 1
        if not rule:
            continue
        _require(index < len(lines), "short_rdb_header")
        fields = lines[index].split(maxsplit=3)
        _require(len(fields) >= 3 and all(re.fullmatch(_NUM, n) for n in fields[:3]),
                 "bad_rdb_header")
        stored, total, description_lines = map(int, fields[:3])
        index += 1 + description_lines
        _require(index <= len(lines) and stored <= total, "invalid_rdb_count")
        if discover:
            _require(re.fullmatch(r"[!-~]{1,256}", rule) and rule not in rules
                     and len(rules) < 65536, "invalid_or_duplicate_erc_rule")
            _require(stored == total, "partial_erc_database")
            rules[rule] = total
            remaining[rule] = total
        # Some decks emit zero-count metadata blocks outside the rule table.
        if total == 0:
            continue
        _require(rule in remaining and total <= remaining[rule], "rdb_rule_mismatch")
        remaining[rule] -= total
        at_primary = True
        for ordinal in range(1, stored + 1):
            _require(index < len(lines), "short_rdb_record")
            shape = re.fullmatch(rf"([pe])\s+({_NUM})\s+({_NUM})", lines[index].strip())
            _require(shape, "unsupported_rdb_shape")
            _require(not discover or int(shape[2]) == ordinal, "invalid_erc_marker_sequence")
            polygon = shape[1] == "p"
            size = int(shape[3])
            index += 1
            _require(index < len(lines), "missing_coordinates")
            if lines[index].lstrip().startswith("CN "):
                at_primary = _primary(lines[index], primary)
                index += 1
            _require(size >= (3 if polygon else 1) and index + size <= len(lines),
                     "invalid_coordinate_count")
            xs, ys = [], []
            for line in lines[index:index + size]:
                points = line.split()
                _require(len(points) == (2 if polygon else 4)
                         and all(re.fullmatch(r"-?[0-9]{1,18}", n) for n in points),
                         "bad_rdb_coordinate")
                xs.extend(map(int, points[::2]))
                ys.extend(map(int, points[1::2]))
            index += size
            if at_primary:
                markers.append({"rule": rule, "count": 1, "kind": "polygon" if polygon else "edge",
                                "bbox_dbu": [min(xs), min(ys), max(xs), max(ys)]})
    return units, markers


def parse_drc(summary: str, rdb: str = "") -> dict:
    """Read a full DRC summary and optional ASCII results database.

    Coordinates use the RDB integer grid, whose units per micrometre are
    evidence.rdb_units_per_um. Convert to the design grid before using a box.
    Rule totals may include checks omitted from the marker database.
    """
    evidence = {"format": "calibre.drc", "primary": None, "checks_executed": None,
                "executed_rules_sha256": None,
                "rdb_units_per_um": None, "located_count": 0}
    try:
        data = _text(summary)
        _one(r"^=+[ \t]+CALIBRE::DRC(?:-[A-Z]+)?[ \t]+SUMMARY REPORT[ \t]*$", data, "drc_title")
        _one(r"^Calibre Version:[ \t]+\S+.*$", data, "missing_version")
        cell = _one(rf"^Layout Primary Cell:[ \t]+({_ID})[ \t]*$", data, "drc_primary")[1]
        evidence["primary"] = cell
        stats = _one(r"^---[ \t]+RULECHECK RESULTS STATISTICS[ \t]*$", data, "missing_rule_table")
        footer = _one(r"^---[ \t]+SUMMARY[ \t]*$", data, "missing_drc_footer")
        geometry = _one(rf"^TOTAL Original Layer Geometries:[ \t]*{_TOTAL}[ \t]*$", data, "geometry_count")
        checks = _one(rf"^TOTAL DRC RuleChecks Executed:[ \t]*({_NUM})[ \t]*$", data, "check_count")
        results = _one(rf"^TOTAL DRC Results Generated:[ \t]*{_TOTAL}[ \t]*$", data, "result_count")
        _require(stats.end() < footer.start() < geometry.start() < checks.start() < results.start(),
                 "unexpected_drc_structure")
        _require(not data[results.end():].strip(" \n\t\f=-"), "trailing_drc_output")
        _require(int(geometry[1]) > 0 and int(checks[1]) > 0, "empty_layout_or_no_checks")
        evidence["checks_executed"] = int(checks[1])
        count = int(results[1])
        _require((count > 0) == (int(results[2] or results[1]) > 0), "inconsistent_drc_totals")
        parts = re.split(r"^---[ \t]+RULECHECK RESULTS STATISTICS \(BY CELL\)[ \t]*$",
                         data[stats.end():footer.start()], flags=re.I | re.M)
        _require(len(parts) <= 2, "duplicate_by_cell_table")
        rules = Counter()
        skipped = set()
        for row in parts[0].splitlines():
            if not row.strip(" -\t"):
                continue
            skip = re.fullmatch(r"RULECHECK\s+(\S+)\s+(?:\.+\s*)?NOT EXECUTED", row.strip(), re.I)
            if skip:
                _require(skip[1] not in rules and skip[1] not in skipped, "duplicate_rule")
                skipped.add(skip[1])
                continue
            check = _RULE.fullmatch(row.strip())
            _require(check and check[1] not in rules and check[1] not in skipped, "invalid_rule_row")
            value = int(check[2])
            _require((value > 0) == (int(check[3] or check[2]) > 0), "inconsistent_rule_totals")
            rules[check[1]] = value
        _require(sum(rules.values()) == count, "rule_total_mismatch")
        _require(len(rules) == int(checks[1]), "incomplete_rule_table")
        # Rule IDs cannot contain whitespace. Include zero-hit checks, independent of order.
        evidence["executed_rules_sha256"] = hashlib.sha256("\n".join(sorted(rules)).encode("utf8")).hexdigest()
        evidence["checks_not_executed"] = len(skipped)
        if not count and len(parts) == 2:
            # A zero footer cannot override a positive result in a cell table.
            for row in parts[1].splitlines():
                if not row.strip(" -\t"):
                    continue
                _require(re.fullmatch(r"(?:CELL|RULECHECK)\s+\S+\s+(?:\.+\s*)?"
                                      r"TOTAL Result Count\s*=\s*0(?:\s*\(0\))?", row.strip(), re.I),
                         "conflicting_cell_totals")
        _require(not re.search(r"^\s*(?:FATAL|ERROR|ABORTED|INCOMPLETE|TERMINATED)\b", data, re.I | re.M),
                 "execution_error")
        violations = []
        if rdb:
            units, violations = _rdb(rdb, cell, rules)
            evidence.update(rdb_units_per_um=units, located_count=len(violations))
        remainder = rules - Counter(v["rule"] for v in violations)
        violations.extend({"rule": rule, "count": n, "kind": "unlocated", "bbox_dbu": None}
                          for rule, n in remainder.items())
        evidence["unlocated_count"] = count - evidence["located_count"]
        return {"status": "FAIL" if count else "PASS", "count": count,
                "violations": violations, "evidence": evidence}
    except _Invalid as exc:
        return _unknown(evidence, str(exc))



# The ERC database has no end marker. Bind its contents to the hierarchical
# checker transcript. The extraction and final summaries must agree.
_ERC_FOOTER = re.compile(
    rf"^---[ \t]+QUERY DATABASE[ \t]*=[ \t]*\S+[ \t]+TOP CELL[ \t]*=[ \t]*({_ID})[ \t]*\n"
    rf"---[ \t]+TOTAL RULECHECKS EXECUTED[ \t]*=[ \t]*({_NUM})[ \t]*\n"
    rf"---[ \t]+TOTAL RESULTS GENERATED[ \t]*=[ \t]*{_TOTAL}[ \t]*\n"
    r"---[ \t]+ERC RESULTS DATABASE FILE[ \t]*=[ \t]*erc\.db[ \t]+\(ASCII\)[ \t]*$",
    re.M | re.I)
_ERC_ERROR = re.compile(
    r"\b(?:ERROR\s+IN\s+PATHCHK|INVALID\s+PATHCHK|operation\s+aborted)\b"
    r"|\b(?:ERC|PATHCHK)\b[^\n]*(?:\b(?:aborted|failed|skipped|disabled|invalid|incomplete|error)\b"
    r"|not\s+executed|do\s+not\s+exist)"
    r"|^[ \t-]*(?:ERROR|FATAL|ABORTED|INCOMPLETE|TERMINATED)\b",
    re.M | re.I)
_LVS_DIFFERENCE = re.compile(
    r"^[ \t]*Error:[ \t]+(?:Different numbers of nets|Connectivity errors)"
    r"(?:[ \t]+\(see below\))?\.[ \t]*\r?$", re.M | re.I)


def _erc_transcript(text, cell, checks, count):
    enabled = _one(r"^[ \t]*#DEFINE[ \t]+ERCCHECK[ \t]+(\S+).*$", text, "erc_enable_option")
    _require(enabled[1].upper() == "YES", "erc_disabled")
    _one(r"^ERC MAXIMUM RESULTS[ \t]+ALL[ \t]*$", text, "erc_result_limit")
    top = _one(rf"""^LAYOUT PRIMARY[ \t]+['"]?({_ID})['"]?[ \t]*$""", text, "erc_layout_primary")
    _require(top[1] == cell, "erc_top_mismatch")
    start = _one(r"^CALIBRE HIERARCHICAL ERC[ \t]*$", text, "missing_erc_start")
    done = _one(r"^CALIBRE HIERARCHICAL ERC completed\..*$", text, "incomplete_erc")
    paths = _one(r"^ERC PATHCHK completed\..*$", text, "incomplete_pathchk")
    final = _one(r"^--- GRAND TOTAL .*LVS COMPARE TOTAL[ \t]+CPU TIME[ \t]*=.*$", text, "short_erc_log")
    summaries = list(_ERC_FOOTER.finditer(text))
    _require(len(summaries) == 2 and summaries[0].groups() == summaries[1].groups()
             and all(len(re.findall(rf"^---[ \t]+{title}\b", text, re.M | re.I)) == 2
                     for title in ("TOTAL RULECHECKS EXECUTED", "TOTAL RESULTS GENERATED",
                                   "ERC RESULTS DATABASE FILE")),
             "inconsistent_erc_summaries")
    _require(enabled.end() < start.start() < done.start() < paths.start()
             < summaries[0].start() < summaries[1].start() < final.start()
             and not text[final.end():].strip(), "incomplete_erc_log")
    entry = summaries[0]
    expanded = int(entry[4] or entry[3])
    _require(entry[1] == cell and int(entry[2]) == checks and checks > 0,
             "erc_rule_scope_mismatch")
    _require(int(entry[3]) == count and expanded >= count and bool(expanded) == bool(count),
             "erc_total_mismatch")
    return expanded


def parse_erc(db, log="", report="", extension="", *, expected_top=None, expected_rules=None,
              shorts=""):
    """Read Calibre ERC evidence independently of the LVS comparison verdict.

    Accept raw bytes or their Latin-1 decoding. expected_rules is the process
    profile's enabled ERC rule set, never inferred from the database being
    checked. Without it, observed markers can fail but zero cannot pass.
    """
    evidence = dict(format="calibre.erc", primary=None, count_unit="markers",
                    rdb_units_per_um=None, database_sha256=None, checks_executed=None,
                    executed_rules_sha256=None, checks_complete=False)
    rules = {}
    try:
        texts = []
        for raw in (db, log, report, extension, shorts):
            _require(isinstance(raw, (str, bytes)), "invalid_erc_input")
            texts.append(raw.decode("latin1") if isinstance(raw, bytes) else raw)
        db, log, report, extension, shorts = texts
        evidence["database_sha256"] = hashlib.sha256(db.encode("latin1")).hexdigest() if db else None
        _require(db.strip(), "missing_erc_database")
        header = _text(db).split("\n", 1)[0].split()
        _require(len(header) == 2 and re.fullmatch(_ID, header[0]), "invalid_erc_header")
        cell = evidence["primary"] = header[0]
        _require(expected_top is None or cell == expected_top, "erc_top_mismatch")
        counts = {}
        units, markers = _rdb(db, cell, counts, discover=True)
        _require(0 < units < 2**53 and counts and len(markers) == sum(counts.values()),
                 "incomplete_erc_database")
        rules = counts
        rule_hash = hashlib.sha256("\n".join(sorted(rules)).encode("ascii")).hexdigest()
        evidence.update(rdb_units_per_um=units, reported_count=len(markers), reported_checks=len(rules),
                        reported_rules_sha256=rule_hash)
        # These two whole lines belong only to an unsuccessful LVS comparison.
        # Never exempt extraction errors, extensions, logs or a mixed diagnostic.
        texts = [t.replace("\r\n", "\n").replace("\r", "\n") for t in texts]
        lvs = parse_lvs(report)
        if lvs["status"] == "FAIL":
            texts[2] = _LVS_DIFFERENCE.sub("", texts[2])
        _require(not any(_ERC_ERROR.search(t) for t in texts), "erc_or_pathchk_execution_error")
        _require(log.strip() and report.strip() and extension.strip(), "missing_erc_context")
        log, report, extension = map(_text, (log, report, extension))
        if shorts:
            _text(shorts)
        _require(lvs["status"] in ("PASS", "FAIL") and lvs["evidence"]["layout_primary"] == cell
                 and lvs["evidence"]["source_primary"] == cell, "invalid_lvs_context")
        ext_cell = _one(rf"""^LAYOUT NAME:.*\(['"]({_ID})['"]\)[ \t]*$""", extension, "missing_extraction_top")
        _require(ext_cell[1] == cell, "erc_top_mismatch")
        version = r"^CALIBRE VERSION:[ \t]+(\S+).*$"
        _require(_one(version, extension, "missing_extraction_version")[1]
                 == _one(version, report, "missing_lvs_version")[1], "different_extraction_version")
        expanded = _erc_transcript(log, cell, len(rules), len(markers))
        evidence.update(checks_executed=len(rules), executed_rules_sha256=rule_hash,
                        expanded_count=expanded)
        if expected_rules is not None:
            _require(isinstance(expected_rules, (list, tuple, set, frozenset)) and expected_rules
                     and all(isinstance(n, str) and re.fullmatch(r"[!-~]{1,256}", n)
                             for n in expected_rules) and len(set(expected_rules)) == len(expected_rules),
                     "invalid_expected_erc_rules")
            evidence["expected_rules_sha256"] = hashlib.sha256(
                "\n".join(sorted(expected_rules)).encode("ascii")).hexdigest()
            _require(set(rules) == set(expected_rules), "erc_rule_scope_mismatch")
            evidence["checks_complete"] = True
        _require(markers or evidence["checks_complete"], "unconfirmed_enabled_erc_rules")
        return dict(status="FAIL" if markers else "PASS", count=len(markers), rules=rules,
                    evidence=evidence, violations=markers)
    except (_Invalid, UnicodeError) as error:
        reason = str(error) if isinstance(error, _Invalid) else "invalid_erc_encoding"
        return dict(_unknown(evidence, reason), rules=rules)


def parse_lvs(report: str) -> dict:
    """Read the overall comparison and cell table. Count failed cells, not nets."""
    evidence = {"format": "calibre.lvs", "layout_primary": None, "source_primary": None,
                "count_unit": "incorrect_cells"}
    try:
        data = _text(report)
        _one(r"^[ \t]*#+[ \t]+C A L I B R E[ \t]+S Y S T E M[ \t]+#+[ \t]*$", data, "lvs_title")
        _one(r"^[ \t]*#+[ \t]+L V S[ \t]+R E P O R T[ \t]+#+[ \t]*$", data, "lvs_report_title")
        _one(r"^CALIBRE VERSION:[ \t]+\S+.*$", data, "missing_version")
        for name in ("layout", "source"):
            found = _one(rf"""^{name} NAME:.*\(['"]({_ID})['"]\)[ \t]*$""", data, name + "_primary")
            evidence[name + "_primary"] = found[1]
        overall = _one(r"^[ \t]*OVERALL COMPARISON RESULTS[ \t]*$", data, "lvs_overall")
        table = _one(r"^[ \t]*CELL[ \t]+SUMMARY[ \t]*$", data, "missing_cell_summary")
        end = _one(r"^[ \t]*SUMMARY[ \t]*$", data, "missing_lvs_footer")
        elapsed = _one(r"^[ \t]*Total Elapsed Time:[ \t]+[0-9.]+[ \t]+sec[ \t]*$", data, "missing_elapsed_time")
        _require(overall.end() < table.start() < end.start() < elapsed.start(), "unexpected_lvs_structure")
        _require(not data[elapsed.end():].strip(" \n\t\f*=-"), "trailing_lvs_output")
        section = data[overall.end():table.start()]
        banner = _one(r"^[ \t#]*\b(INCORRECT|CORRECT)\b[ \t#|]*$", section, "ambiguous_verdict")
        verdict = banner[1].upper()
        after_table = data[table.end():end.start()]
        headings = re.search(r"^[ \t]*Result[ \t]+Layout[ \t]+Source[ \t]*$", after_table, re.I | re.M)
        _require(headings, "missing_lvs_table_headings")
        cells = after_table[headings.end():].split("*****", 1)[0]
        rows = []
        for row in cells.splitlines():
            if not row.strip(" -\t"):
                continue
            found = re.fullmatch(rf"(INCORRECT|CORRECT)\s+({_ID})\s+({_ID})", row.strip(), re.I)
            _require(found, "unknown_cell_result")
            rows.append(found.groups())
        top = [row for row in rows if row[1:] == (evidence["layout_primary"], evidence["source_primary"])]
        _require(len(top) == 1 and top[0][0].upper() == verdict, "missing_or_conflicting_top")
        _require(not re.search(r"^\s*(?:FATAL|ABORTED|INCOMPLETE|TERMINATED)\b|\bNOT COMPARED\b",
                               data, re.M | re.I), "incomplete_comparison")
        if verdict == "CORRECT":
            _require(not re.search(r"\bINCORRECT\b|\bNOT EQUIVALENT\b|^\s*ERROR\s*:", data, re.I | re.M),
                     "conflicting_lvs_status")
        failures = [{"rule": "LVS_INCORRECT", "count": 1, "bbox_dbu": None, "kind": "unlocated",
                     "layout_cell": layout, "source_cell": source}
                    for result, layout, source in rows if result.upper() == "INCORRECT"]
        evidence["compared_cells"] = len(rows)
        return {"status": "FAIL" if failures else "PASS", "count": len(failures),
                "violations": failures, "evidence": evidence}
    except _Invalid as exc:
        return _unknown(evidence, str(exc))
