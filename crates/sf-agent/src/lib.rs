//! Operator-scoped module execution and resumable handoff.
use serde_json::{Value, json};
use sf_core::sha256::digest;
use sf_db::{Database, Result, objects, read, read_json, safe_path, valid_name, write, write_json};
use std::{fs, path::Path};

mod closure;
pub mod control;
pub mod dialog;
pub mod hold_eco;
pub mod intent;
pub mod layout_diff;
pub mod mcmm;
pub mod trace;
pub mod verification;
pub use closure::tune_timing;
mod evidence;
mod explore;
mod feedback;
mod fillrepair;
pub use explore::explore;
pub use feedback::{tune, tune_hold};
mod backannotation;
mod postfill;
pub use backannotation::{backannotate, backannotate_mcmm};
mod timing;
pub use evidence::{read_checked_snapshot, verify};
pub use postfill::{postfill, tune_postfill};

const ASSET: &str = "inputs/project.json";
const PHASES: [&str; 6] = ["init", "synth", "place", "route", "stream", "verify"];
const TIMED: [&str; 7] = ["init", "synth", "place", "route", "stream", "sta", "verify"];
fn phases(db: &Database) -> &'static [&'static str] {
    if db.history()[0].data["timing_enabled"] == true {
        &TIMED
    } else {
        &PHASES
    }
}
const BUILD_FILES: [&str; 5] = [
    "build.json",
    "synth.json",
    "result.json",
    "layout.gds",
    "mapped.v",
];

/// Each capability has a fixed predecessor, output contract and access mode.
/// Host integrations with side effects (notably physical verification) are
/// deliberately absent from the list of locally executable modules.
pub trait EdaModule {
    fn name(&self) -> &'static str;
    fn requires(&self) -> &'static str;
    fn produces(&self) -> &'static str;
    fn execute(&self, design: &Database, destination: &Path) -> Result<Value>;
}
struct FabricModule(usize, &'static str);
const LOCAL: [FabricModule; 4] = [
    FabricModule(1, "mapped gates and transition proof"),
    FabricModule(2, "placed rows, cell orientations and access points"),
    FabricModule(3, "signal and supply wiring, via cuts and boundary"),
    FabricModule(4, "hierarchical GDS, mapped Verilog and build manifest"),
];

pub fn modules() -> Value {
    let mut m: Vec<_> = LOCAL
        .iter()
        .map(|e| {
            json!({"id":e.name(),"requires":e.requires(),"produces":e.produces(),
        "contract":"siliconforge.fabric-stage.v1","access":"scoped_step"})
        })
        .collect();
    m.push(json!({"id":"verify","requires":"stream","produces":"checked layout and linked DRC/LVS/ERC evidence",
        "contract":"siliconforge.signoff.v1","access":"operator_import"}));
    json!({"schema":"siliconforge.modules.v1","modules":m,"input":"siliconforge.counter-project.v1",
        "optional_modules":[{"id":"sta","requires":"stream","produces":"constrained static timing paths",
        "contract":"siliconforge.sta.v1","access":"scoped_step","before":"verify"}],
        "inputs":["siliconforge.counter-project.v1","siliconforge.rtl-project.v1"],
        "scope":"mapped_rtl_subset","release_allowed":false})
}
pub fn open(root: &Path) -> Result<Database> {
    let db = Database::open(root)?;
    let h = db.history();
    let sequence = phases(&db);
    if h.len() > sequence.len()
        || h.iter().zip(sequence).any(|(r, phase)| {
            r.stage != *phase
                || r.data["project_sha256"] != h[0].data["project_sha256"]
                || r.data["release_allowed"] != false
        })
    {
        return Err("Unexpected design pipeline".into());
    }
    Ok(db)
}
fn unverified() -> Value {
    json!({"drc":"NOT_RUN","lvs":"NOT_RUN","erc":"NOT_RUN"})
}
pub fn init(project: &Path, root: &Path) -> Result<Database> {
    let raw = read(project, 1 << 20)?;
    let p: Value = serde_json::from_slice(&raw).map_err(|_| "Invalid project")?;
    let parent = project.parent().ok_or("Missing project parent")?;
    if !matches!(
        p["schema"].as_str(),
        Some("siliconforge.counter-project.v1" | "siliconforge.rtl-project.v1")
    ) || p["sha256"].as_object().map(|a| a.len()) != Some(4)
    {
        return Err("Expected four pinned project inputs".into());
    }
    Database::create(root, |dir| {
        let project_path = dir.join(ASSET);
        fs::create_dir(dir.join("inputs")).map_err(|e| e.to_string())?;
        write(&project_path, &raw)?;
        for key in ["map", "tech", "rtl", "library"] {
            let name = p[key].as_str().ok_or("Missing project file")?;
            let src = safe_path(parent, name)?;
            let bytes = read(&src, if key == "library" { 512 << 20 } else { 2 << 20 })?;
            if p["sha256"][name] != digest(&bytes) {
                return Err(format!("Changed project {key}"));
            }
            let target = dir.join("inputs").join(name);
            fs::create_dir_all(target.parent().ok_or("Missing parent")?)
                .map_err(|e| e.to_string())?;
            write(&target, &bytes)?;
        }
        let timed = timing::snapshot(&p, parent, dir)?;
        Ok(
            json!({"project_sha256":digest(&raw),"verification":unverified(),"timing_enabled":timed,"release_allowed":false}),
        )
    })
}
/// Desktop convenience command. Export detached files alongside the sealed DB.
pub fn build(project: &Path, dir: &Path) -> Result<Value> {
    fs::create_dir(dir).map_err(|_| "Choose a new build directory")?;
    let mut db = init(project, &dir.join("db"))?;
    for module in LOCAL {
        db = step(&db, &db.current().head, module.name(), "local-builder")?;
    }
    if phases(&db) == TIMED {
        db = step(&db, &db.current().head, "sta", "local-builder")?;
    }
    let out = dir.join("build");
    fs::create_dir(&out).map_err(|e| e.to_string())?;
    for name in BUILD_FILES {
        let data = read(&db.path(4, &format!("artifacts/{name}"))?, 512 << 20)?;
        write(&out.join(name), &data)?;
    }
    let mut result = db.json(4, "artifacts/result.json")?;
    if db.current().stage == "sta" {
        result["timing"] = db.current().data["timing"].clone();
        if let Some(pin) = result["timing"]["parasitics"]["spef_sha256"].as_str() {
            let raw = read(&db.path(5, "routing.spef")?, 32 << 20)?;
            if digest(&raw) != pin {
                return Err("Parasitic file changed".into());
            }
            write(&out.join("routing.spef"), &raw)?;
        }
        write(
            &out.join("timing.json"),
            &read(&db.path(5, "timing.json")?, 32 << 20)?,
        )?;
    }
    Ok(result)
}
pub fn status(db: &Database) -> Value {
    let r = db.current();
    let d = &r.data;
    let history: Vec<_> = db
        .history()
        .iter()
        .map(|e| {
            json!({"revision":e.revision,"stage":e.stage,"actor":e.actor,
        "head":e.head,"parent":e.parent,"objects":e.data["summary"]["total_objects"]})
        })
        .collect();
    json!({"schema":"siliconforge.db-status.v1","top":d["summary"]["top"],"revision":r.revision,
        "head":r.head,"stage":r.stage,"next":phases(db).get(r.revision+1),
        "timing_enabled":phases(db)==TIMED,"timing":d["timing"],
        "summary":d["summary"],"history":history,"verification":d["verification"],
        "layout_sha256":d["layout_sha256"],"checked_sha256":d["checked_sha256"],
        "project_sha256":d["project_sha256"],"human_approval":"PENDING","release_allowed":false})
}
pub fn query(db: &Database, id: &str, revision: Option<usize>) -> Result<Value> {
    let n = revision.unwrap_or(db.current().revision);
    if n == 0 {
        return Err("No objects before synthesis".into());
    }
    let mut v = objects::query(&db.json(n, "index.json")?, id)?;
    v["head"] = json!(db.history()[n].head);
    v["revision"] = json!(n);
    v["stage"] = json!(db.history()[n].stage);
    v["geometry_source"] = if matches!(v["kind"].as_str(), Some("violation" | "rule")) {
        json!("drc_report")
    } else if v["kind"] == "timing" {
        json!("timing_report")
    } else {
        json!("compiler")
    };
    Ok(v)
}
impl EdaModule for FabricModule {
    fn name(&self) -> &'static str {
        PHASES[self.0]
    }
    fn requires(&self) -> &'static str {
        PHASES[self.0 - 1]
    }
    fn produces(&self) -> &'static str {
        self.1
    }
    fn execute(&self, db: &Database, destination: &Path) -> Result<Value> {
        let prev = db.current();
        if prev.stage != self.requires() {
            return Err("Module prerequisites not satisfied".into());
        }
        let previous = if self.0 == 1 {
            None
        } else {
            Some(db.json(prev.revision, "state.json")?)
        };
        let out = destination.join("artifacts");
        let state =
            sf_physical::fabric::stage(&db.path(0, ASSET)?, self.name(), previous.as_ref(), &out)?;
        let s = &state["synth"];
        let build = state.get("build").filter(|v| !v.is_null());
        if state["schema"] != "siliconforge.fabric-stage.v1"
            || state["phase"] != self.name()
            || state["project_sha256"] != prev.data["project_sha256"]
            || s["verification"]["status"] != "PASS"
            || s["release_allowed"] != false
            || build.is_some() != (self.0 > 1)
            || previous.is_some_and(|p| p["synth"] != *s)
        {
            return Err("Module changed the project or logical contract".into());
        }
        let index = objects::index(s, build)?;
        let summary = objects::summary(&index);
        if self.0 == 4 {
            if db.json(prev.revision, "index.json")?["objects"] != index["objects"] {
                return Err("Stream changed the routed design graph".into());
            }
            for name in BUILD_FILES {
                safe_path(&out, name)?;
            }
            let result = read_json(&out.join("result.json"))?;
            if result["layout_sha256"] != digest(&read(&out.join("layout.gds"), 512 << 20)?)
                || result["mapped_sha256"] != digest(&read(&out.join("mapped.v"), 4 << 20)?)
                || result["mapped_sha256"] != s["mapped_sha256"]
                || result["layout_sha256"] != state["build"]["layout_sha256"]
                || result["project_sha256"] != state["project_sha256"]
                || result["verification"] != unverified()
                || result["release_allowed"] != false
                || read_json(&out.join("synth.json"))? != *s
            {
                return Err("Stream artifact mismatch".into());
            }
        }
        write_json(&destination.join("state.json"), &state)?;
        write_json(&destination.join("index.json"), &index)?;
        Ok(
            json!({"project_sha256":state["project_sha256"],"release_allowed":false,
            "verification":unverified(),"summary":summary,"layout_sha256":state["build"]["layout_sha256"]}),
        )
    }
}

pub fn step(db: &Database, expected: &str, phase: &str, actor: &str) -> Result<Database> {
    if phases(db).get(db.current().revision + 1) != Some(&phase) {
        return Err("Wrong module order".into());
    }
    if phase == "sta" {
        return db.commit(expected, phase, actor, |dir| timing::run(db, dir));
    }
    let module = LOCAL
        .iter()
        .find(|m| m.name() == phase)
        .ok_or("Module is not locally executable")?;
    if module.requires() != db.current().stage || !valid_name(actor) {
        return Err("Wrong module order or agent label".into());
    }
    db.commit(expected, phase, actor, |dir| module.execute(db, dir))
}
