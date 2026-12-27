//! Native placement panel. The only process it can invoke is the bundled
//! Rust backend. Input and output directories never participate in discovery.
use super::{ACCENT, App, MUTED, egui};
mod counter;
pub(crate) mod database;
mod rows;
pub(super) use database::Probe;
use std::{
    env, fs,
    path::Path,
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    page: Page,
    database: database::Panel,
    counter: counter::Panel,
    rows: rows::Rows,
    inputs: Inputs,
    pending: Option<(Instant, Receiver<Result<Run, String>>)>,
    error: String,
    result: Option<Run>,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    #[default]
    Netlist,
    Row,
    Counter,
    Database,
}

#[derive(Clone, PartialEq, Eq)]
struct Inputs {
    netlist: PathBuf,
    lef: PathBuf,
    parent: PathBuf,
    utilization: u32,
    project: Option<PathBuf>,
}

impl Default for Inputs {
    fn default() -> Self {
        Self {
            netlist: PathBuf::new(),
            lef: PathBuf::new(),
            parent: PathBuf::new(),
            utilization: 65,
            project: None,
        }
    }
}

struct Run {
    output: PathBuf,
    def: PathBuf,
    lef: PathBuf,
    routed: Option<(String, bool)>,
    files: Vec<(String, u64)>,
    summary: String,
    metrics: String,
}

fn installation() -> Result<PathBuf, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let root = exe.parent().ok_or("Missing program directory.")?;
    #[cfg(test)]
    let root = root.parent().ok_or("Missing build directory.")?;
    Ok(root.to_path_buf())
}

fn example_project() -> Result<PathBuf, String> {
    let root = installation()?;
    let file = root.join("examples/physical/project.json");
    if file.is_file() {
        return Ok(file);
    }
    #[cfg(debug_assertions)]
    {
        let file =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/physical/project.json");
        if file.is_file() {
            return Ok(file);
        }
    }
    Err("Install examples/physical beside SiliconForge.".into())
}

fn sample() -> Result<(PathBuf, PathBuf), String> {
    let root = installation()?;
    let roots = [
        root.join("examples/backend"),
        root.join("examples/physical"),
        #[cfg(debug_assertions)]
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/physical"),
    ];
    for folder in roots {
        let netlist = folder.join("tiny.v");
        let lef = folder.join("tiny.lef");
        if netlist.is_file() && lef.is_file() {
            return Ok((netlist, lef));
        }
    }
    Err("Missing example files. Install tiny.v and tiny.lef in examples/backend.".into())
}

fn read_report(bytes: &[u8]) -> Result<(String, String), String> {
    let report: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| "Invalid placement report JSON.")?;
    if report["schema_version"] != 1
        || report["stage"] != "placed"
        || report["legal"] != true
        || report["routed"] != false
    {
        return Err("Backend report does not confirm legal placement.".into());
    }
    let metric = |field: &str| report[field].as_u64().ok_or("Invalid placement metrics.");
    let value = |field: &str| report[field].as_f64().ok_or("Invalid placement metrics.");
    let dbu = value("dbu_per_micron")?;
    let util = value("utilization_pct")?;
    if dbu <= 0. || !(0.0..=100.0).contains(&util) {
        return Err("Invalid units or utilization in placement report.".into());
    }
    let metrics = format!(
        "{}  ·  {} cells  ·  {} nets  ·  {} rows  ·  {util:.1}% utilization\nEstimated HPWL  {:.3} → {:.3} µm",
        report["design"].as_str().ok_or("Missing design name.")?,
        metric("instances")?,
        metric("nets")?,
        metric("rows")?,
        value("hpwl_before_swaps_dbu")? / dbu,
        value("hpwl_dbu")? / dbu
    );
    Ok((metrics, format!("{report:#}").chars().take(5000).collect()))
}

impl Inputs {
    fn ready(&self) -> bool {
        if let Some(path) = &self.project {
            return path.is_absolute() && self.parent.is_absolute();
        }
        [&self.netlist, &self.lef, &self.parent]
            .iter()
            .all(|p| p.is_absolute())
    }

    fn implement(&self, path: &Path, nonce: u128) -> Result<Run, String> {
        let project = sf_physical::project::Project::bind(path)?;
        let output = self.parent.join(format!("sf-route-{nonce}"));
        let build = project.run(&output)?;
        let files = [
            "layout.gds",
            "routed.def",
            "placed.def",
            "upper_layers.lef",
            "report.json",
            "physical.json",
            "build.json",
        ]
        .iter()
        .map(|name| {
            fs::metadata(output.join(name))
                .map(|m| (name.to_string(), m.len()))
                .map_err(|e| e.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
        let name = build["top"].as_str().ok_or("Missing top.")?;
        let hash = build["layout_sha256"]
            .as_str()
            .ok_or("Missing layout digest.")?;
        let metrics = format!(
            "{}  ·  {} cells  ·  {} signal nets  ·  {} terminals  ·  {} vias",
            name, build["instances"], build["signal_nets"], build["terminals"], build["cuts"]
        );
        Ok(Run {
            def: output.join("placed.def"),
            output,
            files,
            lef: project.lef().into(),
            routed: Some((hash.into(), project.demo())),
            metrics,
            summary: format!("{build:#}"),
        })
    }
    fn run(self) -> Result<Run, String> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        if let Some(path) = self.project.as_deref() {
            return self.implement(path, nonce);
        }
        if !self.ready() || !self.netlist.is_file() || !self.lef.is_file() || !self.parent.is_dir()
        {
            return Err("Select an existing mapped netlist, LEF and output parent.".into());
        }
        let output = self.parent.join(format!("sf-place-{nonce}"));
        fs::create_dir(&output)
            .map_err(|e| format!("Could not create a new placement directory. {e}"))?;
        let mut command = sf_physical::project::command()?;
        command
            .arg("run")
            .arg("--lef")
            .arg(&self.lef)
            .arg("--netlist")
            .arg(&self.netlist)
            .arg("--out-dir")
            .arg(&output)
            .arg("--util")
            .arg(self.utilization.to_string());
        let status = command
            .output()
            .map_err(|e| format!("Could not start the placement backend. {e}"))?;
        let message = |bytes: &[u8]| {
            String::from_utf8_lossy(&bytes[..bytes.len().min(4096)])
                .trim()
                .chars()
                .take(1200)
                .collect::<String>()
        };
        if !status.status.success() {
            let detail = message(if status.stderr.is_empty() {
                &status.stdout
            } else {
                &status.stderr
            });
            return Err(format!("Placement failed ({}). {detail}", status.status));
        }
        if output.is_symlink() || !output.is_dir() {
            return Err("Backend did not produce a placement directory.".into());
        }
        let mut files = Vec::new();
        for name in ["placed.def", "report.json"] {
            let path = output.join(name);
            let meta = fs::symlink_metadata(&path)
                .map_err(|_| format!("Backend output missing {name}."))?;
            if !meta.is_file() || meta.len() == 0 {
                return Err(format!("Invalid backend output {name}."));
            }
            files.push((name.to_owned(), meta.len()));
        }
        let def = output.join("placed.def");
        if files[1].1 > 64 * 1024 {
            return Err("Placement report exceeds 64 KiB.".into());
        }
        let report = fs::read(output.join("report.json")).map_err(|e| e.to_string())?;
        let (metrics, summary) = read_report(&report)?;
        Ok(Run {
            metrics,
            lef: self.lef,
            routed: None,
            output,
            def,
            files,
            summary,
        })
    }
}

enum View {
    Row(rows::Open),
    Counter(counter::Selected),
    Database(database::Binding),
    Locate(Probe),
    Placement(PathBuf, PathBuf),
    Layout(PathBuf, String, bool),
}

impl Panel {
    pub(crate) fn chat_rtl_input(&self) -> Option<&Path> {
        self.counter.project()
    }
    pub(crate) fn chat_db_root(&self) -> Option<&Path> {
        self.database.root.as_deref()
    }
    pub(super) fn current_page(&self) -> Page {
        self.page
    }
    pub(super) fn chat_summary(&self) -> Result<String, String> {
        let state = |busy| {
            if busy {
                "任务进行中"
            } else {
                "当前没有运行中的任务"
            }
        };
        match self.page {
            Page::Database => self.database.chat_summary(),
            Page::Counter => Ok(format!(
                "RTL 验证流程 · {}。{}",
                state(self.counter.busy()),
                if self.counter.adapter.is_some() {
                    "已配置 Agent 适配器。"
                } else {
                    "未配置 Agent 适配器。"
                }
            )),
            Page::Row => Ok(format!(
                "标准单元行 · {}。{}",
                state(self.rows.busy()),
                if self.rows.host.is_empty() {
                    "未指定执行主机。"
                } else {
                    "已指定执行主机。"
                }
            )),
            Page::Netlist => {
                let mode = if self.inputs.project.is_some() {
                    "布局布线并导出 GDS".to_owned()
                } else {
                    format!("仅布局，目标利用率 {}%", self.inputs.utilization)
                };
                let status = if self.pending.is_some() {
                    "任务进行中"
                } else if !self.error.is_empty() {
                    "请查看窗口中的错误信息"
                } else if self.result.is_some() {
                    "本轮任务已结束，可查看结果"
                } else if self.inputs.ready() {
                    "已指定输入和输出，尚未启动"
                } else {
                    "输入或输出尚未选齐"
                };
                Ok(format!("网表实现 · {mode}。{status}。"))
            }
        }
    }
    pub(super) fn chat_query(&mut self, id: &str) -> Result<String, String> {
        if self.page != Page::Database || self.running() {
            return Err("请等待后端任务结束，再在设计数据库中查询。".into());
        }
        self.database.chat_query(id)
    }
    pub(crate) fn studio_page(&mut self, page: Page) {
        self.page = page;
        self.open = true;
    }
    pub(crate) fn running(&self) -> bool {
        self.pending.is_some() || self.rows.busy() || self.counter.busy()
    }
    pub(crate) fn tick(&mut self, ctx: &egui::Context) {
        self.poll(ctx);
        self.rows.poll(ctx);
        self.counter.poll(ctx);
        self.database.poll(ctx);
    }
    pub(super) fn design_db(&mut self, path: PathBuf, id: Option<String>) {
        self.open = true;
        self.page = Page::Database;
        self.database.select(path, id);
    }
    pub(super) fn counter_project(&mut self, path: PathBuf) {
        self.open = true;
        self.page = Page::Counter;
        self.counter.select(path);
    }
    pub(super) fn counter_history(&mut self, path: &Path) {
        self.open = true;
        self.page = Page::Counter;
        self.counter.open(path);
    }
    pub(super) fn counter_agent(&mut self, plan: PathBuf, driver: PathBuf, hash: String) {
        self.counter.adapter = Some((plan, driver, hash));
    }
    pub(super) fn select_row(&mut self, path: PathBuf) {
        self.open = true;
        self.page = Page::Row;
        self.rows.select(path);
    }
    pub(super) fn reopen_row(&mut self, path: &Path) {
        self.open = true;
        self.page = Page::Row;
        self.rows.reopen(path);
    }
    pub(super) fn row_host(&mut self, host: &str) {
        self.rows.host = host.into();
    }
    pub(super) fn select(&mut self, path: PathBuf) {
        self.page = Page::Netlist;
        self.open = true;
        self.inputs.project = Some(std::path::absolute(&path).unwrap_or(path));
        self.error.clear();
        self.result = None;
    }
    fn start(&mut self) {
        if self.pending.is_some() {
            return;
        }
        self.error.clear();
        self.result = None;
        let inputs = self.inputs.clone();
        let (tx, rx) = mpsc::channel();
        self.pending = Some((Instant::now(), rx));
        std::thread::spawn(move || {
            let _ = tx.send(inputs.run());
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some((_, rx)) = &self.pending else {
            return;
        };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            Err(TryRecvError::Disconnected) => self.error = "Placement worker stopped.".into(),
            Ok(Ok(run)) => self.result = Some(run),
            Ok(Err(e)) => self.error = e,
        }
        self.pending = None;
    }

    fn fields(&mut self, ui: &mut egui::Ui) {
        let before = self.inputs.clone();
        ui.horizontal_wrapped(|ui| {
            if ui.button("打开工程…").clicked()
                && let Some(file) = rfd::FileDialog::new()
                    .add_filter("实现工程", &["json"])
                    .pick_file()
            {
                self.select(file);
            }
            if ui.button("载入布线示例").clicked() {
                match example_project() {
                    Ok(file) => self.select(file),
                    Err(e) => self.error = e,
                }
            }
            if self.inputs.project.is_some() && ui.button("仅布局").clicked() {
                self.inputs.project = None;
            }
        });
        let routed = self.inputs.project.is_some();
        if let Some(project) = &self.inputs.project {
            ui.add(
                egui::Label::new(project.display().to_string())
                    .wrap()
                    .selectable(true),
            );
            ui.small("工程已指定映射网表、LEF、GDS 单元、布线规则和图层映射。");
        } else if ui.button("载入布局示例").clicked() {
            match sample() {
                Ok((netlist, lef)) => {
                    self.inputs.netlist = netlist;
                    self.inputs.lef = lef;
                    self.inputs.utilization = 65;
                    self.error.clear();
                }
                Err(e) => self.error = e,
            }
        }
        egui::Grid::new("placement-files")
            .num_columns(2)
            .spacing([12., 8.])
            .show(ui, |ui| {
                for (label, file, ext) in [
                    ("映射网表 Verilog…", &mut self.inputs.netlist, "v"),
                    ("单元 LEF…", &mut self.inputs.lef, "lef"),
                    ("输出目录…", &mut self.inputs.parent, ""),
                ] {
                    if routed && !ext.is_empty() {
                        continue;
                    }
                    if ui.button(label).clicked() {
                        let dialog = rfd::FileDialog::new().set_title(label);
                        let selected = if ext.is_empty() {
                            dialog.pick_folder()
                        } else {
                            dialog.add_filter(label, &[ext]).pick_file()
                        };
                        if let Some(p) = selected {
                            *file = p;
                        }
                    }
                    if file.as_os_str().is_empty() {
                        ui.colored_label(crate::theme::color(ui, MUTED), "未选择");
                    } else {
                        ui.add(egui::Label::new(file.display().to_string()).wrap());
                    }
                    ui.end_row();
                }
            });
        if !routed {
            ui.add(
                egui::Slider::new(&mut self.inputs.utilization, 1..=100)
                    .suffix("%")
                    .text("目标利用率"),
            );
        }
        ui.small("每次运行新建子目录，保留已有文件。");
        if self.inputs != before {
            self.result = None;
            self.error.clear();
        }
        if ui
            .add_enabled(
                self.inputs.ready(),
                crate::theme::primary(
                    ui,
                    if routed {
                        "布局布线并导出 GDS"
                    } else {
                        "运行布局"
                    },
                ),
            )
            .clicked()
        {
            self.start();
        }
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        canvas: database::Canvas<'_>,
        verify: &mut bool,
    ) -> Option<View> {
        ui.add_enabled_ui(
            self.pending.is_none() && !self.rows.busy() && !self.counter.busy(),
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (page, title) in [
                        (Page::Netlist, "网表实现"),
                        (Page::Row, "标准单元行"),
                        (Page::Counter, "RTL 验证流程"),
                        (Page::Database, "设计数据库"),
                    ] {
                        if crate::theme::tab(ui, self.page == page, title).clicked() {
                            self.page = page;
                        }
                    }
                });
            },
        );
        ui.separator();
        if self.page != Page::Database {
            crate::theme::section(ui, "物理验证   /   GDS → Calibre");
            ui.small("选择已完成的版图和 PDK 配置，可直接验证，无需导入 Virtuoso。");
            *verify = ui.button("打开 GDS 并配置 DRC / LVS…").clicked();
            ui.separator();
        }
        match self.page {
            Page::Counter => return self.counter.show(ui),
            Page::Row => return self.rows.show(ui).map(View::Row),
            Page::Database => return self.database.show(ui, canvas).map(View::Locate),
            Page::Netlist => {}
        }
        crate::theme::section(ui, "网表实现   /   映射网表 → GDS");
        ui.small("本流程仅处理信号布线，不包含时钟树、电源网络和时序收敛。");
        ui.add_enabled_ui(self.pending.is_none(), |ui| self.fields(ui));
        if let Some((t, _)) = &self.pending {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("后端运行中   ·   {} s", t.elapsed().as_secs()));
            });
        }
        if !self.error.is_empty() {
            ui.colored_label(
                crate::theme::color(ui, egui::Color32::LIGHT_RED),
                &self.error,
            );
        }
        if let Some(result) = &self.result {
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    crate::theme::color(ui, ACCENT),
                    if result.routed.is_some() {
                        "GDS 已生成"
                    } else {
                        "布局完成"
                    },
                );
                if ui.small_button("复制输出路径").clicked() {
                    ui.ctx().copy_text(result.output.display().to_string());
                }
            });
            ui.add(
                egui::Label::new(result.output.display().to_string())
                    .wrap()
                    .selectable(true),
            );
            ui.label(&result.metrics);
            if let Some((hash, demo)) = &result.routed {
                let path = result.output.join("layout.gds");
                if *demo {
                    ui.small("仅含引脚的合成示例单元  ·  未运行 DRC 和 LVS");
                } else {
                    ui.small("已检查信号几何  ·  未运行 DRC 和 LVS");
                }
                if ui.button("查看布线 GDS").clicked() {
                    return Some(View::Layout(path, hash.clone(), false));
                }
                if !*demo && ui.button("使用 PDK 验证此 GDS…").clicked() {
                    return Some(View::Layout(path, hash.clone(), true));
                }
            } else {
                ui.small("仅完成布局，未生成布线 GDS");
            }
            if ui.button("查看布局").clicked() {
                return Some(View::Placement(result.def.clone(), result.lef.clone()));
            }
            egui::CollapsingHeader::new("运行文件与验证依据")
                .id_salt("Run files and evidence")
                .show(ui, |ui| {
                    for (name, size) in &result.files {
                        ui.monospace(format!("{name}   ·   {size} bytes"));
                    }
                    ui.add(egui::Label::new(&result.summary).wrap().selectable(true));
                });
        }
        None
    }
}

impl App {
    pub(super) fn digital_window(&mut self, ctx: &egui::Context) {
        self.digital.tick(ctx);
        if !self.digital.open {
            return;
        }
        let mut open = true;
        let mut view = None;
        let mut verify = false;
        crate::theme::tool_window(ctx, "Digital backend", "数字后端")
            .open(&mut open)
            .default_size([
                660.,
                match self.digital.page {
                    Page::Database => 600.,
                    Page::Netlist => 438.,
                    Page::Counter | Page::Row => 350.,
                },
            ])
            .vscroll(true)
            .show(ctx, |ui| {
                let canvas = database::Canvas {
                    sha: self.source_sha256.as_deref(),
                    cell: &self.cell.0,
                    um: self.um(),
                    markers: self.review.locator.visible(),
                };
                ui.add_enabled_ui(!self.pdk.busy() && !self.dirty, |ui| {
                    view = self.digital.show(ui, canvas, &mut verify);
                });
                if self.dirty {
                    ui.small("切换版图前，请保存或放弃当前编辑。");
                }
            });
        self.digital.open = open && view.is_none();
        if verify
            && let Some(gds) = rfd::FileDialog::new()
                .set_title("选择后端生成的版图")
                .add_filter("GDSII", &["gds", "gdsii", "strm"])
                .pick_file()
            && let Some(profile) = rfd::FileDialog::new()
                .set_title("选择此 GDS 的验证配置")
                .add_filter("PDK 配置", &["json"])
                .pick_file()
        {
            self.load(gds.clone());
            if self.source_path.as_ref() == Some(&gds) && !self.dirty && self.error.is_none() {
                self.digital.open = false;
                self.pdk.set_profile(profile, String::new());
            }
        }
        match view {
            Some(View::Database(binding)) => {
                self.digital.design_db(binding.path.clone(), None);
                self.digital.database.binding = Some(binding);
            }
            Some(View::Locate(probe)) => {
                self.show_probe(Ok(probe));
                ctx.request_repaint();
            }
            Some(View::Placement(def, lef)) => self.load_placement(&def, &lef),
            Some(View::Counter(job)) => {
                self.load(job.layout.clone());
                if self.source_path.as_ref() == Some(&job.layout)
                    && self.error.is_none()
                    && self.source_sha256.as_deref() == Some(job.hash.as_str())
                {
                    if let Some(report) = job.report {
                        self.open_run(&report)
                    }
                } else {
                    self.digital.open = true;
                    self.digital.page = Page::Counter;
                    self.error = Some("RTL layout changed before review".into());
                }
            }
            Some(View::Row(job)) => {
                self.load(job.layout.clone());
                if self.source_path.as_ref() == Some(&job.layout)
                    && self.error.is_none()
                    && self.source_sha256.as_deref() == Some(job.sha.as_str())
                {
                    self.pdk.open_kit(
                        job.profile,
                        job.host,
                        self.editor.snapshot(),
                        self.source_sha256.clone(),
                    );
                    self.pdk.open = false;
                    self.open_run(&job.report);
                } else {
                    self.digital.open = true;
                    self.digital.error = "Row layout changed before review".into();
                }
            }
            Some(View::Layout(path, hash, verify)) => {
                if !fs::read(&path).is_ok_and(|bytes| sf_core::sha256::digest(&bytes) == hash) {
                    self.digital.open = true;
                    self.digital.error =
                        "GDS changed after build. Rebuild or select a trusted layout.".into();
                    return;
                }
                let mut profile = None;
                if verify {
                    profile = rfd::FileDialog::new()
                        .set_title("选择此 GDS 的验证配置")
                        .add_filter("PDK 配置", &["json"])
                        .pick_file();
                    if profile.is_none() {
                        self.digital.open = true;
                        return;
                    }
                }
                self.load(path.clone());
                if self.source_path.as_ref() == Some(&path)
                    && self.error.is_none()
                    && let Some(p) = profile
                {
                    self.pdk.set_profile(p, String::new());
                }
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn placement_metrics_require_legal_output() {
        let mut report = serde_json::json!({"schema_version":1,"design":"DEMO","stage":"placed","legal":true,"routed":false,"instances":6,"nets":8,"rows":2,"dbu_per_micron":1000,"utilization_pct":60.0,"hpwl_before_swaps_dbu":12500,"hpwl_dbu":8000});
        let (text, _) = read_report(report.to_string().as_bytes()).unwrap();
        assert!(text.contains("12.500 → 8.000 µm"));
        report["dbu_per_micron"] = 0.into();
        assert!(read_report(report.to_string().as_bytes()).is_err());
        report["dbu_per_micron"] = 1000.into();
        report["legal"] = false.into();
        assert!(read_report(report.to_string().as_bytes()).is_err());
        assert!(Inputs::default().run().is_err());
    }

    #[test]
    #[ignore = "requires the local backend, example and SF_PLACEMENT_OUTPUT parent directory"]
    fn run_bundled_placement() {
        let (netlist, lef) = sample().unwrap();
        let parent = env::var_os("SF_PLACEMENT_OUTPUT").unwrap().into();
        let run = Inputs {
            netlist,
            lef,
            parent,
            ..Inputs::default()
        }
        .run()
        .unwrap();
        assert!(run.def.is_file());
        println!("{}\n{}", run.metrics, run.output.display());
    }
}
