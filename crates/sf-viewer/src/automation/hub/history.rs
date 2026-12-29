use super::*;
use std::io::Read;
pub(super) fn read_log(db: &Path) -> Option<(Value, Vec<Value>)> {
    let root = db.parent()?;
    fn bytes(p: PathBuf) -> Option<Vec<u8>> {
        if !p.is_file() || p.is_symlink() {
            return None;
        }
        let mut data = Vec::new();
        std::fs::File::open(p)
            .ok()?
            .take(65537)
            .read_to_end(&mut data)
            .ok()?;
        (data.len() <= 65536).then_some(data)
    }
    let receipt: Value = serde_json::from_slice(&bytes(root.join("agent-run.json"))?).ok()?;
    let n = receipt["revision"].as_u64()?;
    if n > 5
        || receipt["schema"] != "siliconforge.agent-run.v1"
        || receipt["release_allowed"] != false
        || receipt["db_head"]
            != sf_core::sha256::digest(&bytes(db.join(format!("r{n}/manifest.json")))?)
    {
        return None;
    }
    let events = bytes(root.join("events.jsonl"))?
        .split(|b| *b == b'\n')
        .filter(|b| !b.is_empty())
        .take(64)
        .map(serde_json::from_slice)
        .collect::<Result<_, _>>()
        .ok()?;
    Some((receipt, events))
}
pub(super) fn short(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or("—")
        .chars()
        .filter(|c| !c.is_control())
        .take(36)
        .collect()
}
fn cell(ui: &mut Ui, width: f32, label: &str, ink: egui::Color32, code: bool) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, 24.),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_width(width);
            let t = egui::RichText::new(label).color(ink);
            ui.add(egui::Label::new(if code { t.monospace() } else { t }).truncate())
                .on_hover_text(label);
        },
    );
}

pub(super) fn stage_label(name: &str) -> &str {
    match name {
        "decision" => "Codex 本机决策",
        "init" => "工程快照",
        "synth" => "逻辑综合",
        "place" => "布局",
        "route" => "布线",
        "stream" => "输出 GDS",
        "sta" => "静态时序",
        "verify" => "联合验证",
        "repair" => "副本修复",
        "verify-repaired" => "修复后复验",
        "qwen" => "Qwen 复核",
        "api" => "API 复核",
        _ => name,
    }
}

fn timeline(ui: &mut Ui, events: &[Value]) {
    let p = theme::palette(ui);
    if events.is_empty() {
        return;
    }
    let widths = [84., 120., 144.];
    ui.add_space(4.);
    ui.horizontal(|ui| {
        cell(ui, widths[0], "累计用时", p.muted, false);
        cell(ui, widths[1], "操作", p.muted, false);
        cell(ui, widths[2], "状态 / 决策", p.muted, false);
        ui.colored_label(p.muted, "执行详情");
    });
    ui.separator();
    for e in events.iter().rev().take(64) {
        let s = short(&e["state"]);
        let name = short(&e["stage"]);
        if name == "decision" && s == "START" {
            continue;
        }
        let label = stage_label(&name);
        let color = match s.as_str() {
            "HOLD" | "STOP" | "INCONCLUSIVE" | "AWAITING_PHYSICAL" => p.warn,
            "INVALID" | "FAILED" | "FAIL" => p.bad,
            _ if name == "decision" => p.accent,
            "APPROVE" | "DONE" | "PASS" | "REVERIFIED" => p.good,
            "START" => p.muted,
            _ => p.bad,
        };
        let mut details = Vec::new();
        if e["trace"]["model_turns"] == 0 {
            details.push(format!(
                "Codex · r{} · MCP × 1",
                e["revision"].as_u64().unwrap_or_default()
            ));
        }
        if e["after"].is_string() {
            details.push(format!("{} → {}", short(&e["before"]), short(&e["after"])));
        }
        if e["timing"].is_string() {
            details.push(format!("STA  {}", short(&e["timing"])));
        }
        if e["head"].is_string() {
            details.push(format!(
                "HEAD {}",
                short(&e["head"]).chars().take(10).collect::<String>()
            ));
        }
        if e["model_turns"] == 1 {
            details.push("本机推理 × 1".to_owned());
        }
        let elapsed = format!(
            "{:.1} s",
            e["ms"].as_u64().unwrap_or_default() as f64 / 1000.
        );
        ui.horizontal(|ui| {
            cell(ui, widths[0], &elapsed, p.muted, true);
            cell(ui, widths[1], label, p.text, false);
            cell(ui, widths[2], &s, color, true);
            let detail = details.join("   ·   ");
            let remaining = (ui.available_width() - 4.).max(48.);
            cell(ui, remaining, &detail, p.muted, false);
        });
    }
}
fn result(ui: &mut Ui, r: &Value) {
    let p = theme::palette(ui);
    ui.horizontal_wrapped(|ui| {
        let state = short(&r["status"]);
        ui.colored_label(
            match state.as_str() {
                "LOCAL_COMPLETE" => p.good,
                "FAILED" => p.bad,
                _ => p.warn,
            },
            state,
        );
        ui.label(format!(
            "{}   r{}",
            short(&r["controller"]),
            r["revision"].as_u64().unwrap_or_default()
        ));
        if let Some(n) = r["model_turns"].as_u64()
            && n > 0
        {
            ui.colored_label(p.accent, format!("本机决策 × {n}"));
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (title, value) in [
            ("STA", &r["timing"]),
            ("逻辑", &r["suite"]["logic"]),
            ("修复", &r["repair"]),
        ] {
            let status = short(value);
            ui.colored_label(p.muted, title);
            ui.colored_label(
                match status.as_str() {
                    "PASS" | "REVERIFIED" => p.good,
                    "FAIL" | "FAILED" => p.bad,
                    "INCONCLUSIVE" => p.warn,
                    _ => p.text,
                },
                status,
            );
            ui.separator();
        }
        ui.colored_label(p.muted, "任务结束时的快照。最新物理结果见验证管理器。");
    });
}
impl Hub {
    pub(super) fn history(&mut self, ui: &mut Ui, db: Option<&Path>, busy: bool) -> Option<Action> {
        let mut action = None;
        let run = &self.run;
        if !run.root.as_os_str().is_empty() {
            ui.vertical(|ui| {
                theme::section(ui, "本次任务");
                path_label(ui, &run.root);
                if run.rx.is_some() {
                    ui.horizontal_wrapped(|ui| {
                        if let Some(e) = run.events.last() {
                            ui.spinner();
                            ui.colored_label(
                                theme::palette(ui).accent,
                                format!("{} · {}", short(&e["stage"]), short(&e["state"])),
                            );
                        }
                        match run.control.load(Ordering::Acquire) {
                            0 => {
                                if ui.button("阶段结束后暂停").clicked() {
                                    self.pause();
                                }
                            }
                            1 => {
                                ui.label("已请求暂停，下个阶段将等待确认");
                                if ui.button("继续执行").clicked() {
                                    run.control.store(0, Ordering::Release);
                                }
                            }
                            _ => {
                                ui.label("停止请求已送达，等待当前阶段结束");
                            }
                        }
                        if run.control.load(Ordering::Acquire) != 2
                            && ui.button("停止后续任务").clicked()
                        {
                            self.stop();
                        }
                    });
                }
                if let Some(r) = &run.result {
                    match r {
                        Err(e) => {
                            ui.colored_label(theme::palette(ui).bad, e);
                        }
                        Ok(summary) => result(ui, summary),
                    }
                    ui.add_enabled_ui(!busy, |ui| {
                        for (name, path) in [
                            ("本轮", Some(&run.primary)),
                            ("修复副本", run.repaired.as_ref()),
                        ] {
                            let Some(path) = path.filter(|p| p.join("r0/manifest.json").is_file())
                            else {
                                continue;
                            };
                            ui.horizontal_wrapped(|ui| {
                                ui.label(name);
                                if ui.button("设计库").clicked() {
                                    action = Some(Action::OpenDb(path.clone()));
                                }
                                let gds = path.join("r4/artifacts/layout.gds");
                                if gds.is_file() {
                                    if ui.button("打开 GDS").clicked() {
                                        action = Some(Action::Result {
                                            db: path.clone(),
                                            gds,
                                        });
                                    }
                                    if ui.button("验证管理器").clicked() {
                                        action = Some(Action::Verify(path.clone()));
                                    }
                                }
                            });
                        }
                    });
                }
                timeline(ui, &run.events);
            });
        }
        if let Some(db) = db.filter(|p| *p != run.primary)
            && let Some((r, events)) = read_log(db)
        {
            ui.add_space(6.);
            ui.vertical(|ui| {
                theme::section(ui, "当前工程 · 已保存的执行记录");
                result(ui, &r);
                timeline(ui, &events);
            });
        } else if run.root.as_os_str().is_empty() {
            theme::section(ui, "当前工程");
            ui.label("暂无与当前版本匹配的执行记录。");
            if ui.button("返回任务编排").clicked() {
                self.select_tab(0);
            }
        }
        action
    }
}
