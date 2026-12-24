"""Hierarchical signoff against a trusted, pre-installed Calibre adapter.

Neither a profile nor an MCP request supplies executable code. Every job starts in
a new private directory. Only the selected GDS and optional source are uploaded.
Reports stay on the EDA host even if the client disconnects.
"""
from pathlib import Path
import hashlib
import json
import os
import re
import shlex
import subprocess
import tempfile
import time
from .profile import digest, require, local_file
from .flow import cli, compact, bound_verdict, write_json

SCHEMA = "siliconforge.chip.v1"
MAX_LAYOUT = 512 * 1024**2
HEX = r"[a-f0-9]{64}"
HOME = ".local/share/siliconforge"


def hash_file(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1024**2), b""):
            h.update(block)
    return h.hexdigest()


def netlist(path, cell):
    require(path.is_file() and 0 < path.stat().st_size <= MAX_LAYOUT, "Missing or oversized source")
    content = path.read_bytes()
    require(b"\0" not in content, "Binary source is not supported")
    names = re.findall(rb"(?im)^[ \t]*\.subckt[ \t]+(\S+)", content)
    require(names.count(cell.encode()) == 1, "Need exactly one matching .SUBCKT for the layout top")
    require(not re.search(rb"(?im)^[ \t]*\.(?:inc(?:lude)?|lib|hdl)\b", content),
            "Use a self-contained CDL/SPICE source with resolved includes")
    return content


def confirm_job(dest, kind, info, rc):
    """Refuse to attribute a report to a different launch, deck or input."""
    path = dest / (kind + ".job.json")
    require(path.is_file() and path.stat().st_size < 1024*1024, "Missing job manifest")
    data = json.loads(path.read_bytes())
    require(isinstance(data, dict) and data.get("mode") == kind and data.get("release_allowed") is False
            and type(data.get("exit_code")) is int and type(rc) is int
            and data.get("exit_code") == rc == 0 and data.get("inputs_unchanged") is True,
            "Calibre did not complete successfully")
    require(data.get("layout_sha256") == info["reference_sha256"] and
            all(data.get(k) == info[k] for k in ("runner_sha256", "stack", "kit", "cell")),
            "Unexpected run settings or input")
    if kind == "lvs":
        require(isinstance(data.get("input_sha256"),dict) and info.get("source_sha256") and
                data.get("input_sha256", {}).get("source.cdl") == info["source_sha256"],
                "LVS source does not match the selected netlist")
    if info.get("deck_hashes"):
        require(data.get("deck_sha256") == info["deck_hashes"].get(kind), "Unexpected deck hash")
    name = "drc.summary" if kind == "drc" else "lvs.report"
    require(isinstance(data.get("report_sha256"),dict) and (dest/name).is_file()
            and data["report_sha256"].get(name) == hash_file(dest/name),
            "Missing or altered check report")
    return data


def context_check(p, report):
    """Compare explicit process-context layer expectations to used layer/type pairs."""
    if "context_layers" not in p:
        return {}
    layers = p["context_layers"]
    require(isinstance(layers, dict) and 1 <= len(layers) <= 64,
            "Expected a small map of context layers")
    used = set(map(tuple,report["layers"]))
    require(all(re.fullmatch(r"[A-Za-z0-9_.$+-]{1,80}", name) and
                isinstance(pair,list) and len(pair)==2 and
                all(type(n) is int and 0<=n<=65535 for n in pair)
                for name,pair in layers.items()),"Invalid context layer")
    missing = sorted(name for name,pair in layers.items() if tuple(pair) not in used)
    context = dict(absent_context_layers=missing, context_layers=layers,
                   context_status="REVIEW_MISSING" if missing else "PAIRS_PRESENT")
    # An outer rectangle alone can make the entire die part of a perimeter
    # check. Only interpret explicitly named layers, never guess a layer ID.
    if "CHIPEDGE" in layers and "GUARDEDG" in layers:
        outer = "CHIPEDGE" not in missing
        inner = "GUARDEDG" not in missing
        context["boundary_context"] = ("MISSING_INNER" if outer and not inner else
                                       "PAIR_PRESENT" if outer else "MISSING_OUTER")
    return context


class Chip:
    def __init__(self, path, raw, exe, source=None):
        self.root = Path(path).resolve(strict=True).parent
        self.p = p = json.loads(raw.decode("utf-8-sig"))
        require(p["schema"] == SCHEMA and p["release_allowed"] is False
                and isinstance(p["stack_confirmed"], bool), "Invalid full-chip profile")
        require(re.fullmatch(HEX, p["runner_sha256"]) and
                re.fullmatch(r"[A-Za-z0-9_][a-zA-Z0-9_.$+-]{0,126}", p["cell"]), "Invalid runner or cell")
        self.fingerprint = digest(raw)
        self.source = None
        required = {p["layout"], p["layermap"]}
        if p.get("source"):
            required.add(p["source"])
        require(required == set(p["asset_hashes"]), "Unexpected full-chip assets")
        files = {}
        for name in required:
            f = local_file(self.root, name)
            require(0 < f.stat().st_size <= MAX_LAYOUT and hash_file(f) == p["asset_hashes"][name],
                    "Missing or changed full-chip asset")
            files[name] = f
        layout = files[p["layout"]]
        if source or p.get("source"):
            self.source = netlist(Path(source) if source else files[p["source"]], p["cell"])
        expected = os.getenv("SF_EXPECT_SOURCE_SHA256")
        require(not expected or (self.source is not None and digest(self.source)==expected),
                "Selected netlist changed")
        report = cli(exe, "inspect", layout)
        require([c["name"] for c in report["cells"] if c["top"]] == [p["cell"]],
                "Profile and design top do not match")
        layers = cli(exe, "check-layers", layout, files[p["layermap"]])
        self.info = {k: p[k] for k in ("cell", "kit", "stack", "stack_confirmed", "deck_versions")}
        self.info.update(schema="siliconforge.pdk-check.v1", scope="full_chip",
                         deck_hashes=p.get("deck_hashes", {}), assets_verified=len(files), profile_sha256=self.fingerprint,
                         reference_sha256=p["asset_hashes"][p["layout"]],
                         runner_sha256=p["runner_sha256"], cells=len(report["cells"]),
                         dbu_m=report["dbu_m"], lvs_ready=self.source is not None,
                         source_sha256=digest(self.source) if self.source else None,
                         release_allowed=False)
        for key in ("used_pairs", "covered_pairs", "ambiguous_pairs", "missing_count", "missing_pairs"):
            self.info[key] = layers[key]
        self.info.update(context_check(p,report))

    def run(self, design, mode, host):
        require(mode in ("drc", "lvs", "both"), "No automatic full-chip edits")
        require(digest(design) == self.info["reference_sha256"], "Selected design differs from profile")
        require(mode == "drc" or self.source, "Select the matching reference CDL first")
        host_cmd = ssh(host)
        out = self.root/"runs"
        require(not out.is_symlink() and out.resolve().parent == self.root, "Invalid output directory")
        out.mkdir(exist_ok=True, mode=0o700)
        root = Path(tempfile.mkdtemp(prefix="sf-", dir=out))
        (root/"input.gds").write_bytes(design)
        dest = root/"checked"
        dest.mkdir(mode=0o700)
        run_id = root.name
        q = dict(schema="siliconforge.signoff.v1", run_id=run_id, scope="full_chip",
                 cell=self.p["cell"], mode=mode, kit=self.info, human_approval="PENDING",
                 repair_accepted=False, release_allowed=False, outcome="CHECKED")
        write_json(root/"request.json", {**q, "outcome": "SUBMITTED"})
        stage = {"layout_sha256": digest(design), "report_sha256": {}}
        try:
            for kind in ("drc", "lvs"):
                if mode not in ("both", kind):
                    stage[kind] = {"status": "NOT_RUN", "count": None}
                    continue
                t = time.monotonic()
                job = RemoteJob(host_cmd, self.info, dest, kind)
                rc = job.execute(design, self.source if kind == "lvs" else None)
                job.fetch()
                record = confirm_job(dest, kind, self.info, rc)
                summary = "drc.summary" if kind == "drc" else "lvs.report"
                files = {summary: (dest/summary).read_bytes()} if (dest/summary).exists() else {}
                meta = dict(exit_code=rc, elapsed_ms=round((time.monotonic()-t)*1000))
                stage[kind] = bound_verdict(kind, {kind:meta}, files, self.p["cell"])
                stage[kind]["remote_run"] = job.remote
                stage[kind]["elapsed_ms"] = record.get("elapsed_ms",meta["elapsed_ms"])
                stage[kind]["deck_sha256"] = record.get("deck_sha256")
                if (dest/"erc.db").exists() and kind=="lvs":
                    stage[kind]["erc"] = "SEPARATE_REPORT_REVIEW_REQUIRED"
                if stage[kind]["status"] == "UNKNOWN":
                    q["outcome"] = "INCONCLUSIVE"
        except (ValueError, RuntimeError, OSError, subprocess.SubprocessError) as e:
            q.update(outcome="BLOCKED", reason=str(e) if type(e) in (ValueError, RuntimeError)
                     else "External job interrupted. Inspect local progress and remote evidence.")
        for kind in ("drc", "lvs"):
            stage.setdefault(kind, {"status":"UNKNOWN" if mode in ("both",kind) else "NOT_RUN", "count":None})
        stage["report_sha256"] = {p.name:hash_file(p) for p in dest.iterdir() if p.is_file()}
        write_json(dest/"evidence.json", stage)
        q["checked"] = compact(stage)
        write_json(root/"result.json", q)
        return q


def ssh(host):
    require(host and re.fullmatch(r"(?:[a-zA-Z0-9_][\w.-]*@)?[a-zA-Z0-9][a-zA-Z0-9.-]*",host,re.ASCII),
            "An explicitly selected trusted SSH host is required")
    return ["ssh", "-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes",
            "-o", "UpdateHostKeys=no", "-o", "ConnectTimeout=12", "-o", "ForwardAgent=no",
            "-o", "ClearAllForwardings=yes", host]


class RemoteJob:
    def __init__(self, cmd, info, dest, kind):
        self.cmd, self.info, self.dest, self.kind = cmd, info, dest, kind
        run = dest.parent.name
        require(kind in ("drc","lvs") and re.fullmatch("sf-[a-z0-9_-]+", run), "Invalid job id")
        self.remote = f"{HOME}/runs/{run}-{kind}"
        self.progress = dest.parent/"progress.log"

    def log(self, message):
        with self.progress.open("a", encoding="utf8") as f:
            f.write(time.strftime("%Y-%m-%d %H:%M:%S ")+self.kind+" "+message+"\n")

    def request(self, command, data=b"", timeout=60):
        cp = subprocess.run([*self.cmd, command], input=data, capture_output=True, timeout=timeout)
        require(cp.returncode == 0, "SSH or job failed. Check progress, runner installation and host.")
        return cp.stdout.strip()

    def poll(self):
        # Read only a bounded tail on the host. Never transmit proprietary rule text.
        probe = ""
        if self.kind == "drc":
            probe = ("tail -c 131072 drc.log 2>/dev/null | "
                     "grep -oE 'OPS COMPLETE = [0-9]+ OF [0-9]+  +ELAPSED TIME = [0-9]+' "
                     "| tail -1; "
                     "test ! -f drc.results || stat -c 'RDB_BYTES %s' drc.results; "
                     "test ! -f drc.log || echo LOG_AGE $(( $(date +%s) - $(stat -c %Y drc.log) )); ")
        reply = self.request(f"cd {self.remote} && if test -s exit.code; then cat exit.code; "
                             f"else echo active; {probe}fi")
        if reply.isdigit():
            return int(reply)
        require(reply.splitlines()[:1] == [b"active"], "Unrecognized runner status")
        match = re.search(rb"OPS COMPLETE = (\d{1,12}) OF (\d{1,12}) +ELAPSED TIME = (\d{1,12})",reply)
        path = self.dest.parent / "progress.json"
        info = dict(run_id=path.parent.name, kind=self.kind, timestamp=int(time.time()))
        if match:
            done, total, elapsed = map(int, match.groups())
            if 0 <= done <= total and total:
                info.update(ops=done, total=total, elapsed_s=elapsed)
        for label, key in ((b"RDB_BYTES", "rdb_bytes"), (b"LOG_AGE","log_age_s")):
            field = re.search(rb"^"+label+rb" ([0-9]{1,17})$",reply,re.M)
            if field and self.kind=="drc":
                info[key]=int(field[1])
        try:
            with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as f:
                json.dump(info, f)
            os.replace(f.name, path)
        except OSError:
            pass  # Status display is optional and cannot affect the check.
        return None

    def execute(self, design, source):
        h = self.info["runner_sha256"]
        require(re.fullmatch(HEX,h), "Missing trusted runner")
        runner = f"{HOME}/{h}/gf22_job.py"
        self.log("preflight "+self.remote)
        self.request(f"umask 077; echo '{h}  {runner}' | sha256sum -c - && "
                     f"mkdir -p {HOME}/runs && mkdir -m 700 {self.remote}")
        for name, data in (("input.gds",design),("source.cdl",source)):
            if data is None:
                continue
            self.log("upload "+name)
            path = self.remote+"/"+name
            actual = self.request(f"umask 077; set -C; cat > {path} && sha256sum {path}",data,600)
            require(actual.split()[0].decode() == digest(data), "Uploaded file differs")
        top = shlex.quote(self.info["cell"])
        run = (f'umask 077; script="$HOME/{runner}"; cd "$HOME/{self.remote}" || exit 1; '
               f'/usr/bin/python3 -I "$script" {self.kind} {top}; '
               'echo $? > .exit.tmp; mv .exit.tmp exit.code')
        self.request(f"umask 077; nohup bash -ic {shlex.quote(run)} </dev/null "
                     f">{self.remote}/launcher.log 2>&1 & echo $!")
        self.log("running")
        until = time.monotonic()+12*3600
        failures = 0
        while time.monotonic() < until:
            time.sleep(10)
            try:
                rc = self.poll()
                failures = 0
            except (ValueError,subprocess.TimeoutExpired):
                failures += 1
                if failures >= 6:
                    raise
                continue
            if rc is not None:
                self.log("exit "+str(rc))
                return rc
        raise ValueError("Monitoring deadline reached. Job remains on the EDA host.")

    def fetch(self):
        common = ["job.json", "launcher.log"]
        files = (["drc.summary","drc.results","drc.log","antenna.results","density.results"] if self.kind=="drc" else
                 ["lvs.report","lvs.report.ext","lvs.report.shorts","lvs.log","erc.db","extracted.sp"])
        manifest = {}
        for name in common + files:
            path = self.remote+"/"+name
            size = self.request(f"if test -f {path} && ! test -L {path}; then stat -c %s {path}; fi")
            if not size.isdigit():
                continue
            n = int(size)
            local = self.dest/(self.kind+"."+name if name in common else name)
            manifest[name] = {"bytes":n,"local":False}
            if n > 64*1024**2:
                manifest[name]["sha256"] = self.request(f"sha256sum {path}",timeout=600).split()[0].decode()
                self.log(name+" retained on host")
                continue
            h = self.request(f"sha256sum {path}",timeout=180).split()[0].decode()
            with local.open("xb") as f:
                cp = subprocess.run([*self.cmd, f"cat {path}"], stdin=subprocess.DEVNULL,
                                    stdout=f, stderr=subprocess.PIPE, timeout=300)
            require(cp.returncode==0 and local.stat().st_size==n and hash_file(local)==h,
                    "Report transfer mismatch")
            manifest[name].update(local=True, sha256=h)
        write_json(self.dest/(self.kind+".artifacts.json"),manifest)
        self.log("reports retrieved")
