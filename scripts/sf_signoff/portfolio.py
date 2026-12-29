"""Compare physically checked ECO alternatives against the pinned source design."""
from .bind import parse, read_file
from .profile import require
from .quality import finite

POLICY = "mcmm-eco-v1"
STRATEGIES = ("tapered_trunks", "distributed_load", "gate_sizing")


def enabled(plan):
    require(plan.get("policy") in (None, POLICY), "Unknown ECO policy")
    if plan.get("policy") != POLICY:
        require(not any(x.get("strategy") in STRATEGIES for x in plan["candidates"]),
                "Missing portfolio policy")
        return False
    require(plan["setup_min_ns"] == 1.8 and plan["max_area_pct"] == 1.0
            and tuple(i["strategy"] for i in plan["candidates"]) == STRATEGIES,
            "Changed portfolio or acceptance condition")
    return True


def mapping(source, trial, item, old, new):
    """Prove the mapped instance graph is unchanged except for named drive substitutions."""
    require(old["top"] == new["top"] and old["layout_sha256"] != new["layout_sha256"],
            "No physical change, or changed top")
    if item["strategy"] != "gate_sizing":
        require(old["mapped_sha256"] == new["mapped_sha256"], "Unexpected remapping")
        return
    def graph(folder, design):
        synth = parse(read_file(folder / "db/r4/artifacts/synth.json", 32 << 20))
        require(synth["mapped_sha256"] == design["mapped_sha256"], "Unexpected graph")
        by_name = {gate["name"]: gate for gate in synth["instances"]}
        require(len(by_name) == len(synth["instances"]), "Duplicate instance")
        return by_name
    base = graph(source, old)
    gates = graph(trial, new)
    changed = set()
    for delta in item["resize"]:
        name = delta["instance"]
        require(name not in changed and base[name]["master"] == delta["from"]
                and delta["to"] != delta["from"], "Invalid sizing request")
        changed.add(name)
        base[name]["master"] = delta["to"]
    require(changed and base == gates, "Unexpected connectivity or unplanned drive change")


def areas(before, after):
    """Integer comparisons. Enforce both die and active-cell area budgets."""
    def values(x):
        a, b, c, d = x["die"]
        active = x["active_area_dbu2"]
        require(all(type(v) is int for v in (a, b, c, d, active))
                and c > a and d > b and active > 0, "Invalid geometry for area")
        return ((c-a)*(d-b), active)
    ar = values(before)
    br = values(after)
    return dict(base_die_dbu2=ar[0], die_dbu2=br[0], base_active_dbu2=ar[1], active_dbu2=br[1],
                growth_pct=100*(br[0]-ar[0])/ar[0], active_growth_pct=100*(br[1]-ar[1])/ar[1],
                within_budget=all(y*100 <= x*101 for x,y in zip(ar,br)))


def matrix(invoke, exe, trial, row, target):
    m = invoke(exe, "mcmm", trial / "db", str(target), "1.8")
    require(m["binding"]["verify_head"] == row["head"]
            and m["binding"]["checked_sha256"] == row["checked_sha256"]
            and m["functional_files"]["postfill.spef"] == row["spef_sha256"]
            and m["scenario_count"] == 2 * len(row["corners"]) == len(m["scenarios"])
            and abs(m["functional"]["hold_ps"] - row["hold_ps"]) < 1e-7
            and abs(m["functional"]["setup_ns"] - row["setup_ns"]) < 1e-10, "Unbound timing matrix")
    require(m["target"] == dict(hold_ps=target, setup_ns=1.8)
            and m["estimated"] is True and m["signoff"] is False and m["release_allowed"] is False
            and m["generated_stress"] is True and coverage(m)
            and {q["corner"] for q in m["scenarios"]} == {q["corner"] for q in row["corners"]},
            "Unexpected mode, corner or threshold")
    row["mcmm"] = m


def coverage(m):
    scenes = m["scenarios"]
    modes = {"functional", "stress"}
    corners = {q["corner"] for q in scenes}
    return (len(corners) >= 2 and m["mode_count"] == 2 and m["corner_count"] == len(corners)
            and m["scenario_count"] == len(scenes) == 2*len(corners)
            and {(q["mode"], q["corner"]) for q in scenes} == {(x, y) for x in modes for y in corners}
            and len({q["endpoints"] for q in scenes}) == 1 and scenes[0]["endpoints"] > 0
            and abs(min(finite(q["hold_ps"]) for q in scenes) - finite(m["hold_ps"])) < 1e-7
            and abs(min(finite(q["setup_ns"]) for q in scenes) - finite(m["setup_ns"])) < 1e-10)


def annotate(invoke, exe, source, trial, first, row, target):
    matrix(invoke, exe, trial, row, target)
    d = invoke(exe, "layout-diff", source / "db", first["head"], first["checked_sha256"],
               trial / "db", row["head"], row["checked_sha256"])
    require(d["changed_nets"] > 0 and d["base"]["head"] == first["head"] and d["candidate"]["head"] == row["head"],
            "No verified physical change")
    row.update(area=areas(d["base"], d["candidate"]), diff=d)


def qualify(row, target):
    m = row["mcmm"]
    return (row["area"]["within_budget"] is True and m["target_met"] is True and coverage(m)
            and m["sta"] == "PASS" and finite(m["setup_ns"]) >= 1.8 and finite(m["hold_ps"]) >= target
            and all(c["status"] == "PASS" and c["target_met"] is True
                    and all(type(c[key]) is int and c[key] == 0 for key in
                            ("hold_below_target", "setup_below_target", "max_cap_violations",
                             "max_slew_violations", "clamped_lookups", "hold_violations", "setup_violations"))
                    and finite(c["hold_ps"]) >= target and finite(c["setup_ns"]) >= 1.8
                    for c in m["scenarios"]))


def leaderboard(rows):
    eligible = [r for r in rows if r.get("target_met") is True]
    return [r["id"] for r in sorted(eligible, key=lambda r: (
        -r["mcmm"]["hold_ps"], -r["mcmm"]["setup_ns"], r["area"]["growth_pct"], r["cap_ff"], r["id"]))]

