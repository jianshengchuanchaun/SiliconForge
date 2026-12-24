"""Offline end-to-end check of the public counter and resumable agent handoff."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

from sf_signoff.handoff import PHASES, READ_ONLY, compile_mcp
from verify_counter import DEFAULT, DEMO, digest, require


CLOCK = "net:clk"
DFF = "inst:u_dff_0"
CK = "pin:u_dff_0/CK"
ARTIFACTS = ("layout.gds", "mapped.v", "result.json", "build.json", "synth.json")


def read(path):
    return json.loads(path.read_bytes())


def invoke(exe, *args, reject=False, payload=None):
    process = subprocess.run([exe, *args], input=payload or b"", capture_output=True, timeout=90)
    if reject:
        require(process.returncode != 0 and json.loads(process.stderr)["error"] == "Design",
                ("expected refusal", args, process.stderr[:200]))
        return
    require(process.returncode == 0, (args, process.stderr[:200]))
    return process.stdout if payload is not None else json.loads(process.stdout)


def session(exe, root, calls, *grant):
    """Send a bounded JSON-RPC transcript, then disconnect, including unused grants."""
    requests = [("initialize", {}), ("tools/list", {})]
    requests.extend(("tools/call", dict(name=name, arguments=args)) for name, args, _ in calls)
    requests.append(("tools/list", {}))
    payload = b"".join(json.dumps(dict(jsonrpc="2.0", id=i, method=method, params=params)).encode() + b"\n"
                       for i, (method, params) in enumerate(requests, 1))
    raw = invoke(exe, "mcp", "--design-db", root, *grant, payload=payload)
    replies = [r for r in map(json.loads, raw.splitlines()) if "id" in r]
    require([r["id"] for r in replies] == list(range(1, len(requests)+1)), "MCP responses out of order")
    tools = replies[1]["result"]["tools"]
    require({t["name"] for t in tools} == READ_ONLY | ({"run_analysis"} if grant and grant[0]=="--allow-analysis" else {"run_module"} if grant else set())
            and all(t["annotations"]["readOnlyHint"] == (t["name"] in READ_ONLY) for t in tools),
            "unexpected tool grants or annotations")
    results = []
    for (name, _, allowed), reply in zip(calls, replies[2:-1], strict=True):
        if name not in READ_ONLY and (not grant or "error" in reply):
            require(not allowed and reply["error"]["code"] == -32602, "disabled tool accepted")
            continue
        result = reply["result"]
        require(result["isError"] is not allowed, ("unexpected MCP decision", name, result))
        if allowed:
            results.append(json.loads(result["content"][0]["text"]))
    return results, {t["name"] for t in replies[-1]["result"]["tools"]}


def check_history(exe, root, status):
    previous = None
    nodes = {}
    for revision, item in enumerate(status["history"]):
        folder = root / f"r{revision}"
        manifest = folder / "manifest.json"
        record = read(manifest)
        require(item["revision"] == record["revision"] == revision
                and item["parent"] == record["parent"] == previous
                and item["head"] == digest(manifest)
                and item["actor"] == record["actor"] ==
                ("operator" if not revision else PHASES[revision-1] + "-agent"),
                f"broken revision {revision}")
        require(record["files"] == {p.relative_to(folder).as_posix(): digest(p)
                                    for p in folder.rglob("*") if p.is_file() and p != manifest},
                f"bad inventory for revision {revision}")
        previous = item["head"]
        if not revision:
            continue
        old, nodes = nodes, read(folder / "index.json")["objects"]
        require(all(a in nodes[b]["links"] for a, node in nodes.items() for b in node["links"]),
                "asymmetric object link")
        require(len(nodes) == item["objects"], "object count drift")
        if revision == 3:
            delta = invoke(exe, "db", "changes", root, str(revision))
            require(delta["stage"] == "route" and delta["head"] == previous, "wrong route delta")
            for key, ids in (("added", nodes.keys() - old.keys()), ("removed", old.keys() - nodes.keys()),
                             ("modified", {k for k in nodes.keys() & old.keys() if nodes[k] != old[k]})):
                require(delta[key] == dict(count=len(ids), ids=sorted(ids)[:32]), f"bad {key} sample")
            require(delta["added"]["count"] > 0 and nodes[CLOCK] != old[CLOCK], "missing clock routes")
    require(previous == status["head"], "wrong head")


def check_objects(exe, root, status):
    synth = invoke(exe, "db", "query", root, DFF, "1")
    require(synth["stage"] == "synth" and synth["head"] == status["history"][1]["head"]
            and "bbox" not in synth and CK in synth["links"], "historical logical query")
    calls = [
        ("design_status", {}, True),
        ("query_object", dict(id=CLOCK), True),
        ("query_object", dict(id=DFF), True),
        ("query_object", dict(id=CK), True),
        ("query_object", dict(id=CK, revision=2), True),
        ("query_object", dict(id=DFF, revision=0), False),
        ("query_object", dict(id=CLOCK, revision=5), False),
        ("query_object", dict(id=CLOCK, path="outside.json"), False),
        ("diff_revision", dict(revision=4), True),
        ("design_status", dict(actor="operator"), False),
        ("run_module", dict(expected_head=status["head"]), False),
        ("run_signoff", {}, False),
    ]
    data, remaining = session(exe, root, calls)
    current, clock, dff, pin, placed, delta = data
    require(remaining == READ_ONLY and current == dict(status, grant=None), "incorrect read-only status")
    require(clock["role"] == "clock" and clock["pin_count"] == 8 and "port:clk" in clock["links"]
            and {f"pin:u_dff_{i}/CK" for i in range(8)} <= set(clock["links"]), "clock connectivity")
    require(dff["master"] == synth["master"] == "DFF_X1" and CK in dff["links"]
            and {DFF, CLOCK} <= set(pin["links"]), "missing pin references")
    x, y = pin["at"]
    left, bottom, right, top = dff["bbox"]
    require(placed["stage"] == "place" and placed["at"] == [x, y]
            and left <= x <= right and bottom <= y <= top, "pin placement changed")
    routes = [w for w in pin["links"] if w.startswith("wire:")]
    require(len(routes) == 1 and routes[0] in clock["links"] and routes[0] not in placed["links"],
            "missing clock pin escape")
    require(delta["head"] == status["head"] and all(delta[k]["count"] == 0
            for k in ("added", "removed", "modified")), "GDS emission changed design objects")


def check_resume(exe, tmp):
    src, root = tmp/"source", tmp/"resume"
    shutil.copytree(DEMO, src)
    initial = invoke(exe, "db", "init", src/"project.json", root)
    grant = ("--allow-step", "synth", "agent-a")
    session(exe, root, [], *grant)
    require(invoke(exe, "db", "status", root) == initial, "interrupted read committed changes")
    invoke(exe, "mcp", "--design-db", root, "--allow-step", "route", "agent-a", reject=True)
    invoke(exe, "db", "step", root, "synth", initial["head"], "../actor", reject=True)
    (src/"counter.v").write_text("modified after import", encoding="utf8")
    synth = invoke(exe, "db", "step", root, "synth", initial["head"], "agent-b")
    require(synth["revision"] == 1 and synth["history"][-1]["actor"] == "agent-b",
            "unable to resume from pinned inputs")
    invoke(exe, "db", "step", root, "place", initial["head"], "agent-a", reject=True)
    _, remaining = session(exe, root, [
        ("run_module", dict(expected_head=synth["head"], module="stream"), False),
        ("run_module", dict(expected_head=initial["head"]), False),
        ("run_module", dict(expected_head=synth["head"]), False),
    ], "--allow-step", "place", "agent-c")
    require(remaining == READ_ONLY and invoke(exe, "db", "status", root) == synth,
            "stale or repeated grant changed head")


def test(exe, tmp):
    trial = tmp/"设计 handoff"
    trial.mkdir()
    project, out, root = DEMO/"project.json", trial/"build", trial/"db"
    report, head = compile_mcp(exe, project, digest(project), out)
    status = invoke(exe, "db", "status", root)
    require(status["head"] == head and status["stage"] == "stream" and status["next"] == "verify"
            and status["revision"] == 4 and [i["stage"] for i in status["history"]] == ["init", *PHASES]
            and status["verification"] == {"drc": "NOT_RUN", "lvs": "NOT_RUN", "erc": "NOT_RUN"}
            and status["human_approval"] == "PENDING" and status["release_allowed"] is False,
            "incorrect terminal scope")
    require(sum(req["method"] == "initialize" for req, _ in read(out/"mcp.json")) == 4,
            "missing module handoffs")
    modules = invoke(exe, "db", "modules")["modules"]
    require([(m["id"], m["requires"]) for m in modules] == list(zip([*PHASES, "verify"], ["init", *PHASES]))
            and modules[-1]["access"] == "operator_import", "unexpected module contracts")
    direct = tmp/"direct"
    require(invoke(exe, "compile", project, direct) == report and report["functional"]["transitions"] == 512,
            "standalone build differs")
    require(all(digest(root/"r4/artifacts"/f) == digest(out/f) == digest(direct/f) for f in ARTIFACTS),
            "staged, exported and standalone artifacts differ")
    check_history(exe, root, status)
    check_objects(exe, root, status)
    check_resume(exe, tmp)
    params = ("--allow-analysis", "power", project, digest(project), tmp/"new-result")
    invoke(exe, "mcp", "--design-db", root, *params[:3], "0"*64, params[-1], reject=True)
    invoke(exe, "mcp", "--design-db", root, params[0], "pex", *params[2:], reject=True)
    invoke(exe, "mcp", "--design-db", root, *params[:-1], out, reject=True)
    data, remaining = session(exe, root, [
        ("design_status", {}, True),
        ("run_analysis", dict(expected_head=head, output="override"), False),
        ("run_analysis", dict(expected_head="0"*64), False),
        ("run_analysis", dict(expected_head=head), False),
    ], *params)
    require(remaining == READ_ONLY and data[0]["grant"] == dict(analysis="power", head=head, input_sha256=digest(project))
            and not params[-1].exists(), "analysis grant scope changed")
    invoke(exe, "db", "init", project, root, reject=True)
    invoke(exe, "mcp", "--design-db", root, "--allow-step", "verify", "agent", reject=True)
    (out/"mapped.v").write_bytes(b"changed export")
    require(invoke(exe, "db", "status", root) == status, "export mutates sealed artifact")
    for target in ("r1/index.json", "r4/artifacts/layout.gds"):
        path = root/target
        before = path.read_bytes()
        path.write_bytes(before + b" ")
        invoke(exe, "db", "status", root, reject=True)
        path.write_bytes(before)
    require(invoke(exe, "db", "status", root) == status, "restored database mismatch")
    print("PASS counter handoff through four MCP processes. Checked immutable revisions, clock and DFF "
          "cross-probing, exact GDS and netlist, disconnect, stale grants, malformed calls and tampering. "
          "DRC/LVS/ERC not run.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=DEFAULT)
    with tempfile.TemporaryDirectory(prefix="sf-db-") as directory:
        test(parser.parse_args().cli.resolve(strict=True), Path(directory))
