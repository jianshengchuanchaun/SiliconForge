//! The host selects a database and, optionally, one local module per MCP process.
use crate::mcp::tool;
use serde::Deserialize;
use serde_json::{Value, json};
use sf_agent::{init, modules, open, query, status, step, verify};
use sf_db::Result;
use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
};

fn text(s: &OsStr) -> Result<&str> {
    s.to_str().ok_or_else(|| "Expected a UTF-8 argument".into())
}
fn number(s: &OsStr) -> Result<usize> {
    text(s)?
        .parse()
        .map_err(|_| "Expected a revision number".into())
}
fn analysis(kind: &str, db: &OsStr, profile: &OsStr, out: &OsStr) -> Result<Value> {
    use std::process::{Command, Stdio};
    let routed = kind == "pex-routed";
    let kind = match kind {
        "pex-routed" => "pex",
        "hold-eco" => "hold_eco",
        "power-eco" => "power_eco",
        "access-eco" => "access_eco",
        "formal" | "pex" => kind,
        _ => return Err("Unknown local analysis".into()),
    };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let script = format!("scripts/sf_signoff/{kind}.py");
    let mut path = exe.parent().ok_or("Invalid installation")?.join(&script);
    if cfg!(debug_assertions) && !path.is_file() {
        path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(script);
    }
    if !path.is_file() || path.is_symlink() {
        return Err("Install the bundled analysis scripts.".into());
    }
    let mut command = Command::new(if cfg!(windows) { "python" } else { "python3" });
    command
        .args(["-I", "-B"])
        .arg(path)
        .args([db, profile, out])
        .stdin(Stdio::null());
    if routed {
        command.arg("--routed");
    }
    for (k, _) in std::env::vars_os() {
        if k.to_str().is_some_and(|s| {
            s.ends_with("_KEY") || s.ends_with("_TOKEN") || s.starts_with("SF_EXPECT_")
        }) {
            command.env_remove(k);
        }
    }
    let r = command.output().map_err(|e| e.to_string())?;
    if !r.status.success() {
        return Err(String::from_utf8_lossy(&r.stderr)
            .lines()
            .last()
            .unwrap_or("Incomplete analysis")
            .chars()
            .take(300)
            .collect());
    }
    let report: Value = serde_json::from_slice(&r.stdout).map_err(|e| e.to_string())?;
    let stored = std::fs::read(std::path::Path::new(out).join("manifest.json"))
        .map_err(|e| e.to_string())?;
    if report["schema"] != format!("siliconforge.{kind}.v1")
        || (kind == "pex" && report["extraction_stage"] != if routed { "r4" } else { "r6" })
        || report["release_allowed"] != false
        || report != serde_json::from_slice::<Value>(&stored).map_err(|e| e.to_string())?
    {
        return Err("Unexpected analysis response".into());
    }
    Ok(report)
}
pub fn cli(args: &[OsString]) -> Result<Value> {
    match args {
        [op, rest @ ..] if crate::logic::supports(text(op)?) => crate::logic::run(text(op)?, rest),
        [op] if op == "modules" => Ok(modules()),
        [op, d, plan, out, hold, setup] if op == "backannotate-mcmm" => {
            sf_agent::backannotate_mcmm(
                d.as_ref(),
                plan.as_ref(),
                out.as_ref(),
                None,
                sf_sta::mcmm::Targets {
                    hold_ps: text(hold)?.parse().map_err(|_| "Expected hold in ps")?,
                    setup_ns: text(setup)?.parse().map_err(|_| "Expected setup in ns")?,
                },
            )
        }
        [op, d, hold, setup, alt, pin] if op == "mcmm" => sf_agent::mcmm::analyze_with_sdc(
            d.as_ref(),
            text(hold)?.parse().map_err(|_| "Expected hold in ps")?,
            text(setup)?.parse().map_err(|_| "Expected setup in ns")?,
            alt.as_ref(),
            text(pin)?,
        ),
        [op, d, hold, setup] if op == "mcmm" => sf_agent::mcmm::analyze(
            d.as_ref(),
            text(hold)?.parse().map_err(|_| "Expected hold in ps")?,
            text(setup)?.parse().map_err(|_| "Expected setup in ns")?,
        ),
        [op, a, ar, ag, b, br, bg] if op == "layout-diff" => Ok(sf_agent::layout_diff::compare(
            a.as_ref(),
            text(ar)?,
            text(ag)?,
            b.as_ref(),
            text(br)?,
            text(bg)?,
        )?
        .summary()),
        [op, d, out, target] if op == "plan-eco" => sf_agent::hold_eco::portfolio(
            d.as_ref(),
            Some(out.as_ref()),
            text(target)?.parse().map_err(|_| "Expected Hold ps")?,
        ),
        [op, d, target] if op == "preview-eco" => sf_agent::hold_eco::portfolio(
            d.as_ref(),
            None,
            text(target)?.parse().map_err(|_| "Expected Hold ps")?,
        ),
        [op, d, target] if op == "preview-hold" => {
            let ps = text(target)?
                .parse::<f64>()
                .map_err(|_| "Expected a Hold target in ps")?;
            sf_agent::hold_eco::preview(d.as_ref(), ps)
        }
        [op, d, out, target] if op == "plan-hold" => {
            let ps = text(target)?
                .parse::<f64>()
                .map_err(|_| "Expected a Hold target in ps")?;
            sf_agent::hold_eco::plan(d.as_ref(), out.as_ref(), ps)
        }
        [op, d, head, gds, stage, mode, corner @ ..] if op == "path-trace" && corner.len() <= 1 => {
            let post = match text(stage)? {
                "post" => true,
                "pre" => false,
                _ => return Err("Expected pre or post".into()),
            };
            let hold = match text(mode)? {
                "hold" => true,
                "setup" => false,
                _ => return Err("Expected hold or setup".into()),
            };
            let path = sf_agent::trace::resolve(
                d.as_ref(),
                text(head)?,
                text(gds)?,
                post,
                hold,
                corner.first().map(|s| text(s)).transpose()?,
            )?;
            Ok(json!({"schema":"siliconforge.path-trace.v1","trace":path,"release_allowed":false}))
        }
        [op, d, out] if op == "postfill" => sf_agent::postfill(d.as_ref(), out.as_ref()),
        [op, d, out, n] if op == "tune-postfill" => {
            sf_agent::tune_postfill(d.as_ref(), out.as_ref(), number(n)?)
        }
        [op, d, out, n] if op == "tune-timing" => {
            sf_agent::tune_timing(&open(d.as_ref())?, out.as_ref(), number(n)?)
        }
        [op, d, out, n] if op == "tune-hold" => {
            sf_agent::tune_hold(&open(d.as_ref())?, out.as_ref(), number(n)?)
        }
        [op, d, out, n] if op == "tune" => {
            sf_agent::tune(&open(d.as_ref())?, out.as_ref(), number(n)?)
        }
        [op, d, projects @ ..] if op == "explore" => sf_agent::explore(
            d.as_ref(),
            &projects.iter().map(PathBuf::from).collect::<Vec<_>>(),
        ),
        [op, db, profile, out]
            if matches!(
                text(op)?,
                "formal" | "pex" | "pex-routed" | "hold-eco" | "power-eco" | "access-eco"
            ) =>
        {
            analysis(text(op)?, db, profile, out)
        }
        [op, db, profile, out] if op == "backannotate" => {
            sf_agent::backannotate(db.as_ref(), profile.as_ref(), out.as_ref(), None)
        }
        [op, db, profile, out] if op == "power" => {
            sf_power::analyze(db.as_ref(), profile.as_ref(), out.as_ref())
        }
        [op, p, d] if op == "build" => sf_agent::build(p.as_ref(), d.as_ref()),
        [op, p, d] if op == "init" => Ok(status(&init(p.as_ref(), d.as_ref())?)),
        [op, d] if op == "status" => Ok(status(&open(d.as_ref())?)),
        [op, d, id, rev @ ..] if op == "query" && rev.len() <= 1 => query(
            &open(d.as_ref())?,
            text(id)?,
            rev.first().map(|x| number(x)).transpose()?,
        ),
        [op, d, n] if op == "changes" => open(d.as_ref())?.changes(number(n)?),
        [op, d, module, head, actor] if op == "step" => Ok(status(&step(
            &open(d.as_ref())?,
            text(head)?,
            text(module)?,
            text(actor)?,
        )?)),
        [op, d, head, report, pin, markers] if op == "verify" => Ok(status(&verify(
            &open(d.as_ref())?,
            text(head)?,
            report.as_ref(),
            text(pin)?,
            text(markers)?,
        )?)),
        _ => Err(
            "Expected db init, status, modules, query, changes, step or verify. See --help.".into(),
        ),
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    id: String,
    revision: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delta {
    revision: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    expected_head: String,
}
struct AnalysisGrant {
    kind: String,
    head: String,
    profile: PathBuf,
    pin: String,
    out: PathBuf,
}
impl AnalysisGrant {
    fn check(&self) -> Result<()> {
        let m = std::fs::symlink_metadata(&self.profile).map_err(|e| e.to_string())?;
        if !m.is_file()
            || m.len() > (64 << 20)
            || self.out.try_exists().map_err(|e| e.to_string())?
            || sf_core::sha256::digest(&std::fs::read(&self.profile).map_err(|e| e.to_string())?)
                != self.pin
        {
            return Err("Provide a pinned local analysis input and an unused destination".into());
        }
        Ok(())
    }

    fn execute(&self, db: &std::path::Path) -> Result<Value> {
        self.check()?;
        let result = if crate::logic::supports(&self.kind) {
            crate::logic::run(
                &self.kind,
                &[
                    db.as_os_str().to_owned(),
                    self.out.as_os_str().to_owned(),
                    if matches!(
                        self.kind.as_str(),
                        "simulate-gate" | "four-gate" | "simulate-sdf" | "verify-suite"
                    ) {
                        "--vectors"
                    } else {
                        "--map"
                    }
                    .into(),
                    self.profile.as_os_str().to_owned(),
                ],
            )?
        } else if self.kind == "backannotate" {
            sf_agent::backannotate(db, &self.profile, &self.out, Some(&self.pin))?
        } else if self.kind == "power" {
            sf_power::analyze(db, &self.profile, &self.out)?
        } else {
            analysis(
                &self.kind,
                db.as_os_str(),
                self.profile.as_os_str(),
                self.out.as_os_str(),
            )?
        };
        let observed = match self.kind.as_str() {
            "power" | "backannotate" => &result["binding"]["profile_sha256"],
            "formal" | "equiv-synth" | "equiv-route" => &result["binding"]["state_map_sha256"],
            "verify-suite" | "four-gate" | "simulate-sdf" | "simulate-gate" => {
                &result["binding"]["vectors_sha256"]
            }
            "pex" | "pex-routed" => &result["receipt_sha256"],
            "hold-eco" | "power-eco" | "access-eco" => &result["policy_sha256"],
            _ => return Err("Unknown analysis".into()),
        };
        if observed != &self.pin
            || result["release_allowed"] != false
            || open(db)?.current().head != self.head
        {
            return Err("Analysis inputs changed".into());
        }
        // Large current maps and local file names stay with the host.
        Ok(
            json!({"analysis":self.kind,"head":self.head,"status":result["status"],
            "input_sha256":observed,"release_allowed":false,"manifest_sha256":
                sf_core::sha256::digest(&std::fs::read(self.out.join("manifest.json")).map_err(|e| e.to_string())?),
            "metrics":(["proved","comparisons","cycles","mismatches","stage","unknown_samples","logic_status","timing_status","physical_status","timing_scope","review_reasons","timing_violations","ir_violations","em_violations","max_drop_mv",
                "max_em_utilization","nets","resistors","capacitors","sta_backannotated","extraction_stage","project_sha256","candidate_sha256","coverage_pct","corners","distinct_networks","setup_ns","hold_ns"]
                .into_iter().filter_map(|k| result.get(k).map(|v|(k.to_owned(),v.clone()))).collect::<serde_json::Map<String,Value>>()) }),
        )
    }
}
struct Grant {
    module: String,
    actor: String,
    head: String,
}
pub struct Session {
    root: PathBuf,
    grant: Option<Grant>,
    local: Option<AnalysisGrant>,
}
impl Session {
    pub fn new(args: &[OsString]) -> Result<Self> {
        let [dir, opts @ ..] = args else {
            return Err("Missing database".into());
        };
        let db = open(dir.as_ref())?;
        let mut local = None;
        let grant = match opts {
            [] => None,
            [f, kind, profile, pin, out]
                if f == "--allow-analysis"
                    && matches!(
                        text(kind)?,
                        "formal"
                            | "equiv-synth"
                            | "equiv-route"
                            | "simulate-gate"
                            | "four-gate"
                            | "simulate-sdf"
                            | "verify-suite"
                            | "power"
                            | "pex"
                            | "pex-routed"
                            | "backannotate"
                            | "hold-eco"
                            | "power-eco"
                            | "access-eco"
                    )
                    && db.current().revision
                        >= if matches!(text(kind)?, "equiv-synth" | "simulate-gate" | "four-gate") {
                            1
                        } else if kind == "equiv-route" {
                            3
                        } else if kind == "backannotate"
                            || kind == "pex"
                            || kind == "pex-routed"
                            || kind == "access-eco"
                        {
                            6
                        } else if matches!(
                            text(kind)?,
                            "verify-suite" | "simulate-sdf" | "hold-eco"
                        ) {
                            5
                        } else {
                            4
                        } =>
            {
                let grant = AnalysisGrant {
                    kind: text(kind)?.to_owned(),
                    profile: profile.into(),
                    pin: text(pin)?.to_owned(),
                    out: out.into(),
                    head: db.current().head.clone(),
                };
                grant.check()?;
                local = Some(grant);
                None
            }
            [f, m, a]
                if f == "--allow-step"
                    && matches!(text(m)?, "synth" | "place" | "route" | "stream" | "sta")
                    && status(&db)["next"] == text(m)?
                    && sf_db::valid_name(text(a)?) =>
            {
                Some(Grant {
                    module: text(m)?.to_owned(),
                    actor: text(a)?.to_owned(),
                    head: db.current().head.clone(),
                })
            }
            _ => {
                return Err(
                    "Expected an optional grant for the next local module and an actor label"
                        .into(),
                );
            }
        };
        Ok(Self {
            root: dir.into(),
            local,
            grant,
        })
    }
    pub fn enabled(&self) -> bool {
        self.grant.is_some() || self.local.is_some()
    }
    pub fn tools(&self) -> Vec<Value> {
        let mut tools = vec![
            tool(
                "design_status",
                "Read the current revision, history, next step, checks and grant.",
                json!({}),
                &[],
            ),
            tool(
                "list_modules",
                "Discover module prerequisites and access restrictions.",
                json!({}),
                &[],
            ),
            tool(
                "query_object",
                "Read a stable object and linked IDs, optionally at a past revision.",
                json!({"id":{"type":"string","maxLength":512},"revision":{"type":"integer","minimum":1}}),
                &["id"],
            ),
            tool(
                "diff_revision",
                "Compare object counts and sample changed IDs with the preceding revision.",
                json!({"revision":{"type":"integer","minimum":1}}),
                &["revision"],
            ),
        ];
        for t in &mut tools {
            t["annotations"] = json!({"readOnlyHint":true,"openWorldHint":false});
        }
        if let Some(g) = &self.local {
            let mut t = tool(
                "run_analysis",
                &format!(
                    "Run the host-selected local {} analysis once without changing the database.",
                    g.kind
                ),
                json!({"expected_head":{"type":"string","pattern":"^[0-9a-f]{64}$"}}),
                &["expected_head"],
            );
            t["annotations"] =
                json!({"readOnlyHint":false,"openWorldHint":false,"destructiveHint":false});
            tools.push(t);
        }
        if let Some(g) = &self.grant {
            let mut t = tool(
                "run_module",
                &format!(
                    "Commit one local {} revision only at the bound head.",
                    g.module
                ),
                json!({"expected_head":{"type":"string","pattern":"^[0-9a-f]{64}$"}}),
                &["expected_head"],
            );
            t["annotations"] =
                json!({"readOnlyHint":false,"openWorldHint":false,"destructiveHint":false});
            tools.push(t);
        }
        tools
    }
    pub fn call(&mut self, name: &str, input: Value) -> Result<Value> {
        if !input.is_object() {
            return Err("Expected arguments object".into());
        }
        if name == "list_modules" && input == json!({}) {
            return Ok(modules());
        }
        let db = open(&self.root)?;
        match name {
            "design_status" if input == json!({}) => {
                let mut s = status(&db);
                s["grant"] = self.grant.as_ref().map_or(
                    Value::Null,
                    |g| json!({"module":g.module,"actor":g.actor,"head":g.head}),
                );
                if let Some(g) = &self.local {
                    s["grant"] = json!({"analysis":g.kind,"head":g.head,"input_sha256":g.pin});
                }
                Ok(s)
            }
            "query_object" => {
                let q: Query = serde_json::from_value(input).map_err(|_| "Invalid query")?;
                query(&db, &q.id, q.revision)
            }
            "diff_revision" => {
                let q: Delta = serde_json::from_value(input).map_err(|_| "Invalid revision")?;
                db.changes(q.revision)
            }
            "run_analysis" => {
                let q: Step =
                    serde_json::from_value(input).map_err(|_| "Invalid analysis request")?;
                let g = self.local.take().ok_or("No local analysis grant")?;
                if q.expected_head != g.head || db.current().head != g.head {
                    return Err("Stale analysis grant".into());
                }
                g.execute(&self.root)
            }
            "run_module" => {
                let q: Step = serde_json::from_value(input).map_err(|_| "Invalid step")?;
                let g = self.grant.take().ok_or("Read-only session")?;
                if q.expected_head != g.head {
                    return Err("Host grant does not match expected head".into());
                }
                Ok(status(&step(&db, &g.head, &g.module, &g.actor)?))
            }
            _ => Err("Unknown tool or unsupported parameters".into()),
        }
    }
}
