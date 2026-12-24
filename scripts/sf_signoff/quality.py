"""Decision policy for immutable RTL trials. No I/O or authority to launch tools."""
import math

from .profile import require


LIMITS = ("clamped_lookups", "max_cap_violations", "max_slew_violations")
PHYSICAL = ("drc", "lvs", "erc")


def count(value):
    require(type(value) is int and 0 <= value <= 2**63 - 1, "Invalid integer metric")
    return value


def finite(value):
    require(type(value) in (int, float) and math.isfinite(value), "Invalid timing metric")
    return value


def timing(t):
    """Preserve reported precision. Unknown coverage is never a positive slack."""
    if t is None:
        return {"status": "NOT_RUN"}
    require(t["schema"] == "siliconforge.sta.v1" and t["estimated"] is True
            and t["release_allowed"] is False and t["binding"]["stage"] == "pre_fill_routing"
            and finite(t["period_ns"]) > 0, "Expected a bound route timing estimate")
    v = {k: t[k] for k in ("status", "estimated", "period_ns", "binding", "synthetic")}
    for k in LIMITS:
        v[k] = count(t[k])
    bad = False
    for k in ("setup", "hold"):
        path = t[k]
        n, total = count(path["violations"]), count(path["endpoints"])
        w, s = finite(path["wns_ns"]), finite(path["tns_ns"])
        require(total > 0 and n <= total and ((n == 0 and w >= 0 and s == 0)
                or (n > 0 and s <= w < 0)), "Inconsistent STA violation totals")
        bad |= bool(n)
        v[k] = {f: path[f] for f in
                ("endpoint", "endpoints", "violations", "wns_ns", "tns_ns", "corner")}
    limited = any(v[k] for k in LIMITS)
    expected = "INCONCLUSIVE" if limited else "FAIL" if bad else "PASS"
    require(t["status"] == expected, "STA status differs from limits and path metrics")
    corners = {}
    for c in t["corners"]:
        name = c["corner"]
        require(isinstance(name, str) and name and name not in corners, "Duplicate or unnamed corner")
        corners[name] = {k: count(c[k]) for k in LIMITS}
        corners[name].update({k: finite(c[k]) for k in ("setup_ns", "hold_ns")})
    require(corners and all(v[k]["corner"] in corners for k in ("setup", "hold")),
            "Incomplete STA corner coverage")
    for k in ("setup", "hold"):
        require(min(row[k + "_ns"] for row in corners.values()) == v[k]["wns_ns"],
                "Corner minimum differs from STA summary")
    v["corners"] = corners
    return v


def diagnose(checks):
    issues = []
    def issue(category, advice, **details):
        issues.append(dict(category=category, advice=advice, **details))

    drc = checks["drc"]
    density = {r: n for r, n in drc["active_rules"].items()
               if "CFILL" in r or ".DEN." in r or ".DEN_" in r}
    if density:
        issue("DRC_DENSITY", "只在副本应用工艺指定的填充流程，核对填充差异后重跑全部物理检查。",
              count=sum(density.values()))
    if drc["count"] > sum(density.values()):
        issue("DRC_GEOMETRY", "检查原始规则和标记，仅尝试规则清单覆盖的布局布线方案。",
              count=drc["count"] - sum(density.values()))
    if checks["lvs"]["status"] != "PASS":
        issue("LVS_MISMATCH", "核对端口、电源和 CDL。未获得该报告专属修复方案前停止自动重试。")
    if checks["erc"]["status"] != "PASS":
        issue("ERC_FAILURE", "核对供电、体偏置和电气连接。禁止放宽电压假设或屏蔽规则。")
    sta = checks["sta"]
    if sta["status"] == "NOT_RUN":
        issue("STA_NOT_RUN", "补充已绑定的 Liberty 和 SDC 后重新执行时序分析。")
        return issues
    for k, advice in (("setup", "减小关键路径负载或线长，保持时钟周期不变。"),
                      ("hold", "检查时钟偏斜和过短路径，尝试保持逻辑极性的缓冲。")):
        if sta[k]["violations"]:
            issue("STA_" + k.upper(), advice, **sta[k])
    for key, advice in zip(LIMITS, ("消除查表越界后重算，当前时序不具备通过条件。",
                                    "减小驱动负载或调整扇出。", "复核转换时间和缓冲分配。")):
        if sta[key]:
            issue("STA_" + key.upper(), advice, count=sta[key])
    return issues


def metrics(checks):
    """Compare deficits, not positive slack. No rounding or tolerance near zero."""
    for kind in PHYSICAL:
        yield kind + ".count", checks[kind]["count"]
        for rule, n in checks[kind]["active_rules"].items():
            yield kind + ".rule." + rule, n
    t = checks["sta"]
    if t["status"] == "NOT_RUN":
        return
    for k in LIMITS:
        yield "sta." + k, t[k]
    for k in ("setup", "hold"):
        p = t[k]
        for key in ("wns_ns", "tns_ns"):
            yield f"sta.{k}.{key}", min(0, p[key])
        yield f"sta.{k}.violations", p["violations"]
    for name, c in t["corners"].items():
        for key in LIMITS:
            yield f"corner.{name}.{key}", c[key]
        for k in ("setup_ns", "hold_ns"):
            yield f"corner.{name}.{k}", min(0, c[k])


def evaluate(a, b):
    """A better total never masks a new rule failure or a worse corner."""
    old, new = a["sta"], b["sta"]
    require(set(old.get("corners", {})) == set(new.get("corners", {})) and
            old.get("period_ns") == new.get("period_ns") and
            old.get("synthetic") == new.get("synthetic"), "Changed timing scope")
    if old["status"] != "NOT_RUN":
        require(all(old[k]["endpoints"] == new[k]["endpoints"] for k in ("setup", "hold")),
                "Changed endpoint coverage")
    before, after = dict(metrics(a)), dict(metrics(b))
    worse, better = [], []
    for key in sorted(before.keys() | after.keys()):
        x, y = before.get(key, 0), after.get(key, 0)
        if x != y:
            delta = dict(metric=key, before=x, after=y)
            gain = y > x if key.endswith("_ns") and ".rule." not in key else y < x
            (better if gain else worse).append(delta)
    passed = all(b[k]["status"] == "PASS" for k in (*PHYSICAL, "sta"))
    # Never promote a design with a known schematic mismatch.
    promoted = bool(better) and not worse and b["lvs"]["status"] == "PASS"
    status = ("CHECKS_PASSED" if promoted and passed else "IMPROVED" if promoted else "REJECTED")
    return dict(status=status, accepted=promoted, preferred="candidate" if promoted else "baseline",
                regressions=worse, improvements=better)
