//! Inspection surface for a rechecked three-trial portfolio.
use super::*;

pub(super) fn name(id: &str) -> &'static str {
    match id {
        "a" => "末级调线",
        "b" => "两级分摊",
        "c" => "门尺寸与调线",
        _ => "基线",
    }
}

pub(super) fn validate(v: &Value) -> Result<(), String> {
    let invalid = "MCMM 推荐缺少完整工况或不满足面积与时序目标。";
    let order = v["ranking"].as_array().ok_or(invalid)?;
    let target = v["target_ps"].as_f64().ok_or(invalid)?;
    let rows = v["candidates"].as_array().ok_or(invalid)?;
    if v["min_setup_ns"].as_f64() != Some(1.8)
        || v["max_area_pct"].as_f64() != Some(1.0)
        || order.len() > 3
        || order.first().unwrap_or(&Value::Null) != &v["recommended"]
        || (!order.is_empty() && rows.iter().any(|r| r["status"] == "INCOMPLETE"))
    {
        return Err(invalid.into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for id in order {
        let r = rows.iter().find(|r| &r["id"] == id).ok_or(invalid)?;
        let m = &r["mcmm"];
        let sc = m["scenarios"].as_array().ok_or(invalid)?;
        if !seen.insert(id.as_str().ok_or(invalid)?)
            || r["target_met"] != true
            || r["status"] != "TARGET_MET"
            || r["area"]["within_budget"] != true
            || m["target_met"] != true
            || m["sta"] != "PASS"
            || !["drc", "lvs", "erc", "sta"].iter().all(|k| r[k] == "PASS")
            || !["growth_pct", "active_growth_pct"]
                .iter()
                .all(|k| r["area"][k].as_f64().is_some_and(|x| x <= 1.))
            || m["mode_count"] != 2
            || m["corner_count"]
                .as_u64()
                .is_none_or(|n| !(2..=512).contains(&n) || sc.len() != 2 * n as usize)
            || !sc.iter().all(|q| {
                q["status"] == "PASS"
                    && q["hold_ps"].as_f64().is_some_and(|h| h >= target)
                    && q["setup_ns"].as_f64().is_some_and(|s| s >= 1.8)
            })
            || m["setup_ns"].as_f64().is_none_or(|s| s < 1.8)
            || m["hold_ps"].as_f64().is_none_or(|h| h < target)
        {
            return Err(invalid.into());
        }
    }
    Ok(())
}

pub(super) fn summary(v: &Value) -> Result<String, String> {
    validate(v)?;
    let mut s = format!(
        "多策略 ECO · {:.0} ps / 1.80 ns / 1%\n",
        v["target_ps"].as_f64().ok_or("缺少目标")?
    );
    for (i, id) in v["ranking"]
        .as_array()
        .ok_or("缺少排名")?
        .iter()
        .enumerate()
    {
        let r = v["candidates"]
            .as_array()
            .and_then(|a| a.iter().find(|q| q["id"] == *id))
            .ok_or("没有复核候选")?;
        let id = id.as_str().ok_or("缺少标识")?;
        s.push_str(&format!("\n{}.  {}   {}\nHold {:.2} ps     Setup {:.4} ns\n版图面积 {:+.3}%    ·    {} 个场景\n",i+1,id.to_uppercase(),name(id),
           r["mcmm"]["hold_ps"].as_f64().ok_or("无 Hold")?,r["mcmm"]["setup_ns"].as_f64().ok_or("无 Setup")?,
           r["area"]["growth_pct"].as_f64().ok_or("无面积")?,r["mcmm"]["scenario_count"]));
    }
    if let Some(id) = v["recommended"].as_str() {
        s.push_str(&format!(
            "\n优先复核 {}。可输入「查看方案 {} 的版图差异」。",
            id.to_uppercase(),
            id.to_uppercase()
        ));
    } else {
        s.push_str("目前没有可推荐的完整方案。");
    }
    s.push_str("\n按最差 Hold 排序。复验采用填充后标称 RC，发布须经人工审批。");
    Ok(s)
}

pub(super) fn show(
    ui: &mut Ui,
    v: &Value,
    root: &Path,
    db: &Path,
    diff: &mut diff::Dialog,
    selected: &mut String,
) -> Option<Command> {
    let mut cmd = None;
    let rows = v["candidates"].as_array()?;
    let first = &v["baseline"];
    let ranking = v["ranking"].as_array()?;
    let row_for = |key: &str| rows.iter().find(|r| r["id"] == key);
    if selected.is_empty() || row_for(selected).is_none() {
        selected.clone_from(&v["recommended"].as_str().unwrap_or("a").to_owned());
    }
    let number = |x: &Value, n: usize| {
        x.as_f64()
            .map(|v| format!("{v:.n$}"))
            .unwrap_or_else(|| "—".into())
    };
    let pass = |r: &Value| ["drc", "lvs", "erc"].iter().all(|k| r[k] == "PASS");
    ui.add_space(4.);
    ui.horizontal_wrapped(|ui| {
        ui.strong("复验排名");
        if let Some(best) = v["recommended"].as_str() {
            ui.strong(format!("推荐 {}", best.to_uppercase()));
        } else {
            ui.colored_label(ui.visuals().warn_fg_color, "暂无推荐");
        }
        ui.weak(format!(
            "原版 {} ps   ·   按最差 Hold 排序",
            number(&first["hold_ps"], 2)
        ));
    });
    egui::ScrollArea::horizontal()
        .id_salt("eco25_cmp")
        .show(ui, |ui| {
            egui::Grid::new("eco25_rows")
                .striped(true)
                .spacing([12., 5.])
                .show(ui, |ui| {
                    for t in [
                        "方案",
                        "Hold / ps",
                        "Setup / ns",
                        "面积 Δ",
                        "物理检查",
                        "查看",
                    ] {
                        ui.weak(t);
                    }
                    ui.end_row();
                    let mut sorted: Vec<_> = rows.iter().collect();
                    sorted.sort_by_key(|r| ranking.iter().position(|v| *v == r["id"]).unwrap_or(4));
                    for row in sorted {
                        let id = row["id"].as_str().unwrap_or_default();
                        let rank = ranking
                            .iter()
                            .position(|v| *v == id)
                            .map(|v| (v + 1).to_string())
                            .unwrap_or_else(|| "–".to_owned());
                        let label = format!("{}   {}  {}", rank, id.to_ascii_uppercase(), name(id));
                        if ui
                            .selectable_label(selected == id, label)
                            .on_hover_text("查看所有场景与几何变化")
                            .clicked()
                        {
                            *selected = id.to_owned();
                        }
                        if row["status"] == "INCOMPLETE" {
                            ui.colored_label(ui.visuals().warn_fg_color, "证据不全")
                                .on_hover_text(row["reason"].as_str().unwrap_or("请检查日志"));
                        } else {
                            ui.monospace(number(&row["mcmm"]["hold_ps"], 2));
                            ui.monospace(number(&row["mcmm"]["setup_ns"], 4));
                            ui.monospace(format!("{}%", number(&row["area"]["growth_pct"], 3)))
                                .on_hover_text("面积按设计边界计算，同时检查有源单元面积。");
                            ui.label(if pass(row) { "通过" } else { "待处理" })
                                .on_hover_text(format!(
                                    "DRC {}   LVS {}   ERC {}",
                                    row["drc"], row["lvs"], row["erc"]
                                ));
                            let trial = root.join(id).join("trial-1");
                            ui.horizontal(|ui| {
                                if ui.small_button("版图差异").clicked() {
                                    *selected = id.to_owned();
                                    diff.open(db, &trial.join("db"), first, row);
                                }
                                if ui.small_button("检查").clicked() {
                                    cmd = Some(Command::OpenTrial(trial));
                                }
                            });
                        }
                        ui.end_row();
                    }
                });
        });
    if let Some(r) = row_for(selected).filter(|r| r["status"] != "INCOMPLETE") {
        let d = &r["diff"];
        ui.add_space(5.);
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!(
                "方案 {}   ·   {}",
                selected.to_uppercase(),
                if r["target_met"] == true {
                    "达到目标"
                } else {
                    "未达标"
                }
            ));
            ui.weak(format!(
                "{} 条网络变化   {} 个有源单元变动   有源面积 {}%",
                d["changed_nets"],
                d["changed_active_instances"],
                number(&r["area"]["active_growth_pct"], 3)
            ));
        });
        ui.label(format!(
            "DRC {} 项违规    LVS {}    ERC {} 项违规    MCMM {}",
            r["counts"]["drc"],
            r["lvs"].as_str().unwrap_or("—"),
            r["counts"]["erc"],
            r["mcmm"]["sta"].as_str().unwrap_or("—")
        ));
        if let Some(sc) = r["mcmm"]["scenarios"].as_array() {
            egui::ScrollArea::horizontal()
                .id_salt("eco25_mode")
                .show(ui, |ui| {
                    egui::Grid::new("eco25_matrix")
                        .striped(true)
                        .spacing([15., 3.])
                        .show(ui, |ui| {
                            for t in [
                                "模式",
                                "周期 / ns",
                                "温度",
                                "电压",
                                "Hold / ps",
                                "Setup / ns",
                                "未达标端点",
                            ] {
                                ui.weak(t);
                            }
                            ui.end_row();
                            for q in sc {
                                ui.label(match q["mode"].as_str() {
                                    Some("functional") => "功能",
                                    Some("stress") => "压力",
                                    _ => "第二模式",
                                });
                                ui.monospace(number(&q["period_ns"], 2));
                                ui.monospace(format!("{} °C", number(&q["nominal_c"], 0)));
                                ui.monospace(format!("{} V", number(&q["nominal_v"], 2)));
                                ui.monospace(number(&q["hold_ps"], 2))
                                    .on_hover_text(q["hold_endpoint"].as_str().unwrap_or_default());
                                ui.monospace(number(&q["setup_ns"], 4)).on_hover_text(
                                    q["setup_endpoint"].as_str().unwrap_or_default(),
                                );
                                ui.monospace(format!(
                                    "{} / {}",
                                    q["hold_below_target"], q["setup_below_target"]
                                ))
                                .on_hover_text("Hold / Setup 低于策略目标的端点数");
                                ui.end_row();
                            }
                        });
                });
        }
        ui.weak(format!(
            "填充后标称 RC 估算   ·   DRC 未执行 {} 项   ·   待人工复核",
            r["drc_not_executed"]
        ));
    }
    cmd
}
