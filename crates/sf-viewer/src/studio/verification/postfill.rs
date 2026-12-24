//! Presentation of a derived STA report. Keep the sealed pre-fill result
//! separate so failed or missing extraction never inherits its verdict.
use super::*;
use crate::workspaces::data;

#[derive(Default)]
pub(crate) enum Postfill {
    #[default]
    Unfilled,
    Missing,
    Invalid(String),
    Checked {
        status: String,
        cap: u64,
        slew: u64,
        clamped: u64,
        delta_ff: f64,
    },
}

impl Postfill {
    pub fn applies(&self) -> bool {
        !matches!(self, Self::Unfilled)
    }
    pub fn passed(&self) -> bool {
        matches!(self, Self::Checked {status, ..} if status == "PASS")
    }
    pub fn label(&self) -> &str {
        match self {
            Self::Unfilled => "不适用",
            Self::Missing => "未提取",
            Self::Invalid(_) => "证据不符",
            Self::Checked { status, .. } => status,
        }
    }
    pub fn show(&self, ui: &mut Ui) {
        let warn = ui.visuals().warn_fg_color;
        match self {
            Self::Unfilled => {}
            Self::Missing => {
                ui.colored_label(
                    warn,
                    "未找到填充后 STA。请在自动修复页执行「填充后提取与 STA」。",
                );
            }
            Self::Invalid(reason) => {
                ui.colored_label(warn, format!("填充后 STA 无法核对。{reason}"));
            }
            Self::Checked {
                status,
                cap,
                slew,
                clamped,
                delta_ff,
            } => {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("填充后 STA  {status}"));
                    ui.label(format!("附加电容 {delta_ff:.2} fF"));
                    ui.label(format!(
                        "负载超限 {cap}    转换超限 {slew}    查表越界 {clamped}"
                    ));
                });
            }
        }
    }

    pub(super) fn read(
        db: &Path,
        before: &Value,
        sta_head: &Value,
        build: &Value,
        spef: &Value,
    ) -> Result<Self, String> {
        let dir = db.parent().ok_or("缺少试验目录")?.join("postfill");
        match dir.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::Missing),
            Ok(m) if m.is_dir() && !linked(&m) => (),
            _ => return Err("填充后报告目录无效".into()),
        }
        let binding = &before["binding"];
        let project = db.join("r0/inputs/project.json");
        let design = data::Inputs::load(&project, true)?;
        if binding["project_sha256"] != design.sha
            || binding["sdc_sha256"] != design.project["timing"]["sdc_sha256"]
            || binding["library_sha256"] != design.project["timing"]["library_sha256"]
        {
            return Err("STA 输入与原始工程不符".into());
        }
        for (file, key, limit) in [
            ("r0/constraints.sdc", "sdc_sha256", 1),
            ("r0/timing-library.json", "library_sha256", 32),
        ] {
            pinned(&db.join(file), &binding[key], limit)?;
        }
        let library = design.project["library"].as_str().ok_or("缺少标准单元库")?;
        pinned(
            &design.root.join(library),
            &design.project["sha256"][library],
            512,
        )?;
        let derived = data::Postfill::load(db, &design, before, sta_head, build, spef)?
            .ok_or("提取结果已移动")?;
        let t = &derived.timing;
        let count = |k: &str| t[k].as_u64().ok_or("缺少电气统计");
        Ok(Self::Checked {
            status: t["status"].as_str().ok_or("缺少填充后时序结论")?.to_owned(),
            cap: count("max_cap_violations")?,
            slew: count("max_slew_violations")?,
            clamped: count("clamped_lookups")?,
            delta_ff: derived.delta_ff,
        })
    }

    // Used on the closure worker thread only. Reuse the verification manager's
    // database and file checks instead of trusting a saved feedback summary.
    pub fn review(db: &Path, row: &Value, direct: bool) -> Self {
        if !direct && (row["filled"] != true || row["checks"]["sta"]["status"] == "NOT_RUN") {
            return Self::Unfilled;
        }
        Self::bound(db, row, direct).unwrap_or_else(Self::Invalid)
    }

    fn bound(db: &Path, row: &Value, direct: bool) -> Result<Self, String> {
        let current = catalog::verified(db)?.ok_or("未绑定验证版本")?;
        let rec = parse(&current.dir.join("result.json"), None)?.ok_or("缺少检查报告")?;
        let (head, run, checked, pre) = if direct {
            let b = &row["binding"];
            let path = db
                .parent()
                .ok_or("缺少试验目录")?
                .join("postfill/manifest.json");
            let saved: Value =
                serde_json::from_slice(&bytes(&path, 1)?).map_err(|_| "提取清单损坏")?;
            if saved != *row {
                return Err("填充后清单与命令返回不符".into());
            }
            (
                &b["verify_head"],
                &b["run_id"],
                &b["checked_sha256"],
                &row["pre"]["status"],
            )
        } else {
            (
                &row["db_head"],
                &row["run_id"],
                &row["checked_sha256"],
                &row["checks"]["sta"]["status"],
            )
        };
        if head != &current.head
            || run != rec.id()
            || checked.as_str() != rec.layout()
            || pre.as_str() != rec.sta.as_deref()
            || !rec.post.applies()
        {
            return Err("反馈与受检版本不一致".into());
        }
        Ok(rec.post)
    }
}
