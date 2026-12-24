//! Design iteration. A local timing search has no access to a verification adapter.
use super::verification::Postfill;
use super::*;
use crate::pdk;
use egui::{RichText, Ui};
use serde_json::Value;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

type Reply = Result<(Value, Review), String>;

#[derive(Default)]
struct Review {
    baseline: Postfill,
    candidate: Postfill,
}

impl Review {
    fn read(kind: Job, db: &Path, other: Option<&Path>, out: &Path, v: &Value) -> Self {
        if kind == Job::Postfill {
            return Self {
                baseline: Postfill::review(db, v, true),
                ..Default::default()
            };
        }
        let candidate = if v["candidate"].is_object() {
            let trial = out.join("trial-1/db");
            Postfill::review(other.unwrap_or(&trial), &v["candidate"], false)
        } else {
            Postfill::default()
        };
        Self {
            baseline: Postfill::review(db, &v["baseline"], false),
            candidate,
        }
    }

    // Feedback may contain a positive judgment on r5 alone. Show its scope
    // without granting a pass for a different, filled implementation.
    fn status<'a>(&self, v: &'a Value) -> &'a str {
        let raw = v["status"].as_str().unwrap_or("REVIEW");
        let target = if v["candidate"].is_object() {
            &self.candidate
        } else {
            &self.baseline
        };
        if target.applies() && !target.passed() && matches!(raw, "CHECKS_PASSED" | "IMPROVED") {
            "REVIEW"
        } else {
            raw
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    Inspect,
    Tune,
    TunePostfill,
    Postfill,
    Compare,
    Repair,
    Auto,
}
impl Job {
    fn local_search(self) -> bool {
        matches!(self, Self::Tune | Self::TunePostfill)
    }
    fn external(self) -> bool {
        matches!(self, Self::Repair | Self::Auto)
    }
    fn title(self) -> &'static str {
        match self {
            Self::Inspect => "核对验证报告",
            Self::Tune => "填充前时序搜索",
            Self::TunePostfill => "按填充后时序搜索",
            Self::Postfill => "填充后提取与 STA",
            Self::Compare => "对比两轮验证",
            Self::Repair => "按修复计划复验",
            Self::Auto => "时序优化并复验",
        }
    }
}
struct Pending {
    rx: mpsc::Receiver<Reply>,
    time: Instant,
    kind: Job,
}
#[derive(Default)]
pub(super) struct Closure {
    owner: Option<PathBuf>,
    budget: usize,
    directory: Option<PathBuf>,
    plan: Option<PathBuf>,
    adapter: Option<(PathBuf, String)>,
    confirm: bool,
    error: String,
    task: Option<Pending>,
    result: Option<Value>,
    review: Review,
    output: Option<PathBuf>,
}
fn trial(db: &Path) -> Result<&Path, String> {
    if db.file_name().is_some_and(|n| n == "db")
        && db.join("r0/manifest.json").is_file()
        && catalog::verified(db)?.is_some()
    {
        return db.parent().ok_or("缺少运行目录".into());
    }
    Err("请选择已写入物理检查结果的 trial/db，或先进行本地时序搜索。".into())
}
fn check_result(v: &Value, kind: Job) -> Result<(), String> {
    if v["release_allowed"] != false
        || v["schema"]
            != if kind.local_search() {
                "siliconforge.timing-tuning.v1"
            } else if kind == Job::Postfill {
                "siliconforge.postfill.v1"
            } else {
                "siliconforge.verification-feedback.v1"
            }
        || (kind == Job::Postfill
            && (v["estimated"] != true
                || v["binding"]["stage"] != "post_fill_estimate"
                || !v["post"]["status"].is_string()))
        || (kind == Job::TunePostfill && v["scope"] != "post_fill_driven_search")
        || (!kind.local_search() && (v["waivers_applied"] != 0 || v["human_approval"] != "PENDING"))
    {
        return Err("反馈格式无效或包含发布授权。".into());
    }
    Ok(())
}
impl Closure {
    pub(super) fn busy(&self) -> bool {
        self.task.is_some()
    }
    pub(super) fn poll(&mut self, ctx: &Context) {
        let Some(job) = self.task.as_ref() else {
            return;
        };
        let result = match job.rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(300));
                return;
            }
            Err(_) => Err("执行线程已退出。请核对本轮输出。".into()),
        };
        self.task = None;
        match result {
            Ok((v, review)) => {
                self.result = Some(v);
                self.review = review;
            }
            Err(e) => self.error = e,
        }
        ctx.request_repaint();
    }
    fn run(&mut self, kind: Job, db: &Path, comparison: Option<PathBuf>) -> Result<(), String> {
        if self.busy() {
            return Err("已有任务运行中。".into());
        }
        if kind.external() && !std::mem::take(&mut self.confirm) {
            return Err("请明确授权本次复验。".into());
        }
        let mut cmd = pdk::cli()?;
        let parent = if kind == Job::Postfill {
            trial(db)?.to_owned()
        } else {
            self.directory.clone().ok_or("请选择输出目录")?
        };
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        let mut out = parent.join(format!("sf-eco-{}-{stamp}", std::process::id()));
        let budget = self.budget.clamp(1, 8).to_string();
        let source = std::fs::canonicalize(db).map_err(|e| e.to_string())?;
        if std::fs::canonicalize(&parent)
            .map_err(|e| e.to_string())?
            .ancestors()
            .any(|p| p == source || p.join("r0/manifest.json").is_file())
        {
            return Err("输出不能写入原有数据库。".into());
        }
        match kind {
            Job::Postfill => {
                out = parent.join("postfill");
                if out.try_exists().map_err(|e| e.to_string())? {
                    return Err("已有 postfill 目录，请在时序分析中核对结果。".into());
                }
                cmd.args(["db", "postfill"]).arg(db).arg(&out);
            }
            Job::Tune | Job::TunePostfill => {
                if kind == Job::TunePostfill && !filled_db(db) {
                    return Err("请选择已填充且包含时序和物理检查回执的数据库。".into());
                }
                let operation = if kind == Job::TunePostfill {
                    "tune-postfill"
                } else {
                    "tune-timing"
                };
                cmd.args(["db", operation]).arg(db).arg(&out).arg(budget);
            }
            Job::Inspect | Job::Compare => {
                out.set_extension("json");
                cmd.arg("feedback")
                    .arg(if kind == Job::Inspect {
                        "inspect"
                    } else {
                        "compare"
                    })
                    .arg(trial(db)?);
                if let Some(path) = &comparison {
                    cmd.arg(trial(path)?);
                }
                cmd.arg(&out);
                if let Some(plan) = &self.plan {
                    cmd.arg("--plan").arg(plan);
                }
            }
            Job::Auto | Job::Repair => {
                let (driver, hash) = self.adapter.as_ref().ok_or("未选择可信适配器")?;
                cmd.arg("feedback")
                    .arg(if kind == Job::Auto { "auto" } else { "repair" })
                    .arg(trial(db)?);
                if kind == Job::Repair {
                    cmd.arg(self.plan.as_deref().ok_or("缺少修复计划")?)
                        .arg(&out);
                } else {
                    cmd.arg(&out).arg(budget);
                }
                cmd.arg(driver).arg(hash).arg("--authorize-verify");
            }
        }
        let db = db.to_path_buf();
        let output = out.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("studio-eco".into())
            .spawn(move || {
                let result = pdk::invoke(&mut cmd).and_then(|v| {
                    check_result(&v, kind)?;
                    let review = Review::read(kind, &db, comparison.as_deref(), &output, &v);
                    Ok((v, review))
                });
                let _ = tx.send(result);
            })
            .map_err(|e| e.to_string())?;
        self.result = None;
        self.error.clear();
        self.output = Some(out);
        self.task = Some(Pending {
            rx,
            time: Instant::now(),
            kind,
        });
        Ok(())
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        project: Option<&Project>,
        blocked: bool,
    ) -> Option<Command> {
        let mut cmd = None;
        ui.heading("自动修复与时序收敛");
        ui.weak("使用独立副本。保持原始 RTL、单元库、SDC 和时序库，逐工况核对退化。");
        let db = project.and_then(|p| p.db.as_deref());
        if self.owner.as_deref() != db && !self.busy() {
            *self = Self {
                owner: db.map(Path::to_owned),
                directory: self.directory.take(),
                budget: 3,
                ..Default::default()
            };
        }
        ui.add_space(8.);
        let Some(db) = db else {
            ui.label("请从工作台选择已实现的工程，或打开 r5 / r6 数据库。");
            if ui.button("打开数据库").clicked() {
                cmd = Some(Command::BrowseDb);
            }
            if ui.button("进入运行流程").clicked() {
                cmd = Some(Command::Launch(Tool::Flow));
            }
            return cmd;
        };
        ui.label(format!("基准    {}", db.display()));
        let verified = trial(db).is_ok();
        let timed = db.join("r5/timing.json").is_file();
        let idle = !blocked && !self.busy();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(idle, egui::Button::new("选择输出目录…"))
                .clicked()
                && let Some(dir) = rfd::FileDialog::new().pick_folder()
            {
                self.directory = Some(dir);
                self.confirm = false;
            }
            if let Some(d) = &self.directory {
                ui.label(d.display().to_string());
            } else {
                ui.weak("每轮自动新建独立文件或目录");
            }
        });
        let mut start = None;
        ui.add_space(8.);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.strong("01    检查反馈与本地搜索");
            ui.horizontal_wrapped(|ui| {
                ui.label("最多候选数");
                ui.add_enabled(idle, egui::DragValue::new(&mut self.budget).range(1..=8));
                for (k, allowed) in [
                    (Job::Inspect, verified),
                    (Job::Tune, timed),
                    (Job::TunePostfill, verified && filled_db(db)),
                    (Job::Postfill, verified && timed && db.join("r6/fill-report.json").is_file()),
                    (Job::Compare, verified),
                ] {
                    if ui
                        .add_enabled(
                            idle && allowed && (k == Job::Postfill || self.directory.is_some()),
                            egui::Button::new(k.title()),
                        )
                        .clicked()
                    {
                        if k == Job::Compare {
                            if let Some(db) = rfd::FileDialog::new()
                                .set_title("选择复验轮次的 db 文件夹")
                                .pick_folder()
                            {
                                start = Some((k, Some(db)));
                            }
                        } else {
                            start = Some((k, None));
                        }
                    }
                }
            });
            ui.weak("本地搜索会重新综合、布局布线并估算 STA。按填充后时序选择的候选仍需重新填充、物理复验和提取。");
            if verified && timed {
                ui.weak("填充后提取读取受检 GDS，在 db 同级 postfill 目录保存估算 SPEF 与各工况结果。原验证记录保持不变。");
            }
            if !verified {
                ui.weak("未发现完整物理检查记录，需在验证管理器中核对。");
            }
        });
        ui.add_space(6.);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.strong("02    自动修改副本并重新执行 DRC / LVS / ERC");
            ui.weak("物理检查已通过时可搜索时序候选。处理物理违规需加载与报错匹配的修复计划。");
            ui.add_enabled_ui(idle && verified, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.button("修复计划…").clicked()
                        && let Some(p) = rfd::FileDialog::new()
                            .add_filter("Plan", &["json"])
                            .pick_file()
                    {
                        self.plan = Some(p);
                        self.confirm = false;
                    }
                    if let Some(p) = &self.plan {
                        ui.label(p.display().to_string());
                        if ui.small_button("移除计划").clicked() {
                            self.plan = None;
                            self.confirm = false;
                        }
                    } else {
                        ui.weak("当前使用时序自动搜索");
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.button("可信适配器…").clicked()
                        && let Some(p) = rfd::FileDialog::new()
                            .add_filter("Trusted adapter", &["py"])
                            .pick_file()
                    {
                        self.confirm = false;
                        self.adapter = None;
                        if !p.is_symlink()
                            && p.is_file()
                            && p.metadata().is_ok_and(|m| m.len() <= 1 << 20)
                            && let Ok(raw) = fs::read(&p)
                        {
                            self.adapter = Some((p, sf_core::sha256::digest(&raw)));
                        } else {
                            self.error = "适配器须为不超过 1 MiB 的本地普通文件。".into();
                        }
                    }
                    if let Some((p, sha)) = &self.adapter {
                        ui.label(p.display().to_string());
                        ui.monospace(sha);
                    }
                });
                ui.checkbox(
                    &mut self.confirm,
                    "允许本轮执行所选 Python 适配器，向其配置的检查主机提交版图与网表",
                );
                let job = if self.plan.is_some() {
                    Job::Repair
                } else {
                    Job::Auto
                };
                if ui
                    .add_enabled(
                        self.directory.is_some() && self.confirm && self.adapter.is_some(),
                        egui::Button::new(job.title()),
                    )
                    .clicked()
                {
                    start = Some((job, None));
                }
            });
        });
        if let Some((job, path)) = start
            && let Err(e) = self.run(job, db, path)
        {
            self.error = e;
        }
        ui.add_space(6.);
        if let Some(t) = &self.task {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!(
                    "{}    {} s",
                    t.kind.title(),
                    t.time.elapsed().as_secs()
                ));
            });
        }
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        if let Some(out) = &self.output {
            ui.label(format!("本轮输出    {}", out.display()));
            if let Some(r) = &self.result {
                report(ui, r, &self.review);
                if r["accepted"] == true
                    && r["project"] == "best/project.json"
                    && ui.button("载入推荐工程副本").clicked()
                {
                    cmd = Some(Command::Project(out.join("best/project.json")));
                }
                if r["candidate"].is_object()
                    && trial(&out.join("trial-1/db")).is_ok()
                    && ui.button("检查本轮副本").clicked()
                {
                    cmd = Some(Command::OpenTrial(out.join("trial-1")));
                }
            }
        }
        if ui.button("返回验证管理器").clicked() {
            cmd = Some(Command::Launch(Tool::Verify));
        }
        cmd
    }
}
fn filled_db(db: &Path) -> bool {
    db.join("r6/fill-report.json").is_file() && db.join("r5/timing.json").is_file()
}

fn report_color(ui: &Ui, status: &str) -> egui::Color32 {
    if status == "CHECKS_PASSED" {
        crate::theme::color(ui, crate::ACCENT)
    } else {
        ui.visuals().warn_fg_color
    }
}

fn report(ui: &mut Ui, value: &Value, review: &Review) {
    let status = review.status(value);
    let color = report_color(ui, status);
    ui.label(
        RichText::new(format!(
            "{}{}    ·    等待人工复核",
            if value["scope"] == "post_fill_driven_search" {
                "填充后驱动搜索    "
            } else if value["scope"] == "pre_fill_timing_only" {
                "填充前 STA    "
            } else {
                ""
            },
            status
        ))
        .strong()
        .color(color),
    );
    if value["scope"] == "post_fill_driven_search" {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            "候选时序基于新布线的填充前估算。必须重新填充、执行 DRC / LVS / ERC 并复核填充后 STA。",
        );
    }
    if value["status"] != status {
        ui.label("原报告只支持阶段性结论，填充后时序仍需复核。");
    } else if let Some(reason) = value["reason"].as_str() {
        ui.label(reason);
    }
    if value["schema"] == "siliconforge.postfill.v1" {
        ui.label(format!(
            "填充前 STA    {}",
            value["pre"]["status"].as_str().unwrap_or("—")
        ));
        review.baseline.show(ui);
    }
    for (label, key, post) in [
        ("基准", "baseline", &review.baseline),
        ("候选", "candidate", &review.candidate),
    ] {
        let rec = &value[key];
        if let Some(checks) = rec["checks"].as_object() {
            ui.horizontal_wrapped(|ui| {
                ui.strong(label);
                for k in ["drc", "lvs", "erc", "sta"] {
                    if let Some(c) = checks.get(k) {
                        ui.label(format!(
                            "{}  {}  {}",
                            if k == "sta" {
                                "填充前 STA".to_string()
                            } else {
                                k.to_uppercase()
                            },
                            c["status"].as_str().unwrap_or("—"),
                            c["count"]
                                .as_u64()
                                .map(|n| n.to_string())
                                .unwrap_or_default()
                        ));
                    }
                }
            });
            post.show(ui);
            if let Some(issues) = rec["issues"].as_array() {
                for issue in issues {
                    if let Some(s) = issue["advice"].as_str() {
                        ui.label(s);
                    }
                }
            }
        }
    }
    if let Some(rows) = value["candidates"].as_array() {
        for (i, row) in rows.iter().enumerate() {
            ui.label(format!(
                "方案 {}   填充前 STA {}    {}",
                i + 1,
                row["status"].as_str().unwrap_or("—"),
                if row["accepted"] == true {
                    "满足改进条件"
                } else {
                    "未推荐"
                }
            ));
        }
    }
    if let Some(rows) = value["regressions"].as_array() {
        for row in rows.iter().take(10) {
            ui.label(format!(
                "{}    {} → {}",
                row["metric"].as_str().unwrap_or(""),
                row["before"],
                row["after"]
            ));
        }
    }
}

#[cfg(test)]
#[path = "closure_tests.rs"]
mod tests;
