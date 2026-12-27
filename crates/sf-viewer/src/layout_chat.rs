//! Bounded, view-only commands. No chat action writes GDS or starts verification.
use crate::{App, Tool, digital::Page, egui, studio::count};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LayoutAction {
    Summary,
    Fit,
    Zoom(bool),
    Grid(Option<bool>),
    Find(String),
    Solo(u16, u16),
    ShowAll,
    SelectTool(String),
    Back,
}

fn query(text: &str) -> Result<&str, String> {
    let q = text.trim();
    if q.is_empty() || q.len() > 512 || q.chars().any(char::is_control) {
        return Err("请输入单行名称，最多 512 字节。".into());
    }
    Ok(q)
}

impl App {
    /// Use the same precedence as the editor's auxiliary window paint order.
    pub(crate) fn chat_tool(&self) -> &'static str {
        if self.digital.open {
            match self.digital.current_page() {
                Page::Database => "db",
                Page::Counter => "rtl-flow",
                Page::Netlist => "netlist",
                Page::Row => "row",
            }
        } else if self.pdk.open {
            "pdk"
        } else if self.review.open {
            "review"
        } else if self.assistant.open {
            "assistant"
        } else {
            "layout"
        }
    }

    fn layout_summary(&self) -> String {
        let s = self.editor.document().summaries()[&self.cell];
        let visible = self.layers.values().filter(|layer| layer.visible).count();
        let (layer, kind) = self.layer;
        let grid = if self.grid { "开" } else { "关" };
        let draft = if self.dirty {
            " · 有未保存修改"
        } else {
            ""
        };
        format!(
            "{}{draft}\n共 {} 个图层，{} 个可见。绘制层 {layer}/{kind}，网格{grid}。\n{} 个矩形，{} 个多边形，{} 条路径，{} 个文本。",
            self.cell.0,
            self.layers.len(),
            visible,
            count(s.occurrences),
            count(s.polygon_occurrences),
            count(s.path_occurrences),
            count(s.text_occurrences)
        )
    }

    pub(crate) fn chat_tool_summary(&self) -> Result<String, String> {
        match self.chat_tool() {
            "db" | "row" | "netlist" | "rtl-flow" => self.digital.chat_summary(),
            "pdk" => {
                let named = self
                    .layers
                    .keys()
                    .filter(|&&k| self.pdk.layer_label(k).is_some())
                    .count();
                let state = if self.pdk.busy() {
                    "工艺任务进行中"
                } else if !self.dirty && self.pdk.matches_layout(self.source_sha256.as_deref()) {
                    "工艺参考版图与已加载文件的摘要一致"
                } else {
                    "尚未确认当前版图与工艺参考版图一致"
                };
                Ok(format!(
                    "{state}。\n当前 {} 个图层中有 {named} 个可读取工艺别名。",
                    self.layers.len()
                ))
            }
            "review" => {
                let state = if self.review.locator.available() {
                    "可按完整的 DRC 规则名称定位标记。"
                } else {
                    "暂无可定位的 DRC 标记，请核对运行记录和加载状态。"
                };
                Ok(format!(
                    "正在复核 {}。{state}\n复核决定由你确认。",
                    self.cell.0
                ))
            }
            "assistant" => Ok(format!(
                "AI 讨论的当前单元是 {}。本次摘要仅读取本地画布。\n{}",
                self.cell.0,
                self.layout_summary()
            )),
            _ => Ok(self.layout_summary()),
        }
    }

    pub(crate) fn logic_probe(&self, raw: &str) -> Result<crate::digital::Probe, String> {
        let issue = serde_json::from_str(raw).map_err(|_| "定位记录格式错误。")?;
        let probe = crate::digital::Probe::from_logic(
            &issue,
            self.source_sha256.as_deref(),
            &self.cell.0,
            self.um(),
        )
        .ok_or("请核对 GDS 摘要、顶层单元、坐标和 DBU 单位。")?;
        // Repair targets must belong to the actual top. Database DRC markers
        // can legitimately extend beyond the chip edge.
        if !probe.in_cell(&self.editor.document().summaries()[&self.cell]) {
            return Err("修复目标不在当前顶层版图范围内。".into());
        }
        Ok(probe)
    }

    pub(crate) fn prepare_probe(&mut self) -> Result<(), String> {
        self.probe = None;
        if self
            .error
            .as_deref()
            .is_some_and(|e| e.starts_with("版图定位失败 · "))
        {
            self.error = None;
        }
        self.check_view_action()?;
        if self.dirty {
            return Err("版图有未保存修改，请先保存副本。".into());
        }
        if self.review.locator.visible() {
            return Err("请关闭 DRC 标记后再定位。".into());
        }
        Ok(())
    }

    pub(crate) fn show_probe(&mut self, target: Result<crate::digital::Probe, String>) {
        match self.prepare_probe().and(target) {
            Ok(probe) => {
                self.set_tool(crate::Tool::Select);
                self.ruler = None;
                self.selected = None;
                self.fit = false;
                self.probe = Some(probe);
            }
            Err(reason) => {
                self.error
                    .get_or_insert_with(|| format!("版图定位失败 · {reason}"));
            }
        }
    }

    fn check_view_action(&self) -> Result<(), String> {
        if self.layer_popup || self.error.is_some() || self.placement.is_some() {
            return Err("请先关闭提示、图层对话框或布局预览。".into());
        }
        if self.start.is_some() {
            return Err("有尚未结束的画布操作，请先完成或在画布按 Esc 取消。".into());
        }
        Ok(())
    }

    pub(crate) fn chat_tool_find(&mut self, q: &str) -> Result<String, String> {
        let q = query(q)?;
        self.check_view_action()?;
        match self.chat_tool() {
            "layout" => self.layout_chat(LayoutAction::Find(q.to_owned())),
            "db" if self.dirty || self.pdk.busy() => {
                Err("请先处理版图修改或等待工艺任务结束。".into())
            }
            "db" => self.digital.chat_query(q),
            "review" => {
                if self.dirty || !self.review.locator.can_locate(q) {
                    return Err(
                        "当前复核记录没有可定位的对应标记，请核对规则全名和版图版本。".into(),
                    );
                }
                self.review.locator.request(q.to_owned());
                self.review.open = false;
                Ok(format!("已请求定位规则 {q} 的第一条可用标记。"))
            }
            _ => Err(
                "当前工具不支持名称筛选。可切换到设计数据库追踪对象，或在版图中筛选单元。".into(),
            ),
        }
    }

    fn find_cells(&mut self, q: &str) -> String {
        let n = self
            .browser
            .find_cells(self.editor.document(), &self.cell, q);
        format!("已按「{q}」筛选单元层次，共匹配 {n} 个单元。")
    }

    pub(crate) fn layout_chat(&mut self, action: LayoutAction) -> Result<String, String> {
        if action != LayoutAction::Summary {
            self.check_view_action()?;
            if self.chat_tool() != "layout" {
                return Err("请先返回版图画布，再调整视图。".into());
            }
        }
        match action {
            LayoutAction::Summary => Ok(self.layout_summary()),
            LayoutAction::Fit => {
                self.fit = true;
                Ok(format!("已设置全图适配，当前单元 {}。", self.cell.0))
            }
            LayoutAction::Zoom(enlarge) => {
                let before = self.camera.zoom;
                let ratio = if enlarge { 2. } else { 0.5 };
                // Centered zoom does not require a screen coordinate or pointer.
                self.camera
                    .zoom_at(egui::Rect::ZERO, egui::Pos2::ZERO, ratio);
                if self.camera.zoom == before {
                    return Err("已到缩放范围边界。".into());
                }
                self.fit = false;
                Ok(format!(
                    "已围绕画布中心缩放到原来的 {:.0}%。",
                    self.camera.zoom * 100. / before
                ))
            }
            LayoutAction::Grid(value) => {
                self.grid = value.unwrap_or(!self.grid);
                let state = if self.grid { "显示" } else { "隐藏" };
                Ok(format!("已{state}网格。捕捉间距仍为 {} DBU。", self.snap))
            }
            LayoutAction::Find(q) => Ok(self.find_cells(query(&q)?)),
            LayoutAction::Solo(layer, kind) => {
                let key = (layer, kind);
                if !self.layers.contains_key(&key) {
                    return Err(format!(
                        "版图中没有 {layer}/{kind} 图层，已保留原来的可见性。"
                    ));
                }
                self.layer = key;
                for (k, style) in &mut self.layers {
                    style.visible = *k == key;
                }
                Ok(format!(
                    "已独显 {layer}/{kind}，并将其设为当前绘制层。\n隐藏了其余 {} 个图层。可发送「显示所有图层」恢复。",
                    self.layers.len() - 1
                ))
            }
            LayoutAction::ShowAll => {
                for style in self.layers.values_mut() {
                    style.visible = true;
                }
                Ok(format!("已显示全部 {} 个图层。", self.layers.len()))
            }
            LayoutAction::SelectTool(key) => {
                let (tool, label) = match key.as_str() {
                    "select" => (Tool::Select, "选择"),
                    "pan" => (Tool::Pan, "平移"),
                    "ruler" => (Tool::Ruler, "测量"),
                    "box" => (Tool::Box, "矩形"),
                    "move" => (Tool::Move, "移动"),
                    _ => return Err("未识别该画布工具。".into()),
                };
                self.set_tool(tool);
                Ok(format!("已切换到{label}工具。"))
            }
            LayoutAction::Back => {
                if self.history.is_empty() {
                    return Err("没有可返回的上一个单元。".into());
                }
                if self.dirty || self.review.locator.visible() {
                    return Err("切换单元前，请先处理未保存的修改并关闭 DRC 标记。".into());
                }
                self.back();
                Ok(format!("已返回单元 {}。", self.cell.0))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LayoutAction::*, *};

    #[test]
    fn view_actions_change_visible_state_but_never_edit_layout() {
        let mut app = App::demo();
        let initial = app.editor.document().encode();
        let visible = app.layers.len();
        let (layer, kind) = *app.layers.keys().next_back().unwrap();
        assert_eq!(app.chat_tool(), "layout");
        app.layout_chat(Solo(layer, kind)).unwrap();
        assert_eq!(app.layer, (layer, kind));
        assert!(
            app.layers
                .iter()
                .all(|(k, s)| s.visible == (*k == app.layer))
        );
        let reply = app.layout_chat(Summary).unwrap();
        assert!(reply.contains(&format!("{visible} 个图层，1 个可见")));
        assert!(app.layout_chat(Solo(u16::MAX, u16::MAX)).is_err());
        assert_eq!(reply, app.chat_tool_summary().unwrap());
        app.layout_chat(ShowAll).unwrap();
        assert!(app.layers.values().all(|s| s.visible));
        app.layout_chat(Grid(Some(false))).unwrap();
        assert!(!app.grid);
        app.layout_chat(Grid(None)).unwrap();
        assert!(app.grid);
        let before = app.camera;
        app.layout_chat(Zoom(true)).unwrap();
        assert!(!app.fit);
        assert_eq!(app.camera.zoom, before.zoom * 2.);
        assert_eq!(app.camera.center, before.center);
        app.layout_chat(Zoom(false)).unwrap();
        assert_eq!(app.camera.zoom, before.zoom);
        app.layout_chat(Fit).unwrap();
        assert!(app.fit);
        app.layout_chat(SelectTool("ruler".into())).unwrap();
        assert!(app.tool == Tool::Ruler);
        assert!(app.layout_chat(SelectTool("delete".into())).is_err());
        assert!(app.tool == Tool::Ruler);
        assert_eq!(app.editor.document().encode(), initial);
        assert!(!app.dirty);
    }

    #[test]
    fn respects_hierarchy_and_pending_operations() {
        let mut app = App::demo();
        let top = app.cell.clone();
        let child = app.editor.document().layout().cells[&top].instances[0]
            .target
            .clone();
        let found = app.layout_chat(Find(child.0.clone())).unwrap();
        assert!(!found.contains("匹配 0 个单元"));
        assert_eq!(app.cell, top);
        assert!(
            app.chat_tool_find("unknown-name!")
                .unwrap()
                .contains("匹配 0 个单元")
        );
        assert!(app.chat_tool_find(" \n").is_err());
        assert!(app.layout_chat(Back).is_err());
        app.focus(child);
        app.start = Some(app.position);
        assert!(app.layout_chat(Back).is_err());
        assert!(app.layout_chat(SelectTool("pan".into())).is_err());
        assert_eq!(app.start, Some(app.position));
        app.start = None;
        app.dirty = true;
        assert!(app.layout_chat(Back).is_err());
        app.dirty = false;
        app.layout_chat(Back).unwrap();
        assert_eq!(app.cell, top);
    }

    #[test]
    fn auxiliary_context_follows_open_tool_and_blocks_unbound_queries() {
        let mut app = App::demo();
        for (page, expected) in [
            (Page::Netlist, "netlist"),
            (Page::Counter, "rtl-flow"),
            (Page::Row, "row"),
            (Page::Database, "db"),
        ] {
            app.digital.studio_page(page);
            assert_eq!(app.chat_tool(), expected);
            assert_eq!(app.chat_tool_summary().is_ok(), page != Page::Database);
            assert!(app.chat_tool_find("net:clk").is_err());
            assert!(app.layout_chat(Grid(None)).is_err());
        }
        app.digital.open = false;
        app.pdk.open = true;
        assert_eq!(app.chat_tool(), "pdk");
        assert!(app.chat_tool_summary().unwrap().contains("尚未确认"));
        app.pdk.open = false;
        app.review.open = true;
        assert_eq!(app.chat_tool(), "review");
        assert!(app.chat_tool_find("NO_MARKERS").is_err());
        assert!(app.review.open);
        app.review.open = false;
        app.assistant.open = true;
        assert_eq!(app.chat_tool(), "assistant");
        assert!(app.chat_tool_summary().unwrap().contains(&app.cell.0));
    }
}
