"""Run each local module through a separate, single-grant MCP server."""
import json
from .reports import parse_drc
import subprocess

from .bind import parse, read_file
from .flow import write_json
from .profile import digest, require

PHASES = ("synth", "place", "route", "stream")
READ_ONLY = {"design_status", "list_modules", "query_object", "diff_revision"}


def db_command(exe, *args):
    p = subprocess.run([exe, "db", *args], capture_output=True, timeout=180)
    if p.returncode:
        raise ValueError(parse(p.stderr).get("message", "Database operation failed"))
    result = parse(p.stdout)
    require(result["schema"] == "siliconforge.db-status.v1"
            and result["release_allowed"] is False, "Missing database status")
    return result


def advance(exe, root, prior, transcript):
    module = prior["next"]
    require(module in (*PHASES, "sta"), "Local module expected")
    actor = module + "-agent"
    with subprocess.Popen([exe, "mcp", "--design-db", root, "--allow-step", module, actor],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as p:
        def rpc(method, **params):
            req = dict(jsonrpc="2.0", id=len(transcript)+1, method=method, params=params)
            p.stdin.write(json.dumps(req).encode() + b"\n")
            p.stdin.flush()
            while True:
                data = p.stdout.readline(1048577)
                require(0 < len(data) <= 1048576, "Missing or oversized MCP response")
                msg = parse(data)
                if "id" in msg:
                    break
            require(msg["id"] == req["id"] and "result" in msg, "Invalid MCP response")
            transcript.append([req, msg])
            return msg["result"]

        def call(tool, **opts):
            response = rpc("tools/call", name=tool, arguments=opts)
            body = response["content"][0]["text"]
            require(not response["isError"], "Module " + module + " failed: " + body[:180])
            return json.loads(body)

        try:
            rpc("initialize")
            require({t["name"] for t in rpc("tools/list")["tools"]} == READ_ONLY | {"run_module"},
                    "Unexpected granted tools")
            initial = call("design_status")
            require(initial["head"] == prior["head"] and initial["project_sha256"] == prior["project_sha256"]
                    and initial["grant"] == dict(head=prior["head"], module=module, actor=actor),
                    "Stale handoff")
            catalog = call("list_modules")
            modules = catalog["modules"] + catalog.get("optional_modules", [])
            require(any(m["id"] == module and m["requires"] == prior["stage"] for m in modules),
                    "Module has the wrong input contract")
            status = call("run_module", expected_head=initial["head"])
            require(status["stage"] == module and status["revision"] == prior["revision"] + 1
                    and status["history"][-1]["parent"] == prior["head"]
                    and status["history"][-1]["actor"] == actor
                    and status["project_sha256"] == prior["project_sha256"]
                    and status["verification"] == dict(drc="NOT_RUN", lvs="NOT_RUN", erc="NOT_RUN")
                    and status["release_allowed"] is False, "Unexpected phase result")
            require({t["name"] for t in rpc("tools/list")["tools"]} == READ_ONLY,
                    "Module retained write access")
            require(call("diff_revision", revision=status["revision"])["head"] == status["head"],
                    "Revision changed")
            return status
        finally:
            p.stdin.close()


def compile_mcp(exe, path, pin, out):
    """A fresh DB per candidate. Every server resumes from the committed data."""
    require(digest(read_file(path)) == pin, "Project changed before compile")
    root = out.parent / "db"
    state = db_command(exe, "init", path, root)
    require(state["project_sha256"] == pin, "Project changed during import")
    transcript = []
    for phase in PHASES:
        require(state["next"] == phase, "Unexpected stage order")
        state = advance(exe, root, state, transcript)
    if state["next"] == "sta":
        state = advance(exe, root, state, transcript)
        require(state["next"] == "verify" and state["timing"]["binding"]["layout_sha256"]
                == state["layout_sha256"], "Missing post-route timing evidence")
    # The legacy checker expects a build folder. Never give it a writable
    # reference into the sealed database.
    out.mkdir()
    for name in ("result.json", "build.json", "synth.json", "mapped.v", "layout.gds"):
        with (out/name).open("xb") as stream:
            limit = 512 if name in ("build.json", "layout.gds") else 32
            stream.write(read_file(root/"r4"/"artifacts"/name, limit << 20))
    value = parse(read_file(out/"result.json", 16 << 20))
    require(value["project_sha256"] == pin
            and state["layout_sha256"] == value["layout_sha256"] == digest(read_file(out/"layout.gds",512<<20))
            and state["summary"]["mapped_sha256"] == value["mapped_sha256"] == digest(read_file(out/"mapped.v",4<<20))
            and value["functional"]["status"] == "PASS" and value["release_allowed"] is False,
            "Counter build evidence changed")
    if state["stage"] == "sta":
        timing = read_file(root/"r5"/"timing.json", 32 << 20)
        require(parse(timing)["binding"] == state["timing"]["binding"], "Timing binding changed")
        if state["timing"].get("parasitics"):
            spef = read_file(root/"r5"/"routing.spef", 32 << 20)
            require(digest(spef) == state["timing"]["parasitics"]["spef_sha256"],
                    "SPEF binding changed")
            with (out/"routing.spef").open("xb") as stream:
                stream.write(spef)
        with (out/"timing.json").open("xb") as stream:
            stream.write(timing)
    write_json(out/"mcp.json", transcript)
    return value, state["head"]


def attach(exe, trial, head, report, step):
    # Parse the original RDB again, without borrowing any annotations from the GUI.
    summary = read_file(report.parent/"checked"/"drc.summary", 128 << 20)
    rdb = read_file(report.parent/"checked"/"drc.results", 128 << 20)
    parsed = parse_drc(summary.decode("latin1"), rdb.decode("latin1"))
    require(parsed["status"] == step["drc"] and parsed["count"] == step["drc_count"],
            "Raw DRC evidence differs from the step")
    markers = trial/"markers.json"
    write_json(markers, dict(parsed=parsed, result_sha256=step["result_sha256"],
                             rdb_sha256=digest(rdb), summary_sha256=digest(summary)))
    status = db_command(exe, "verify", trial/"db", head, report, step["result_sha256"],
                        digest(read_file(markers, 32 << 20)))
    require(status["stage"] == "verify" and status["checked_sha256"] == step["layout_sha256"]
            and status["history"][-1]["parent"] == head
            and all(status["verification"][k] == step[k] for k in
                    ("drc", "erc", "lvs", "drc_count", "lvs_count", "erc_count")),
            "Physical checks do not match this revision")
    step["database"] = dict(path=f"trial-{step['trial']}/db", head=status["head"], revision=status["revision"])
    write_json(trial/"handoff.json", status)
    return status
