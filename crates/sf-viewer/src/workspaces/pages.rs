//! Interactive engineering pages. Lists use only visible rows. A changed
//! filter is evaluated once and cached for the lifetime of this DB view.
use super::*;
use crate::theme;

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
    ui.add_space(3.);
    ui.separator();
    if !title.is_empty() {
        ui.horizontal_wrapped(|ui| {
            let (name, scope) = title.split_once("  /  ").unwrap_or((title, ""));
            ui.label(RichText::new(name).strong().size(15.));
            if !scope.is_empty() {
                hint(ui, scope);
            }
        });
    }
    f(ui);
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
                None if matches!(k, "wns_ns" | "tns_ns") => timing_value(value, false),
                None if value.is_f64() => number(value),
                None if value.is_array() => list(value)
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .map_or_else(|| item.to_string(), str::to_owned)
                    })
                    .collect::<Vec<_>>()
                    .join("  ·  "),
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
        .min_scrolled_height(if id == "timing" {
            (height + 4.) * n.min(8) as f32
        } else {
            64.
        })
        .auto_shrink([false, true])
        .show_rows(ui, height, n, |ui, range| {
            for i in range {
                ui.push_id(i, |ui| f(ui, i));
            }
        });
}
/// Headers and clickable data rows share column fractions. Keep the complete
/// unshortened line for keyboard users and for object trace tooltips.
#[derive(Clone, Copy)]
enum RowKind {
    Header,
    Trace,
    Comparison,
    Corner(bool),
    Slack,
}
impl RowKind {
    fn negative_slack(self, col: usize) -> bool {
        match self {
            Self::Comparison => matches!(col, 1 | 2),
            Self::Corner(_) => col >= 2,
            Self::Slack => col == 2,
            _ => false,
        }
    }
}

struct Columns<'a> {
    widths: &'a [f32],
    numeric: usize,
}
impl Columns<'_> {
    fn heading(&self, ui: &mut Ui, fields: &[&str]) {
        self.draw(ui, fields, RowKind::Header);
    }
    fn trace(&self, ui: &mut Ui, fields: &[&str], id: String, action: &mut Option<Action>) {
        if self.draw(ui, fields, RowKind::Trace).clicked() {
            *action = Some(Action::Trace(id));
        }
    }
    fn draw(&self, ui: &mut Ui, fields: &[&str], kind: RowKind) -> egui::Response {
        debug_assert_eq!(fields.len(), self.widths.len());
        let p = theme::palette(ui);
        let height = ui
            .spacing()
            .interact_size
            .y
            .max(ui.text_style_height(&egui::TextStyle::Body) + 6.);
        let header = matches!(kind, RowKind::Header);
        let selected = matches!(kind, RowKind::Corner(true));
        let interactive = !matches!(kind, RowKind::Header | RowKind::Comparison);
        let sense = if !interactive {
            egui::Sense::hover()
        } else {
            egui::Sense::click()
        };
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), height), sense);
        let paint = ui.painter();
        if header || selected || (interactive && (response.hovered() || response.has_focus())) {
            paint.rect_filled(
                rect,
                3,
                if header {
                    theme::tool_surface(ui)
                } else if selected {
                    theme::active_fill(ui)
                } else {
                    p.hover
                },
            );
        }
        if selected || response.has_focus() {
            paint.vline(
                rect.left() + 1.,
                rect.y_range(),
                egui::Stroke::new(2.0_f32, theme::active_ink(ui)),
            );
        }
        let mut elided = false;
        let mut x = rect.left();
        for (i, (&field, &fraction)) in fields.iter().zip(self.widths).enumerate() {
            let w = fraction * rect.width();
            let fg = if header {
                p.muted
            } else if kind.negative_slack(i) && field.starts_with('-') {
                p.bad
            } else {
                p.text
            };
            let font = if header {
                egui::FontId::proportional(12.)
            } else {
                egui::FontId::monospace(12.5)
            };
            let mut job = egui::text::LayoutJob::simple_singleline(field.into(), font, fg);
            job.wrap.max_width = (w - 12.).max(1.);
            job.wrap.max_rows = 1;
            job.wrap.break_anywhere = true;
            let galley = paint.layout_job(job);
            elided |= galley.elided;
            let left = if i >= self.numeric {
                x + w - 6. - galley.size().x
            } else {
                x + 6.
            };
            paint.galley(
                egui::pos2(left, rect.center().y - galley.size().y / 2.),
                galley,
                fg,
            );
            x += w;
        }
        if interactive {
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    fields.join("   ·   "),
                )
            });
        }
        let response = if interactive {
            response.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            response
        };
        if elided {
            response.on_hover_text(fields.join("   ·   "))
        } else {
            response
        }
    }
}
#[derive(Default)]
pub(super) struct Filter {
    key: Option<(String, i64)>,
    rows: Vec<usize>,
}
impl Controls {
    fn path_scope(&self, post: bool) -> i64 {
        (self.corner * 8 + self.mode * 4 + (!self.violations_only) as usize * 2 + post as usize)
            as i64
    }
}
impl Filter {
    fn gates(&mut self, gates: &[Value], query: &str) -> &[usize] {
        self.get(gates.len(), query, 0, |i, q| {
            let g = &gates[i];
            ["name", "master", "kind"]
                .iter()
                .any(|k| matches(txt(&g[k]), q))
                || g["pins"]
                    .as_object()
                    .is_some_and(|pins| pins.values().any(|p| matches(txt(p), q)))
        })
    }
    fn cells(&mut self, r: &Results, query: &str, row: Option<i64>) -> &[usize] {
        self.get(r.cells.len(), query, row.unwrap_or(-1), |i, q| {
            let c = &r.cells[i];
            row.is_none_or(|row| row == c.row) && (matches(&c.name, q) || matches(&c.master, q))
        })
    }
    fn branches(&mut self, data: &[Value], query: &str, kind: usize) -> &[usize] {
        self.get(data.len(), query, kind as i64, |i, q| {
            let b = &data[i];
            matches(txt(&b["input"]), q)
                || matches(txt(&b["output"]), q)
                || ["drivers", "sinks"]
                    .iter()
                    .any(|k| list(&b[k]).iter().any(|v| matches(txt(v), q)))
        })
    }
    fn nets(&mut self, r: &Results, query: &str) -> &[usize] {
        self.get(r.nets.len(), query, 0, |i, q| matches(&r.nets[i].name, q))
    }
    fn paths(&mut self, rows: &[Value], query: &str, scope: i64) -> &[usize] {
        self.get(rows.len(), query, scope, |i, q| {
            ["id", "net", "startpoint"]
                .iter()
                .any(|k| matches(txt(&rows[i][k]), q))
        })
    }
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
mod chat;
mod rtl;
pub(crate) use chat::ChatAction;
impl Controls {
    pub(super) fn rtl(&mut self, ui: &mut Ui, d: &Inputs, draft: &mut Draft, dirty: &mut bool) {
        panel(ui, "", |ui| {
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
                    let cols = Columns {
                        widths: &[0.65, 0.35],
                        numeric: 2,
                    };
                    cols.heading(ui, &["层次路径", "模块"]);
                    table(ui, "rtl_tree", nodes.len(), 4, |ui, i| {
                        let path = txt(&nodes[i]["path"]);
                        cols.trace(
                            ui,
                            &[path, txt(&nodes[i]["module"])],
                            format!("rtl:{path}"),
                            action,
                        );
                    });
                }
            });
            panel(ui, "门级网表  /  实例与连接", |ui| {
                search(ui, &mut self.gate, "实例名、单元类型或连接网络");
                let ids = self.gate_filter.gates(gates, &self.gate);
                ui.horizontal_wrapped(|ui| {
                    hint(ui, "匹配对象");
                    theme::count_badge(ui, ids.len());
                    hint(ui, format!("共 {} 项    ·    点击行追踪对象", gates.len()));
                });
                let cols = Columns {
                    widths: &[0.30, 0.28, 0.42],
                    numeric: 3,
                };
                cols.heading(ui, &["实例", "主单元", "引脚连接"]);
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
                    cols.trace(
                        ui,
                        &[name, txt(&g["master"]), &pins],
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
                        hint(ui, format!("× {n}"));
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
                if fixed {
                    ui.label("行数");
                    theme::count_badge(ui, draft.rows as usize)
                        .on_hover_text("由分区确定的核心区总行数");
                } else {
                    edit(ui, "行数", &mut draft.rows, 2..=1024, dirty)
                }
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
            if let Some((w, h)) = core_size(t, draft) {
                ui.label(format!(
                    "核心区    {w:.3} × {h:.3} µm      面积    {:.2} µm²",
                    w * h
                ));
                let (board, _) = ui.allocate_exact_size(
                    egui::vec2(
                        ui.available_width(),
                        (ui.available_height() * 0.46).clamp(164., 380.),
                    ),
                    egui::Sense::hover(),
                );
                let bounds = board.shrink(18.);
                ui.painter().rect_filled(board, 4, theme::tool_surface(ui));
                let scale = (bounds.width() as f64 / w).min(bounds.height() as f64 / h);
                let rect = egui::Rect::from_center_size(
                    bounds.center(),
                    egui::vec2((w * scale) as f32, (h * scale) as f32),
                );
                ui.painter().rect_filled(rect, 2., theme::active_fill(ui));
                ui.painter().text(
                    rect.center_top() - egui::vec2(0., 2.),
                    egui::Align2::CENTER_BOTTOM,
                    format!("{w:.3} µm"),
                    egui::FontId::monospace(12.),
                    theme::palette(ui).text,
                );
                if rect.left() - board.left() > 100. {
                    ui.painter().text(
                        rect.left_center() - egui::vec2(9., 0.),
                        egui::Align2::RIGHT_CENTER,
                        format!("{h:.3} µm"),
                        egui::FontId::monospace(12.),
                        theme::palette(ui).text,
                    );
                }
                for i in 0..=draft.rows.min(24) {
                    let y =
                        rect.bottom() - rect.height() * i as f32 / draft.rows.clamp(1, 24) as f32;
                    ui.painter().hline(
                        rect.x_range(),
                        y,
                        egui::Stroke::new(
                            1.0_f32,
                            crate::theme::palette(ui).muted.gamma_multiply(0.6),
                        ),
                    );
                }
                ui.painter().rect_stroke(
                    rect,
                    1,
                    egui::Stroke::new(1.5_f32, theme::active_ink(ui)),
                    egui::StrokeKind::Inside,
                );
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
            stats(ui, t, &[("cap", "Endcap")]);
            stats(ui, t, &[("fillers", "Filler")]);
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
            let dark = ui.visuals().dark_mode;
            if self
                .placement_map
                .as_ref()
                .is_some_and(|(old, _)| *old != dark)
            {
                self.placement_map = None;
            }
            let (_, map) = self
                .placement_map
                .get_or_insert_with(|| (dark, placement_map(ui.ctx(), r, dark)));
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
                let (_, reg, logic) = map_colors(dark);
                ui.colored_label(reg, "■");
                ui.label("DFF");
                ui.colored_label(logic, "■");
                ui.label("其他逻辑单元");
                hint(ui, "仅显示逻辑单元，密集区域为抽样预览。");
            });
            ui.horizontal_wrapped(|ui| {
                if theme::tab(ui, self.row.is_none(), "全部行").clicked() {
                    self.row = None;
                }
                let mut row = self.row.unwrap_or(0);
                if theme::tab(ui, self.row.is_some(), "按行").clicked() {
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
            let ids = self.cell_filter.cells(r, &self.cell, self.row);
            ui.horizontal_wrapped(|ui| {
                hint(ui, "匹配对象");
                theme::count_badge(ui, ids.len());
                hint(
                    ui,
                    format!("共 {} 项    ·    点击行追踪对象", r.cells.len()),
                );
            });
            let cols = Columns {
                widths: &[0.08, 0.25, 0.26, 0.08, 0.33],
                numeric: 5,
            };
            cols.heading(ui, &["行号", "实例", "主单元", "方向", "原点与尺寸 / DBU"]);
            table(ui, "cells", ids.len(), 10, |ui, i| {
                let c = &r.cells[ids[i]];
                cols.trace(
                    ui,
                    &[
                        &c.row.to_string(),
                        &c.name,
                        &c.master,
                        &c.orient,
                        &format!("({}, {})   {}×{}", c.x, c.y, c.width, c.height),
                    ],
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
                    if theme::tab(
                        ui,
                        self.branch_type == i,
                        format!("{name}   {}", data.len()),
                    )
                    .clicked()
                    {
                        self.branch_type = i;
                    }
                }
            });
            let (_, kind, data, offset) = categories[self.branch_type];
            search(ui, &mut self.branch, "输入、输出、驱动或负载实例");
            let indices = self
                .tree_filter
                .branches(data, &self.branch, self.branch_type);
            ui.horizontal_wrapped(|ui| {
                hint(ui, "匹配对象");
                theme::count_badge(ui, indices.len());
                hint(ui, format!("共 {} 项    ·    点击行追踪对象", data.len()));
            });
            let cols = Columns {
                widths: &[0.12, 0.37, 0.37, 0.14],
                numeric: 3,
            };
            cols.heading(ui, &["分支", "输入", "输出", "负载数"]);
            table(ui, kind, indices.len(), 9, |ui, i| {
                let n = indices[i];
                let b = &data[n];
                cols.trace(
                    ui,
                    &[
                        &format!("#{}", n + offset),
                        txt(&b["input"]),
                        txt(&b["output"]),
                        &list(&b["sinks"]).len().to_string(),
                    ],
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
            let ids = self.net_filter.nets(r, &self.signal);
            ui.horizontal_wrapped(|ui| {
                hint(ui, "匹配对象");
                theme::count_badge(ui, ids.len());
                hint(ui, format!("共 {} 项    ·    点击行追踪对象", r.nets.len()));
            });
            let cols = Columns {
                widths: &[0.34, 0.38, 0.15, 0.13],
                numeric: 2,
            };
            cols.heading(ui, &["网络", "层 / 数据类型", "线段图形数", "过孔图形数"]);
            table(ui, "nets", ids.len(), 10, |ui, i| {
                let n = &r.nets[ids[i]];
                let layers = n
                    .layers
                    .iter()
                    .map(|[l, t]| format!("{l}/{t}"))
                    .collect::<Vec<_>>()
                    .join("   ");
                cols.trace(
                    ui,
                    &[
                        &n.name,
                        &layers,
                        &n.segments.to_string(),
                        &n.vias.to_string(),
                    ],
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
        let reveal = self.reveal.take();
        if matches!(reveal, Some(TimingTarget::Comparison)) {
            ui.scroll_to_cursor(Some(egui::Align::Min));
        }
        let mut t = &r.timing;
        let mut post = false;
        if let Some(p) = &r.postfill {
            let id = ui.make_persistent_id(("sta-stage", txt(&p.timing["binding"]["verify_head"])));
            post = self
                .post_fill
                .or_else(|| ui.data(|d| d.get_temp::<bool>(id)))
                .unwrap_or(true);
            ui.horizontal_wrapped(|ui| {
                for (flag, title) in [(false, "填充前"), (true, "填充后")] {
                    if theme::tab(ui, post == flag, title).clicked() {
                        post = flag;
                    }
                }
                ui.separator();
                hint(ui, format!("互连电容增加  {:.3} fF", p.delta_ff));
                if ui
                    .button("复制报告目录")
                    .on_hover_text(p.root.display().to_string())
                    .clicked()
                {
                    ui.ctx().copy_text(p.root.display().to_string());
                }
            });
            self.post_fill = Some(post);
            ui.data_mut(|d| d.insert_temp(id, post));
            if post {
                t = &p.timing;
            }
            if ui.available_width() >= 910. {
                ui.columns(2, |cols| {
                    comparison(&mut cols[0], &r.timing, &p.timing, self.corner);
                    corners_table(&mut cols[1], t, &mut self.corner);
                });
            } else {
                comparison(ui, &r.timing, &p.timing, self.corner);
                corners_table(ui, t, &mut self.corner);
            }
        } else {
            corners_table(ui, t, &mut self.corner);
        }
        let c = selected_corner(t, self.corner);
        ui.horizontal_wrapped(|ui| {
            theme::section(
                ui,
                if post {
                    "填充后估算"
                } else {
                    "填充前估算"
                },
            );
            stats(
                ui,
                c,
                &[
                    ("status", "状态"),
                    ("period_ns", "周期 / ns"),
                    ("max_slew_violations", "转换时间违规"),
                    ("max_cap_violations", "负载违规"),
                    ("clamped_lookups", "越界查表"),
                ],
            );
        });
        hint(
            ui,
            if post {
                "基于受检 GDS 填充几何和分布式 RC 的工程估算，不能作为签核依据。"
            } else {
                "基于填充前布线的估算结果，不能作为签核依据。"
            },
        );
        for (key, label, unit) in [
            ("slow_pins_ps", "转换时间超限", "ps"),
            ("overloaded_pins_ff", "负载超限", "fF"),
        ] {
            let Some(pins) = c[key].as_object().filter(|pins| !pins.is_empty()) else {
                continue;
            };
            panel(ui, &format!("{label}  /  {} 个引脚", pins.len()), |ui| {
                let cols = Columns {
                    widths: &[0.29, 0.22, 0.24, 0.13, 0.12],
                    numeric: 3,
                };
                cols.heading(
                    ui,
                    &[
                        "引脚",
                        "网络",
                        "工况",
                        &format!("估算值 / {unit}"),
                        &format!("上限 / {unit}"),
                    ],
                );
                let rows = pins.iter().collect::<Vec<_>>();
                table(ui, key, rows.len(), 6, |ui, i| {
                    let (id, p) = rows[i];
                    let corner = p["corner"].as_str().unwrap_or_else(|| txt(&c["corner"]));
                    cols.trace(
                        ui,
                        &[
                            id,
                            txt(&p["net"]),
                            corner,
                            &number(&p["value"]),
                            &number(&p["limit"]),
                        ],
                        id.clone(),
                        action,
                    );
                });
            });
        }
        if matches!(reveal, Some(TimingTarget::Path)) {
            ui.scroll_to_cursor(Some(egui::Align::Min));
        }
        panel(ui, "", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("路径分析").size(15.).strong());
                for (idx, label) in ["Setup", "Hold"].into_iter().enumerate() {
                    if theme::tab(ui, self.mode == idx, label).clicked() {
                        self.mode = idx;
                    }
                }
                hint(ui, "单位  ns");
                let stage = if post { "填充后" } else { "填充前" };
                if let (Some(temp), Some(volts)) =
                    (c["nominal_c"].as_f64(), c["nominal_v"].as_f64())
                {
                    hint(ui, format!("{stage} · {temp} °C · {volts} V"));
                } else {
                    hint(ui, stage);
                }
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
                let name = txt(&check["corner"]);
                let corner = list(&t["corners"]).iter().find(|row| row["corner"] == name);
                if let Some((temp, volts)) =
                    corner.and_then(|row| row["nominal_c"].as_f64().zip(row["nominal_v"].as_f64()))
                {
                    ui.small(format!("最差工况  {temp} °C · {volts} V"))
                        .on_hover_text(name);
                } else {
                    hint(ui, name);
                }
            }
            ui.label(format!(
                "{}   →   {}",
                txt(&check["startpoint"]),
                txt(&check["endpoint"])
            ));
            let path = list(&check["critical_path"]);
            let violations = list(&check["violating_endpoints"]);
            ui.horizontal_wrapped(|ui| {
                for (flag, label, n) in [
                    (false, "关键路径", path.len()),
                    (true, "违规端点", violations.len()),
                ] {
                    if theme::tab(ui, self.violations_only == flag, format!("{label}   {n}"))
                        .clicked()
                    {
                        self.violations_only = flag;
                    }
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.endpoint)
                        .hint_text("端点、引脚或网络")
                        .desired_width(232.)
                        .char_limit(180),
                );
                if !self.endpoint.is_empty() && ui.button("清除").clicked() {
                    self.endpoint.clear();
                }
            });
            let critical = !self.violations_only;
            let rows = if critical { path } else { violations };
            let scope = self.path_scope(post);
            let ids = self.path_filter.paths(rows, &self.endpoint, scope);
            let cols = Columns {
                widths: if critical {
                    &[0.32, 0.26, 0.14, 0.14, 0.14]
                } else {
                    &[0.34, 0.34, 0.16, 0.16]
                },
                numeric: 2,
            };
            if critical {
                cols.heading(ui, &["对象", "网络", "增量", "到达时间", "转换时间"]);
            } else {
                cols.heading(ui, &["起点", "违规端点", "裕量", "到达时间"]);
            }
            table(ui, "timing", ids.len(), 12, |ui, i| {
                let p = &rows[ids[i]];
                let id = txt(&p["id"]);
                if critical {
                    cols.trace(
                        ui,
                        &[
                            id,
                            txt(&p["net"]),
                            &number(&p["increment_ns"]),
                            &number(&p["arrival_ns"]),
                            &number(&p["slew_ns"]),
                        ],
                        id.to_owned(),
                        action,
                    );
                } else if cols
                    .draw(
                        ui,
                        &[
                            txt(&p["startpoint"]),
                            id,
                            &timing_value(&p["slack_ns"], false),
                            &number(&p["arrival_ns"]),
                        ],
                        RowKind::Slack,
                    )
                    .clicked()
                {
                    *action = Some(Action::Trace(id.to_owned()));
                }
            });
        });
    }
}

fn core_size(t: &Value, draft: &Draft) -> Option<(f64, f64)> {
    let unit = t["dbu_per_micron"].as_f64()?;
    let w = draft.sites as f64 * t["site"].as_f64()? / unit;
    let h = draft.rows as f64 * t["height"].as_f64()? / unit;
    (w.is_finite() && h.is_finite() && w > 0. && h > 0.).then_some((w, h))
}
// Keep the usual column precision for round values, without rounding a
// small violation or a change between reports to a signed zero.
fn timing_number(v: f64, digits: usize) -> String {
    if !v.is_finite() {
        return "—".into();
    }
    if v == 0. {
        return format!("{:.digits$}", 0.);
    }
    if v.abs() < 10_f64.powi(-(digits as i32)) {
        return format!("{v:.digits$e}");
    }
    format!("{v:.digits$}")
}
fn timing_value(v: &Value, ps: bool) -> String {
    v.as_f64().map_or_else(
        || "—".into(),
        |ns| {
            if ps {
                timing_number(ns * 1000., 2)
            } else {
                timing_number(ns, 4)
            }
        },
    )
}
fn selected_corner(t: &Value, index: usize) -> &Value {
    index
        .checked_sub(1)
        .and_then(|i| list(&t["corners"]).get(i))
        .unwrap_or(t)
}

fn comparison(ui: &mut Ui, before: &Value, after: &Value, index: usize) {
    let task = txt(&after["binding"]["run_id"]);
    let (before, after, label) = if index == 0 {
        (before, after, "综合最差值".to_owned())
    } else {
        let Some((a, b)) = data::timing_pairs(before, after)
            .ok()
            .and_then(|rows| rows.get(index - 1).copied())
        else {
            hint(ui, "所选工况无法与另一阶段配对。");
            return;
        };
        (a, b, format!("工况 {index}"))
    };
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        theme::section(ui, "填充前后对比");
        hint(
            ui,
            format!(
                "{label}    {}  →  {}",
                txt(&before["status"]),
                txt(&after["status"])
            ),
        );
    });
    let cols = Columns {
        widths: &[0.31, 0.23, 0.23, 0.23],
        numeric: 1,
    };
    cols.heading(ui, &["指标", "填充前", "填充后", "变化"]);
    for (label, key, metric) in [
        ("电容 / fF", "parasitics", "total_cap_ff"),
        ("Setup WNS / ns", "setup", "wns_ns"),
        ("Setup TNS / ns", "setup", "tns_ns"),
        ("Hold WNS / ps", "hold", "wns_ns"),
        ("Hold TNS / ps", "hold", "tns_ns"),
    ] {
        let a = &before[key][metric];
        let b = &after[key][metric];
        let ps = key == "hold";
        let delta = a
            .as_f64()
            .zip(b.as_f64())
            .map(|(x, y)| if ps { (y - x) * 1000. } else { y - x })
            .filter(|v| v.is_finite())
            .map_or_else(
                || "—".to_owned(),
                |delta| {
                    format!(
                        "{}{}",
                        if delta >= 0. { "+" } else { "" },
                        timing_number(delta, if ps { 2 } else { 5 })
                    )
                },
            );
        let value = |v| {
            if key == "parasitics" {
                number(v)
            } else {
                timing_value(v, ps)
            }
        };
        cols.draw(
            ui,
            &[label, &value(a), &value(b), &delta],
            RowKind::Comparison,
        );
    }
    hint(ui, format!("任务  {task}"));
}

fn corners_table(ui: &mut Ui, t: &Value, selected: &mut usize) {
    let corners = list(&t["corners"]);
    let single = t.get("corners").is_none();
    if *selected > corners.len() {
        *selected = 0;
    }
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        if single {
            theme::section(ui, "单工况 STA");
            hint(ui, txt(&t["corner"]));
        } else {
            theme::section(ui, "多工况 STA");
            theme::count_badge(ui, corners.len()).on_hover_text("报告中独立列出的工况总数");
            hint(ui, "选择工况查看路径");
        }
    });
    let cols = Columns {
        widths: &[0.30, 0.19, 0.25, 0.26],
        numeric: 1,
    };
    cols.heading(ui, &["温度", "电压", "建立裕量 / ns", "保持裕量 / ps"]);
    let key = ui.make_persistent_id("sta-selected-corner");
    let moved = ui.data_mut(|d| {
        let changed = d.get_temp::<usize>(key) != Some(*selected);
        d.insert_temp(key, *selected);
        changed
    });
    egui::ScrollArea::vertical()
        .id_salt("sta-corners")
        .min_scrolled_height(178.)
        .max_height(178.)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (i, c) in std::iter::once(t).chain(corners).enumerate() {
                let cond = |key: &str, unit: &str| {
                    c[key]
                        .as_f64()
                        .map_or_else(|| "—".into(), |v| format!("{v} {unit}"))
                };
                let aggregate = i == 0 && !single;
                let temp = if aggregate {
                    "综合最差值".to_owned()
                } else {
                    cond("nominal_c", "°C")
                };
                let voltage = if aggregate {
                    "—".to_owned()
                } else {
                    cond("nominal_v", "V")
                };
                let hold = timing_value(&c["hold"]["wns_ns"], true);
                let row = cols.draw(
                    ui,
                    &[
                        &temp,
                        &voltage,
                        &timing_value(&c["setup"]["wns_ns"], false),
                        &hold,
                    ],
                    RowKind::Corner(i == *selected),
                );
                if moved && !aggregate && *selected == i && corners.len() >= 5 {
                    row.scroll_to_me(None);
                }
                if row
                    .on_hover_text(if aggregate {
                        "各项独立取最差值"
                    } else {
                        txt(&c["corner"])
                    })
                    .clicked()
                {
                    *selected = i;
                }
            }
        });
    if *selected > 0 {
        let name = txt(&selected_corner(t, *selected)["corner"]);
        ui.label(
            RichText::new(format!("已选工况 {} · 悬停查看完整名称", selected))
                .small()
                .color(theme::palette(ui).muted),
        )
        .on_hover_text(name);
    }
}

fn map_colors(dark: bool) -> (Color32, Color32, Color32) {
    let p = theme::tones(dark);
    (
        if dark { p.bg } else { theme::SHELL_TOP },
        if dark {
            BLUE
        } else {
            Color32::from_rgb(41, 95, 161)
        },
        p.muted,
    )
}
/// Upload a single bounded texture per design. Use the actual X extents of
/// each active instance and its row, with row zero at the bottom.
fn placement_map(ctx: &egui::Context, r: &Results, dark: bool) -> egui::TextureHandle {
    const WIDTH: usize = 1024;
    let (bg, reg, logic) = map_colors(dark);
    let mut image = egui::ColorImage::new([WIDTH, r.rows], bg);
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
            reg
        } else {
            logic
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
    let p = theme::palette(ui);
    ui.painter()
        .rect_filled(bounds, 3., theme::tool_surface(ui));
    for (i, v) in values.iter().enumerate() {
        let amount = v.as_f64().unwrap_or(0.);
        let h = (bounds.height() - 4.) * (amount / peak).clamp(0., 1.) as f32;
        let x = bounds.left() + dx * i as f32;
        let color = if hover == Some(i) || selected == Some(i as i64) {
            theme::active_ink(ui)
        } else if capacity.is_some_and(|c| amount > c) {
            p.warn
        } else {
            p.muted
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn slack_precision_preserves_tiny_violations_and_normalizes_zero() {
        assert_eq!(timing_number(-0., 4), "0.0000");
        assert_eq!(timing_value(&json!(-0.), true), "0.00");
        assert_eq!(timing_value(&json!(-0.00000005), true), "-5.00e-5");
        assert_eq!(timing_value(&json!(2.300663829), false), "2.3007");
        for ps in [true, false] {
            let tiny = timing_value(&json!(-1e-14), ps);
            assert!(tiny.parse::<f64>().unwrap() < 0.);
            assert_eq!(timing_value(&Value::Null, ps), "—");
        }
    }
    #[test]
    fn timing_selects_corner_and_preserves_slack_units_and_trace_id() {
        let r = Results {
            timing: json!({
                "setup":{"wns_ns":0.9},
                "hold":{"wns_ns":0.020},
                "corners":[{"nominal_c":-40,"nominal_v":0.8,"corner":"fast",
                    "setup":{"wns_ns":1.25, "critical_path":[{"id":"pin:ff/D","net":"data"}]},
                    "hold":{"wns_ns":-0.00325}}]
            }),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        for dark in [false, true] {
            crate::theme::Appearance::load(None, Some(dark)).configure(&ctx);
            let mut view = Controls::default();
            let mut frame = |events| {
                let mut action = None;
                let out = ctx.run(
                    egui::RawInput {
                        events,
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(850., 1000.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default()
                            .show(ctx, |ui| view.timing(ui, &r, &mut action));
                    },
                );
                (action, out)
            };
            let mut click = |label: &str| {
                frame(vec![]);
                let (_, out) = frame(vec![]);
                let text = |s: &str| {
                    out.shapes
                        .iter()
                        .find_map(|shape| match &shape.shape {
                            egui::Shape::Text(t) if t.galley.text() == s => Some(t),
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("missing {s}"))
                };
                let neg = text("-3.25");
                assert_eq!(
                    neg.galley.job.sections[0].format.color,
                    theme::tones(dark).bad
                );
                assert_ne!(
                    text("-40 °C").galley.job.sections[0].format.color,
                    theme::tones(dark).bad
                );
                let target = text(label);
                let pos = target.pos + target.galley.size() * 0.5;
                let pointer = |pressed| {
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: Default::default(),
                        },
                    ]
                };
                frame(pointer(true));
                frame(pointer(false)).0
            };
            assert!(click("-40 °C").is_none());
            assert!(matches!(click("pin:ff/D"), Some(Action::Trace(ref id)) if id=="pin:ff/D"));
            assert_eq!(view.corner, 1);
        }
    }
    #[test]
    fn timing_missing_corner_resets_to_worst_and_negative_delta_is_neutral() {
        assert!(!RowKind::Comparison.negative_slack(3));
        assert!(RowKind::Comparison.negative_slack(2));
        let ctx = egui::Context::default();
        let mut stale = 3;
        let report = json!({"corners":[]});
        let out = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| corners_table(ui, &report, &mut stale));
        });
        assert_eq!(stale, 0);
        assert!(
            out.shapes
                .iter()
                .any(|x| matches!(&x.shape,egui::Shape::Text(t) if t.galley.text()=="—"))
        );
    }
}
