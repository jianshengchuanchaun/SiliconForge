//! The side panel and the full-page conversation share the same planner,
//! connections and one-shot approval UI as the existing task form.
use super::super::{Automation, LABELS};
use super::{Ordering, PHASES, Preview, Value, history};
use std::path::Path;

impl Automation {
    pub(crate) fn chat_discard_preview(&mut self) {
        self.hub.preview = None;
    }

    pub(crate) fn chat_uncheck_ballot(&mut self) {
        self.hub.uncheck_ballot();
    }

    pub(crate) fn chat_tab_epoch(&self) -> u64 {
        self.hub.tab_epoch
    }

    pub(crate) fn chat_rebind(&mut self, owner: Option<&crate::recent::Project>) {
        // An unsubmitted preview owns the one-shot ballot and cloned endpoints.
        // Rotate the text editor ID too, so undo cannot restore another project's draft.
        let hub = &mut self.hub;
        hub.preview = None;
        hub.project_pin = owner.and_then(|p| p.project_sha256.clone());
        hub.snapshot_head = owner.and_then(|p| p.snapshot_head.clone());
        hub.form_epoch = hub.form_epoch.wrapping_add(1);
        hub.text.clear();
        hub.error = None;
        hub.fault = None;
        hub.trusted = None;
    }

    pub(crate) fn chat_tab(&mut self, tab: usize) {
        // Conversation shortcuts are connections / task / history, while
        // the existing task form starts with the task tab.
        if let Some(&index) = [1, 0, 2].get(tab) {
            self.hub.select_tab(index);
        }
    }

    pub(crate) fn chat_model(&self) -> Option<sf_ai::connection::Endpoint> {
        self.hub.links.chat_model()
    }

    pub(crate) fn chat_generation(&self) -> u64 {
        self.hub.links.generation()
    }

    pub(crate) fn chat_plan(
        &mut self,
        project: Option<&Path>,
        text: &str,
    ) -> Result<String, String> {
        if self.busy() {
            return Err("请等待当前任务或连接操作完成，再生成新计划。".into());
        }
        // Never transfer even a checked remote ballot from an older preview.
        self.chat_discard_preview();
        let project = project.ok_or("请先选择当前 RTL 工程，再生成计划。")?;
        let preview = self.hub.prepare(Some(project), &self.parent, Some(text))?;
        let message = preview_message(&preview);
        self.hub.text.clone_from(&preview.task.text);
        self.hub.preview = Some(preview);
        self.hub.error = None;
        self.chat_tab(1);
        Ok(message)
    }

    pub(crate) fn chat_pause_for(
        &mut self,
        project: Option<&Path>,
        db: Option<&Path>,
    ) -> Result<String, String> {
        const OTHER: &str = "运行中的任务不属于当前工程或设计库，请在运行记录中核对。";
        if self.hub.run.rx.is_some() {
            if !self.hub.run.belongs_to(project, db) {
                return Err(OTHER.into());
            }
            if self.hub.run.control.load(Ordering::Acquire) == 2 {
                return Err("已请求停止后续任务，无法再暂停。".into());
            }
            self.hub.pause();
            return Ok("已请求在下一阶段边界暂停。可在运行记录中继续执行。".into());
        }
        if let Some(job) = self.job.as_mut().filter(|j| j.worker.is_some()) {
            if !job.belongs_to(project, db) {
                return Err(OTHER.into());
            }
            job.automatic = false;
            return Ok("本地流程将在本阶段结束后暂停。".into());
        }
        Err("当前没有可暂停的流程。".into())
    }

    pub(crate) fn chat_status_for(&self, project: Option<&Path>, db: Option<&Path>) -> String {
        let hub = &self.hub;
        let controller = if hub.links.codex().is_some() {
            "Codex 主控"
        } else {
            "原生主控"
        };
        if hub.links.busy() {
            return "正在处理模型连接，请稍候。".into();
        }
        let bound = hub.run.belongs_to(project, db);
        let job = self.job.as_ref().filter(|j| j.belongs_to(project, db));
        if (hub.run.rx.is_some() && !bound)
            || (job.is_none() && self.job.as_ref().is_some_and(|j| j.worker.is_some()))
        {
            return "另一工程或设计库有任务运行，请在运行记录中核对。".into();
        }
        if hub.run.rx.is_some() {
            let state = match hub.run.control.load(Ordering::Acquire) {
                0 => "运行中",
                1 => "已请求暂停",
                _ => "已请求停止",
            };
            let step = hub
                .run
                .events
                .last()
                .map(|e| {
                    let label = history::stage_label(e["stage"].as_str().unwrap_or("—"));
                    format!("{label} · {}", history::short(&e["state"]))
                })
                .unwrap_or_else(|| "等待首个阶段回执".into());
            return format!("{controller} · {state}\n{step}");
        }
        let mut lines = Vec::new();
        if let Some(job) = job {
            let stage = LABELS.get(job.count()).unwrap_or(&"结束");
            if job.worker.is_some() {
                let mode = if job.automatic {
                    "本地自动"
                } else {
                    "本阶段后暂停"
                };
                return format!(
                    "本地流程 · {mode}\n正在执行{stage}，已完成 {} 个阶段。",
                    job.count()
                );
            }
            let state = if job.error.is_some() {
                format!("{stage}失败")
            } else if job.count() == job.total() {
                "已结束".into()
            } else {
                "等待继续".into()
            };
            lines.push(format!(
                "本地流程 · {state} · 已完成 {} 个阶段",
                job.count()
            ));
        }
        if bound && let Some(result) = &hub.run.result {
            lines.push(match result {
                Ok(receipt) => format!("当前工程的上一轮 Agent 任务\n{}", receipt_summary(receipt)),
                Err(_) => "上一轮任务没有完成，请到运行记录查看原因。".into(),
            });
        }
        let pending = if hub.preview.as_ref().is_some_and(|p| {
            let input = if p.task.reference.is_some() {
                db
            } else {
                project
            };
            input == Some(p.task.input.as_path()) && p.generation == hub.links.generation()
        }) {
            "任务编排中有未提交的计划"
        } else {
            "当前没有 Agent 流程运行"
        };
        lines.push(format!("{controller} · {pending}"));
        lines.join("\n")
    }

    pub(crate) fn chat_history(&self, db: Option<&Path>) -> String {
        let Some(db) = db else {
            return "当前工程尚未关联设计库。".into();
        };
        match history::read_log(db) {
            Some((receipt, _))
                if self
                    .hub
                    .snapshot_head
                    .as_deref()
                    .is_some_and(|head| receipt["db_head"] != head) =>
            {
                "运行记录与当前工程快照的修订不一致。".into()
            }
            Some((receipt, _)) => format!("当前工程的历史任务\n{}", receipt_summary(&receipt)),
            None => "没有找到与当前设计库版本匹配的执行记录。".into(),
        }
    }
}

fn preview_message(preview: &Preview) -> String {
    let plan = &preview.plan;
    let mut stages = Vec::new();
    for (stage, name) in PHASES {
        stages.push(if stage == "sta" && plan.target == "all" {
            "STA（按工程配置）"
        } else {
            name
        });
        if plan.target == stage {
            break;
        }
    }
    let mut parts = vec![stages.join(" → ")];
    if let Some(kind) = &plan.repair {
        parts.push(format!("仅在副本上演练并修复 {kind}"));
    }
    if plan.verify {
        parts.push(format!("联合验证 · {} 周期", plan.cycles));
    }
    if plan.physical {
        parts.push("DRC、LVS、ERC 需要单独授权。".into());
    }
    let controller = if preview.task.codex.is_some() {
        "Codex 主控"
    } else {
        "原生主控"
    };
    parts.push(format!(
        "{controller} · 计划已生成，尚未执行。请在任务编排中核对并确认。"
    ));
    parts.join("\n")
}

fn receipt_summary(receipt: &Value) -> String {
    let short = history::short;
    let controller = match receipt["controller"].as_str() {
        Some("codex-app-server") => "Codex 主控",
        Some("native") => "原生主控",
        _ => "主控未知",
    };
    let stage = receipt["revision"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .and_then(|n| LABELS.get(n))
        .copied()
        .unwrap_or("阶段未知");
    let mut lines = vec![format!(
        "{controller} · r{} · {stage} · {}",
        receipt["revision"],
        short(&receipt["status"])
    )];
    if let Some(n) = receipt["model_turns"].as_u64().filter(|&n| n > 0) {
        lines.push(format!("本机决策 {n} 次"));
    }
    lines.push(format!(
        "STA {} · 逻辑 {} · 物理检查 {}",
        short(&receipt["timing"]),
        short(&receipt["suite"]["logic"]),
        short(&receipt["physical"])
    ));
    lines.push("以上为任务结束时的记录，最新结果请查看验证管理器。".into());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::{Job, Worker, runner};
    use serde_json::json;
    use std::{fs, sync::mpsc, time::Instant};

    #[test]
    fn chat_requires_an_explicit_project_and_rejects_stale_repair_inputs() {
        let mut agent = Automation {
            sample: Some("example.json".into()),
            ..Default::default()
        };
        agent.hub.fault = Some("another-db".into());
        agent.hub.trusted = Some("another-reference".into());
        let project = Some(Path::new("active.json"));
        assert!(agent.chat_plan(None, "运行综合").is_err());
        assert!(
            agent
                .chat_plan(project, "对照可信库修复")
                .unwrap_err()
                .contains("任务编排")
        );
        assert!(
            agent
                .chat_plan(project, "使用 Codex 进行综合")
                .unwrap_err()
                .contains("Codex")
        );
        assert!(agent.chat_plan(project, "布局后删除文件").is_err());
        assert!(agent.hub.preview.is_none());
        assert!(agent.hub.text.is_empty());
        assert!(agent.job.is_none() && !agent.busy());
        assert!(agent.chat_pause_for(project, None).is_err());
    }

    #[test]
    fn chat_status_and_pause_follow_live_stages_only() {
        let mut agent = Automation::default();
        let project = Some(Path::new("example.json"));
        let source = Some(Path::new("original-db"));
        let other = Some(Path::new("other.json"));
        let unrelated = Some(Path::new("another-db"));
        let (_tx, rx) = mpsc::channel();
        agent.hub.run.project = project.map(Path::to_owned);
        agent.hub.run.source_db = source.map(Path::to_owned);
        agent.hub.run.rx = Some(rx);
        agent
            .hub
            .run
            .events
            .push(json!({"stage":"route", "state":"START"}));
        assert!(agent.chat_status_for(project, source).contains("布线"));
        assert!(agent.chat_plan(None, "综合").is_err());
        for (p, db) in [
            (None, None),
            (other, None),
            (other, source),
            (project, unrelated),
        ] {
            assert!(!agent.chat_status_for(p, db).contains("布线"));
            assert!(agent.chat_pause_for(p, db).is_err());
        }
        assert_eq!(agent.hub.run.control.load(Ordering::Acquire), 0);
        assert!(agent.chat_pause_for(project, source).is_ok());
        assert!(
            agent
                .chat_status_for(project, source)
                .contains("已请求暂停")
        );
        assert_eq!(agent.hub.run.control.load(Ordering::Acquire), 1);
        agent.stop();
        assert!(agent.chat_pause_for(project, source).is_err());
        assert_eq!(agent.hub.run.control.load(Ordering::Acquire), 2);
        agent.hub.run.rx = None;
        let (_tx, rx) = mpsc::channel();
        let mut job = Job::new("example.json".into(), source, Path::new("output"));
        job.worker = Some(Worker {
            started: Instant::now(),
            result: rx,
        });
        job.automatic = true;
        let output_db = job.db.clone();
        agent.job = Some(job);
        for (p, db) in [
            (None, None),
            (other, None),
            (other, source),
            (project, unrelated),
        ] {
            assert!(!agent.chat_status_for(p, db).contains("本地自动"));
            assert!(agent.chat_pause_for(p, db).is_err());
        }
        assert!(agent.job.as_ref().unwrap().automatic);
        assert!(
            agent
                .chat_status_for(None, Some(&output_db))
                .contains("本地自动")
        );
        assert!(agent.chat_pause_for(project, source).is_ok());
        assert!(
            agent
                .chat_status_for(project, source)
                .contains("本阶段后暂停")
        );
        assert!(!agent.job.as_ref().unwrap().automatic);
    }

    fn checked_preview() -> Automation {
        let mut agent = Automation::default();
        let text = "只跑到布局";
        agent.hub.text = text.into();
        agent.hub.preview = Some(Preview {
            task: sf_agent::control::Task {
                cli: "unused".into(),
                input: "one.json".into(),
                out: "new".into(),
                text: text.into(),
                codex: None,
                qwen: None,
                local_decisions: false,
                api: None,
                allow_remote_ballot: true,
                reference: None,
            },
            pin: "fixture".into(),
            plan: sf_agent::intent::parse(text).unwrap(),
            generation: agent.chat_generation(),
        });
        agent
    }

    impl Automation {
        pub(crate) fn with_checked_preview() -> Self {
            checked_preview()
        }
        pub(crate) fn test_preview_ballot(&self) -> Option<bool> {
            self.hub
                .preview
                .as_ref()
                .map(|p| p.task.allow_remote_ballot)
        }
    }

    #[test]
    fn workflow_boundary_tab_roundtrip_never_revives_a_checked_ballot() {
        let mut agent = checked_preview();
        let epoch = agent.chat_tab_epoch();
        agent.chat_tab(1);
        agent.chat_tab(usize::MAX);
        assert_eq!(agent.chat_tab_epoch(), epoch);
        assert!(agent.hub.preview.as_ref().unwrap().task.allow_remote_ballot);
        agent.chat_tab(0);
        assert_eq!(agent.hub.tab, 1);
        assert!(!agent.hub.preview.as_ref().unwrap().task.allow_remote_ballot);
        agent.hub.select_tab(0);
        assert_eq!(agent.chat_tab_epoch(), epoch + 2);
        assert_eq!(agent.hub.text, "只跑到布局");
        assert!(!agent.hub.preview.as_ref().unwrap().task.allow_remote_ballot);
        agent.hub.preview.as_mut().unwrap().task.allow_remote_ballot = true;
        agent.hub.select_tab(2);
        agent.chat_tab(1);
        assert_eq!(agent.chat_tab_epoch(), epoch + 4);
        assert!(!agent.hub.preview.as_ref().unwrap().task.allow_remote_ballot);
    }

    #[test]
    fn workflow_boundary_discard_preview_keeps_text_and_previous_receipt() {
        let mut agent = checked_preview();
        let project = Some(Path::new("one.json"));
        agent.hub.run.project = project.map(Path::to_owned);
        agent.hub.run.result = Some(Ok(json!({"status":"LOCAL_COMPLETE","revision":2})));
        assert!(agent.chat_status_for(project, None).contains("未提交"));
        agent.chat_discard_preview();
        assert_eq!(agent.hub.text, "只跑到布局");
        assert!(agent.hub.preview.is_none());
        let status = agent.chat_status_for(project, None);
        assert!(status.contains("LOCAL_COMPLETE") && !status.contains("未提交"));
    }

    #[test]
    fn workflow_boundary_uncheck_does_not_pause_or_stop_a_submitted_task() {
        let mut agent = checked_preview();
        let (_tx, rx) = mpsc::channel();
        agent.hub.run.rx = Some(rx);
        let epoch = agent.chat_tab_epoch();
        agent.chat_uncheck_ballot();
        let preview = agent.hub.preview.as_ref().unwrap();
        assert_eq!(preview.pin, "fixture");
        assert!(!preview.task.allow_remote_ballot);
        assert_eq!(agent.chat_tab_epoch(), epoch);
        agent.chat_discard_preview();
        agent.chat_tab(2);
        assert!(agent.hub.run.rx.is_some());
        assert_eq!(agent.hub.run.control.load(Ordering::Acquire), 0);
    }

    #[test]
    fn chat_rebind_drops_authority_and_keeps_matching_history() {
        let mut agent = checked_preview();
        let project = Some(Path::new("one.json"));
        let other = Some(Path::new("two.json"));
        let db = Some(Path::new("out/db"));
        let repaired = Some(Path::new("out/repair"));
        agent.hub.error = Some("previous project".into());
        agent.hub.fault = Some("old-db".into());
        agent.hub.trusted = Some("old-reference".into());
        agent.hub.run.project = project.map(Path::to_owned);
        agent.hub.run.primary = "out/db".into();
        agent.hub.run.repaired = repaired.map(Path::to_owned);
        agent.hub.run.result = Some(Ok(json!({"status":"LOCAL_COMPLETE","revision":2})));
        agent.job = Some(Job::new("one.json".into(), None, Path::new("output")));
        assert!(agent.chat_status_for(project, None).contains("未提交"));
        assert!(!agent.chat_status_for(other, None).contains("未提交"));
        let epoch = agent.hub.form_epoch;
        agent.chat_rebind(None);
        assert_ne!(agent.hub.form_epoch, epoch);
        assert!(agent.hub.preview.is_none() && agent.hub.text.is_empty());
        assert!(agent.hub.fault.is_none() && agent.hub.trusted.is_none());
        assert!(agent.hub.error.is_none());
        for (p, d) in [
            (None, None),
            (other, None),
            (other, db),
            (project, Some(Path::new("other-db"))),
        ] {
            let status = agent.chat_status_for(p, d);
            assert!(!status.contains("LOCAL_COMPLETE") && !status.contains("本地流程"));
        }
        assert!(agent.chat_status_for(project, None).contains("本地流程"));
        for (p, d) in [(project, None), (None, db), (project, repaired)] {
            let status = agent.chat_status_for(p, d);
            assert!(status.contains("LOCAL_COMPLETE") && !status.contains("未提交"));
        }
    }

    #[test]
    fn chat_reference_repair_requires_the_actual_database() {
        let mut agent = Automation::default();
        let source = Some(Path::new("fault-db"));
        let (_tx, rx) = mpsc::channel();
        agent.hub.run.source_db = source.map(Path::to_owned);
        agent.hub.run.primary = "repaired-db".into();
        agent.hub.run.rx = Some(rx);
        assert!(agent.chat_pause_for(None, None).is_err());
        assert!(
            agent
                .chat_pause_for(None, Some(Path::new("unrelated-db")))
                .is_err()
        );
        assert_eq!(agent.hub.run.control.load(Ordering::Acquire), 0);
        agent.chat_rebind(None);
        assert!(agent.chat_pause_for(None, source).is_ok());
        assert_eq!(agent.hub.run.control.load(Ordering::Acquire), 1);
    }

    #[test]
    fn chat_history_requires_a_matching_revision() {
        let root = runner::unique(&std::env::temp_dir());
        fs::create_dir(&root).unwrap();
        let db = root.join("db");
        fs::create_dir_all(db.join("r1")).unwrap();
        let revision = db.join("r1/manifest.json");
        fs::write(&revision, b"{}").unwrap();
        let report = json!({
            "schema":"siliconforge.agent-run.v1","revision":1,"db_head":sf_core::sha256::digest(b"{}"),
            "controller":"native","status":"LOCAL_COMPLETE","release_allowed":false,"physical":"NOT_RUN",
        });
        fs::write(root.join("agent-run.json"), report.to_string()).unwrap();
        fs::write(root.join("events.jsonl"), "").unwrap();
        let mut agent = Automation::default();
        let history = agent.chat_history(Some(&db));
        assert!(history.contains("原生主控 · r1 · 逻辑综合 · LOCAL_COMPLETE"));
        assert!(history.contains("物理检查 NOT_RUN"));
        agent.hub.snapshot_head = Some("0".repeat(64));
        assert!(!agent.chat_history(Some(&db)).contains("LOCAL_COMPLETE"));
        agent.hub.snapshot_head = Some(sf_core::sha256::digest(b"{}"));
        assert!(agent.chat_history(Some(&db)).contains("LOCAL_COMPLETE"));
        fs::write(&revision, b"changed").unwrap();
        assert!(!agent.chat_history(Some(&db)).contains("LOCAL_COMPLETE"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "requires a sibling siliconforge CLI"]
    fn chat_plan_is_a_bound_preview_without_output_or_approval() {
        let project =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/counter/project.json");
        let mut agent = Automation::default();
        agent.chat_tab(0);
        assert_eq!(agent.hub.tab, 1);
        let msg = agent
            .chat_plan(Some(&project), "从 RTL 到 GDS，联合验证 32 周期并运行 DRC")
            .unwrap();
        assert!(msg.contains("联合验证 · 32 周期") && msg.contains("单独授权"));
        let preview = agent.hub.preview.as_mut().unwrap();
        assert_eq!(preview.task.input, project);
        assert_eq!(preview.pin, preview.task.pin().unwrap());
        assert!(!preview.task.out.exists() && !preview.task.allow_remote_ballot);
        preview.task.allow_remote_ballot = true;
        assert_eq!(agent.hub.tab, 0);
        assert!(!agent.busy() && agent.job.is_none());
        let next = agent.chat_plan(Some(&project), "只跑到布局").unwrap();
        assert!(next.contains("综合 → 布局") && !next.contains("布线"));
        assert!(!agent.hub.preview.as_ref().unwrap().task.allow_remote_ballot);
        agent.chat_tab(2);
        assert_eq!(agent.hub.tab, 2);
        let expected = agent.hub.preview.as_ref().unwrap().pin.clone();
        agent.hub.project_pin = Some("0".repeat(64));
        assert!(
            agent
                .chat_plan(Some(&project), "只跑到布局")
                .unwrap_err()
                .contains("快照")
        );
        assert!(agent.hub.preview.is_none());
        agent.hub.project_pin = Some(expected);
        agent.chat_plan(Some(&project), "只跑到布局").unwrap();
        assert!(!agent.hub.preview.as_ref().unwrap().task.out.exists());
        eprintln!("rejected mismatched project pin before preview");
    }
}
