"""Read module ERC runs with a separate ASCII marker database and summary.

Only matching, complete runner evidence and an independently pinned rule set
can establish PASS. This reader does not execute a PDK or follow report paths.
"""
import hashlib
import re

from .reports import (_ERC_ERROR, _ID, _LVS_DIFFERENCE, _NUM, _RULE, _TOTAL,
                      _Invalid, _one, _rdb, _require, _text, _unknown, parse_lvs)

DB = "ERC_results.asc"
SUMMARY = "ERC_results.rep"
CONTEXT = (SUMMARY, "lvs.log", "lvs.report", "lvs.report.ext")
_FOOTER = re.compile(
    rf"^---[ \t]+QUERY DATABASE[ \t]*=[ \t]*\S+[ \t]+TOP CELL[ \t]*=[ \t]*({_ID})[ \t]*\n"
    rf"---[ \t]+TOTAL RULECHECKS EXECUTED[ \t]*=[ \t]*({_NUM})[ \t]*\n"
    rf"---[ \t]+TOTAL RESULTS GENERATED[ \t]*=[ \t]*{_TOTAL}[ \t]*\n"
    r"---[ \t]+ERC RESULTS DATABASE FILE[ \t]*=[ \t]*\./ERC_results\.asc[ \t]+\(ASCII\)[ \t]*\n"
    r"---[ \t]+ERC SUMMARY REPORT FILE[ \t]*=[ \t]*\./ERC_results\.rep[ \t]*$", re.M)
_INSTANCES = re.compile(
    r"^[ \t]*Error:[ \t]+Different numbers of instances(?:[ \t]+\(see below\))?\.[ \t]*$", re.M)


def _summary(text, top, rules):
    _one(r"^=+[ \t]+CALIBRE::ERC-H SUMMARY REPORT[ \t]*$", text, "erc_title")
    _require(_one(rf"^Layout Primary Cell:[ \t]+({_ID})[ \t]*$", text, "summary_primary")[1]
             == top, "erc_top_mismatch")
    start = _one(r"^---[ \t]+RULECHECK RESULTS STATISTICS[ \t]*$", text, "missing_rule_table")
    end = _one(r"^---[ \t]+SUMMARY[ \t]*$", text, "missing_summary")
    geom = _one(rf"^TOTAL Original Layer Geometries:[ \t]*{_TOTAL}[ \t]*$", text, "geometry_count")
    n = _one(rf"^TOTAL ERC RuleChecks Executed:[ \t]*({_NUM})[ \t]*$", text, "erc_scope")
    v = _one(rf"^TOTAL ERC RuleCheck Results Generated:[ \t]*{_TOTAL}[ \t]*$", text, "erc_total")
    _require(start.end() < end.start() < geom.start() < n.start() < v.start()
             and int(geom[1]) and not text[v.end():].strip(" \n\t\f=-"), "incomplete_summary")
    counts = {}
    expanded = 0
    for row in text[start.end():end.start()].splitlines():
        if not row.strip("- \t"):
            continue
        item = _RULE.fullmatch(row.strip())
        _require(item and item[1] not in counts, "invalid_summary_rule")
        raw, flat = int(item[2]), int(item[3] or item[2])
        _require(flat >= raw and bool(raw) == bool(flat), "invalid_expanded_count")
        expanded += flat
        counts[item[1]] = raw
    _require(int(n[1]) == len(rules) and counts == rules and sum(counts.values()) == int(v[1])
             and int(v[2] or v[1]) == expanded, "summary_database_mismatch")
    return expanded


def _transcript(text, top, stack, checks, count, expanded):
    params = {}
    for key, value in re.findall(r"^setenv[ \t]+(\S+)[ \t]+(.*)$", text, re.M):
        params.setdefault(key, set()).add(value.strip())
    _require(stack and all(params.get(k) == {v} for k, v in (
        ("LAYOUT_PRIMARY", top), ("BEOL_STACK", stack),
        ("RUN_ERC", "RUN_ALL"), ("ERC_OTHER", "TRUE"))), "erc_run_settings")
    begin = _one(r"^CALIBRE HIERARCHICAL ERC[ \t]*$", text, "missing_erc_start")
    path = _one(r"^ERC PATHCHK completed\..*$", text, "incomplete_pathchk")
    done = _one(r"^CALIBRE HIERARCHICAL ERC completed\..*$", text, "incomplete_erc")
    end = _one(r"^--- GRAND TOTAL .*LVS COMPARE TOTAL[ \t]+CPU TIME[ \t]*=.*$", text, "short_erc_log")
    groups = list(_FOOTER.finditer(text))
    _require(len(groups) == 2 and groups[0].groups() == groups[1].groups()
             and all(text.count("--- " + key) == 2 for key in (
                 "TOTAL RULECHECKS EXECUTED", "TOTAL RESULTS GENERATED",
                 "ERC RESULTS DATABASE FILE", "ERC SUMMARY REPORT FILE")),
             "inconsistent_erc_summaries")
    g = groups[0]
    _require(begin.end() < path.start() < done.start() < g.start() < groups[1].start()
             < end.start() and not text[end.end():].strip(), "incomplete_erc_log")
    _require(g[1] == top and int(g[2]) == checks and int(g[3]) == count
             and int(g[4] or g[3]) == expanded, "erc_total_mismatch")


def parse_block_erc(outputs, job, top, *, stack, expected_rules_sha256, source_top=None):
    """Validate raw bytes downloaded from one LVS invocation and its bound job."""
    rules = {}
    evidence = dict(format="calibre.erc.summary", primary=top, database=DB,
                    expected_rules_sha256=expected_rules_sha256, checks_complete=False,
                    count_unit="markers", context_sha256={})
    result = {key: job[key] for key in ("exit_code", "elapsed_ms", "oversized", "deck_sha256")
              if key in job}
    try:
        _require(type(job.get("exit_code")) is int and job["exit_code"] == 0
                 and not job.get("oversized"), "execution_or_report_limit")
        pins = job.get("report_sha256")
        _require(isinstance(pins, dict) and "erc.db" not in pins and "erc.db" not in outputs,
                 "ambiguous_erc_database")
        files = (DB, *CONTEXT)
        if "lvs.report.shorts" in outputs or "lvs.report.shorts" in pins:
            files += ("lvs.report.shorts",)
        texts = {}
        for name in files:
            b = outputs.get(name)
            _require(isinstance(b, bytes) and b and hashlib.sha256(b).hexdigest() == pins.get(name),
                     "erc_report_digest_mismatch")
            if name != DB:
                evidence["context_sha256"][name] = pins[name]
            texts[name] = _text(b.decode("latin1"))
        evidence["database_sha256"] = pins[DB]
        report = texts["lvs.report"]
        lvs = parse_lvs(report)
        _require(lvs["status"] in ("PASS", "FAIL") and lvs["evidence"]["layout_primary"] == top
                 and lvs["evidence"]["source_primary"] == (source_top or top), "invalid_lvs_context")
        if lvs["status"] == "FAIL":
            texts["lvs.report"] = _INSTANCES.sub("", _LVS_DIFFERENCE.sub("", report))
        _require(not any(_ERC_ERROR.search(t) for t in texts.values()), "erc_or_pathchk_execution_error")
        ext = texts["lvs.report.ext"]
        _require(_one(rf"""^LAYOUT NAME:.*\(['"]({_ID})['"]\)[ \t]*$""", ext, "missing_extraction_top")[1]
                 == top, "erc_top_mismatch")
        versions = {_one(r"^CALIBRE VERSION:[ \t]+(\S+).*$", texts[k], "missing_version")[1]
                    for k in (SUMMARY, "lvs.report", "lvs.report.ext")}
        _require(len(versions) == 1, "calibre_version_mismatch")
        result["tool_version"] = versions.pop()
        units, markers = _rdb(texts[DB], top, rules, discover=True)
        _require(0 < units < 2**53 and rules and sum(rules.values()) == len(markers),
                 "incomplete_erc_database")
        expanded = _summary(texts[SUMMARY], top, rules)
        _transcript(texts["lvs.log"], top, stack, len(rules), len(markers), expanded)
        scope = hashlib.sha256("\n".join(sorted(rules)).encode("ascii")).hexdigest()
        evidence.update(rdb_units_per_um=units, expanded_count=expanded, checks_executed=len(rules),
                        reported_count=len(markers), executed_rules_sha256=scope, stack=stack)
        _require(scope == expected_rules_sha256, "erc_rule_scope_mismatch")
        evidence["checks_complete"] = True
        return dict(result, status="FAIL" if markers else "PASS", count=len(markers),
                    evidence=evidence, rules=rules, violations=markers)
    except _Invalid as error:
        return dict(result, **_unknown(evidence, str(error)), rules={})
