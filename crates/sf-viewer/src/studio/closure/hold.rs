//! Review independently recomputed checks. Never take an upload or a stored summary as a verdict.
use super::*;

const PLAN: &str = "siliconforge.hold-plan.v1";
const LOOP: &str = "siliconforge.hold-loop.v1";
pub(super) fn is_report(v: &Value) -> bool {
    matches!(v["schema"].as_str(), Some(PLAN | LOOP))
}
pub(super) fn validate(v: &Value, plan: bool) -> Result<(), String> {
    if v["schema"] != if plan { PLAN } else { LOOP }
        || v["release_allowed"] != false
        || !v["target_ps"]
            .as_f64()
            .is_some_and(|ps| ps > 0. && ps <= 1000.)
        || !v["candidates"].as_array().is_some_and(|rows| {
            rows.len() == 3
                && rows
                    .iter()
                    .zip(["a", "b", "c"])
                    .all(|(r, id)| r["id"] == id)
        })
        || (!plan
            && (v["waivers_applied"] != 0
                || v["human_approval"] != "PENDING"
                || v["estimated"] != true
                || v["signoff"] != false))
    {
        return Err("Hold 方案与复验证据不完整。".into());
    }
    if !plan && v["policy"] == "mcmm-eco-v1" {
        portfolio::validate(v)?;
    }
    if !plan && let Some(id) = v["recommended"].as_str() {
        let ok = v["candidates"].as_array().unwrap().iter().any(|r| {
            r["id"] == id
                && r["target_met"] == true
                && r["status"] == "TARGET_MET"
                && ["sta", "drc", "lvs", "erc"].iter().all(|&k| r[k] == "PASS")
                && r["hold_ps"]
                    .as_f64()
                    .is_some_and(|h| h >= v["target_ps"].as_f64().unwrap())
                && r["setup_ns"].as_f64().is_some_and(|s| s >= 0.)
        });
        if !ok || v["status"] != "TARGET_MET" {
            return Err("候选推荐与检查记录不一致。".into());
        }
    }
    Ok(())
}

pub(super) fn bound_plan(root: &Path, head: &str) -> Result<Value, String> {
    let path = root.join("designs/manifest.json");
    if root.is_symlink()
        || root.join("designs").is_symlink()
        || path.is_symlink()
        || !path.is_file()
        || path.metadata().map_or(true, |f| f.len() > 1 << 20)
    {
        return Err("请选择含 designs 和三份候选的本机运行目录。".into());
    }
    let v: Value = serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|_| "无法读取 ECO 计划")?;
    validate(&v, true)?;
    if v["head"] != head || v["status"] != "PLANNED" {
        return Err("运行目录不属于当前工程修订。".into());
    }
    Ok(v)
}

fn stage(root: &Path, id: &str) -> &'static str {
    let run = root.join(id);
    let trial = run.join("trial-1");
    if trial.join("postfill/manifest.json").is_file() {
        return "等待核对";
    }
    if root.join(format!("{id}.exit.json")).is_file() {
        return "需要检查日志";
    }
    if run.join("evidence.json").is_file() {
        return "寄生提取与 STA";
    }
    if trial.join("db/r6/manifest.json").is_file() {
        return "读取物理报告";
    }
    if trial.join("physical-input.json").is_file() {
        return "物理复验阶段";
    }
    if trial.join("fill").is_dir() {
        return "密度填充阶段";
    }
    if run.join("routed.json").is_file() {
        return "布线后检查";
    }
    if trial.join("db/r4/manifest.json").is_file() {
        return "布线后 STA";
    }
    if trial.join("db/r2/manifest.json").is_file() {
        return "布线与 GDS";
    }
    if trial.join("db").is_dir() {
        return "综合与布局";
    }
    "等待实施"
}
pub(super) fn progress_summary(root: &Path) -> String {
    format!(
        "Hold ECO · 本地进度文件\nA   {}\nB   {}\nC   {}\n最终结论需复核原始证据。",
        stage(root, "a"),
        stage(root, "b"),
        stage(root, "c")
    )
}
pub(super) fn progress(ui: &mut Ui, root: &Path) {
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(3));
    ui.horizontal_wrapped(|ui| {
        for id in ["a", "b", "c"] {
            ui.strong(id.to_uppercase());
            ui.label(stage(root, id));
            ui.add_space(8.);
        }
    });
    ui.weak("按本地进度文件显示，全部结束后核对原始报告。");
}

pub(super) fn summary(v: &Value) -> Result<String, String> {
    if v["schema"] == LOOP && v["policy"] == "mcmm-eco-v1" {
        return portfolio::summary(v);
    }
    let mut s = format!(
        "Hold ECO · 目标 {:.0} ps",
        v["target_ps"].as_f64().ok_or("缺少目标")?
    );
    if v["schema"] == PLAN {
        s.push_str(if v["status"] == "PREVIEW" {
            " · 仅预览"
        } else {
            " · 副本已生成"
        });
        for r in v["candidates"].as_array().ok_or("缺少候选")? {
            let id = r["id"].as_str().ok_or("候选无标识")?;
            let title = if v["policy"] == "mcmm-eco-v1" {
                portfolio::name(id)
            } else {
                "调整"
            };
            s.push_str(&format!(
                "\n{}   {}   {} 条网络",
                id.to_uppercase(),
                title,
                r["net_count"]
            ));
        }
        if v["policy"] == "mcmm-eco-v1" {
            s.push_str("\n\n约束为 Setup ≥ 1.80 ns，面积增长 ≤ 1%。");
        }
        s.push_str("\n实际裕量待物理复验和填充后提取。");
    } else {
        s.push_str(&format!(
            " · 原版 {:.2} ps",
            v["baseline"]["hold_ps"].as_f64().ok_or("缺少基准")?
        ));
        for r in v["candidates"].as_array().ok_or("缺少候选")? {
            let id = r["id"].as_str().ok_or("候选无标识")?;
            let slack = r["hold_ps"]
                .as_f64()
                .map_or_else(|| "证据不全".to_owned(), |h| format!("{h:.2} ps"));
            s.push_str(&format!(
                "\n{}    {}    {}",
                id.to_uppercase(),
                slack,
                if r["target_met"] == true {
                    "达到目标"
                } else {
                    "未确认达标"
                }
            ));
        }
        if let Some(best) = v["recommended"].as_str() {
            s.push_str(&format!("\n建议复核方案 {}。", best.to_uppercase()));
        }
        s.push_str("\n填充后多工况工程估算，发布仍需人工复核。");
    }
    Ok(s)
}

pub(super) fn show(
    ui: &mut Ui,
    v: &Value,
    root: &Path,
    db: &Path,
    diff: &mut super::diff::Dialog,
    selected: &mut String,
) -> Option<Command> {
    let multi = v["policy"] == "mcmm-eco-v1";
    if v["schema"] == LOOP && multi {
        return portfolio::show(ui, v, root, db, diff, selected);
    }
    let mut cmd = None;
    let plan = v["schema"] == PLAN;
    let rows = v["candidates"].as_array()?;
    if plan {
        let preview = v["status"] == "PREVIEW";
        let scale = v["dbu_per_micron"].as_f64().filter(|s| *s > 0.);
        ui.label(format!(
            "基准 Hold  {:.2} ps     {} → {}",
            v["baseline_hold_ps"].as_f64()?,
            v["startpoint"].as_str()?,
            v["endpoint"].as_str()?
        ));
        egui::Grid::new("hold_plan_table")
            .striped(true)
            .spacing([20., 5.])
            .show(ui, |ui| {
                for title in ["方案", "调整网络", "计划增线", "预留量"] {
                    ui.weak(title);
                }
                if multi {
                    ui.weak("新增行");
                    ui.weak("前级 / 换型");
                }
                ui.end_row();
                for r in rows {
                    let id = r["id"].as_str().unwrap_or_default();
                    if multi {
                        ui.strong(format!("{}   {}", id.to_uppercase(), portfolio::name(id)));
                    } else {
                        ui.strong(match id {
                            "a" => "A   最少增线",
                            "b" => "B   均衡余量",
                            _ => "C   加大余量",
                        });
                    }
                    ui.monospace(r["net_count"].to_string());
                    let dbu = r["added_wire_dbu"].as_f64().unwrap_or_default();
                    ui.monospace(scale.map_or_else(
                        || format!("{dbu} DBU"),
                        |s| format!("{:.3} mm", dbu / s / 1000.),
                    ));
                    ui.monospace(format!(
                        "{:+.0} ps",
                        r["guard_ps"].as_f64().unwrap_or_default()
                    ));
                    if multi {
                        ui.monospace(r["extra_rows"].to_string());
                        ui.monospace(format!(
                            "{} / {}",
                            r["upstream_nets"],
                            r["resize"].as_array().map_or(0, Vec::len)
                        ));
                    }
                    if !preview && ui.small_button("打开工程副本").clicked() {
                        cmd = Some(Command::Project(root.join(id).join("project.json")));
                    }
                    ui.end_row();
                }
            });
        ui.weak(if preview {
            "仅预览，尚未写入副本。预留量是规划参数，实际裕量需在填充后重算。"
        } else {
            "副本已生成。实际改善需重新实施、填充并复验。"
        });
        return cmd;
    }
    ui.strong(format!(
        "填充后多工况估算    ·    目标 ≥ {:.0} ps",
        v["target_ps"].as_f64()?
    ));
    egui::Grid::new("hold_eco_rows")
        .striped(true)
        .spacing([12., 5.])
        .show(ui, |ui| {
            for title in [
                "方案",
                "Hold / ps",
                "Setup / ns",
                "DRC",
                "LVS",
                "ERC",
                "STA",
                "差异",
                "复核",
            ] {
                ui.weak(title);
            }
            ui.end_row();
            for row in std::iter::once(&v["baseline"]).chain(rows) {
                let id = row["id"].as_str();
                let best = id.is_some() && row["id"] == v["recommended"];
                let name = id.unwrap_or("原版").to_uppercase();
                ui.strong(if best {
                    format!("{name} · 推荐")
                } else {
                    name
                })
                .on_hover_text(row["strategy"].as_str().unwrap_or("原工程"));
                if row["status"] == "INCOMPLETE" {
                    ui.colored_label(ui.visuals().warn_fg_color, "未完成")
                        .on_hover_text(row["reason"].as_str().unwrap_or("请查阅运行日志"));
                } else {
                    for (field, n) in [("hold_ps", 2), ("setup_ns", 4)] {
                        ui.monospace(
                            row[field]
                                .as_f64()
                                .map_or_else(|| "—".into(), |s| format!("{s:.n$}")),
                        );
                    }
                    for k in ["drc", "lvs", "erc", "sta"] {
                        ui.label(row[k].as_str().unwrap_or("—"));
                    }
                    if let Some(id) = id {
                        let trial = root.join(id).join("trial-1");
                        if ui.small_button("版图差异").clicked() {
                            diff.open(db, &trial.join("db"), &v["baseline"], row);
                        }
                        if ui.small_button("检查").clicked() {
                            cmd = Some(Command::OpenTrial(trial));
                        }
                    } else {
                        ui.weak("基线");
                    }
                }
                ui.end_row();
            }
        });
    let status = match v["status"].as_str() {
        Some("TARGET_MET") => "达到目标",
        Some("INCOMPLETE") => "证据不全，暂不推荐",
        _ => "没有合格方案",
    };
    ui.colored_label(
        ui.visuals().warn_fg_color,
        format!(
            "{status}    ·    工程估算，仍需人工复核。原版未执行 DRC 规则 {} 项。",
            v["baseline"]["drc_not_executed"]
        ),
    );
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn recommendation_rejects_partial_checks_and_rounded_margin() {
        let mut v = json!({"schema":LOOP,"release_allowed":false,"signoff":false,"target_ps":80,"estimated":true,"waivers_applied":0,"human_approval":"PENDING","status":"TARGET_MET","recommended":"a","candidates":[
          {"id":"a","status":"TARGET_MET","target_met":true,"drc":"PASS","lvs":"PASS","erc":"PASS","sta":"PASS","hold_ps":80.0,"setup_ns":1.0},{"id":"b"},{"id":"c"}]});
        assert!(validate(&v, false).is_ok());
        v["candidates"][0]["hold_ps"] = json!(79.9999);
        assert!(validate(&v, false).is_err());
        v["candidates"][0]["hold_ps"] = json!(90.);
        v["candidates"][0]["erc"] = json!("NOT_RUN");
        assert!(validate(&v, false).is_err());
        assert!(
            Job::HoldLoop.external() && !Job::HoldPlan.external() && !Job::HoldReview.external()
        );
    }
}
