//! Optional, locally computed side reports. A proof, electrical model or
//! extraction never changes the physical checks or grants a release.
use super::*;
use crate::pdk;
#[cfg(test)]
mod tests;
mod timing;
use sf_core::sha256::digest;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Formal,
    Power,
    Pex,
    Routed,
    Timing,
}
const KINDS: [Kind; 5] = [
    Kind::Formal,
    Kind::Power,
    Kind::Pex,
    Kind::Routed,
    Kind::Timing,
];
impl Kind {
    fn cmd(self) -> &'static str {
        match self {
            Self::Formal => "formal",
            Self::Power => "power",
            Self::Pex => "pex",
            Self::Routed => "pex-routed",
            Self::Timing => "backannotate",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Formal => "独立状态映射证明",
            Self::Power => "IR / EM",
            Self::Pex => "受检版寄生",
            Self::Routed => "布线版寄生",
            Self::Timing => "SPEF 回标",
        }
    }
    fn input(self) -> &'static str {
        match self {
            Self::Formal => "状态映射",
            Self::Power => "直流情景配置",
            Self::Pex => "受检版提取回执",
            Self::Routed => "填充前信号网提取回执",
            Self::Timing => "多工况 SPEF 计划",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Owner {
    db: PathBuf,
    expected: Option<String>,
}
#[derive(Default)]
struct Row {
    short: String,
    detail: String,
    warn: bool,
    report: Option<PathBuf>,
}
impl Row {
    fn stale(error: String) -> Self {
        Self {
            short: "待核对".into(),
            detail: error,
            warn: true,
            report: None,
        }
    }
}
fn hex(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
fn label(v: &Value) -> Result<&str, String> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.len() < 256 && !s.chars().any(char::is_control))
        .ok_or("来源字段无效".into())
}
fn count(v: &Value) -> Result<u64, String> {
    v.as_u64().ok_or("计数无效".into())
}
fn positive(v: &Value) -> Result<f64, String> {
    v.as_f64()
        .filter(|n| n.is_finite() && *n >= 0.)
        .ok_or("数值无效".into())
}

#[derive(Default)]
struct Heads {
    stream: Value,
    stream_hash: String,
    lib: Value,
    verify: Option<(String, Value)>,
    checks: Value,
    timing: Value,
}
impl Heads {
    /// Only the small, hash-linked manifests are read. Full GDS and input
    /// inventories are checked by the corresponding execution command.
    fn read(owner: &Owner) -> Result<Self, String> {
        let mut h = Self::default();
        let mut previous = Value::Null;
        let mut project = Value::Null;
        let verified = owner.db.join("r6/manifest.json");
        if !records::local(&owner.db) {
            return Err("请选择本地数据库".into());
        }
        let last = if verified.try_exists().map_err(|_| "无法查询验证版本")? {
            6
        } else {
            4
        };
        for rev in 0..=last {
            let raw = records::bytes(&owner.db.join(format!("r{rev}/manifest.json")), 1)?;
            let v: Value = serde_json::from_slice(&raw).map_err(|_| "版本清单损坏")?;
            let d = &v["data"];
            if rev == 0 {
                project = d["project_sha256"].clone();
                h.lib = v["files"]["timing-library.json"].clone();
            }
            if v["schema"] != "siliconforge.revision.v1"
                || v["revision"] != rev
                || v["parent"] != previous
                || !hex(&project)
                || d["project_sha256"] != project
                || d["release_allowed"] != false
            {
                return Err("工程与数据库版本链不匹配".into());
            }
            let hash = digest(&raw);
            if rev == 4 {
                if v["stage"] != "stream"
                    || !hex(&d["layout_sha256"])
                    || d["layout_sha256"] != v["files"]["artifacts/layout.gds"]
                    || d["summary"]["mapped_sha256"] != v["files"]["artifacts/mapped.v"]
                {
                    return Err("r4 布线或映射摘要不符".into());
                }
                h.stream = d.clone();
                h.stream_hash = hash.clone();
            }
            if rev == 5 {
                h.timing = d["timing"].clone();
            }
            if rev == 6 {
                if v["stage"] != "verify"
                    || d["layout_sha256"] != h.stream["layout_sha256"]
                    || !hex(&d["checked_sha256"])
                    || v["files"]["input.gds"] != d["checked_sha256"]
                {
                    return Err("r6 受检版图摘要不符".into());
                }
                h.verify = Some((hash.clone(), d["checked_sha256"].clone()));
                h.checks = d["verification"].clone();
            }
            previous = Value::String(hash);
        }
        if let Some(pin) = owner.expected.as_deref()
            && h.stream["layout_sha256"] != pin
            && !h.verify.as_ref().is_some_and(|(_, digest)| digest == pin)
        {
            return Err("所选工程的版图与数据库不一致".into());
        }
        Ok(h)
    }
}
fn verified_row(kind: Kind, v: &Value, h: &Heads, dir: &Path) -> Result<Row, String> {
    let b = &v["binding"];
    let s = &h.stream["summary"];
    let schema = format!(
        "siliconforge.{}.v1",
        if kind == Kind::Routed {
            "pex"
        } else {
            kind.cmd()
        }
    );
    let mismatch = "报告未绑定此工程或结论不一致";
    if v["schema"] != schema
        || v["release_allowed"] != false
        || v.get("top").is_some_and(|n| n != &s["top"])
        || (!matches!(kind, Kind::Pex | Kind::Routed)
            && (b["stream_head"] != h.stream_hash || v["top"] != s["top"] || !s["top"].is_string()))
    {
        return Err(mismatch.into());
    }
    let status = label(&v["status"])?;
    let (short, detail, warn) = match kind {
        Kind::Formal => {
            if b["mapped_sha256"] != s["mapped_sha256"]
                || !hex(&b["mapped_sha256"])
                || b["rtl_sha256"] != s["rtl_sha256"]
                || !hex(&b["rtl_sha256"])
                || b["library_sha256"] != h.lib
                || !hex(&h.lib)
                || !hex(&b["model_sha256"])
                || !hex(&b["state_map_sha256"])
                || v["domain"] != "two_state_single_clock_transition"
            {
                return Err(mismatch.into());
            }
            let n = count(&v["comparisons"])?;
            let proved = count(&v["proved"])?;
            let states = count(&v["state_bits"])?;
            if n == 0 || proved > n || states.checked_add(count(&v["outputs"])?) != Some(n) {
                return Err(mismatch.into());
            }
            let result = match (status, v["solver_result"].as_str()) {
                ("EQUIVALENT", Some("unsat")) if proved == n => "等价",
                ("NOT_EQUIVALENT", Some("sat")) if proved < n => "有反例",
                ("INCONCLUSIVE", Some("unknown")) => "未决",
                _ => return Err(mismatch.into()),
            };
            let note = if v["reason"] == "timeout" {
                " · 求解超时"
            } else {
                ""
            };
            (
                format!("{result}{note}"),
                format!(
                    "已证明 {proved}/{n} 项 · {states} 位状态 · 双态单时钟，依赖用户状态映射 · Z3 {}",
                    label(&v["z3"])?
                ),
                result != "等价",
            )
        }
        Kind::Power => {
            if h.stream["layout_sha256"] != b["layout_sha256"]
                || b["project_sha256"] != h.stream["project_sha256"]
                || b["stage"] != "stream"
                || !hex(&b["profile_sha256"])
                || b["profile_sha256"] != v["files"]["profile.json"]
                || !hex(&v["files"]["points.json"])
                || v["estimated"] != true
                || v["scope"] != "static_dc_standard_cell_grid"
                || v["human_approval"] != "PENDING"
                || v["waivers_applied"] != 0
            {
                return Err(mismatch.into());
            }
            let ir = count(&v["ir_violations"])?;
            let em = count(&v["em_violations"])?;
            let drop = positive(&v["max_drop_mv"])?;
            let allowed = positive(&v["ir_limit_mv"])?;
            let utilization = positive(&v["max_em_utilization"])?;
            let taps = |key: &str| {
                v[key]["sources"]
                    .as_array()
                    .filter(|xs| !xs.is_empty())
                    .map(Vec::len)
                    .ok_or(mismatch)
            };
            let (high, low) = (taps("supply")?, taps("return")?);
            let ma = positive(&v["total_current_ma"])?;
            let risk = ir > 0 || em > 0;
            if count(&v["supply"]["em_violations"])?
                .checked_add(count(&v["return"]["em_violations"])?)
                != Some(em)
                || v["worst_cell"]["total_drop_mv"] != v["max_drop_mv"]
                || (ir > 0) != (drop > allowed)
                || (em > 0) != (utilization > 1.)
                || allowed == 0.
                || status
                    != if risk {
                        "ESTIMATED_VIOLATIONS"
                    } else {
                        "ESTIMATED_WITHIN_LIMITS"
                    }
            {
                return Err(mismatch.into());
            }
            let detail = format!(
                "{} · {high}+{low} 个供电点 · {ma:.3} mA · IR {drop:.2} / {allowed:.2} mV · EM {:.1}% · 估算超限 {ir} / {em}",
                label(&v["scenario"])?,
                100. * utilization
            );
            (
                format!("{drop:.2} mV · {}", if risk { "有超限" } else { "情景内" }),
                detail,
                risk,
            )
        }
        Kind::Timing => timing::review(v, h, dir)?,
        Kind::Pex | Kind::Routed => {
            let routed = kind == Kind::Routed;
            let Some((head, pin)) = &h.verify else {
                return Err("缺少受检版图记录".into());
            };
            if b["verify_head"] != *head
                || &b["checked_sha256"] != pin
                || b["top"] != s["top"]
                || !hex(&b["source_sha256"])
                || h.checks["lvs"] != "PASS"
                || h.checks["lvs_count"] != 0
                || ["source_sha256", "run_id", "stack", "stack_confirmed"]
                    .iter()
                    .any(|k| b[*k].is_null() || b[*k] != h.checks[*k])
            {
                return Err(mismatch.into());
            }
            if routed {
                if v["extraction_stage"] != "r4"
                    || v["extracted_layout_sha256"] != h.stream["layout_sha256"]
                    || !hex(&v["extracted_layout_sha256"])
                    || v["extraction_level"] != "gate"
                    || v["excluded_nets"]
                        .as_array()
                        .is_none_or(|xs| xs.len() != 4 || xs.iter().any(|x| label(x).is_err()))
                {
                    return Err(mismatch.into());
                }
            } else if v.get("extraction_stage").is_some_and(|stage| stage != "r6")
                || v.get("extracted_layout_sha256")
                    .is_some_and(|hash| hash != pin)
            {
                return Err(mismatch.into());
            }
            let engine = label(&v["engine"])?;
            match status {
                "EXTRACTED" | "REVIEW" => {
                    let negative = v
                        .get("negative_resistors")
                        .map(count)
                        .transpose()?
                        .unwrap_or(0);
                    let warnings = v
                        .get("extractor_warnings")
                        .map(count)
                        .transpose()?
                        .unwrap_or(0);
                    if (negative > 0) != (status == "REVIEW") {
                        return Err(mismatch.into());
                    }
                    let (n, r, c, cap) = (
                        count(&v["nets"])?,
                        count(&v["resistors"])?,
                        count(&v["capacitors"])?,
                        positive(&v["capacitance_ff"])?,
                    );
                    if negative > r
                        || n == 0
                        || r == 0
                        || c == 0
                        || cap == 0.
                        || positive(&v["resistance_ohm"])? == 0.
                        || v["scope"]
                            != if routed {
                                "external_routed_signal_rc_inventory"
                            } else {
                                "external_rc_inventory"
                            }
                        || v["sta_backannotated"] != false
                        || v["human_approval"] != "PENDING"
                        || !hex(&v["files"]["net-rc.json"])
                        || [
                            "receipt_sha256",
                            "netlist_sha256",
                            "log_sha256",
                            "technology_sha256",
                            "deck_sha256",
                        ]
                        .iter()
                        .any(|k| !hex(&v[*k]))
                    {
                        return Err(mismatch.into());
                    }
                    let corner = label(&v["corner"])?;
                    let pending = if b["stack_confirmed"] == true {
                        ""
                    } else {
                        " · 层栈待确认"
                    };
                    (
                        if negative > 0 {
                            "负电阻待复核 · 未回标"
                        } else if routed {
                            "填充前 · 未回标"
                        } else {
                            "已提取 · 未回标"
                        }
                        .into(),
                        format!(
                            "{engine} · {corner}{} · {n} 网 · {r} 个电阻 · {c} 个电容 · {cap:.2} fF · {negative} 个负电阻 · {warnings} 条警告{pending}",
                            if routed {
                                " · r4 门级信号 · 排除 4 个供电与体偏置网"
                            } else {
                                ""
                            }
                        ),
                        negative > 0 || warnings > 0,
                    )
                }
                "INCONCLUSIVE" => (
                    "未决".into(),
                    format!("{engine} · 提取覆盖或来源待核实"),
                    true,
                ),
                _ => return Err(mismatch.into()),
            }
        }
    };
    Ok(Row {
        short,
        detail,
        warn,
        report: None,
    })
}
type Rows = [Row; KINDS.len()];
fn read_rows(owner: &Owner, dirs: &[PathBuf; KINDS.len()]) -> Rows {
    let h = Heads::read(owner);
    std::array::from_fn(|i| {
        let path = dirs[i].join("manifest.json");
        let read = || -> Result<Row, String> {
            if !records::local(&path) {
                return Err("只读本地报告".into());
            }
            if !path.try_exists().map_err(|_| "无法查询报告")? {
                return Ok(Row {
                    short: "未运行".into(),
                    detail: format!("选择{}后在本机计算", KINDS[i].input()),
                    ..Row::default()
                });
            }
            let heads = h.as_ref().map_err(Clone::clone)?;
            let value =
                serde_json::from_slice(&records::bytes(&path, 4)?).map_err(|_| "报告格式无效")?;
            let mut row = verified_row(KINDS[i], &value, heads, &dirs[i])?;
            row.report = Some(path);
            Ok(row)
        };
        read().unwrap_or_else(Row::stale)
    })
}

type Job = Result<PathBuf, String>;
#[derive(Default)]
pub(super) struct Sidecars {
    owner: Option<Owner>,
    roots: [PathBuf; KINDS.len()],
    rows: Option<Rows>,
    loading: Option<mpsc::Receiver<Rows>>,
    running: Option<(Owner, usize, mpsc::Receiver<Job>)>,
    message: String,
    open: bool,
    loaded: Option<Instant>,
}
impl Sidecars {
    fn reload(&mut self, owner: &Owner) {
        let new = owner.clone();
        let roots = self.roots.clone();
        let (tx, rx) = mpsc::channel();
        self.loading = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(read_rows(&new, &roots));
        });
    }
    fn run(&mut self, i: usize, owner: &Owner, file: PathBuf) -> Result<(), String> {
        let kind = KINDS[i];
        if !records::local(&file) || !records::local(&owner.db) {
            return Err("仅支持本地配置和数据库".into());
        }
        let mut cmd = pdk::cli()?;
        let (tx, rx) = mpsc::channel();
        let target = owner.clone();
        let trial = target.db.parent().ok_or("缺少工程目录")?.to_owned();
        std::thread::Builder::new()
            .name("sf-local-analysis".into())
            .spawn(move || {
                let job = || -> Job {
                    crate::signoff::local_file(&file)?;
                    Heads::read(&target)?;
                    let mut dir = trial.join(kind.cmd());
                    if dir.try_exists().map_err(|_| "无法查询输出目录")? {
                        let stamp = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map_err(|e| e.to_string())?
                            .as_nanos();
                        dir = trial.join(format!("{}-{stamp}", kind.cmd()));
                    }
                    cmd.arg("db")
                        .arg(kind.cmd())
                        .arg(&target.db)
                        .arg(file)
                        .arg(&dir);
                    let actual = pdk::invoke(&mut cmd)?;
                    let report = serde_json::from_slice::<Value>(&records::bytes(
                        &dir.join("manifest.json"),
                        4,
                    )?)
                    .map_err(|_| "报告格式无效")?;
                    if report != actual {
                        return Err("回执与本地输出不符".into());
                    }
                    verified_row(kind, &report, &Heads::read(&target)?, &dir)?;
                    Ok(dir)
                };
                let _ = tx.send(job());
            })
            .map_err(|e| e.to_string())?;
        self.running = Some((owner.clone(), i, rx));
        self.message.clear();
        Ok(())
    }
    pub(super) fn show(&mut self, ui: &mut Ui, p: Option<&Project>, refresh: bool) {
        let Some((project, db)) = p.and_then(|p| Some((p, p.db.as_ref()?))) else {
            self.owner = None;
            self.rows = None;
            self.loading = None;
            ui.weak("本地分析需要先打开设计数据库。");
            return;
        };
        let key = Owner {
            db: db.clone(),
            expected: project.gds_sha256.clone(),
        };
        if self.owner.as_ref() != Some(&key) {
            self.owner = Some(key.clone());
            self.rows = None;
            self.loading = None;
            self.message.clear();
            self.loaded = None;
            self.roots = KINDS.map(|k| {
                let root = db.parent().unwrap_or(db);
                // The independent r4 proof can coexist with a stage proof.
                if k == Kind::Formal && root.join("formal-r4/manifest.json").is_file() {
                    root.join("formal-r4")
                } else {
                    root.join(k.cmd())
                }
            });
        }
        if let Some((job, i, rx)) = &self.running {
            let result = match rx.try_recv() {
                Ok(v) => Some(v),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err("本地分析线程退出".into())),
                _ => None,
            };
            if let Some(value) = result {
                if job == &key {
                    match value {
                        Ok(dir) => {
                            self.message = format!("结果已保存到 {}", dir.display());
                            self.roots[*i] = dir;
                            self.rows = None;
                            self.loaded = None;
                            self.loading = None;
                        }
                        Err(e) => self.message = format!("运行未完成。{e}"),
                    }
                }
                self.running = None;
            }
        }
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(data) => {
                    self.rows = Some(data);
                    self.loaded = Some(Instant::now());
                    self.loading = None
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.rows = None;
                    self.message = "本地读取线程退出".into();
                    self.loading = None;
                    self.loaded = Some(Instant::now())
                }
                _ => (),
            }
        }
        if self.loading.is_none()
            && (self.loaded.is_none()
                || refresh
                    && self
                        .loaded
                        .is_some_and(|t| t.elapsed() > Duration::from_secs(1)))
        {
            self.reload(&key);
        }
        if self.loading.is_some() || self.running.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(300))
        }
        ui.horizontal_wrapped(|ui| {
            let details = theme::tab(
                ui,
                self.open,
                if self.open {
                    "收起本地分析"
                } else {
                    "展开本地分析"
                },
            );
            if details.clicked() {
                self.open = !self.open;
            }
            let palette = theme::palette(ui);
            for (i, kind) in KINDS.iter().enumerate() {
                let row = self.rows.as_ref().map(|rows| &rows[i]);
                let running = self
                    .running
                    .as_ref()
                    .is_some_and(|(db, n, _)| db == &key && *n == i);
                let value = if running {
                    "正在运行"
                } else {
                    row.map_or("读取中", |r| r.short.as_str())
                };
                let color = if row.is_some_and(|r| r.warn) {
                    palette.warn
                } else if matches!(value, "未运行" | "读取中") {
                    palette.muted
                } else {
                    palette.text
                };
                let r = ui.colored_label(
                    color,
                    egui::RichText::new(format!("{}  {value}", kind.label())).small(),
                );
                if let Some(rich) = row {
                    r.on_hover_text(&rich.detail);
                }
                if i + 1 < KINDS.len() {
                    ui.separator();
                }
            }
            if self.running.is_some() {
                ui.spinner();
            }
        });
        if !self.open {
            return;
        }
        ui.weak("报告按版本摘要配对，独立于历史四项判定。选择本地 JSON 即运行，原报告保留。");
        for (i, k) in KINDS.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        self.running.is_none(),
                        egui::Button::new(format!("{} · 选择{}…", k.label(), k.input())),
                    )
                    .clicked()
                    && let Some(file) = rfd::FileDialog::new()
                        .set_title(format!("{} · 选择{}后立即运行", k.label(), k.input()))
                        .add_filter("JSON", &["json"])
                        .pick_file()
                    && let Err(e) = self.run(i, &key, file)
                {
                    self.message = e;
                }
                if let Some(row) = self.rows.as_ref().map(|r| &r[i]) {
                    ui.label(&row.detail);
                    if let Some(report) = &row.report
                        && ui
                            .small_button("复制路径")
                            .on_hover_text(report.display().to_string())
                            .clicked()
                    {
                        ui.ctx().copy_text(report.display().to_string());
                    }
                }
            });
        }
        if !self.message.is_empty() {
            ui.weak(&self.message);
        }
    }
}
