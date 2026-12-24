//! Read-only, revision-bound object inspection. Only the installed CLI may
//! open a database. No project command, path or adapter is fetched from JSON.
use super::{ACCENT, Duration, MUTED, Path, PathBuf, Receiver, TryRecvError, egui, mpsc};
use crate::{Camera, pdk};
use egui::{Color32, Rect, RichText, Ui};
use serde_json::Value;

const STEPS: [&str; 6] = ["init", "synth", "place", "route", "stream", "verify"];
const TIMED: [&str; 7] = ["init", "synth", "place", "route", "stream", "sta", "verify"];
fn steps(status: &Value) -> &'static [&'static str] {
    if status["timing_enabled"] == true {
        &TIMED
    } else {
        &STEPS
    }
}
fn label(stage: &str) -> &str {
    match stage {
        "init" => "Inputs",
        "synth" => "Synthesis",
        "place" => "Placement",
        "route" => "Routing",
        "stream" => "GDS",
        "sta" => "STA",
        "verify" => "Verification",
        _ => stage,
    }
}
const WARN: Color32 = Color32::LIGHT_YELLOW;
type Reply = Result<Snapshot, String>;

#[derive(Default)]
pub(super) struct Panel {
    root: Option<PathBuf>,
    pub(super) binding: Option<Binding>,
    input: String,
    snapshot: Option<Snapshot>,
    pending: Option<Receiver<Reply>>,
    error: String,
}

#[derive(Clone)]
pub(super) struct Binding {
    pub path: PathBuf,
    pub layout: String,
    pub head: Option<String>,
}

impl Binding {
    fn matches(&self, status: &Value) -> bool {
        match &self.head {
            Some(head) => status["head"] == *head && status["checked_sha256"] == self.layout,
            None => status["layout_sha256"] == self.layout,
        }
    }
}

struct Snapshot {
    status: Value,
    object: Option<Result<Value, String>>,
}

fn digest(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(crate) fn validate(status: &Value) -> Result<(), String> {
    let phases = steps(status);
    let rev = status["revision"]
        .as_u64()
        .filter(|n| *n < phases.len() as u64)
        .ok_or("Invalid database revision.")? as usize;
    let verified = phases[rev] == "verify";
    let timed = status["timing_enabled"] == true && rev >= 5;
    let log = status["history"]
        .as_array()
        .ok_or("Missing revision history.")?;
    if status["schema"] != "siliconforge.db-status.v1"
        || status["release_allowed"] != false
        || !digest(&status["head"])
        || status["stage"] != phases[rev]
        || status["next"].as_str() != phases.get(rev + 1).copied()
        || log.len() != rev + 1
        || log.iter().enumerate().any(|(i, r)| {
            r["revision"] != i
                || r["stage"] != phases[i]
                || !r["actor"].is_string()
                || !digest(&r["head"])
                || if i == 0 {
                    !r["parent"].is_null()
                } else {
                    r["parent"] != log[i - 1]["head"]
                }
        })
        || log[rev]["head"] != status["head"]
        || rev >= 4 && !digest(&status["layout_sha256"])
        || verified && !digest(&status["checked_sha256"])
        || !verified && !status["checked_sha256"].is_null()
    {
        return Err("Invalid database history. Check the folder and CLI version.".into());
    }
    let sta = &status["timing"];
    if timed {
        if !valid_timing(sta)
            || sta["binding"]["layout_sha256"] != status["layout_sha256"]
            || sta["binding"]["stream_head"] != log[4]["head"]
        {
            return Err("Timing estimate does not match the compiled revision.".into());
        }
    } else if !sta.is_null() {
        return Err("Unexpected STA result before timing analysis.".into());
    }
    let v = &status["verification"];
    for k in ["drc", "lvs", "erc"] {
        let count = v[format!("{k}_count")].as_u64();
        let ok = match v[k].as_str() {
            Some("NOT_RUN") => !verified,
            Some("PASS") => verified && count == Some(0),
            Some("FAIL") => verified && count.is_some_and(|n| n > 0),
            _ => false,
        };
        if !ok {
            return Err("Inconsistent physical verification status.".into());
        }
    }
    Ok(())
}

pub(super) fn valid_timing(t: &Value) -> bool {
    if t["schema"] != "siliconforge.sta.v1"
        || t["estimated"] != true
        || t["release_allowed"] != false
        || !t["period_ns"].as_f64().is_some_and(|n| n > 0.)
        || t["binding"]["stage"] != "pre_fill_routing"
        || !digest(&t["binding"]["layout_sha256"])
        || !digest(&t["binding"]["stream_head"])
    {
        return false;
    }
    let mut limited = false;
    for k in [
        "clamped_lookups",
        "max_cap_violations",
        "max_slew_violations",
    ] {
        let Some(n) = t[k].as_u64() else { return false };
        limited |= n > 0;
    }
    let mut fail = false;
    for k in ["setup", "hold"] {
        let p = &t[k];
        let (Some(w), Some(tns), Some(bad), Some(count)) = (
            p["wns_ns"].as_f64(),
            p["tns_ns"].as_f64(),
            p["violations"].as_u64(),
            p["endpoints"].as_u64(),
        ) else {
            return false;
        };
        if count == 0
            || count < bad
            || (bad > 0) != (w < 0.)
            || (bad > 0) != (tns < 0.)
            || tns > 0.
            || !p["endpoint"].as_str().is_some_and(valid_id)
        {
            return false;
        }
        fail |= bad > 0;
    }
    t["status"]
        == if limited {
            "INCONCLUSIVE"
        } else if fail {
            "FAIL"
        } else {
            "PASS"
        }
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control)
}

fn check_object(status: &Value, id: &str, obj: Value) -> Result<Value, String> {
    if obj["head"] != status["head"] || obj["revision"] != status["revision"] {
        return Err(
            "The database advanced during this lookup. Refresh to see the new revision.".into(),
        );
    }
    if obj["schema"] != "siliconforge.object.v1"
        || obj["id"] != id
        || obj["top"] != status["top"]
        || obj["dbu_per_micron"] != status["summary"]["dbu_per_micron"]
        || !obj["links"].as_array().is_some_and(|list| {
            list.len() <= 128
                && list.iter().all(|x| x.as_str().is_some_and(valid_id))
                && obj["link_count"]
                    .as_u64()
                    .is_some_and(|n| n >= list.len() as u64)
        })
    {
        return Err("Unexpected database object response.".into());
    }
    Ok(obj)
}

fn read(root: &Path, id: Option<&str>, expected: Option<&Value>) -> Reply {
    if !root.is_dir() {
        return Err("Select an existing database directory.".into());
    }
    let status = pdk::invoke(pdk::cli()?.args(["db", "status"]).arg(root))?;
    validate(&status)?;
    let object = id.map(|id| {
        if expected.is_some_and(|head| head != &status["head"]) {
            return Err(
                "The database changed. Review the new revision and repeat this lookup.".into(),
            );
        }
        if !valid_id(id) {
            return Err("Enter an object ID, for example net:clk.".into());
        }
        let obj = pdk::invoke(pdk::cli()?.args(["db", "query"]).arg(root).arg(id))?;
        check_object(&status, id, obj)
    });
    Ok(Snapshot { status, object })
}

impl Panel {
    pub(super) fn select(&mut self, root: PathBuf, id: Option<String>) {
        self.snapshot = None;
        self.binding = None;
        self.root = Some(std::path::absolute(&root).unwrap_or(root));
        self.input = id.clone().unwrap_or_else(|| "net:clk".into());
        self.refresh(id);
    }
    fn refresh(&mut self, id: Option<String>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let expected = self.snapshot.take().map(|mut s| s.status["head"].take());
        self.error.clear();
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(read(&root, id.as_deref(), expected.as_ref()));
        });
    }
    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.pending else { return };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(90));
                return;
            }
            Err(TryRecvError::Disconnected) => self.error = "Database reader stopped.".into(),
            Ok(Err(e)) => self.error = e,
            Ok(Ok(s)) if self.binding.as_ref().is_some_and(|b| !b.matches(&s.status)) => {
                self.error = "This database no longer matches the selected trial.".into();
            }
            Ok(Ok(s)) => self.snapshot = Some(s),
        }
        self.pending = None;
    }
    pub(super) fn show(&mut self, ui: &mut Ui, canvas: Canvas<'_>) -> Option<Probe> {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(crate::theme::color(ui, ACCENT), "Design database");
            ui.small("Read only");
            if ui.button("Open folder…").clicked()
                && let Some(p) = rfd::FileDialog::new()
                    .set_title("Select a design database")
                    .pick_folder()
            {
                self.select(p, None);
            }
            if self.root.is_some()
                && ui
                    .add_enabled(self.pending.is_none(), egui::Button::new("Refresh"))
                    .clicked()
            {
                self.refresh(None);
            }
        });
        let Some(root) = &self.root else {
            ui.label("Select a database directory to inspect its revision history and trace design objects.");
            ui.small("For an RTL run, choose the db folder inside a trial.");
            return None;
        };
        ui.add(
            egui::Label::new(
                RichText::new(root.display().to_string())
                    .small()
                    .color(crate::theme::color(ui, MUTED)),
            )
            .truncate()
            .selectable(true),
        )
        .on_hover_text(root.display().to_string());
        if self.pending.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading revision…");
            });
        }
        if !self.error.is_empty() {
            ui.colored_label(crate::theme::color(ui, Color32::LIGHT_RED), &self.error);
        }
        let snapshot = self.snapshot.as_ref()?;
        let status = &snapshot.status;
        let mut lookup = summary(ui, status, root);
        ui.separator();
        let binding = canvas.binding(status);
        ui.horizontal_wrapped(|ui| {
            ui.strong("Trace an object");
            ui.small(binding.unwrap_or_else(|e| e));
        });
        if status["revision"] == 0 {
            ui.small("Synthesis creates the first object index.");
            return None;
        }
        ui.horizontal_wrapped(|ui| {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .desired_width(160.)
                    .hint_text("Object ID")
                    .char_limit(4096),
            );
            if ui.button("Find").clicked()
                || (edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
            {
                lookup = Some(self.input.trim().to_owned());
            }
            if status["summary"]["hierarchy"].is_object() && ui.small_button("RTL tree").clicked() {
                lookup = Some(format!(
                    "rtl:{}",
                    status["top"].as_str().unwrap_or_default()
                ));
            }
            let samples = if status["summary"]["cts"].is_object() {
                ["net:clk", "clock:0", "pin:u_dff_0/D"]
            } else if status["timing"]["clock"] == "virtual" {
                ["port:a0", "net:y0", "inst:u_expr_0"]
            } else {
                ["net:clk", "inst:u_d0", "pin:u_dff_0/D"]
            };
            for id in samples {
                if ui.small_button(id).clicked() {
                    lookup = Some(id.to_owned())
                }
            }
        });
        let mut probe = None;
        match &snapshot.object {
            Some(Err(e)) => {
                ui.colored_label(crate::theme::color(ui, Color32::LIGHT_RED), e);
            }
            Some(Ok(obj)) => {
                probe = object(ui, obj, &mut lookup, binding.is_ok(), canvas.um);
            }
            None => {
                ui.small("Enter an object ID or follow a timing path.");
            }
        }
        if let Some(id) = lookup {
            self.input = id.clone();
            self.refresh(Some(id));
            return None;
        }
        probe
    }
}

fn summary(ui: &mut Ui, s: &Value, root: &Path) -> Option<String> {
    let rev = s["revision"].as_u64().unwrap() as usize;
    let phases = steps(s);
    let mut lookup = None;
    let head = s["head"].as_str().unwrap();
    let top = s["top"].as_str().unwrap_or("Inputs");
    let pin = |ui: &mut Ui| {
        if ui.small_button("Copy handoff").on_hover_text("Copy the local database path, top, stage, next step and expected revision as JSON.").clicked(){
            ui.ctx().copy_text(serde_json::json!({
                "directory":root.display().to_string(),"top":s["top"],"stage":s["stage"],
                "revision":rev,"head":head,"next":s["next"],"release_allowed":false
            }).to_string());
        }
    };
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        ui.strong(top);
        ui.monospace(format!("r{rev}  ·  {}", &head[..12]))
            .on_hover_text(head);
        ui.colored_label(
            crate::theme::color(ui, ACCENT),
            if rev + 1 == phases.len() {
                "Human review pending".to_owned()
            } else {
                format!("Next   {}", label(phases[rev + 1]))
            },
        );
        pin(ui);
    });
    ui.horizontal_wrapped(|ui| {
        for (i, stage) in phases.iter().copied().enumerate() {
            if i > 0 {
                ui.colored_label(crate::theme::color(ui, MUTED), "→");
            }
            let tint = if i <= rev {
                crate::theme::color(ui, ACCENT)
            } else {
                crate::theme::color(ui, MUTED)
            };
            let mut text = RichText::new(label(stage)).color(tint);
            if i == rev {
                text = text.strong().underline()
            }
            ui.label(text).on_hover_text(stage);
        }
    });
    let counts = &s["summary"]["counts"];
    ui.horizontal_wrapped(|ui| {
        for (key, label) in [
            ("inst", "instances"),
            ("net", "nets"),
            ("pin", "pins"),
            ("row", "rows"),
            ("wire", "wires"),
            ("via", "vias"),
        ] {
            if let Some(n) = counts[key].as_u64() {
                ui.label(format!("{n} {label}"));
            }
        }
        if let Some(n) = s["summary"]["dbu_per_micron"].as_u64() {
            ui.small(format!("{n} DBU/µm"));
        }
    });
    let hierarchy = &s["summary"]["hierarchy"];
    if hierarchy.is_object() {
        ui.small(format!(
            "RTL    {} modules    ·    {} instances    ·    {} levels",
            hierarchy["definitions"], hierarchy["instances"], hierarchy["depth"]
        ));
    }
    let plan = &s["summary"]["global_route"];
    if plan.is_object() {
        let scale = s["summary"]["dbu_per_micron"].as_f64().unwrap_or(1.);
        ui.small(format!(
            "Global route    {}    ·    overflow {}    ·    pin HPWL {:.2} µm",
            plan["panel_tracks"].as_u64().map_or_else(
                || format!("{} + {} tracks", plan["top_tracks"], plan["bottom_tracks"]),
                |n| format!("{n} panel tracks")
            ),
            plan["overflow"],
            plan["hpwl_dbu"].as_f64().unwrap_or_default() / scale
        ));
    }
    let tree = &s["summary"]["cts"];
    if tree.is_object() {
        ui.small(format!(
            "CTS    {} banks    ·    {} sinks    ·    {} inverter stages",
            tree["banks"], tree["sinks"], tree["depth"]
        ));
    }
    if !s["timing"].is_null() {
        lookup = timing(ui, &s["timing"]);
    }
    let v = &s["verification"];
    ui.horizontal_wrapped(|ui| {
        for key in ["drc", "lvs", "erc"] {
            let result = v[key].as_str().unwrap_or("UNKNOWN");
            let tint = match result {
                "PASS" => crate::theme::color(ui, ACCENT),
                "FAIL" => crate::theme::color(ui, Color32::LIGHT_RED),
                _ => crate::theme::color(ui, MUTED),
            };
            let mut label = format!("{} {result}", key.to_uppercase());
            if result != "NOT_RUN"
                && let Some(n) = v[format!("{key}_count")].as_u64()
            {
                label.push_str(&format!(" {n}"));
            }
            ui.colored_label(tint, label);
        }
        ui.small("Module scope · Release blocked");
    });
    if let (Some(drc), Some(erc), Some(skipped)) = (
        v["drc_checks"].as_u64(),
        v["erc_checks"].as_u64(),
        v["checks_not_executed"].as_u64(),
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.small(format!(
                "{drc} DRC checks · {skipped} not run · {erc} ERC checks"
            ));
            if v["stack_confirmed"] == false {
                ui.colored_label(
                    crate::theme::color(ui, WARN),
                    RichText::new("Stack unconfirmed").small(),
                );
            }
        });
    }
    ui.collapsing(
        format!("Revision history   ·   {} entries", rev + 1),
        |ui| {
            egui::Grid::new("db-history").show(ui, |ui| {
                for row in s["history"].as_array().unwrap() {
                    let head = row["head"].as_str().unwrap();
                    ui.monospace(format!("r{}", row["revision"]));
                    ui.label(row["stage"].as_str().unwrap());
                    ui.label(row["actor"].as_str().unwrap());
                    ui.small(
                        row["objects"]
                            .as_u64()
                            .map_or_else(|| "—".to_owned(), |n| format!("{n} objects")),
                    );
                    ui.monospace(&head[..12]).on_hover_text(head);
                    ui.end_row();
                }
            });
            json_detail(ui, s, "Status JSON");
        },
    );
    lookup
}

pub(super) fn timing_color(ui: &Ui, result: &str) -> Color32 {
    match result {
        "PASS" => crate::theme::color(ui, ACCENT),
        "FAIL" => crate::theme::color(ui, Color32::LIGHT_RED),
        "INCONCLUSIVE" => crate::theme::color(ui, WARN),
        _ => crate::theme::color(ui, MUTED),
    }
}

fn timing(ui: &mut Ui, t: &Value) -> Option<String> {
    let mut lookup = None;
    let result = t["status"].as_str().unwrap_or("UNKNOWN");
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(
            timing_color(ui, result),
            RichText::new(format!("STA   {result}")).strong(),
        );
        ui.small(format!(
            "{} ns  ·  {}  ·  Pre-fill estimate  ·  {}",
            t["period_ns"],
            if t["synthetic"] == true {
                "Synthetic"
            } else {
                "NLDM"
            },
            if t["clock"] == "virtual" {
                "Virtual clock"
            } else if t["clock_tree"]["sinks"].as_u64().unwrap_or_default() > 0 {
                "Propagated clock"
            } else {
                "Ideal clock"
            }
        ))
        .on_hover_text(t["corner"].as_str().unwrap_or_default());
    });
    if let Some(corners) = t["corners"].as_array() {
        let p = &t["parasitics"];
        ui.small(format!(
            "SPEF    {} nets   ·   {} RC sections   ·   {:.1} fF   ·   {} timing corners",
            p["nets"],
            p["sections"],
            p["total_cap_ff"].as_f64().unwrap_or_default(),
            corners.len()
        ));
        ui.collapsing("Timing by corner", |ui| {
            egui::Grid::new("pvt-summary").striped(true).show(ui, |ui| {
                for col in ["Operating point", "Setup", "Hold", "Skew", "Status"] {
                    ui.small(col);
                }
                ui.end_row();
                for c in corners {
                    let id = c["corner"].as_str().unwrap_or("?");
                    let label = match (c["nominal_v"].as_f64(), c["nominal_c"].as_f64()) {
                        (Some(v), Some(temp)) if t["synthetic"] != true => {
                            format!("{v:.2} V  {temp:.0} °C")
                        }
                        _ => id.chars().take(18).collect(),
                    };
                    ui.label(label).on_hover_text(id);
                    for w in [&c["setup_ns"], &c["hold_ns"], &c["clock_tree"]["skew_ns"]] {
                        if let Some(v) = w.as_f64() {
                            ui.monospace(format!("{v:.4} ns"));
                        } else {
                            ui.label("—");
                        }
                    }
                    let result = c["status"].as_str().unwrap_or("?");
                    ui.colored_label(timing_color(ui, result), result);
                    ui.end_row();
                }
            });
            ui.small(
                p["capacitance_source"]
                    .as_str()
                    .unwrap_or("Approximate RC parameters"),
            );
        });
    }
    egui::Grid::new("db-time")
        .spacing([14., 4.])
        .show(ui, |ui| {
            for k in ["Path", "WNS (ns)", "TNS (ns)", "Fails", "Endpoint"] {
                ui.small(k);
            }
            ui.end_row();
            for (k, name) in [("setup", "Setup"), ("hold", "Hold")] {
                let p = &t[k];
                if ui
                    .small_button(name)
                    .on_hover_text("Trace the critical path")
                    .clicked()
                {
                    lookup = Some(format!("timing:{k}"));
                }
                for key in ["wns_ns", "tns_ns"] {
                    let slack = p[key].as_f64().unwrap();
                    let color = if slack < 0. {
                        crate::theme::color(ui, Color32::LIGHT_RED)
                    } else if result == "INCONCLUSIVE" {
                        crate::theme::color(ui, WARN)
                    } else {
                        crate::theme::color(ui, ACCENT)
                    };
                    ui.colored_label(color, RichText::new(format!("{slack:+.5}")).monospace());
                }
                ui.label(format!("{} / {}", p["violations"], p["endpoints"]));
                let id = p["endpoint"].as_str().unwrap();
                if ui.small_button(id).clicked() {
                    lookup = Some(id.to_owned())
                }
                ui.end_row();
            }
        });
    ui.small(format!(
        "{}   ·   {} clamped lookups   ·   {} load and {} slew violations",
        if t["parasitics"].is_object() {
            "Routed RC estimate".to_string()
        } else {
            format!("{} fF/µm assumed", t["wire_ff_per_um"])
        },
        t["clamped_lookups"],
        t["max_cap_violations"],
        t["max_slew_violations"]
    ));
    ui.separator();
    lookup
}

fn json_detail(ui: &mut Ui, v: &Value, title: &str) {
    ui.collapsing(title, |ui| {
        ui.add(
            egui::Label::new(RichText::new(format!("{v:#}")).monospace().small())
                .selectable(true)
                .wrap(),
        );
    });
}

fn object(
    ui: &mut Ui,
    obj: &Value,
    lookup: &mut Option<String>,
    bound: bool,
    um: f64,
) -> Option<Probe> {
    let mut probe = None;
    let id = obj["id"].as_str().unwrap();
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(
            crate::theme::color(ui, ACCENT),
            RichText::new(id).monospace().strong(),
        );
        if ui.small_button("Copy ID").clicked() {
            ui.ctx().copy_text(id.into())
        }
        if let Some(b) = bounds(obj) {
            ui.small(format!("DBU   {b:?}"));
            if ui
                .add_enabled(bound, egui::Button::new("Locate").small())
                .on_hover_text(
                    "Zoom to the pre-fill database coordinates. Esc clears the highlight.",
                )
                .clicked()
            {
                probe = Some(Probe {
                    id: id.into(),
                    bounds: b,
                    um,
                    jump: true,
                });
            }
        }
    });
    if let Some(connections) = obj["connections"].as_object().filter(|c| !c.is_empty()) {
        ui.collapsing(format!("HDL connections ({})", connections.len()), |ui| {
            for (port, net) in connections {
                ui.monospace(format!("{} → {}", port, net.as_str().unwrap_or("?")));
            }
        });
    }
    let mut attributes = Vec::new();
    for key in [
        "module",
        "master",
        "role",
        "pin_count",
        "orient",
        "row",
        "instance",
        "net",
        "layer",
        "direction",
    ] {
        let value = &obj[key];
        if !value.is_null() {
            attributes.push(format!(
                "{key}  {}",
                value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned)
            ));
        }
    }
    if !attributes.is_empty() {
        ui.small(attributes.join("    ·    "));
    }
    let links = obj["links"].as_array().unwrap();
    if !links.is_empty() {
        let n = obj["link_count"].as_u64().unwrap_or_default();
        let label = if n > links.len() as u64 {
            format!("Connected objects   ·   {} of {n}", links.len())
        } else {
            format!("Connected objects   ·   {n}")
        };
        let path = obj["kind"] == "timing";
        if path {
            ui.strong(format!(
                "Critical path   ·   {} nodes   ·   Select a pin to inspect",
                links.len()
            ));
        } else {
            ui.strong(label);
        }
        egui::ScrollArea::vertical()
            .id_salt(("db-links", id))
            .max_height(125.)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (i, link) in links.iter().enumerate() {
                        let id = link.as_str().unwrap();
                        let text = if path {
                            format!("{}   {id}", i + 1)
                        } else {
                            id.to_owned()
                        };
                        if ui.small_button(text).clicked() {
                            *lookup = Some(id.to_owned());
                        }
                    }
                });
            });
    }
    json_detail(ui, obj, "Object JSON");
    probe
}

pub(super) struct Canvas<'a> {
    pub sha: Option<&'a str>,
    pub cell: &'a str,
    pub um: f64,
    pub markers: bool,
}
impl Canvas<'_> {
    fn binding(&self, s: &Value) -> Result<&'static str, &'static str> {
        if s["layout_sha256"].is_null() {
            return Err("Coordinates available after GDS export.");
        }
        if self.markers {
            return Err("Close DRC markers to locate database objects.");
        }
        let unit_ok = s["summary"]["dbu_per_micron"]
            .as_u64()
            .is_some_and(|n| (self.um * n as f64 - 1.).abs() < 1e-8);
        if !unit_ok || s["top"] != self.cell {
            return Err("Open the matching top-level GDS to locate objects.");
        }
        let Some(hash) = self.sha else {
            return Err("Open the matching layout to locate objects.");
        };
        if s["layout_sha256"] == hash {
            Ok("GDS matches the compiled layout.")
        } else if s["checked_sha256"] == hash {
            Ok("Checked GDS · Locations use pre-fill coordinates.")
        } else {
            Err("GDS differs from this snapshot. Location disabled.")
        }
    }
}

fn bounds(obj: &Value) -> Option<[i64; 4]> {
    if let Some(a) = obj["at"].as_array()
        && a.len() == 2
    {
        let (x, y) = (a[0].as_i64()?, a[1].as_i64()?);
        return Some([x, y, x, y]);
    }
    let b: [i64; 4] = serde_json::from_value(obj["bbox"].clone()).ok()?;
    (b[0] <= b[2] && b[1] <= b[3]).then_some(b)
}

pub(crate) struct Probe {
    id: String,
    bounds: [i64; 4],
    um: f64,
    jump: bool,
}
impl Probe {
    pub(crate) fn focus(&mut self, viewport: Rect, camera: &mut Camera) {
        if std::mem::take(&mut self.jump) {
            let [x, y, r, t] = self.bounds.map(|v| v as f64);
            camera.center = [(x + r) * 0.5, (y + t) * 0.5];
            let scale = (r - x).max(t - y).max(0.25 / self.um);
            camera.zoom =
                (viewport.width().min(viewport.height()) as f64 / (scale * 2.2)).clamp(1e-12, 1e4);
        }
    }
    pub(crate) fn paint(&self, p: &egui::Painter, viewport: Rect, camera: Camera) {
        let [x, y, r, t] = self.bounds.map(|v| v as f64);
        let region = Rect::from_two_pos(
            camera.screen(viewport, [x, y]),
            camera.screen(viewport, [r, t]),
        )
        .expand(6.);
        if !region.intersects(viewport) {
            return;
        }
        p.rect_stroke(
            region,
            2.,
            egui::Stroke::new(2.0_f32, WARN),
            egui::StrokeKind::Outside,
        );
        let text = p.layout_no_wrap(self.id.clone(), egui::FontId::monospace(13.), WARN);
        let pos = egui::pos2(
            (region.center().x - text.size().x * 0.5).clamp(
                viewport.left() + 4.,
                (viewport.right() - text.size().x - 4.).max(viewport.left() + 4.),
            ),
            (region.top() - text.size().y - 14.).max(viewport.top() + 42.),
        );
        p.rect_filled(
            Rect::from_min_size(pos, text.size()).expand(4.),
            2.,
            crate::BG,
        );
        p.galley(pos, text, WARN);
    }
}

#[cfg(test)]
mod tests;
