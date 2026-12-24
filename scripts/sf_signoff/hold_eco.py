"""Recommend a *new*, unverified physical candidate from a bound local STA report.

Only standard Python modules are used so this works in the isolated host adapter.
No subprocesses, remote checks or changes to the SDC or original DB.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path, PurePosixPath
import re
import sys

SCHEMA = "siliconforge.hold_eco.v1"
POLICY = "siliconforge.hold_eco_policy.v1"
DEFAULTS = dict(stage="auto", target_ps=100, span_um=47, max_targets=64,
                congestion_effort=1, sink_weight=4, max_extra_rows=0)


def require(ok, cause):
    if not ok:
        raise ValueError(cause)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def encode(obj):
    return (json.dumps(obj, sort_keys=True, indent=2, allow_nan=False) + "\n").encode()


def unique(items):
    obj = dict(items)
    require(len(obj) == len(items), "Duplicate JSON keys")
    return obj


def parse(raw):
    obj = json.loads(raw.decode("utf-8-sig"), object_pairs_hook=unique,
                     parse_constant=lambda _: require(False, "Non-finite number"))
    require(isinstance(obj, dict), "Expected a JSON object")
    return obj


def read(path, limit=4 << 20):
    require(path.is_file() and not path.is_symlink() and 0 < path.stat().st_size <= limit,
            "Missing or invalid file")
    with path.open("rb") as f:
        raw = f.read(limit + 1)
    require(0 < len(raw) <= limit, "Invalid file size")
    return raw


def file_sha(path, root):
    require(path.is_file() and not path.is_symlink() and path.resolve().is_relative_to(root)
            and 0 < path.stat().st_size <= 2 << 30, "Invalid stream artifact")
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(4 << 20), b""):
            h.update(block)
    return h.hexdigest()


def policy(raw):
    obj = parse(raw)
    require(obj.get("schema") == POLICY and set(obj) <= set(DEFAULTS) | {"schema"},
            "Invalid policy schema or keys")
    opts = {**DEFAULTS, **obj}
    require(opts["stage"] in ("auto", "routing", "postfill"), "Invalid stage")
    require(type(opts["max_extra_rows"]) is int and opts["max_extra_rows"] in (0, 2),
            "Extra rows must be 0 or 2")
    for key, bound in (("target_ps", 1000), ("span_um", 1000), ("max_targets", 128),
                       ("congestion_effort", 4), ("sink_weight", 32)):
        require(type(opts[key]) is int and 1 <= opts[key] <= bound, "Invalid policy " + key)
    return opts


def asset(name):
    require(isinstance(name, str) and re.fullmatch(r"[A-Za-z0-9_./+-]+", name)
            and not name.startswith("/") and ".." not in name.split("/")
            and name == str(PurePosixPath(name)) and name != ".", "Unsafe project asset")
    return name


def inputs(db, requested):
    post = db.parent / "postfill"
    filled = requested == "postfill" or (requested == "auto" and (post.exists() or post.is_symlink()))
    chain, heads = [], []
    for i, stage in enumerate(("init", "synth", "place", "route", "stream", "sta", "verify")):
        if i == 6 and not filled:
            break
        path = db / f"r{i}" / "manifest.json"
        require(path.resolve().is_relative_to(db), "External revision")
        raw = read(path, 32 << 20)
        rev = parse(raw)
        require(rev["schema"] == "siliconforge.revision.v1" and rev["revision"] == i
                and rev["stage"] == stage and rev["parent"] == (heads[-1] if heads else None),
                "Broken revision history")
        chain.append(rev)
        heads.append(sha(raw))

    def pinned(i, name, limit=32 << 20):
        path = db / f"r{i}" / name
        require(path.resolve().is_relative_to(db), "External DB asset")
        raw = read(path, limit)
        require(sha(raw) == chain[i]["files"][name], "Changed DB asset")
        return raw

    proj = parse(pinned(0, "inputs/project.json"))
    require(proj["schema"] == "siliconforge.rtl-project.v1", "Expected an RTL project")
    pins = proj["timing"]
    names = [asset(proj[k]) for k in ("tech", "rtl", "library", "map")]
    require(set(proj["sha256"]) == set(names), "Unexpected RTL asset set")
    names += [asset(pins[k]) for k in ("sdc", "library")] + ["project.json"]
    require(len(set(map(str.casefold, names))) == len(names), "Conflicting project roles")
    assets = {}
    for name, pin in proj["sha256"].items():
        raw = pinned(0, "inputs/" + name, 256 << 20)
        require(sha(raw) == pin, "Changed project input")
        assets[name] = raw
    for role, stored in (("sdc", "constraints.sdc"), ("library", "timing-library.json")):
        raw = pinned(0, stored, 128 << 20)
        require(sha(raw) == pins[role + "_sha256"], "Changed timing inputs")
        assets[pins[role]] = raw
    tech = parse(assets[proj["tech"]])
    mapping = parse(assets[proj["map"]])
    synth = parse(pinned(4, "artifacts/synth.json", 64 << 20))
    build = parse(pinned(4, "artifacts/result.json"))
    stream = chain[4]["files"]
    for artifact in ("artifacts/layout.gds", "artifacts/mapped.v"):
        require(file_sha(db / "r4" / artifact, db) == stream[artifact], "Changed stream artifact")
    project_id = chain[0]["files"]["inputs/project.json"]
    require(tech["schema"] == "siliconforge.fabric.v1"
            and synth["schema"] == "siliconforge.synthesis.v1"
            and build["project_sha256"] == project_id
            and build["mapped_sha256"] == synth["mapped_sha256"] == stream["artifacts/mapped.v"]
            and build["layout_sha256"] == stream["artifacts/layout.gds"]
            and synth["rtl_sha256"] == proj["sha256"][proj["rtl"]]
            and synth["map_sha256"] == proj["sha256"][proj["map"]], "Inconsistent stream")
    if filled:
        require(post.resolve().parent == db.parent and not post.is_symlink(), "External postfill")
        manifest = parse(read(post / "manifest.json"))
        raw = read(post / "timing.json", 32 << 20)
        spef = read(post / "postfill.spef", 128 << 20)
        b = manifest["binding"]
        require(manifest["schema"] == "siliconforge.postfill.v1"
                and manifest["files"]["timing.json"] == sha(raw)
                and manifest["files"]["postfill.spef"] == sha(spef)
                and file_sha(post / "extraction.json", post) == manifest["files"]["extraction.json"] == b["pex_sha256"]
                and file_sha(db / "r6/input.gds", db) == b["checked_sha256"]
                and file_sha(db / "r6/fill-report.json", db) == b["fill_sha256"]
                and b["checked_sha256"] == chain[6]["files"]["input.gds"]
                and b["fill_sha256"] == chain[6]["files"]["fill-report.json"]
                and b["verify_head"] == heads[6] and b == parse(raw)["binding"], "Stale postfill STA")
    else:
        raw = pinned(5, "timing.json")
        spef = pinned(5, "routing.spef", 128 << 20)
    sta = parse(raw)
    b = sta["binding"]
    require(sta["schema"] == "siliconforge.sta.v1" and sta["synthetic"] is False
            and sta["top"] == synth["top"] == build["top"]
            and b["project_sha256"] == project_id and b["stream_head"] == heads[4]
            and b["layout_sha256"] == build["layout_sha256"]
            and b["mapped_sha256"] == sta["mapped_sha256"] == build["mapped_sha256"]
            and b["sdc_sha256"] == sta["sdc_sha256"] == pins["sdc_sha256"]
            and b["library_sha256"] == sta["library_sha256"] == pins["library_sha256"]
            and b["stage"] == ("post_fill_estimate" if filled else "pre_fill_routing")
            and sta["parasitics"]["spef_sha256"] == sha(spef), "Unbound timing report")
    require(b"*C_UNIT 1 FF" in spef, "Expected routed capacitance in fF")
    caps = {net.decode(): float(value) for net, value in
            re.findall(rb"^\*D_NET (\S+) (\S+)", spef, re.M)}
    require(len(caps) == sta["timed_nets"] and all(math.isfinite(c) and c >= 0 for c in caps.values()),
            "Incomplete SPEF")
    meta = dict(project_sha256=project_id, timing_sha256=sha(raw), stream_head=heads[4],
                stage=b["stage"], binding=b, db_head=heads[-1])
    route = build.get("global_route") or {}
    congestion = dict(route.get("congestion") or {}, channels=route.get("channels", {}))
    return meta, proj, assets, tech, mapping, synth, sta, caps, congestion


def recommend(tech, mapping, synth, sta, caps, congestion, opts):
    """Change soft placement hints only. Measured endpoints always outrank inferred peers."""
    limit = opts["target_ps"] / 1000
    corners = sta.get("corners") or [sta]
    require(all(math.isfinite(c["hold"]["wns_ns"]) for c in corners)
            and min(c["hold"]["wns_ns"] for c in corners) == sta["hold"]["wns_ns"],
            "Invalid worst hold slack")
    changed, targets, weights, notes = {}, [], [], []
    result = dict(status="REVIEW_REQUIRED", tech_patch=changed, targets=targets,
                  sink_actions=weights, notes=notes, worst_hold_ns=sta["hold"]["wns_ns"],
                  worst_setup_ns=sta["setup"]["wns_ns"], outline_change=None)
    if not tech.get("panel_rows") or not tech.get("drive_outputs"):
        notes.append("Requires panel placement and explicit drive_outputs")
        return result
    out = tech["drive_outputs"]
    drivers, endpoints, ports = {}, {}, set(synth["ports"])
    for g in synth["instances"]:
        pin = out.get(g["kind"])
        if pin:
            net = g["pins"][pin]
            require(net not in drivers, "Ambiguous output driver")
            drivers[net] = g
        if g["kind"] == "DFF":
            data = mapping["cells"]["DFF"]["pins"]["D"]
            endpoints[f"pin:{g['name']}/{data}"] = g["pins"][data], g

    def eligible(net):
        g = drivers.get(net)
        return (net not in ports and g and g["kind"] in ("INV", "AND2", "NAND2", "XOR2")
                and not g["name"].startswith("u_cts_"))

    measured, upstream = {}, {}
    fanout = {}
    for gate in synth["instances"]:
        for pin, net in gate["pins"].items():
            if pin != out.get(gate["kind"]):
                fanout[net] = fanout.get(net, 0) + 1
    for c in corners:
        h = c["hold"]
        require(len(h["violating_endpoints"]) == h["violations"], "Incomplete hold failures")
        rows = [(h["endpoint"], h["startpoint"], h["wns_ns"], h["critical_path"])]
        rows.extend((v["id"], v["startpoint"], v["slack_ns"], []) for v in h["violating_endpoints"])
        for end, start, slack, path in rows:
            require(math.isfinite(slack), "Invalid endpoint slack")
            if slack >= limit:
                continue
            if end not in endpoints:
                notes.append("Skipped non-register endpoint " + end)
                continue
            net, gate = endpoints[end]
            if path:
                require(path[-1]["net"] == net and path[-1]["id"] == end, "Timing pin mismatch")
            if net not in measured or slack < measured[net]["slack_ns"]:
                measured[net] = dict(endpoint=end, startpoint=start, slack_ns=slack,
                                     corner=c["corner"], reason="reported_hold", net=net,
                                     feedback=start == f"pin:{gate['name']}/{out.get('DFF')}")
                upstream.pop(net, None)
                if len(path) >= 3 and eligible(net) and path[-2]["net"] == net:
                    earlier = path[-3]["net"]
                    if (earlier in drivers[net]["pins"].values() and fanout.get(earlier) == 1
                            and eligible(earlier)):
                        upstream[net] = earlier
    spans = dict(tech.get("hold_min_span_dbu", {}))
    sinks = dict(tech.get("sink_weights", {}))
    shortfall = congestion.get("target_shortfall_dbu", {})
    ceiling = min(500_000_000, tech["row_sites"] * tech["site"] // 4)
    default = min(ceiling, opts["span_um"] * tech["dbu_per_micron"])
    require(default > 0 and len(spans) <= 128 and len(sinks) <= 4096, "Invalid placement budget")

    def add(target):
        net = target["net"]
        if len(targets) >= opts["max_targets"] or (len(spans) == 128 and net not in spans):
            return
        previous = spans.get(net, 0)
        if not eligible(net) or net in sinks or net in tech.get("net_weights", {}):
            if target["reason"] == "reported_hold":
                notes.append("Unsupported driver or conflicting weight on " + net)
            return
        if previous and shortfall.get(net, 0):
            notes.append("Previous span not realized on " + net + ". Review legal slots or delay cells.")
            return
        floor = min(ceiling, max(default, previous + max(1, previous // 4)))
        if floor > previous:
            spans[net] = floor
            targets.append(dict(target, old_dbu=previous, requested_dbu=floor))

    ranked = sorted(measured.values(), key=lambda r: (r["slack_ns"], r["net"]))
    # If all prior hints missed and the reported critical trunk's panel is
    # saturated, retry the same hints with one explicitly authorized row pair.
    heights = tech.get("panel_heights", [])
    if (ranked and heights and spans and all(shortfall.get(n, 0) > 0 for n in spans)
            and tech["rows"] + 2 <= min(1024, len(synth["instances"]))):
        for item in ranked:
            net = item["net"]
            channel = congestion.get("channels", {}).get(net)
            if net not in spans or channel is None:
                continue
            y = channel - tech["origin"][1]
            if y < 0 or y >= tech["rows"] * tech["height"]:
                continue
            panel = next(i for i in range(len(heights)) if y < sum(heights[:i+1]) * tech["height"])
            capacity = congestion["track_capacity"][panel]
            peak = congestion["peak_demand"][panel]
            if capacity < 1 or not 0 <= capacity - peak <= 1:
                continue
            notes.append("All prior spans missed. A critical panel has at most one spare track.")
            if opts["max_extra_rows"] == 2:
                sizes = list(heights)
                sizes[panel] += 2
                changed.update(rows=tech["rows"] + 2, panel_heights=sizes)
                result.update(status="RECOMMENDED", outline_change=dict(
                    panel=panel, net=net, prior_peak=peak, track_capacity=capacity,
                    extra_rows=2, height_increase_dbu=2 * tech["height"], approval_required=True))
                notes.append("Outline changes. Reconfirm floorplan, ports and power access, then rebuild and reverify.")
                return result
            break
    for target in ranked:
        net = target["net"]
        # If a previous placement could not realize its final span, try the
        # adjacent private data segment traced in this same reported path.
        if (net in spans and shortfall.get(net, 0) and net in upstream
                and upstream[net] not in measured):
            add(dict(target, net=upstream[net], endpoint_net=net, reason="reported_upstream"))
        else:
            add(target)
    # STA exposes one worst positive-slack path per corner. Expand only if a measured
    # register endpoint was actionable. A sum of routed net C ranks similar loops,
    # it is not a propagated slack or evidence of a violation.
    if targets and "DFF" in out and len(spans) < opts["max_targets"]:
        peers = []
        for end, (net, gate) in endpoints.items():
            if net in spans or net in measured or not eligible(net):
                continue
            q = gate["pins"][out["DFF"]]
            for mid in set(drivers[net]["pins"].values()) - {net}:
                if mid == q or (eligible(mid) and q in drivers[mid]["pins"].values()):
                    if {net, q, mid} <= caps.keys():
                        length = 1 if mid == q else 2
                        load = sum(caps[n] for n in sorted({net, q, mid}))
                        peers.append((length, load, net, end))
        for length, load, net, end in sorted(peers):
            if len(spans) >= opts["max_targets"]:
                break
            if net not in spans:
                add(dict(net=net, endpoint=end, reason="structural_peer", feedback=True,
                         logic_depth=length, spef_sum_ff=load, slack_ns=None))
    if targets:
        changed["hold_min_span_dbu"] = spans

    # Do not counteract the hold objective or touch the clock tree.
    bad = set()
    for c in corners:
        for key in ("slow_pins_ps", "overloaded_pins_ff"):
            bad.update(x["net"] for x in c.get(key, {}).values())
        bad.update(x["net"] for x in c.get("clamp_details", []) if x.get("side") == "above")
    if tech.get("timing_sweeps"):
        for net in sorted(bad):
            if not eligible(net) or net in spans or net in measured:
                continue
            prior = sinks.get(net, 0)
            after = min(32, max(opts["sink_weight"], 2 * prior))
            if after > prior and (prior or len(sinks) < 4096):
                weights.append(dict(net=net, previous=prior, requested=after))
                sinks[net] = after
    electrical = bad or any(sta.get(k, 0) for k in
                            ("max_cap_violations", "max_slew_violations", "clamped_lookups"))
    if weights:
        changed["sink_weights"] = sinks
    if changed:
        effort = opts["congestion_effort"]
        if tech.get("congestion_effort", 0) < effort:
            changed["congestion_effort"] = effort
        result["status"] = "RECOMMENDED"
    elif sta["hold"]["wns_ns"] >= limit and sta["setup"]["wns_ns"] >= 0 and not electrical:
        result["status"] = "NO_ACTION"
    else:
        notes.append("No supported incremental placement change")
    if sta["setup"]["wns_ns"] < 0 or electrical:
        notes.append("Setup and electrical closure require independent rechecks")
    return result


def run(db, plan, out):
    policy_bytes = read(plan, 65536)
    opts = policy(policy_bytes)
    db = db.resolve(strict=True)
    require(not out.resolve().is_relative_to(db) and not out.exists() and not out.is_symlink()
            and not out.resolve().is_relative_to(db.parent / "postfill"),
            "Choose a new output outside the DB")
    meta, project, assets, tech, mapping, synth, sta, caps, pressure = inputs(db, opts["stage"])
    proposal = recommend(tech, mapping, synth, sta, caps, pressure, opts)
    result = dict(schema=SCHEMA, policy_sha256=sha(policy_bytes), policy=opts, **meta, **proposal,
                  candidate_project=None, candidate_sha256=None, release_allowed=False,
                  human_approval="PENDING", waivers_applied=0, candidate_verified=False)
    out.mkdir(mode=0o700)
    if proposal["status"] == "RECOMMENDED":
        name = project["tech"]
        assets[name] = encode({**tech, **proposal["tech_patch"]})
        project["sha256"][name] = sha(assets[name])
        assets["project.json"] = encode(project)
        root = out / "candidate"
        root.mkdir(mode=0o700)
        for filename, raw in assets.items():
            dest = root / filename
            dest.parent.mkdir(parents=True, exist_ok=True)
            with dest.open("xb") as f:
                f.write(raw)
        result.update(candidate_project="candidate/project.json", candidate_sha256=sha(assets["project.json"]))
    with (out / "manifest.json").open("xb") as f:
        f.write(encode(result))
    return result


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    for key in ("db", "policy", "new_dir"):
        ap.add_argument(key, type=Path)
    a = ap.parse_args()
    try:
        result = run(a.db, a.policy, a.new_dir)
    except (OSError, ValueError, KeyError, IndexError, TypeError, OverflowError, AttributeError, RecursionError):
        sys.exit("Hold ECO needs valid pinned inputs, a bounded policy and a fresh output directory.")
    sys.stdout.buffer.write(encode(result))


if __name__ == "__main__":
    main()
