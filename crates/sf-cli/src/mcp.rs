//! A stdio MCP server with a host-bound snapshot and optional single destination.
use super::{Failure, USAGE, assistant, io_error, layermap};
use serde::Deserialize;
use serde_json::{Value, json};
use sf_ai::{CellContext, Config, Mode, summary, verify_cell};
use sf_core::{CellId, Point, Rect};
use sf_gds::{Document, Edit, Editor};
use std::{
    ffi::OsString,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
};

#[derive(Default)]
struct Server {
    design: Option<super::design::Session>,
    doc: Option<Document>,
    project: Option<(sf_physical::project::Project, PathBuf)>,
    row: Option<RowJob>,
    build: Option<Value>,
    raw: Vec<u8>,
    layer_report: Option<Value>,
    output: Option<PathBuf>,
    config: Option<Config>,
    remote: bool,
    initialized: bool,
    kit: Option<super::signoff::Kit>,
    derive_kit: bool,
    comparison: Option<Value>,
    repair: bool,
    last: Option<Value>,
}
struct RowJob {
    counter: bool,
    plan: PathBuf,
    out: PathBuf,
    pin: String,
    opts: Vec<OsString>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cell {
    cell: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddBox {
    cell: String,
    layer: u16,
    datatype: u16,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    mode: Mode,
    prompt: String,
    model: Option<String>,
    cell: Option<String>,
}

pub(super) fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    let mut spec = json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":props,
           "required":required,"additionalProperties":false}});
    if matches!(
        name,
        "build_status"
            | "compare_drc"
            | "layout_summary"
            | "cell_summary"
            | "verify_geometry"
            | "review_status"
            | "check_layers"
            | "pdk_check"
            | "preview_box"
    ) {
        spec["annotations"] = json!({"readOnlyHint":true, "openWorldHint":false});
    }
    spec
}
fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
fn args<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, String> {
    serde_json::from_value(v).map_err(|_| "Invalid arguments for tool".into())
}

fn attach_erc(status: &mut Value, run: &Value, blockers: &mut Vec<String>) {
    let stage = &run["checked"];
    let erc = &stage["erc"];
    let pin = &stage["report_sha256"]["erc.db"];
    if erc.is_null() && pin.is_null() {
        return;
    }
    let ev = &erc["evidence"];
    let valid_hash = |v: &Value| {
        v.as_str()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let verdict = match erc["status"].as_str() {
        Some("FAIL") if erc["count"].as_u64().is_some_and(|n| n > 0) => "FAIL",
        Some("PASS")
            if erc["count"] == 0
                && erc["exit_code"] == 0
                && ev["checks_complete"] == true
                && ev["primary"] == run["cell"]
                && valid_hash(pin)
                && *pin == ev["database_sha256"]
                && valid_hash(&ev["expected_rules_sha256"])
                && ev["expected_rules_sha256"] == ev["executed_rules_sha256"]
                && erc["rules"].as_object().is_some_and(|rules| {
                    let mut names = rules.keys().map(String::as_str).collect::<Vec<_>>();
                    names.sort_unstable();
                    !rules.is_empty()
                        && ev["checks_executed"] == rules.len()
                        && rules.values().all(|count| count == 0)
                        && ev["executed_rules_sha256"]
                            == sf_core::sha256::digest(names.join("\n").as_bytes())
                }) =>
        {
            "PASS"
        }
        Some("NOT_RUN") if pin.is_null() => "NOT_RUN",
        _ => "UNKNOWN",
    };
    status["verification"]["erc"] = json!(verdict);
    if verdict != "PASS" {
        blockers.push(format!("ERC_{verdict}"));
    }
    let count = if matches!(verdict, "FAIL" | "PASS") {
        erc["count"].clone()
    } else {
        Value::Null
    };
    status["reports"]["erc"] = json!({
        "run_id":run["run_id"],"stage":"checked","count":count,"rules":erc["rules"],
        "primary":ev["primary"],"rdb_units_per_um":ev["rdb_units_per_um"],
        "checks_executed":ev["checks_executed"],"checks_complete":ev["checks_complete"],
        "database_sha256":pin,"reason":ev["reason"]
    });
}

impl Server {
    fn tools(&self) -> Vec<Value> {
        if let Some(s) = &self.design {
            return s.tools();
        }
        let build_status = || {
            tool(
                "build_status",
                "Inspect the host-selected build inputs or completed stream-out evidence. Does not run tools.",
                json!({}),
                &[],
            )
        };
        if let Some(bound) = &self.row {
            let mut list = vec![build_status()];
            if self.build.is_none() {
                let mut job = tool(
                    if bound.counter {
                        "compile_counter"
                    } else {
                        "run_row_flow"
                    },
                    if bound.counter {
                        "Compile the pinned synchronous counter, exhaustively check transitions and write the hierarchical physical stream. No external program or signoff."
                    } else {
                        "Build and verify the host-selected row on the configured EDA host. Apply only pinned tap and fill recipes, at most three Calibre runs."
                    },
                    json!({}),
                    &[],
                );
                job["annotations"] = json!({"readOnlyHint":false,"destructiveHint":false,"openWorldHint":!bound.counter});
                list.push(job);
            }
            return list;
        }
        if self.doc.is_none() {
            let mut run = tool(
                "run_backend",
                "Place the bound mapped netlist, route signals, check connectivity, write a new GDS and load it in this session. Does not run signoff.",
                json!({}),
                &[],
            );
            run["annotations"] =
                json!({"readOnlyHint":false,"destructiveHint":false,"openWorldHint":false});
            return vec![build_status(), run];
        }
        let string = json!({"type":"string","minLength":1});
        let integer = json!({"type":"integer","minimum":i32::MIN,"maximum":i32::MAX});
        let unsigned = json!({"type":"integer","minimum":0,"maximum":65535});
        let props = json!({"cell":string,"layer":unsigned,"datatype":unsigned,"x1":integer,"x2":integer,"y1":integer,"y2":integer});
        let required = &["cell", "layer", "datatype", "x1", "y1", "x2", "y2"];
        let mut list = vec![
            tool(
                "layout_summary",
                "List cells, layers, counts and bounds of the loaded snapshot.",
                json!({}),
                &[],
            ),
            tool(
                "cell_summary",
                "Read counts and bounds for one cell.",
                json!({"cell":string}),
                &["cell"],
            ),
            tool(
                "verify_geometry",
                "Recompute a cell's bounds, dimensions and counts locally. Check bbox_estimated before relying on measurements. Bounding-box area does not establish coverage or signoff.",
                json!({"cell":string}),
                &["cell"],
            ),
            tool(
                "review_status",
                "Read DRC, LVS, available ERC evidence, human approval and release blockers for the loaded snapshot. This tool cannot run signoff or grant approval.",
                json!({}),
                &[],
            ),
            tool(
                "preview_box",
                "Validate one new box in integer DBU and return before and after summaries. Writes nothing.",
                props.clone(),
                required,
            ),
        ];
        if self.build.is_some() {
            list.push(build_status());
        }
        if self.comparison.is_some() {
            list.push(tool("compare_drc","Read pre-waiver DRC changes for two host-selected runs. The AFTER layout matches this session. Totals cover all rules. Prefix filters rows, most changed first, 20 per page.",
                json!({"prefix":{"type":"string","maxLength":256},"offset":{"type":"integer","minimum":0}}),&[]));
        }
        if self.layer_report.is_some() {
            list.push(tool(
                "check_layers",
                "Read numeric layer/type coverage of the input snapshot against the host-selected map. No names, process validation or signoff.",
                json!({}),
                &[],
            ));
        }
        if let Some(kit) = &self.kit {
            list.push(tool(
                "pdk_check",
                "Verify the selected profile, layer map, reference and pinned assets locally.",
                json!({}),
                &[],
            ));
            for (name, description) in [
                (
                    "run_drc",
                    "Run Calibre DRC on the host-bound snapshot. Saves private evidence.",
                ),
                (
                    "run_lvs",
                    "Run Calibre LVS against the pinned CDL. Saves private evidence.",
                ),
                (
                    "run_signoff",
                    "Run DRC and LVS on the loaded cell. No release approval.",
                ),
                (
                    "repair_and_verify",
                    "Compare real DRC/LVS against the trusted cell. Try one authorized metal edit on a copy, then rerun both checks. BASELINE_RESTORED can still contain violations.",
                ),
            ] {
                if !kit.lvs && matches!(name, "run_lvs" | "run_signoff") {
                    continue;
                }
                if name == "repair_and_verify" && !self.repair {
                    continue;
                }
                let mut spec = tool(name, description, json!({}), &[]);
                spec["annotations"] =
                    json!({"readOnlyHint":false,"destructiveHint":false,"openWorldHint":true});
                list.push(spec);
            }
        }
        if self.output.is_some() {
            list.push(tool("save_box","Write a new copy with one box to the host-selected output once. The open snapshot stays unchanged.",props,required));
        }
        if self.config.is_some() {
            list.push(tool("ai_consult","Consult configured models. Supplying a cell shares its summary and enables geometry feedback in discussion. Remote calls can incur charges when enabled by the host.",json!({
                "mode":{"type":"string","enum":["single","basic","complex","auto","discuss"]},
                "prompt":{"type":"string","minLength":1,"maxLength":8192},"model":string,"cell":string
            }),&["mode","prompt"]));
        }
        list
    }
    fn call(&mut self, name: &str, input: Value) -> Result<Value, String> {
        if let Some(s) = &mut self.design {
            return s.call(name, input);
        }
        if !input.is_object() {
            return Err("Tool arguments must be a JSON object".into());
        }
        if let Some(job) = &self.row {
            if input != json!({}) {
                return Err("Row tools take no arguments".into());
            }
            return match name {
                "build_status" => Ok(self.build.clone().unwrap_or_else(
                    || json!({"stage":"ready","plan_sha256":job.pin,"release_allowed":false}),
                )),
                "compile_counter" if job.counter && self.build.is_none() => {
                    self.build = Some(json!({"stage":"stopped","release_allowed":false}));
                    let data =
                        sf_physical::fabric::compile_pinned(&job.plan, &job.out, Some(&job.pin))?;
                    self.build = Some(data.clone());
                    Ok(data)
                }
                "run_row_flow" if !job.counter && self.build.is_none() => {
                    self.build = Some(json!({"stage":"stopped","release_allowed":false}));
                    let data =
                        super::signoff::closure(&job.plan, &job.out, &job.opts, Some(&job.pin))
                            .map_err(|e| e.1)?;
                    self.build = Some(data.clone());
                    Ok(data)
                }
                _ => Err("Row tool unavailable".into()),
            };
        }
        if name == "build_status" && input == json!({}) {
            if let Some(build) = &self.build {
                return Ok(build.clone());
            }
            let mut summary = self.project.as_ref().ok_or("No project bound")?.0.summary();
            summary["stage"] = json!("ready");
            return Ok(summary);
        }
        if name == "run_backend" && input == json!({}) && self.doc.is_none() {
            let (plan, dir) = self.project.as_ref().ok_or("No project bound")?;
            let mut build = plan.run(dir)?;
            let raw = std::fs::read(dir.join("layout.gds")).map_err(|e| e.to_string())?;
            if build["layout_sha256"] != sf_core::sha256::digest(&raw) {
                return Err("Output changed before loading".into());
            }
            let doc = sf_gds::decode(&raw).map_err(|e| e.to_string())?;
            if self.derive_kit {
                let template = self.kit.take().ok_or("Template missing")?;
                match template.for_build(
                    dir,
                    build["layout_sha256"]
                        .as_str()
                        .ok_or("Missing layout hash")?,
                ) {
                    Ok(kit) => {
                        build["profile"] = json!({"status":"BOUND","lvs_ready":kit.lvs});
                        self.kit = Some(kit);
                    }
                    Err(message) => build["profile"] = json!({"status":"BLOCKED","reason":message}),
                }
                self.derive_kit = false;
            } else if let Some(kit) = self.kit.take() {
                match kit.invoke("pdk", None) {
                    Ok(info)
                        if info["reference_sha256"] == build["layout_sha256"]
                            && info["cell"] == build["top"] =>
                    {
                        build["profile"] =
                            json!({"status":"BOUND","scope":info["scope"],"lvs_ready":kit.lvs});
                        self.kit = Some(kit);
                    }
                    _ => {
                        build["profile"] = json!({"status":"BLOCKED","reason":"The bound verification profile differs from the generated GDS."})
                    }
                }
            }
            self.doc = Some(doc);
            self.raw = raw;
            self.project = None;
            self.build = Some(build.clone());
            return Ok(build);
        }
        let doc = self.doc.as_ref().ok_or("Run the bound project first")?;
        match name {
            "compare_drc" => super::comparison::page(
                self.comparison.as_ref().ok_or("Comparison disabled")?,
                input,
            ),
            "layout_summary" if input == json!({}) => Ok(super::report(doc, false)),
            "cell_summary" => summary(doc, &CellId(args::<Cell>(input)?.cell)),
            "verify_geometry" => verify_cell(doc, &CellId(args::<Cell>(input)?.cell)),
            "review_status" if input == json!({}) => {
                let mut status = super::review_status(doc);
                if let Some(c) = &self.comparison {
                    status["comparison"] = json!({"before":c["before"]["run_id"],"after":c["after"]["run_id"],"totals":c["totals"]});
                    if self.last.is_none() {
                        let a = &c["after"];
                        status["verification"]["drc"] = a["status"].clone();
                        status["reports"]["drc"] = json!({"run_id":a["run_id"],"stage":"checked"});
                        let mut blockers = vec![
                            "LVS_NOT_RUN",
                            "HUMAN_APPROVAL_PENDING",
                            "FULL_CHIP_REVIEW_REQUIRED",
                        ];
                        if a["status"] != "PASS" {
                            blockers.push("DRC_FAIL");
                        }
                        status["blockers"] = json!(blockers);
                    }
                }
                if let Some(run) = &self.last {
                    let mut blockers = vec![];
                    for k in ["drc", "lvs"] {
                        let verdict = run["checked"][k]["status"].as_str().unwrap_or("NOT_RUN");
                        status["verification"][k] = json!(verdict);
                        if verdict != "PASS" {
                            blockers.push(format!("{}_{}", k.to_uppercase(), verdict));
                        }
                        if verdict != "NOT_RUN" {
                            status["reports"][k] =
                                json!({"run_id":run["run_id"],"stage":"checked"});
                        }
                    }
                    attach_erc(&mut status, run, &mut blockers);
                    blockers.push("HUMAN_APPROVAL_PENDING".into());
                    blockers.push(
                        if run["scope"] == "full_chip" {
                            "FULL_CHIP_REVIEW_REQUIRED"
                        } else if run["scope"] == "hierarchical_block" {
                            "BLOCK_REVIEW_REQUIRED"
                        } else {
                            "ISOLATED_CELL_ONLY"
                        }
                        .into(),
                    );
                    status["blockers"] = json!(blockers);
                    status["last_run"] = run.clone();
                }
                Ok(status)
            }
            "pdk_check" | "run_drc" | "run_lvs" | "run_signoff" | "repair_and_verify"
                if input == json!({}) =>
            {
                let kit = self.kit.as_ref().ok_or("External checks disabled")?;
                let mode = match name {
                    "pdk_check" => "pdk",
                    "run_drc" => "drc",
                    "run_lvs" => "lvs",
                    "run_signoff" => "both",
                    "repair_and_verify" if self.repair => "repair",
                    _ => return Err("Repairs disabled".into()),
                };
                let value = kit.invoke(mode, Some((doc, &self.raw)))?;
                if mode != "pdk" {
                    self.last = Some(value.clone());
                }
                Ok(value)
            }
            "check_layers" if input == json!({}) => self
                .layer_report
                .clone()
                .ok_or_else(|| "Layer check disabled".into()),
            "preview_box" | "save_box" => {
                let a: AddBox = args(input)?;
                let cell = CellId(a.cell);
                let before = summary(doc, &cell)?;
                let mut draft =
                    Editor::new(sf_gds::decode(&doc.encode()).map_err(|e| e.to_string())?);
                draft.apply(
                    &cell,
                    Edit::Box {
                        layer: a.layer,
                        datatype: a.datatype,
                        rect: Rect {
                            min: Point {
                                x: a.x1.into(),
                                y: a.y1.into(),
                            },
                            max: Point {
                                x: a.x2.into(),
                                y: a.y2.into(),
                            },
                        },
                    },
                )?;
                let after = summary(draft.document(), &cell)?;
                let bytes = if name == "save_box" {
                    let path = self.output.as_deref().ok_or("Saving disabled")?;
                    sf_gds::save_copy(draft.document(), path)
                        .map_err(|_| "Cannot save copy. A new writable destination is required.")?
                } else {
                    0
                };
                Ok(
                    json!({"before":before,"after":after,"bytes_written":bytes,"original_unchanged":true}),
                )
            }
            "ai_consult" => {
                let cfg = self.config.as_ref().ok_or("Model access disabled")?;
                let ask: Ask = args(input)?;
                let context = ask
                    .cell
                    .map(|name| CellContext::new(doc, &CellId(name)))
                    .transpose()?;
                cfg.run_with_cell(
                    ask.mode,
                    &ask.prompt,
                    ask.model.as_deref(),
                    context,
                    self.remote,
                )
            }
            _ => Err("Unknown tool or invalid arguments".into()),
        }
    }
    fn rpc(&mut self, v: Value) -> Option<Value> {
        let id = v["id"].clone();
        let method = v["method"].as_str();
        if v["jsonrpc"] != "2.0"
            || method.is_none()
            || v.get("id").is_some() && !(id.is_string() || id.is_i64() || id.is_u64())
        {
            return Some(rpc_error(Value::Null, -32600, "Invalid Request"));
        }
        v.get("id")?; // Notifications never invoke tools or receive responses.
        let p = &v["params"];
        let result = match method? {
            "initialize" => {
                self.initialized = true;
                let version = p["protocolVersion"]
                    .as_str()
                    .filter(|v| matches!(*v, "2025-06-18" | "2025-03-26" | "2024-11-05"))
                    .unwrap_or("2025-11-25");
                json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":self.design.is_some() || self.project.is_some() || self.build.is_some()}},"serverInfo":{"name":"siliconforge","version":env!("CARGO_PKG_VERSION")}})
            }
            "ping" => json!({}),
            _ if !self.initialized => return Some(rpc_error(id, -32002, "Initialize first")),
            "tools/list" => json!({"tools":self.tools()}),
            "tools/call" => {
                let Some(name) = p["name"].as_str() else {
                    return Some(rpc_error(id, -32602, "Tool name required"));
                };
                if !self.tools().iter().any(|t| t["name"] == name) {
                    return Some(rpc_error(id, -32602, "Unknown or disabled tool"));
                }
                let input = p.get("arguments").cloned().unwrap_or(json!({}));
                let (failed, text) = match self.call(name, input) {
                    Ok(data) => (false, data.to_string()),
                    Err(e) => (true, e),
                };
                json!({"isError":failed,"content":[{"type":"text","text":text}]})
            }
            _ => return Some(rpc_error(id, -32601, "Method not found")),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}

pub fn serve(values: &[OsString]) -> Result<(), Failure> {
    let usage = || ("Usage", USAGE.into());
    let [input, opts @ ..] = values else {
        return Err(usage());
    };
    if input == "--design-db" {
        let session = super::design::Session::new(opts).map_err(|e| ("Design", e))?;
        return serve_loop(Server {
            design: Some(session),
            ..Default::default()
        });
    }
    let mut row = None;
    let counter = input == "--counter-project";
    let (project, raw, doc, opts) = if input == "--row-project" || counter {
        let [plan, out, flags @ ..] = opts else {
            return Err(usage());
        };
        if !(flags.is_empty()
            || matches!(flags,[flag,host] if flag=="--eda-host" && !host.is_empty()))
        {
            return Err(usage());
        }
        let plan = PathBuf::from(plan);
        let out = PathBuf::from(out);
        if out.try_exists().map_err(io_error)? || out.file_name().is_none() {
            return Err(("Row", "A fresh run directory is required".into()));
        }
        let pin = if counter {
            if !flags.is_empty() {
                return Err(usage());
            }
            let mut bytes = vec![];
            std::fs::File::open(&plan)
                .map_err(io_error)?
                .take(1_048_577)
                .read_to_end(&mut bytes)
                .map_err(io_error)?;
            if bytes.len() > 1_048_576
                || serde_json::from_slice::<Value>(&bytes).map_err(|_| usage())?["schema"]
                    != "siliconforge.counter-project.v1"
            {
                return Err(usage());
            }
            sf_core::sha256::digest(&bytes)
        } else {
            super::signoff::row_pin(&plan)?
        };
        row = Some(RowJob {
            counter,
            plan,
            out,
            pin,
            opts: flags.to_vec(),
        });
        (None, Vec::new(), None, &opts[..0])
    } else if input == "--project" {
        let [file, out, opts @ ..] = opts else {
            return Err(usage());
        };
        let project =
            sf_physical::project::Project::bind(file.as_ref()).map_err(|e| ("Physical", e))?;
        let out = PathBuf::from(out);
        if out.try_exists().map_err(io_error)? || out.file_name().is_none() {
            return Err(("Physical", "A new output directory is required.".into()));
        }
        (Some((project, out)), Vec::new(), None, opts)
    } else {
        let raw = std::fs::read(input).map_err(io_error)?;
        let doc = sf_gds::decode(&raw).map_err(|e| (e.code(), e.to_string()))?;
        (None, raw, Some(doc), opts)
    };
    let mut server = Server {
        design: None,
        doc,
        project,
        row,
        build: None,
        raw,
        layer_report: None,
        output: None,
        config: None,
        remote: false,
        initialized: false,
        kit: None,
        derive_kit: false,
        comparison: None,
        repair: false,
        last: None,
    };
    let (mut profile, mut host, mut source) = (None, None, None);
    let mut opts = opts.iter();
    while let Some(flag) = opts.next() {
        match flag.to_str() {
            Some("--pdk-template") if profile.is_none() && server.project.is_some() => {
                server.derive_kit = true;
                profile = Some(PathBuf::from(opts.next().ok_or_else(usage)?))
            }
            Some("--compare-drc") if server.comparison.is_none() && server.project.is_none() => {
                let old = opts.next().ok_or_else(usage)?;
                let new = opts.next().ok_or_else(usage)?;
                let data = super::comparison::compare(old.as_ref(), new.as_ref())
                    .map_err(|e| ("Comparison", e))?;
                if data["after"]["layout_sha256"] != sf_core::sha256::digest(&server.raw) {
                    return Err((
                        "Comparison",
                        "After run does not belong to this layout.".into(),
                    ));
                }
                server.comparison = Some(data);
            }
            Some("--signoff-profile") if profile.is_none() => {
                profile = Some(PathBuf::from(opts.next().ok_or_else(usage)?))
            }
            Some("--source") if source.is_none() => {
                source = Some(PathBuf::from(opts.next().ok_or_else(usage)?))
            }
            Some("--eda-host") if host.is_none() => {
                host = Some(opts.next().ok_or_else(usage)?.clone())
            }
            Some("--allow-repair") if !server.repair && server.project.is_none() => {
                server.repair = true
            }
            Some("--layermap") if server.layer_report.is_none() => {
                let path = opts.next().ok_or_else(usage)?;
                server.layer_report = Some(layermap::check(
                    server.doc.as_ref().ok_or_else(usage)?,
                    path.as_ref(),
                )?);
            }
            Some("--output") if server.output.is_none() && server.project.is_none() => {
                server.output = Some(opts.next().ok_or_else(usage)?.into())
            }
            Some("--config") if server.config.is_none() => {
                server.config = Some(
                    Config::load(opts.next().ok_or_else(usage)?.as_ref())
                        .map_err(assistant::error)?,
                )
            }
            Some("--allow-remote") if !server.remote => server.remote = true,
            _ => return Err(usage()),
        }
    }
    if let Some(path) = profile {
        if server.project.as_ref().is_some_and(|p| p.0.demo()) {
            return Err((
                "Profile",
                "Synthetic examples cannot be submitted for signoff.".into(),
            ));
        }
        let kit = super::signoff::Kit::bind(path, host, source)?;
        if server.project.is_some() && !kit.full && (!kit.block || server.derive_kit) {
            return Err((
                "Profile",
                "Use a matching block or full-chip profile, or a full-chip template.".into(),
            ));
        }
        if (kit.full || kit.block) && server.repair {
            return Err(("Profile", "Only isolated-cell repairs are enabled.".into()));
        }
        server.kit = Some(kit);
    } else if source.is_some() || host.is_some() || server.repair {
        return Err(usage());
    }
    if !server.kit.as_ref().is_some_and(|kit| kit.full || kit.block) {
        server.raw = Vec::new();
    }
    if server.remote && server.config.is_none() {
        return Err(usage());
    }
    serve_loop(server)
}
fn serve_loop(mut server: Server) -> Result<(), Failure> {
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    loop {
        let mut line = vec![];
        let n = stdin
            .by_ref()
            .take(65537)
            .read_until(b'\n', &mut line)
            .map_err(io_error)?;
        if n == 0 {
            break;
        }
        if n > 65536 {
            return Err(("MCP", "Message exceeds 64 KiB".into()));
        }
        let pending =
            server.project.is_some() || server.design.as_ref().is_some_and(|s| s.enabled());
        let result = match serde_json::from_slice(&line) {
            Ok(v) => server.rpc(v),
            Err(_) => Some(rpc_error(Value::Null, -32700, "Parse error")),
        };
        if let Some(response) = result {
            writeln!(stdout, "{response}").map_err(io_error)?;
            if pending
                && server.project.is_none()
                && !server.design.as_ref().is_some_and(|s| s.enabled())
            {
                writeln!(
                    stdout,
                    "{}",
                    json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"})
                )
                .map_err(io_error)?;
            }
            stdout.flush().map_err(io_error)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod erc_tests {
    use super::*;

    #[test]
    fn erc_is_independent_and_refuses_unconfirmed_zero_results() {
        let mut status =
            json!({"verification":{"drc":"PASS","lvs":"PASS"},"release_allowed":false});
        let mut blockers = vec![];
        let mut run = json!({"run_id":"demo","cell":"TOP","checked":{}});
        attach_erc(&mut status, &run, &mut blockers);
        assert!(status["verification"].get("erc").is_none());
        let hash = "a".repeat(64);
        run["checked"]["report_sha256"] = json!({"erc.db":hash});
        run["checked"]["erc"] = json!({"status":"FAIL","count":2,"exit_code":0,
            "rules":{"TEST":2},"evidence":{"primary":"TOP","rdb_units_per_um":1000,
            "database_sha256":hash,"checks_executed":1}});
        attach_erc(&mut status, &run, &mut blockers);
        assert_eq!(blockers, ["ERC_FAIL"]);
        assert_eq!(status["verification"]["lvs"], "PASS");
        assert_eq!(status["reports"]["erc"]["count"], 2);
        let erc = &mut run["checked"]["erc"];
        erc["status"] = json!("PASS");
        erc["count"] = json!(0);
        erc["rules"]["TEST"] = json!(0);
        blockers.clear();
        attach_erc(&mut status, &run, &mut blockers);
        assert_eq!(blockers, ["ERC_UNKNOWN"]);
        assert!(status["reports"]["erc"]["count"].is_null());
        let ev = &mut run["checked"]["erc"]["evidence"];
        ev["checks_complete"] = json!(true);
        ev["expected_rules_sha256"] = json!(sf_core::sha256::digest(b"TEST"));
        ev["executed_rules_sha256"] = ev["expected_rules_sha256"].clone();
        blockers.clear();
        attach_erc(&mut status, &run, &mut blockers);
        assert!(blockers.is_empty());
        assert_eq!(status["verification"]["erc"], "PASS");
        assert_eq!(status["release_allowed"], false);
    }
}
