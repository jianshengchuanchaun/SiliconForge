//! RTL implementation and independent trial inspection.
use super::{
    ACCENT, Duration, Instant, MUTED, Path, PathBuf, Receiver, SystemTime, TryRecvError,
    UNIX_EPOCH, egui, fs, mpsc,
};
use crate::pdk;
use serde_json::Value;
use sf_core::sha256::digest;
use std::io::Read;

type Pending = (Instant, Receiver<Result<Vec<Trial>, String>>);
#[derive(Default)]
pub(super) struct Panel {
    project: PathBuf,
    parent: PathBuf,
    pub(super) adapter: Option<(PathBuf, PathBuf, String)>,
    error: String,
    history: Vec<Trial>,
    pending: Option<Pending>,
}

pub(super) struct Selected {
    pub layout: PathBuf,
    pub hash: String,
    pub report: Option<PathBuf>,
}
struct Trial {
    action: String,
    data: Value,
    selected: Selected,
    database: Option<super::database::Binding>,
}
fn raw(p: &Path, max: u64) -> Result<Vec<u8>, String> {
    let mut b = Vec::new();
    fs::File::open(p)
        .and_then(|f| f.take(max + 1).read_to_end(&mut b))
        .map_err(|e| e.to_string())?;
    if b.len() as u64 > max {
        return Err("Oversized evidence".into());
    }
    Ok(b)
}
fn history(path: &Path) -> Result<Vec<Trial>, String> {
    let data: Value =
        serde_json::from_slice(&raw(path, 1 << 20)?).map_err(|_| "Expected history.json")?;
    let root = path.canonicalize().map_err(|e| e.to_string())?;
    let root = root.parent().ok_or("Missing history parent")?;
    let steps = data["steps"].as_array().ok_or("No trials in file")?;
    if data["schema"] != "siliconforge.counter-history.v1"
        || data["release_allowed"] != false
        || data["waivers_applied"] != 0
        || !(1..=4).contains(&steps.len())
    {
        return Err("Select a bounded RTL flow history".into());
    }
    let mut out = Vec::new();
    for (i, s) in steps.iter().enumerate() {
        let id = s["run_id"].as_str().ok_or("Missing trial id")?;
        let name = format!("trial-{i}/{id}/result.json");
        if !id.starts_with("sf-")
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            || s["trial"] != i
            || s["report"] != name
        {
            return Err("Invalid trial reference".into());
        }
        let report = root.join(name);
        let layout = report.with_file_name("input.gds");
        if [&report, &layout]
            .iter()
            .any(|p| p.is_symlink() || !p.canonicalize().is_ok_and(|q| q.starts_with(root)))
        {
            return Err("Missing or external trial".into());
        }
        let hash = digest(&raw(&layout, 512 << 20)?);
        let bytes = raw(&report, 1 << 20)?;
        let r: Value = serde_json::from_slice(&bytes).map_err(|_| "Malformed result")?;
        let stage = &r["checked"];
        if s["result_sha256"] != digest(&bytes)
            || s["layout_sha256"] != hash
            || r["run_id"] != id
            || r["outcome"] != "CHECKED"
            || r["release_allowed"] != false
            || stage["layout_sha256"] != hash
            || r["kit"]["source_sha256"] != s["source_sha256"]
            || ["drc", "lvs", "erc"].iter().any(|&k| {
                stage[k]["status"] != s[k] || stage[k]["count"] != s[format!("{k}_count")]
            })
        {
            return Err("Trial and summary do not match".into());
        }
        // v0.11 histories have no database. Bind newer rows to their exact
        // verified revision and layout rather than opening a nearby folder.
        let database = if let Some(meta) = s.get("database") {
            let dir = format!("trial-{i}/db");
            let path = root.join(&dir);
            let timed = !s["timing"].is_null();
            if meta["path"] != dir
                || meta["revision"] != if timed { 6 } else { 5 }
                || !path.is_dir()
                || path.is_symlink()
                || !path.canonicalize().is_ok_and(|p| p.starts_with(root))
            {
                return Err("Missing or external trial database.".into());
            }
            if timed {
                let status = pdk::invoke(pdk::cli()?.args(["db", "status"]).arg(&path))?;
                super::database::validate(&status)?;
                if status["stage"] != "verify"
                    || status["head"] != meta["head"]
                    || status["checked_sha256"] != hash
                    || status["timing"] != s["timing"]
                {
                    return Err("STA result does not match the selected verification trial.".into());
                }
            }
            Some(super::database::Binding {
                path,
                layout: hash.clone(),
                head: Some(
                    meta["head"]
                        .as_str()
                        .ok_or("Missing database revision.")?
                        .to_owned(),
                ),
            })
        } else if !s["timing"].is_null() {
            return Err("Expected the source database for STA.".into());
        } else {
            None
        };
        out.push(Trial {
            action: s["action"].as_str().unwrap_or("Run").into(),
            database,
            data: s.clone(),
            selected: Selected {
                layout,
                hash,
                report: Some(report),
            },
        });
    }
    Ok(out)
}
fn run(
    project: PathBuf,
    root: PathBuf,
    adapter: Option<(PathBuf, PathBuf, String)>,
) -> Result<Vec<Trial>, String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let out = root.join(format!("sf-counter-{stamp}"));
    if let Some((plan, driver, pin)) = adapter {
        let mut cmd = pdk::cli()?;
        cmd.arg("counter-flow")
            .arg(plan)
            .arg(&out)
            .arg("--adapter")
            .arg(driver)
            .arg(pin);
        pdk::invoke(&mut cmd)?;
        return history(&out.join("history.json"));
    }
    let data = pdk::invoke(pdk::cli()?.args(["db", "build"]).arg(project).arg(&out))?;
    let hash: String = data["layout_sha256"]
        .as_str()
        .ok_or("No layout hash")?
        .into();
    Ok(vec![Trial {
        action: "Compile".into(),
        database: Some(super::database::Binding {
            path: out.join("db"),
            layout: hash.clone(),
            head: None,
        }),
        data,
        selected: Selected {
            layout: out.join("build/layout.gds"),
            hash,
            report: None,
        },
    }])
}
impl Panel {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn project(&self) -> Option<&Path> {
        (!self.project.as_os_str().is_empty()).then_some(&self.project)
    }
    pub(super) fn select(&mut self, path: PathBuf) {
        self.parent = path.parent().unwrap_or(Path::new("")).into();
        self.project = path;
        self.history.clear();
        self.error.clear();
    }
    pub(super) fn open(&mut self, path: &Path) {
        self.history.clear();
        self.error.clear();
        match history(path) {
            Ok(h) => self.history = h,
            Err(e) => self.error = e,
        }
    }
    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        if let Some((_, rx)) = &self.pending {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(150));
                    return;
                }
                Err(_) => self.error = "RTL worker stopped".into(),
                Ok(Err(e)) => self.error = e,
                Ok(Ok(h)) => self.history = h,
            }
            self.pending = None;
        }
    }
    fn start(&mut self, agent: bool) {
        let mut adapter = None;
        if agent {
            adapter = self.adapter.clone()
        }
        let p = self.project.clone();
        let root = self.parent.clone();
        self.error.clear();
        self.history.clear();
        let (tx, rx) = mpsc::channel();
        self.pending = Some((Instant::now(), rx));
        std::thread::spawn(move || {
            let _ = tx.send(run(p, root, adapter));
        });
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui) -> Option<super::View> {
        crate::theme::section(ui, "RTL 流程   /   Verilog → 门级映射 → GDS");
        ui.small("支持同步计数器和组合逻辑，可选用 Liberty 与 SDC 估算时序。");
        ui.add_enabled_ui(!self.busy(), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("打开工程…").clicked()
                    && let Some(f) = rfd::FileDialog::new()
                        .add_filter("RTL 工程", &["json"])
                        .pick_file()
                {
                    self.select(f);
                    self.adapter = None;
                }
                if ui.button("输出目录…").clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_folder()
                {
                    self.parent = p;
                }
                if ui.button("打开历史记录…").clicked()
                    && let Some(p) = rfd::FileDialog::new()
                        .add_filter("history.json", &["json"])
                        .pick_file()
                {
                    self.open(&p)
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.small("示例");
                let examples = super::example_project();
                let root = examples.as_ref().ok().and_then(|p| p.parent()?.parent());
                for (title, relative) in [
                    ("8 位计数器", "counter/project.json"),
                    ("32 位计数器", "rtl/counter32/project.json"),
                    ("8 位 ALU", "rtl/alu8/project.json"),
                    ("32 位 ALU", "rtl/alu32/project.json"),
                    ("流水线 ALU", "rtl/pipe32/project.json"),
                    ("寄存器组", "rtl/regfile/project.json"),
                    ("同步 FIFO", "rtl/fifo/project.json"),
                ] {
                    let file = root.map(|r| r.join(relative)).filter(|p| p.is_file());
                    if file.is_none() && relative != "counter/project.json" {
                        continue;
                    }
                    if ui.button(title).clicked() {
                        if let Some(path) = file {
                            self.select(path);
                            self.adapter = None;
                        } else {
                            self.error = "Missing counter example. Check the installation.".into();
                        }
                    }
                }
            });
            if !self.project.as_os_str().is_empty() {
                ui.small(format!("工程   {}", self.project.display()));
            } else {
                ui.small("请选择 RTL 工程或载入示例。");
            }
            if self.parent.as_os_str().is_empty() {
                ui.small("尚未选择输出目录。");
            } else {
                ui.small(format!("输出   {}", self.parent.display()));
            }
            if ui
                .add_enabled(
                    self.project.is_file() && self.parent.is_dir(),
                    crate::theme::primary(ui, "编译 RTL 并导出 GDS"),
                )
                .clicked()
            {
                self.start(false)
            }
            if let Some((plan, adapter, _)) = &self.adapter {
                ui.small(format!(
                    "可信适配器   {}   ·   {}",
                    adapter.display(),
                    plan.display()
                ));
                ui.colored_label(
                    crate::theme::palette(ui).warn,
                    "本地适配器可能将工艺与设计文件发送至已配置的 EDA 主机。",
                );
                if ui
                    .add_enabled(
                        self.parent.is_dir(),
                        egui::Button::new("运行 Agent   ·   编译、填充与验证"),
                    )
                    .clicked()
                {
                    self.start(true)
                }
            }
        });
        if let Some((start, _)) = &self.pending {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("运行中   ·   {} s", start.elapsed().as_secs()));
            });
        }
        if !self.error.is_empty() {
            ui.colored_label(
                crate::theme::color(ui, egui::Color32::LIGHT_RED),
                &self.error,
            );
        }
        let last = &self.history.last()?.data;
        ui.separator();
        let f = &last["functional"];
        let checked = match f["method"].as_str() {
            Some("exhaustive_mapped_combinational") => {
                format!("{} 组输入组合", f["transitions"])
            }
            Some("symbolic_counter_and_directed_transitions") => {
                format!("符号检查与 {} 组测试向量", f["transitions"])
            }
            _ => format!("已检查 {} 次状态转换", f["transitions"]),
        };
        ui.strong(format!(
            "{checked}   ·   {} 个逻辑门   ·   {} 个 Tap 单元",
            last["counts"]["active"], last["counts"]["tap"]
        ));
        let timed = !last["timing"].is_null();
        if timed {
            ui.small(format!(
                "填充前 STA 估算   ·   时钟周期 {} ns   ·   建立与保持 WNS 单位为 ns",
                last["timing"]["period_ns"]
            ));
        }
        if self.history[0].selected.report.is_some() {
            ui.small(format!(
                "{} 条 DRC 规则   ·   {} 条 ERC 规则   ·   仅供诊断",
                last["drc_checks"], last["erc_checks"]
            ));
        } else {
            ui.colored_label(crate::theme::color(ui, MUTED), "尚未运行物理验证。");
        }
        let mut selected = None;
        egui::Grid::new("counter-results")
            .spacing([9., 8.])
            .show(ui, |ui| {
                ui.strong("轮次");
                if timed {
                    ui.strong("STA");
                    ui.strong("建立 / 保持");
                }
                for h in ["DRC", "LVS", "ERC", "版图"] {
                    ui.strong(h);
                }
                if self.history.iter().any(|t| t.database.is_some()) {
                    ui.strong("追踪");
                }
                ui.end_row();
                for t in &self.history {
                    ui.label(&t.action)
                        .on_hover_text(if t.data["accepted"] == false {
                            "未采纳的轮次"
                        } else {
                            "已记录的轮次"
                        });
                    if timed {
                        let timing = &t.data["timing"];
                        let state = timing["status"].as_str().unwrap_or("—");
                        ui.colored_label(
                            super::database::timing_color(ui, state),
                            egui::RichText::new(state).small(),
                        )
                        .on_hover_text(format!(
                            "{} lookups clamped · {} load / {} slew violations",
                            timing["clamped_lookups"],
                            timing["max_cap_violations"],
                            timing["max_slew_violations"]
                        ));
                        let slack = |k: &str| {
                            timing[k]["wns_ns"]
                                .as_f64()
                                .map_or_else(|| "—".to_owned(), |v| format!("{v:+.4}"))
                        };
                        ui.monospace(format!("{} / {}", slack("setup"), slack("hold")));
                    }
                    for key in ["drc", "lvs", "erc"] {
                        let s = t.data[key].as_str().unwrap_or("—");
                        let color = match s {
                            "PASS" => crate::theme::color(ui, ACCENT),
                            "FAIL" => crate::theme::color(ui, egui::Color32::LIGHT_RED),
                            _ => crate::theme::color(ui, MUTED),
                        };
                        let result = match t.data[format!("{key}_count")].as_u64() {
                            Some(n) if s == "FAIL" => format!("{s} {n}"),
                            _ => s.to_string(),
                        };
                        ui.colored_label(color, result);
                    }
                    let f = &t.selected;
                    if ui
                        .small_button(if f.report.is_some() {
                            "复核"
                        } else {
                            "查看 GDS"
                        })
                        .clicked()
                    {
                        if raw(&f.layout, 512 << 20).is_ok_and(|b| digest(&b) == f.hash) {
                            selected = Some(super::View::Counter(Selected {
                                layout: f.layout.clone(),
                                hash: f.hash.clone(),
                                report: f.report.clone(),
                            }));
                        } else {
                            self.error = "Layout changed on disk".into()
                        }
                    }
                    if let Some(db) = &t.database
                        && ui.small_button("设计数据库").clicked()
                    {
                        selected = Some(super::View::Database(db.clone()));
                    }
                    ui.end_row();
                }
            });
        ui.small(self.history.last()?.selected.layout.display().to_string());
        ui.colored_label(
            crate::theme::color(ui, MUTED),
            "请打开人工复核查看原始文件，等待人工批准。",
        );
        selected
    }
}

#[test]
#[ignore = "requires a sibling CLI and SF_VIEWER_HISTORY pointing at the RTL history"]
fn open_rtl_history() {
    let root = PathBuf::from(std::env::var_os("SF_VIEWER_HISTORY").unwrap());
    let panel = Panel {
        history: history(&root).unwrap(),
        ..Panel::default()
    };
    assert!(!panel.history.is_empty());
    for t in &panel.history {
        if let Some(binding) = &t.database {
            let status = pdk::invoke(
                pdk::cli()
                    .unwrap()
                    .args(["db", "status"])
                    .arg(&binding.path),
            )
            .unwrap();
            super::database::validate(&status).unwrap();
            assert_eq!(status["checked_sha256"], binding.layout);
            assert_eq!(status["head"].as_str(), binding.head.as_deref());
        }
    }
}
