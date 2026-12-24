//! Interactive engineering pages. Lists use only visible rows. A changed
//! filter is evaluated once and cached for the lifetime of this DB view.
use super::*;

fn txt(v: &Value) -> &str {
    v.as_str().unwrap_or("—")
}
fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn number(v: &Value) -> String {
    if let Some(f) = v.as_f64() {
        format!("{f:.4}")
    } else {
        "—".into()
    }
}
fn panel(ui: &mut Ui, title: &str, f: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(crate::theme::color(ui, PANE))
        .stroke(egui::Stroke::new(1.0_f32, crate::theme::color(ui, STROKE)))
        .corner_radius(7)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width().max(0.));
            ui.label(
                RichText::new(title)
                    .strong()
                    .color(crate::theme::color(ui, ACCENT)),
            );
            f(ui);
        });
}
fn hint(ui: &mut Ui, text: impl Into<String>) {
    ui.label(
        RichText::new(text)
            .small()
            .color(crate::theme::color(ui, MUTED)),
    );
}
fn stats(ui: &mut Ui, v: &Value, keys: &[(&str, &str)]) {
    ui.horizontal_wrapped(|ui| {
        for &(k, title) in keys {
            let value = &v[k];
            if value.is_null() {
                continue;
            }
            let text = match value.as_str() {
                Some(s) => s.to_string(),
                None if value.is_f64() => number(value),
                None => value.to_string(),
            };
            ui.colored_label(crate::theme::color(ui, MUTED), title);
            let attention = match k {
                "status" => value != "PASS",
                "wns_ns" | "tns_ns" => value.as_f64().is_some_and(|v| v < 0.),
                "violations"
                | "overflow"
                | "max_slew_violations"
                | "max_cap_violations"
                | "clamped_lookups" => value.as_u64().is_some_and(|n| n > 0),
                _ => false,
            };
            let text = RichText::new(text).strong();
            ui.label(if attention {
                text.color(crate::theme::color(ui, WARN))
            } else {
                text
            });
            ui.add_space(7.);
        }
    });
}
fn edit(
    ui: &mut Ui,
    title: &str,
    n: &mut u64,
    range: std::ops::RangeInclusive<u64>,
    dirty: &mut bool,
) {
    ui.label(title);
    *dirty |= ui
        .add(
            egui::DragValue::new(n)
                .range(range)
                .clamp_existing_to_range(false),
        )
        .changed();
}
fn search(ui: &mut Ui, query: &mut String, desc: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::TextEdit::singleline(query)
                .desired_width((ui.available_width() - 80.).clamp(80., 420.))
                .char_limit(180)
                .hint_text(desc),
        );
        if !query.is_empty() && ui.button("清除").clicked() {
            query.clear();
        }
    });
}
fn table(ui: &mut Ui, id: &str, n: usize, max_rows: usize, mut f: impl FnMut(&mut Ui, usize)) {
    if n == 0 {
        hint(ui, "没有匹配的对象");
        return;
    }
    let height = ui
        .spacing()
        .interact_size
        .y
        .max(ui.text_style_height(&egui::TextStyle::Body) + 6.);
    ui.spacing_mut().item_spacing.y = 4.;
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height((height + 4.) * max_rows as f32)
        .auto_shrink([false, true])
        .show_rows(ui, height, n, |ui, range| {
            for i in range {
                ui.push_id(i, |ui| f(ui, i));
            }
        });
}
fn row(ui: &mut Ui, title: String) -> bool {
    let h = ui
        .spacing()
        .interact_size
        .y
        .max(ui.text_style_height(&egui::TextStyle::Body) + 6.);
    ui.add(
        egui::Button::new(&title)
            .min_size(egui::vec2(ui.available_width(), h))
            .truncate(),
    )
    .on_hover_text(title)
    .clicked()
}
fn trace(ui: &mut Ui, label: String, id: String, action: &mut Option<Action>) {
    if row(ui, label) {
        *action = Some(Action::Trace(id));
    }
}
#[derive(Default)]
pub(super) struct Filter {
    key: Option<(String, i64)>,
    rows: Vec<usize>,
}
impl Filter {
    fn get(
        &mut self,
        n: usize,
        q: &str,
        scope: i64,
        mut matches: impl FnMut(usize, &str) -> bool,
    ) -> &[usize] {
        let key = (q.trim().to_lowercase(), scope);
        if self.key.as_ref() != Some(&key) {
            self.rows = (0..n).filter(|&i| matches(i, &key.0)).collect();
            self.key = Some(key);
        }
        &self.rows
    }
}
fn matches(name: &str, q: &str) -> bool {
    q.is_empty() || name.to_lowercase().contains(q)
}
mod rtl;
impl Controls {
    pub(super) fn rtl(&mut self, ui: &mut Ui, d: &Inputs, draft: &mut Draft, dirty: &mut bool) {
        panel(ui, "Verilog  /  源码草稿", |ui| {
            rtl::editor(self, ui, txt(&d.project["rtl"]), draft, dirty);
        });
        panel(ui, "工程输入  /  只读", |ui| {
            stats(
                ui,
                &d.project,
                &[("tech", "工艺"), ("map", "映射"), ("library", "单元库")],
            );
            stats(
                ui,
                &d.project["timing"],
                &[("sdc", "约束"), ("library", "时序库")],
            );
        });
    }
    pub(super) fn synthesis(
        &mut self,
        ui: &mut Ui,
        d: &Inputs,
        r: &Results,
        action: &mut Option<Action>,
    ) {
        let s = &r.synth;
        let gates = list(&s["instances"]);
        if s.is_null() {
            hint(
                ui,
                "运行流程后显示综合层次和实例。当前可查阅工程的逻辑映射表。",
            );
        } else {
            panel(ui, "综合结果  /  只读", |ui| {
                stats(
                    ui,
                    s,
                    &[
                        ("top", "顶层"),
                        ("design_kind", "类型"),
                        ("clock", "时钟"),
                        ("width", "位宽"),
                    ],
                );
                stats(
                    ui,
                    &s["verification"],
                    &[("status", "映射功能检查"), ("method", "方法")],
                );
                let nodes = list(&s["hierarchy"]["instances"]);
                if !nodes.is_empty() {
                    hint(ui, "点击层次路径查看端口绑定与上层实例");
                    table(ui, "rtl_tree", nodes.len(), 4, |ui, i| {
                        let path = txt(&nodes[i]["path"]);
                        trace(
                            ui,
                            format!("{}    ·    {}", path, txt(&nodes[i]["module"])),
                            format!("rtl:{path}"),
                            action,
                        );
                    });
                }
            });
            panel(ui, "门级网表  /  实例与连接", |ui| {
                search(ui, &mut self.gate, "实例名、单元类型或连接网络");
                let ids = self.gate_filter.get(gates.len(), &self.gate, 0, |i, q| {
                    let g = &gates[i];
                    ["name", "master", "kind"]
                        .iter()
                        .any(|k| matches(txt(&g[k]), q))
                        || g["pins"]
                            .as_object()
                            .is_some_and(|pins| pins.values().any(|p| matches(txt(p), q)))
                });
                hint(
                    ui,
                    format!(
                        "匹配 {} / {}    ·    实例    ·    主单元    ·    引脚连接",
                        ids.len(),
                        gates.len()
                    ),
                );
                table(ui, "mapped", ids.len(), 8, |ui, i| {
                    let g = &gates[ids[i]];
                    let name = txt(&g["name"]);
                    let pins = g["pins"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .map(|(pin, net)| format!("{pin}={}", txt(net)))
                        .collect::<Vec<_>>()
                        .join("   ");
                    trace(
                        ui,
                        format!("{name}    ·    {}    ·    {pins}", txt(&g["master"])),
                        format!("inst:{name}"),
                        action,
                    );
                });
            });
        }
        panel(ui, "工艺映射  /  单元库", |ui| {
            for (kind, c) in d.map["cells"].as_object().into_iter().flatten().take(128) {
                ui.horizontal_wrapped(|ui| {
                    if ui.link(kind).on_hover_text("按类型筛选网表").clicked() {
                        self.gate = kind.clone();
                    }
                    ui.label(txt(&c["master"]));
                    if let Some(n) = s["counts"][kind].as_u64() {
                        ui.colored_label(crate::theme::color(ui, BLUE), format!("× {n}"));
                    }
                    hint(ui, format!("{}", c["pins"]));
                });
            }
        });
    }
    pub(super) fn floorplan(
        &mut self,
        ui: &mut Ui,
        d: &Inputs,
        draft: &mut Draft,
        dirty: &mut bool,
    ) {
        let t = &d.tech;
        let fixed = !list(&t["panel_heights"]).is_empty();
        panel(ui, "核心区规划  /  工艺草稿", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!fixed, |ui| {
                    edit(ui, "行数", &mut draft.rows, 2..=1024, dirty)
                });
                edit(ui, "每行站点数", &mut draft.sites, 1..=50_000, dirty);
            });
            if fixed {
                hint(ui, "可变高度分区锁定行数。");
            } else if let Some(n) = t["panel_rows"].as_u64().filter(|n| *n > 0) {
                if draft.rows.is_multiple_of(n) {
                    hint(
                        ui,
                        format!("每分区 {n} 行   ·   共 {} 个分区", draft.rows / n),
                    );
                } else {
                    ui.colored_label(
                        crate::theme::color(ui, WARN),
                        format!("行数应为 {n} 的整数倍"),
                    );
                }
            }
            let unit = t["dbu_per_micron"].as_f64().unwrap_or(0.);
            let w = draft.sites as f64 * t["site"].as_f64().unwrap_or(0.) / unit;
            let h = draft.rows as f64 * t["height"].as_f64().unwrap_or(0.) / unit;
            if w.is_finite() && h.is_finite() && w > 0. && h > 0. {
                ui.label(format!(
                    "核心区    {w:.3} × {h:.3} µm      面积    {:.2} µm²",
                    w * h
                ));
                let (bounds, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 158.),
                    egui::Sense::hover(),
                );
                let scale = (bounds.width() as f64 / w).min(bounds.height() as f64 / h);
                let rect = egui::Rect::from_center_size(
                    bounds.center(),
                    egui::vec2((w * scale) as f32, (h * scale) as f32),
                );
                ui.painter()
                    .rect_filled(rect, 2., Color32::from_rgb(24, 72, 79));
                for i in 0..=draft.rows.min(24) {
                    let y =
                        rect.bottom() - rect.height() * i as f32 / draft.rows.clamp(1, 24) as f32;
                    ui.painter().hline(
                        rect.x_range(),
                        y,
                        egui::Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.6)),
                    );
                }
                hint(
                    ui,
                    "按工艺站点等比预览，横线为抽样示意，不含外围电源环与边界。",
                );
            }
        });
        panel(ui, "工艺约束  /  只读", |ui| {
            stats(
                ui,
                t,
                &[
                    ("dbu_per_micron", "DBU/µm"),
                    ("grid", "网格"),
                    ("site", "站点宽"),
                    ("height", "行高"),
                    ("origin", "原点"),
                ],
            );
            stats(
                ui,
                t,
                &[
                    ("tap", "Tap"),
                    ("tap_pitch_sites", "间距 / 站点"),
                    ("supply", "电源"),
                    ("ring", "电源环宽 / DBU"),
                ],
            );
            stats(ui, t, &[("cap", "Endcap"), ("fillers", "Filler")]);
        });
    }
    pub(super) fn placement(&mut self, ui: &mut Ui, r: &Results, action: &mut Option<Action>) {
        if r.revision < 2 {
            hint(ui, "运行至 Placement 后，可按行或实例名查看坐标与连接。");
            return;
        }
        panel(ui, "标准单元布局  /  只读", |ui| {
            stats(
                ui,
                &r.counts,
                &[
                    ("active", "逻辑单元"),
                    ("tap", "Tap"),
                    ("filler", "Filler"),
                    ("boundary", "边界"),
                    ("corner", "角单元"),
                ],
            );
            hint(
                ui,
                format!(
                    "Die 边界    {:?} DBU    ·    横向按 X 坐标、纵向按行缩放。点击图中任意行筛选实例。",
                    r.die
                ),
            );
            let map = self
                .placement_map
                .get_or_insert_with(|| placement_map(ui.ctx(), r));
            let size = egui::vec2(
                ui.available_width().max(1.),
                (r.rows as f32 * 1.25).clamp(120., 230.),
            );
            let response = ui.add(egui::Image::new((map.id(), size)).sense(egui::Sense::click()));
            let rect = response.rect;
            let pitch = rect.height() / r.rows as f32;
            if let Some(mouse) = response.hover_pos() {
                let n = (((rect.bottom() - mouse.y) / pitch).floor() as usize).min(r.rows - 1);
                let width = &r.route["row_active_width_dbu"][n];
                if response.clicked() {
                    self.row = Some(n as i64);
                }
                let tip = if width.is_number() {
                    format!("行 {n}   ·   逻辑单元总宽 {width} DBU")
                } else {
                    format!("行 {n}")
                };
                response.on_hover_text(tip);
            }
            if let Some(row) = self.row {
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() - pitch * (row as f32 + 0.5),
                    egui::Stroke::new(1.5_f32, crate::theme::color(ui, WARN)),
                );
            }
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(crate::theme::color(ui, BLUE), "■ DFF");
                ui.colored_label(crate::theme::color(ui, ACCENT), "■ 其他逻辑单元");
                hint(ui, "仅显示逻辑单元，密集区域为抽样预览。");
            });
            ui.horizontal_wrapped(|ui| {
                if ui.selectable_label(self.row.is_none(), "全部行").clicked() {
                    self.row = None;
                }
                let mut row = self.row.unwrap_or(0);
                if ui.selectable_label(self.row.is_some(), "按行").clicked() {
                    self.row = Some(row);
                }
                if ui
                    .add(egui::DragValue::new(&mut row).range(0..=r.rows as i64 - 1))
                    .changed()
                {
                    self.row = Some(row);
                }
            });
        });
        panel(ui, "实例定位  /  物理坐标", |ui| {
            search(ui, &mut self.cell, "查找实例或主单元");
            let ids =
                self.cell_filter
                    .get(r.cells.len(), &self.cell, self.row.unwrap_or(-1), |i, q| {
                        let c = &r.cells[i];
                        self.row.is_none_or(|row| row == c.row)
                            && (matches(&c.name, q) || matches(&c.master, q))
                    });
            hint(
                ui,
                format!(
                    "匹配 {} / {}    ·    行号    ·    实例    ·    主单元    ·    方向    ·    原点及宽高 / DBU",
                    ids.len(),
                    r.cells.len()
                ),
            );
            table(ui, "cells", ids.len(), 10, |ui, i| {
                let c = &r.cells[ids[i]];
                trace(
                    ui,
                    format!(
                        "{:>3}    ·    {}    ·    {}    ·    {}    ·    ({}, {})   {}×{}",
                        c.row, c.name, c.master, c.orient, c.x, c.y, c.width, c.height
                    ),
                    format!("inst:{}", c.name),
                    action,
                );
            });
        });
    }
    pub(super) fn clock(
        &mut self,
        ui: &mut Ui,
        r: &Results,
        draft: &mut Draft,
        dirty: &mut bool,
        action: &mut Option<Action>,
    ) {
        let c = &r.synth["cts"];
        if draft.clock > 0 || draft.signal > 0 {
            panel(ui, "扇出上限  /  工程草稿", |ui| {
                ui.horizontal_wrapped(|ui| {
                    if draft.clock > 0 {
                        edit(ui, "时钟树", &mut draft.clock, 2..=64, dirty);
                    }
                    if draft.signal > 0 {
                        edit(ui, "数据信号", &mut draft.signal, 2..=64, dirty);
                    }
                });
                hint(ui, "另存并重新运行后生效。下方显示原有时钟树。");
            });
        }
        if c.is_null() {
            hint(
                ui,
                if r.synth.is_null() {
                    "暂无时钟树。请加载已执行 CTS 的工程。"
                } else {
                    "该次实现未生成时钟树。"
                },
            );
            return;
        }
        panel(ui, "时钟树  /  只读", |ui| {
            stats(
                ui,
                c,
                &[
                    ("root", "根节点"),
                    ("sinks", "负载"),
                    ("depth", "深度"),
                    ("buffers", "缓冲单元"),
                    ("fanout_limit", "扇出上限"),
                ],
            );
            stats(
                ui,
                &r.timing["clock_tree"],
                &[
                    ("skew_ns", "Skew / ns"),
                    ("latency_min_ns", "最小延迟 / ns"),
                    ("latency_max_ns", "最大延迟 / ns"),
                ],
            );
            let groups = list(&c["groups"]);
            let branches = list(&c["branches"]);
            let buffers = list(&c["signal_groups"]);
            let categories = [
                ("叶组", "clock", groups, 0),
                ("时钟分支", "branch", branches, groups.len()),
                ("信号缓冲", "buffer", buffers, groups.len() + branches.len()),
            ];
            ui.horizontal_wrapped(|ui| {
                for (i, (name, _, data, _)) in categories.iter().enumerate() {
                    ui.selectable_value(
                        &mut self.branch_type,
                        i,
                        format!("{name}   {}", data.len()),
                    );
                }
            });
            let (_, kind, data, offset) = categories[self.branch_type];
            search(ui, &mut self.branch, "输入、输出、驱动或负载实例");
            let indices =
                self.tree_filter
                    .get(data.len(), &self.branch, self.branch_type as i64, |i, q| {
                        let b = &data[i];
                        matches(txt(&b["input"]), q)
                            || matches(txt(&b["output"]), q)
                            || ["drivers", "sinks"]
                                .iter()
                                .any(|k| list(&b[k]).iter().any(|v| matches(txt(v), q)))
                    });
            hint(ui, "点击分支查看驱动、网络及负载实例");
            table(ui, kind, indices.len(), 9, |ui, i| {
                let n = indices[i];
                let b = &data[n];
                trace(
                    ui,
                    format!(
                        "#{}      {}   →   {}        {} 个负载",
                        n + offset,
                        txt(&b["input"]),
                        txt(&b["output"]),
                        list(&b["sinks"]).len()
                    ),
                    format!("{kind}:{}", offset + n),
                    action,
                );
            });
        });
    }
    pub(super) fn routing(
        &mut self,
        ui: &mut Ui,
        d: &Inputs,
        r: &Results,
        draft: &mut Draft,
        dirty: &mut bool,
        action: &mut Option<Action>,
    ) {
        if d.tech["global_route"] == true {
            panel(ui, "全局布线  /  工艺草稿", |ui| {
                ui.horizontal_wrapped(|ui| {
                    edit(
                        ui,
                        "通道边距 / DBU",
                        &mut draft.margin,
                        0..=10_000_000,
                        dirty,
                    );
                    stats(ui, &d.tech, &[("grid", "工艺网格"), ("track", "轨距")]);
                });
            });
        }
        if r.revision < 3 {
            hint(ui, "运行至 Routing 后，可查询布线层、线段和过孔。");
            return;
        }
        if !r.route.is_null() {
            panel(ui, "布线需求  /  只读", |ui| {
                stats(
                    ui,
                    &r.route,
                    &[
                        ("capacity", "容量"),
                        ("peak_demand", "峰值需求"),
                        ("overflow", "溢出"),
                        ("hpwl_dbu", "HPWL / DBU"),
                    ],
                );
                let _ = bars(
                    ui,
                    list(&r.route["demand_bins"]),
                    "区段",
                    None,
                    r.route["capacity"].as_f64(),
                );
                hint(ui, "沿 X 方向分段显示布线需求。悬停查看分段数值。");
            });
        }
        panel(ui, "物理网络  /  布线前后关联", |ui| {
            search(ui, &mut self.signal, "查找网络名");
            let ids = self.net_filter.get(r.nets.len(), &self.signal, 0, |i, q| {
                matches(&r.nets[i].name, q)
            });
            hint(
                ui,
                format!(
                    "匹配 {} / {}    ·    网络    ·    线段图形数    ·    过孔图形数    ·    层 / 数据类型",
                    ids.len(),
                    r.nets.len()
                ),
            );
            table(ui, "nets", ids.len(), 10, |ui, i| {
                let n = &r.nets[ids[i]];
                let layers = n
                    .layers
                    .iter()
                    .map(|[l, t]| format!("{l}/{t}"))
                    .collect::<Vec<_>>()
                    .join("   ");
                trace(
                    ui,
                    format!(
                        "{}    ·    {}    ·    {}    ·    {layers}",
                        n.name, n.segments, n.vias
                    ),
                    format!("net:{}", n.name),
                    action,
                );
            });
        });
    }
    pub(super) fn timing(&mut self, ui: &mut Ui, r: &Results, action: &mut Option<Action>) {
        if let Some(reason) = &r.postfill_error {
            ui.colored_label(
                crate::theme::color(ui, WARN),
                format!("已拒绝填充后报告  ·  {reason}"),
            );
        }
        if r.timing.is_null() {
            hint(
                ui,
                "暂无 STA 报告。请选择带 SDC 和时序库的数字工程，运行至 STA。",
            );
            return;
        }
        let mut t = &r.timing;
        let mut post = false;
        if let Some(p) = &r.postfill {
            let id = ui.make_persistent_id(("sta-stage", txt(&p.timing["binding"]["verify_head"])));
            post = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(true);
            panel(ui, "填充前后对比  /  多工况综合最差值", |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut post, false, "填充前");
                    ui.selectable_value(&mut post, true, "填充后");
                    ui.label(format!("互连电容增加  {:.3} fF", p.delta_ff));
                    if ui
                        .button("复制报告目录")
                        .on_hover_text(p.root.display().to_string())
                        .clicked()
                    {
                        ui.ctx().copy_text(p.root.display().to_string());
                    }
                });
                egui::Grid::new("sta-comparison")
                    .striped(true)
                    .spacing([14., 4.])
                    .show(ui, |ui| {
                        for label in ["指标", "填充前", "填充后", "变化"] {
                            ui.strong(label);
                        }
                        ui.end_row();
                        for (label, key, metric) in [
                            ("电容 / fF", "parasitics", "total_cap_ff"),
                            ("Setup WNS / ns", "setup", "wns_ns"),
                            ("Setup TNS / ns", "setup", "tns_ns"),
                            ("Hold WNS / ns", "hold", "wns_ns"),
                            ("Hold TNS / ns", "hold", "tns_ns"),
                        ] {
                            let a = &r.timing[key][metric];
                            let b = &p.timing[key][metric];
                            ui.label(label);
                            ui.monospace(number(a));
                            ui.monospace(number(b));
                            if let (Some(x), Some(y)) = (a.as_f64(), b.as_f64()) {
                                ui.monospace(format!("{:+.5}", y - x));
                            }
                            ui.end_row();
                        }
                    });
                hint(
                    ui,
                    format!(
                        "任务  {}    ·    STA   {}  →  {}",
                        txt(&p.timing["binding"]["run_id"]),
                        txt(&r.timing["status"]),
                        txt(&p.timing["status"])
                    ),
                );
            });
            ui.data_mut(|d| d.insert_temp(id, post));
            if post {
                t = &p.timing;
            }
        }
        let corners = list(&t["corners"]);
        panel(
            ui,
            if post {
                "多工况 STA  /  填充后估算"
            } else {
                "多工况 STA  /  填充前估算"
            },
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut self.corner, 0, "综合最差值");
                    for (i, c) in corners.iter().enumerate() {
                        ui.selectable_value(
                            &mut self.corner,
                            i + 1,
                            format!("{}    {} V   {} °C", i + 1, c["nominal_v"], c["nominal_c"]),
                        )
                        .on_hover_text(txt(&c["corner"]));
                    }
                });
                let c = self
                    .corner
                    .checked_sub(1)
                    .and_then(|i| corners.get(i))
                    .unwrap_or(t);
                if self.corner > 0 {
                    hint(ui, txt(&c["corner"]));
                }
                stats(
                    ui,
                    c,
                    &[
                        ("status", "估算状态"),
                        ("period_ns", "周期 / ns"),
                        ("max_slew_violations", "转换时间违规"),
                        ("max_cap_violations", "负载违规"),
                        ("clamped_lookups", "越界查表"),
                    ],
                );
                hint(
                    ui,
                    if post {
                        "基于受检 GDS 填充几何和分布式 RC 的工程估算，不能作为签核依据。"
                    } else {
                        "基于填充前布线的估算结果，不能作为签核依据。"
                    },
                );
            },
        );
        let c = self
            .corner
            .checked_sub(1)
            .and_then(|i| corners.get(i))
            .unwrap_or(t);
        for (key, label, unit) in [
            ("slow_pins_ps", "转换时间超限", "ps"),
            ("overloaded_pins_ff", "负载超限", "fF"),
        ] {
            let Some(pins) = c[key].as_object().filter(|pins| !pins.is_empty()) else {
                continue;
            };
            panel(ui, &format!("{label}  /  {} 个引脚", pins.len()), |ui| {
                hint(
                    ui,
                    "引脚    ·    网络    ·    估算值 / 上限    ·    工况    ·    点击追踪布线对象",
                );
                let rows = pins.iter().collect::<Vec<_>>();
                table(ui, key, rows.len(), 6, |ui, i| {
                    let (id, p) = rows[i];
                    let corner = p["corner"].as_str().unwrap_or_else(|| txt(&c["corner"]));
                    trace(
                        ui,
                        format!(
                            "{id}    ·    {}    ·    {} / {} {unit}    ·    {corner}",
                            txt(&p["net"]),
                            number(&p["value"]),
                            number(&p["limit"])
                        ),
                        id.clone(),
                        action,
                    );
                });
            });
        }
        panel(ui, "关键路径  /  ns", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.mode, 0, "Setup");
                ui.selectable_value(&mut self.mode, 1, "Hold");
                // The DB trace command only knows the pre-fill timing index.
                if !post && self.corner == 0 && ui.button("追踪整条路径").clicked() {
                    *action = Some(Action::Trace(format!(
                        "timing:{}",
                        ["setup", "hold"][self.mode]
                    )));
                }
            });
            let check = &c[["setup", "hold"][self.mode]];
            stats(
                ui,
                check,
                &[
                    ("wns_ns", "WNS"),
                    ("tns_ns", "TNS"),
                    ("violations", "违规"),
                    ("endpoints", "端点"),
                    ("required_ns", "要求时间"),
                ],
            );
            if self.corner == 0 && check["corner"].is_string() {
                hint(ui, txt(&check["corner"]));
            }
            ui.label(format!(
                "{}   →   {}",
                txt(&check["startpoint"]),
                txt(&check["endpoint"])
            ));
            let path = list(&check["critical_path"]);
            let violations = list(&check["violating_endpoints"]);
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(
                    &mut self.violations_only,
                    false,
                    format!("关键路径   {}", path.len()),
                );
                ui.selectable_value(
                    &mut self.violations_only,
                    true,
                    format!("违规端点   {}", violations.len()),
                );
            });
            search(ui, &mut self.endpoint, "端点、引脚或网络");
            let critical = !self.violations_only;
            let rows = if critical { path } else { violations };
            let scope =
                (self.corner * 8 + self.mode * 4 + critical as usize * 2 + post as usize) as i64;
            let ids = self
                .path_filter
                .get(rows.len(), &self.endpoint, scope, |i, q| {
                    ["id", "net", "startpoint"]
                        .iter()
                        .any(|k| matches(txt(&rows[i][k]), q))
                });
            hint(
                ui,
                if critical {
                    "对象    ·    网络    ·    增量    ·    到达时间    ·    转换时间"
                } else {
                    "起点    ·    违规端点    ·    裕量    ·    到达时间"
                },
            );
            table(ui, "timing", ids.len(), 12, |ui, i| {
                let p = &rows[ids[i]];
                let id = txt(&p["id"]);
                let line = if critical {
                    format!(
                        "{id}    ·    {}    ·    {}    ·    {}    ·    {}",
                        txt(&p["net"]),
                        number(&p["increment_ns"]),
                        number(&p["arrival_ns"]),
                        number(&p["slew_ns"])
                    )
                } else {
                    format!(
                        "{}    ·    {id}    ·    {}    ·    {}",
                        txt(&p["startpoint"]),
                        number(&p["slack_ns"]),
                        number(&p["arrival_ns"])
                    )
                };
                trace(ui, line, id.to_owned(), action);
            });
        });
    }
}

/// Upload a single bounded texture per design. Use the actual X extents of
/// each active instance and its row, with row zero at the bottom.
fn placement_map(ctx: &egui::Context, r: &Results) -> egui::TextureHandle {
    const WIDTH: usize = 1024;
    let mut image = egui::ColorImage::new([WIDTH, r.rows], Color32::from_rgb(11, 19, 31));
    let registers: std::collections::BTreeSet<_> = list(&r.synth["instances"])
        .iter()
        .filter(|g| g["kind"] == "DFF")
        .map(|g| txt(&g["name"]))
        .collect();
    let left = r.die[0] as f64;
    let width = r.die[2] as f64 - left;
    let pixel = |x: f64| ((x - left) / width * WIDTH as f64).clamp(0., WIDTH as f64);
    for c in &r.cells {
        if !(0..r.rows as i64).contains(&c.row) {
            continue;
        }
        let base = (r.rows - 1 - c.row as usize) * WIDTH;
        let x0 = (pixel(c.x as f64).floor() as usize).min(WIDTH - 1);
        let x1 = (pixel(c.x as f64 + c.width as f64).ceil() as usize).max(x0 + 1);
        let color = if registers.contains(c.name.as_str()) {
            BLUE
        } else {
            ACCENT
        };
        image.pixels[base + x0..base + x1].fill(color);
    }
    ctx.load_texture("active-cell-placement", image, egui::TextureOptions::LINEAR)
}
fn bars(
    ui: &mut Ui,
    values: &[Value],
    label: &str,
    selected: Option<i64>,
    capacity: Option<f64>,
) -> Option<usize> {
    if values.is_empty() || values.len() > 1024 {
        return None;
    }
    let peak = values.iter().filter_map(Value::as_f64).fold(1., f64::max);
    let (bounds, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().max(1.), 86.),
        egui::Sense::click(),
    );
    let dx = bounds.width() / values.len() as f32;
    let hover = response
        .hover_pos()
        .map(|p| (((p.x - bounds.left()) / dx) as usize).min(values.len() - 1));
    ui.painter()
        .rect_filled(bounds, 3., Color32::from_rgb(12, 20, 31));
    for (i, v) in values.iter().enumerate() {
        let amount = v.as_f64().unwrap_or(0.);
        let h = (bounds.height() - 4.) * (amount / peak).clamp(0., 1.) as f32;
        let x = bounds.left() + dx * i as f32;
        let color = if hover == Some(i) || selected == Some(i as i64) {
            BLUE
        } else if capacity.is_some_and(|c| amount > c) {
            WARN
        } else {
            ACCENT
        };
        let rect = egui::Rect::from_min_size(
            egui::pos2(x, bounds.bottom() - h),
            egui::vec2((dx - 1.).max(dx * 0.65), h),
        );
        ui.painter().rect_filled(rect, 0., color);
    }
    let clicked = response.clicked();
    if let Some(i) = hover {
        response.on_hover_text(format!("{label}  {i}    ·    {}", values[i]));
    }
    hover.filter(|_| clicked)
}
