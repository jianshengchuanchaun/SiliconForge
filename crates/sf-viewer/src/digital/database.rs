//! Read-only, revision-bound object inspection. Only the installed CLI may
//! open a database. No project command, path or adapter is fetched from JSON.
use super::{ACCENT, Duration, MUTED, Path, PathBuf, Receiver, TryRecvError, egui, mpsc};
use crate::{Camera, pdk};
use egui::{Color32, Rect, RichText, Ui};
use serde_json::Value;
mod path_overlay;
pub(crate) use path_overlay::PathOverlay;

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
        "init" => "输入",
        "synth" => "综合",
        "place" => "布局",
        "route" => "布线",
        "stream" => "GDS",
        "sta" => "STA",
        "verify" => "验证",
        _ => stage,
    }
}
const WARN: Color32 = Color32::LIGHT_YELLOW;
type Reply = Result<Snapshot, String>;

#[derive(Default)]
pub(super) struct Panel {
    pub(super) root: Option<PathBuf>,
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
    fn chat_snapshot(&self) -> Result<&Snapshot, String> {
        if self.pending.is_some() {
            return Err("正在读取修订，请稍后再试。".into());
        }
        self.snapshot
            .as_ref()
            .ok_or_else(|| "请先打开有效的设计数据库。".into())
    }
    pub(super) fn chat_summary(&self) -> Result<String, String> {
        let snapshot = self.chat_snapshot()?;
        let s = &snapshot.status;
        let mut details = vec![format!(
            "{} · r{} · {}",
            s["top"].as_str().unwrap_or("输入"),
            s["revision"],
            label(s["stage"].as_str().unwrap_or_default())
        )];
        let counts = &s["summary"]["counts"];
        if let (Some(inst), Some(net)) = (counts["inst"].as_u64(), counts["net"].as_u64()) {
            details.push(format!(
                "{} 个实例，{} 条网络",
                crate::studio::count(inst),
                crate::studio::count(net)
            ));
        }
        if let Some(obj) = &snapshot.object {
            details.push(match obj {
                Ok(obj) => format!(
                    "{} · {} 个关联对象",
                    obj["id"].as_str().unwrap_or_default(),
                    obj["link_count"]
                ),
                Err(_) => "上次查询失败，请检查对象 ID 和数据库修订".into(),
            });
        }
        Ok(details.join("\n"))
    }
    pub(super) fn chat_query(&mut self, id: &str) -> Result<String, String> {
        let snapshot = self.chat_snapshot()?;
        if self.root.is_none() || snapshot.status["revision"] == 0 {
            return Err("综合后才有可查询的对象索引。".into());
        }
        if !valid_id(id)
            || id.len() > 512
            || !id.split_once(':').is_some_and(|(kind, name)| {
                !kind.is_empty()
                    && kind.bytes().all(|c| c.is_ascii_lowercase())
                    && !name.trim().is_empty()
            })
        {
            return Err("请提供完整的对象 ID，例如 net:clk。".into());
        }
        // Reuse the manual lookup's expected revision, checked binding and background reader.
        self.input = id.to_owned();
        self.refresh(Some(self.input.clone()));
        Ok(format!("已提交只读查询 {id}。结果将在对象追踪区显示。"))
    }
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
            crate::theme::section(ui, "设计数据库");
            ui.small("只读");
            if ui.button("打开目录…").clicked()
                && let Some(p) = rfd::FileDialog::new()
                    .set_title("选择设计数据库")
                    .pick_folder()
            {
                self.select(p, None);
            }
            if self.root.is_some()
                && ui
                    .add_enabled(self.pending.is_none(), egui::Button::new("刷新"))
                    .clicked()
            {
                self.refresh(None);
            }
        });
        let Some(root) = &self.root else {
            ui.label("选择数据库目录，即可查看修订历史并追踪设计对象。");
            ui.small("对于 RTL 工程，请选择对应轮次下的 db 目录。");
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
                ui.label("正在读取修订…");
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
            crate::theme::section(ui, "对象追踪");
            ui.small(binding.unwrap_or_else(|e| e));
        });
        if status["revision"] == 0 {
            ui.small("综合完成后会生成首份对象索引。");
            return None;
        }
        ui.horizontal_wrapped(|ui| {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .desired_width(160.)
                    .hint_text("对象 ID")
                    .char_limit(4096),
            );
            if ui.button("查找").clicked()
                || (edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
            {
                lookup = Some(self.input.trim().to_owned());
            }
            if status["summary"]["hierarchy"].is_object() && ui.small_button("RTL 层次").clicked()
            {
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
                ui.small("输入对象 ID，或沿时序路径查看关联对象。");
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
    let top = s["top"].as_str().unwrap_or("输入");
    let pin = |ui: &mut Ui| {
        if ui
            .small_button("复制交接信息")
            .on_hover_text("以 JSON 格式复制本地数据库路径、顶层、阶段、下一步和预期修订。")
            .clicked()
        {
            ui.ctx().copy_text(
                serde_json::json!({
                    "directory":root.display().to_string(),"top":s["top"],"stage":s["stage"],
                    "revision":rev,"head":head,"next":s["next"],"release_allowed":false
                })
                .to_string(),
            );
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
                "待人工复核".to_owned()
            } else {
                format!("下一步   {}", label(phases[rev + 1]))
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
                text = text.strong()
            }
            let phase = ui.label(text).on_hover_text(stage);
            if i == rev {
                crate::theme::active_line(ui, phase.rect.expand2(egui::vec2(0., 3.)));
            }
        }
    });
    let counts = &s["summary"]["counts"];
    ui.horizontal_wrapped(|ui| {
        for (key, label) in [
            ("inst", "个实例"),
            ("net", "条网络"),
            ("pin", "个引脚"),
            ("row", "行"),
            ("wire", "段布线"),
            ("via", "个过孔"),
        ] {
            if let Some(n) = counts[key].as_u64() {
                ui.label(format!("{} {label}", crate::studio::count(n)));
            }
        }
        if let Some(n) = s["summary"]["dbu_per_micron"].as_u64() {
            ui.small(format!("{n} DBU/µm"));
        }
    });
    let hierarchy = &s["summary"]["hierarchy"];
    if hierarchy.is_object() {
        ui.small(format!(
            "RTL    {} 个模块    ·    {} 个实例    ·    {} 层",
            hierarchy["definitions"], hierarchy["instances"], hierarchy["depth"]
        ));
    }
    let plan = &s["summary"]["global_route"];
    if plan.is_object() {
        let scale = s["summary"]["dbu_per_micron"].as_f64().unwrap_or(1.);
        ui.small(format!(
            "全局布线    {}    ·    溢出 {}    ·    引脚 HPWL {:.2} µm",
            plan["panel_tracks"].as_u64().map_or_else(
                || format!("{} + {} 条轨道", plan["top_tracks"], plan["bottom_tracks"]),
                |n| format!("{n} 条分区轨道")
            ),
            plan["overflow"],
            plan["hpwl_dbu"].as_f64().unwrap_or_default() / scale
        ));
    }
    let tree = &s["summary"]["cts"];
    if tree.is_object() {
        ui.small(format!(
            "CTS    {} 组    ·    {} 个叶端    ·    {} 级反相器",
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
        ui.small("仅限模块级检查 · 禁止发布");
    });
    if let (Some(drc), Some(erc), Some(skipped)) = (
        v["drc_checks"].as_u64(),
        v["erc_checks"].as_u64(),
        v["checks_not_executed"].as_u64(),
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.small(format!(
                "DRC 检查 {drc} 项 · 未运行 {skipped} 项 · ERC 检查 {erc} 项"
            ));
            if v["stack_confirmed"] == false {
                ui.colored_label(
                    crate::theme::color(ui, WARN),
                    RichText::new("工艺栈未确认").small(),
                );
            }
        });
    }
    ui.collapsing(format!("修订记录   ·   {} 项", rev + 1), |ui| {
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
    });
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
            "{} ns  ·  {}  ·  填充前估算  ·  {}",
            t["period_ns"],
            if t["synthetic"] == true {
                "合成示例"
            } else {
                "NLDM"
            },
            if t["clock"] == "virtual" {
                "虚拟时钟"
            } else if t["clock_tree"]["sinks"].as_u64().unwrap_or_default() > 0 {
                "传播时钟"
            } else {
                "理想时钟"
            }
        ))
        .on_hover_text(t["corner"].as_str().unwrap_or_default());
    });
    if let Some(corners) = t["corners"].as_array() {
        let p = &t["parasitics"];
        ui.small(format!(
            "SPEF    {} 条网络   ·   {} 段 RC   ·   {:.1} fF   ·   {} 个工况",
            p["nets"],
            p["sections"],
            p["total_cap_ff"].as_f64().unwrap_or_default(),
            corners.len()
        ));
        ui.collapsing("按工况查看时序", |ui| {
            egui::Grid::new("pvt-summary").striped(true).show(ui, |ui| {
                for col in ["工况", "建立", "保持", "时钟偏斜", "状态"] {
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
            for k in ["路径", "WNS (ns)", "TNS (ns)", "违规 / 总数", "终点"] {
                ui.small(k);
            }
            ui.end_row();
            for (k, name) in [("setup", "建立"), ("hold", "保持")] {
                let p = &t[k];
                if ui
                    .small_button(name)
                    .on_hover_text("追踪关键路径")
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
        "{}   ·   {} 次查表钳位   ·   {} 处负载超限   ·   {} 处转换时间超限",
        if t["parasitics"].is_object() {
            "布线后 RC 估算".to_string()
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
        if ui.small_button("复制 ID").clicked() {
            ui.ctx().copy_text(id.into())
        }
        if let Some(b) = bounds(obj) {
            ui.small(format!("DBU   {b:?}"));
            if ui
                .add_enabled(bound, egui::Button::new("定位版图").small())
                .on_hover_text("放大至填充前的数据库坐标。按 Esc 清除高亮。")
                .clicked()
            {
                probe = Some(Probe {
                    id: id.into(),
                    path: None,
                    bounds: b,
                    um,
                    stage: ProbeStage::Waiting,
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
            format!("关联对象   ·   显示 {} / {n}", links.len())
        } else {
            format!("关联对象   ·   {n}")
        };
        let path = obj["kind"] == "timing";
        if path {
            ui.strong(format!(
                "关键路径   ·   {} 个节点   ·   选取引脚查看详情",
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
        if !digest(&s["layout_sha256"]) {
            return Err("导出 GDS 后可查看坐标。");
        }
        if self.markers {
            return Err("请关闭 DRC 标记再定位数据库对象。");
        }
        let unit_ok = s["summary"]["dbu_per_micron"]
            .as_u64()
            .is_some_and(|n| matching_units(self.um, n));
        if !unit_ok || s["top"] != self.cell {
            return Err("请打开匹配的顶层 GDS 后再定位。");
        }
        let Some(hash) = self.sha else {
            return Err("请打开匹配的版图后再定位。");
        };
        if s["layout_sha256"] == hash {
            Ok("当前 GDS 与编译版图匹配。")
        } else if digest(&s["checked_sha256"]) && s["checked_sha256"] == hash {
            Ok("已检查的 GDS · 使用填充前坐标（pre-fill）")
        } else {
            Err("当前 GDS 与快照不匹配，已禁用定位。")
        }
    }
}

fn matching_units(um: f64, units: u64) -> bool {
    um.is_finite() && (1..=1_000_000).contains(&units) && (um * units as f64 - 1.).abs() <= 1e-8
}

fn ordered_box(value: &Value) -> Option<[i64; 4]> {
    let [x, y, r, t] = value.as_array()?.as_slice() else {
        return None;
    };
    let b = [x.as_i64()?, y.as_i64()?, r.as_i64()?, t.as_i64()?];
    (b[0] <= b[2] && b[1] <= b[3]).then_some(b)
}

pub(crate) fn logic_bounds(issue: &Value) -> Option<[i64; 4]> {
    ordered_box(&issue["bbox_dbu"]).filter(|b| b.iter().all(|v| i32::try_from(*v).is_ok()))
}

fn bounds(obj: &Value) -> Option<[i64; 4]> {
    if !obj["at"].is_null() {
        let [x, y] = obj["at"].as_array()?.as_slice() else {
            return None;
        };
        let (x, y) = (
            i32::try_from(x.as_i64()?).ok()?,
            i32::try_from(y.as_i64()?).ok()?,
        );
        return Some([x, y, x, y].map(i64::from));
    }
    let b = ordered_box(&obj["bbox"])?;
    // RDB windows may extend outside the GDS coordinate range. Retain
    // half-DBU centers when converting their signed coordinates to f64.
    if obj["kind"] == "violation" {
        return b.iter().all(|v| v.unsigned_abs() < 1 << 52).then_some(b);
    }
    b.iter().all(|v| i32::try_from(*v).is_ok()).then_some(b)
}

#[derive(PartialEq, Eq)]
enum ProbeStage {
    Waiting,
    ChatWaiting(u64),
    Focused,
    Visible,
}
pub(crate) struct Probe {
    id: String,
    path: Option<Box<PathOverlay>>,
    bounds: [i64; 4],
    um: f64,
    stage: ProbeStage,
}
impl Probe {
    pub(crate) fn in_cell(&self, summary: &sf_core::Summary) -> bool {
        let [x, y, r, t] = self.bounds;
        summary.top
            && summary.bbox.is_some_and(|cell| {
                cell.min.x <= x && cell.min.y <= y && cell.max.x >= r && cell.max.y >= t
            })
    }
    pub(crate) fn same_target(&self, expected: &Self) -> bool {
        self.id == expected.id
            && self.bounds == expected.bounds
            && self.um == expected.um
            && self.path == expected.path
    }
    pub(crate) fn is_trace(&self) -> bool {
        self.path.is_some()
    }
    pub(crate) fn waiting(&self) -> bool {
        matches!(self.stage, ProbeStage::Waiting | ProbeStage::ChatWaiting(_))
    }
    pub(crate) fn bind_chat(&mut self, seq: u64) {
        if self.stage == ProbeStage::Waiting {
            self.stage = ProbeStage::ChatWaiting(seq);
        }
    }
    pub(crate) fn queued_chat(&self) -> Option<u64> {
        match self.stage {
            ProbeStage::ChatWaiting(seq) => Some(seq),
            _ => None,
        }
    }
    pub(crate) fn visible(&self) -> bool {
        self.stage == ProbeStage::Visible
    }
    pub(crate) fn description(&self) -> String {
        if let Some(path) = &self.path {
            return path.description.clone();
        }
        let [x, y, r, t] = self.bounds;
        let name = self.id.chars().take(110).collect::<String>();
        format!("{name}\nDBU  ({x}, {y}) → ({r}, {t})")
    }
    pub(crate) fn from_logic(
        issue: &Value,
        sha: Option<&str>,
        cell: &str,
        um: f64,
    ) -> Option<Self> {
        let hash = sha?;
        let units = issue["dbu_per_micron"].as_u64()?;
        if !valid_id(cell)
            || issue["top"] != cell
            || !matching_units(um, units)
            || !digest(&issue["layout_sha256"])
            || (issue["layout_sha256"] != hash
                && (!digest(&issue["checked_sha256"]) || issue["checked_sha256"] != hash))
        {
            return None;
        }
        let id = issue["label"].as_str()?;
        if id.trim().is_empty() || !valid_id(id) {
            return None;
        }
        let bounds = logic_bounds(issue)?;
        let path = match issue.get("path_overlay") {
            Some(raw) => Some(Box::new(PathOverlay::checked(raw, bounds)?)),
            None => None,
        };
        Some(Self {
            id: id.to_owned(),
            path,
            bounds,
            um,
            stage: ProbeStage::Waiting,
        })
    }
    pub(crate) fn focus(&mut self, viewport: Rect, camera: &mut Camera) {
        if self.waiting() && viewport.is_finite() && viewport.is_positive() {
            self.stage = ProbeStage::Focused;
            let [x, y, r, t] = self.bounds.map(|v| v as f64);
            camera.center = [(x + r) * 0.5, (y + t) * 0.5];
            if self.path.is_some() {
                let w = (r - x).max(1.0 / self.um);
                let h = (t - y).max(1.0 / self.um);
                camera.zoom = (0.76
                    * (viewport.width() as f64 / w).min(viewport.height() as f64 / h))
                .clamp(1e-12, 1e4);
                return;
            }
            let scale = (r - x).max(t - y).max(0.25 / self.um);
            camera.zoom =
                (viewport.width().min(viewport.height()) as f64 / (scale * 2.2)).clamp(1e-12, 1e4);
        }
    }
    pub(crate) fn paint(&mut self, p: &egui::Painter, viewport: Rect, camera: Camera) {
        if self.waiting() {
            return;
        }
        self.stage = ProbeStage::Focused;
        if !viewport.is_finite() || !viewport.is_positive() {
            return;
        }
        let [x, y, r, t] = self.bounds.map(|v| v as f64);
        let region = Rect::from_two_pos(
            camera.screen(viewport, [x, y]),
            camera.screen(viewport, [r, t]),
        )
        .expand(6.);
        if !region.is_finite() || !region.intersects(viewport.intersect(p.clip_rect())) {
            return;
        }
        if let Some(path) = &self.path {
            if path.paint(p, viewport, camera, &self.id) {
                self.stage = ProbeStage::Visible;
            }
            return;
        }
        self.stage = ProbeStage::Visible;
        // Back the fine highlight with a dark outline on either canvas.
        let dark = p.ctx().style().visuals.dark_mode;
        let ink = if dark {
            Color32::WHITE
        } else {
            crate::theme::SHELL_PINK
        };
        let base = Color32::from_rgb(32, 33, 36);
        for (width, color) in [(5.0_f32, base), (2.0_f32, ink)] {
            p.rect_stroke(
                region,
                2.,
                egui::Stroke::new(width, color),
                egui::StrokeKind::Middle,
            );
        }
        let width = viewport.width() - 20.;
        if width < 30. || viewport.height() < 38. {
            return;
        }
        let mut job = egui::text::LayoutJob::simple(
            self.id.clone(),
            egui::FontId::monospace(13.),
            Color32::WHITE,
            width,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        let text = p.layout_job(job);
        let left = viewport.left() + 8.;
        let top = viewport.top() + 8.;
        let pos = egui::pos2(
            (region.center().x - text.size().x * 0.5)
                .clamp(left, (viewport.right() - text.size().x - 8.).max(left)),
            (region.top() - text.size().y - 10.)
                .clamp(top, (viewport.bottom() - text.size().y - 8.).max(top)),
        );
        p.rect_filled(Rect::from_min_size(pos, text.size()).expand(4.), 3., base);
        p.galley(pos, text, Color32::WHITE);
    }
}

#[cfg(test)]
mod tests;
