//! Cached master lists. Only visible rows are submitted to egui.
use super::*;

#[derive(Default)]
pub(super) struct Browser {
    children: bool,
    root: Option<CellId>,
    entries: Vec<(CellId, String, String)>,
    filter: String,
    rows: Vec<usize>,
    reset_scroll: bool,
}

impl Browser {
    pub(super) fn find_cells(&mut self, doc: &Document, cell: &CellId, query: &str) -> usize {
        self.filter = query.to_owned();
        self.reset_scroll = true;
        if self.children || self.root.is_none() {
            self.children = false;
            self.populate(doc, cell);
        } else {
            self.filter_rows();
        }
        self.rows.len()
    }

    fn populate(&mut self, doc: &Document, cell: &CellId) {
        self.entries.clear();
        self.root = Some(cell.clone());
        if self.children {
            let mut counts = BTreeMap::<&CellId, u64>::new();
            for inst in &doc.layout().cells[cell].instances {
                *counts.entry(&inst.target).or_default() += inst.multiplicity();
            }
            for (id, n) in counts {
                self.entries
                    .push((id.clone(), format!("{n} × {}", id.0), id.0.to_lowercase()));
            }
        } else {
            for top in [true, false] {
                for (id, s) in doc.summaries() {
                    if s.top == top {
                        let prefix = if top { "◆ " } else { "" };
                        self.entries.push((
                            id.clone(),
                            format!("{prefix}{}", id.0),
                            id.0.to_lowercase(),
                        ));
                    }
                }
            }
        }
        self.filter_rows();
    }
    fn filter_rows(&mut self) {
        let f = self.filter.to_lowercase();
        self.rows = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, v)| v.2.contains(&f).then_some(i))
            .collect();
    }
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        cell: &CellId,
    ) -> Option<CellId> {
        let previous = self.children;
        ui.horizontal(|ui| {
            crate::theme::section(ui, "单元层次");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.selectable_value(&mut self.children, true, "子级")
                    .on_hover_text("直接引用的子单元，计数包含阵列实例");
                ui.selectable_value(&mut self.children, false, "全部")
                    .on_hover_text("所有单元，顶层单元置顶");
            });
        });
        if previous != self.children {
            self.filter.clear();
            self.root = None;
        }
        if self.root.is_none() || (self.children && self.root.as_ref() != Some(cell)) {
            self.populate(doc, cell);
        }
        let filtered = ui
            .add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text("按单元名称筛选")
                    .desired_width(f32::INFINITY),
            )
            .changed();
        if filtered {
            self.filter_rows();
        }
        let mut pick = None;
        let mut area = egui::ScrollArea::vertical()
            .id_salt((
                "names",
                self.children,
                if self.children { &cell.0 } else { "" },
            ))
            .min_scrolled_height(0.)
            .auto_shrink([false, false]);
        if filtered || std::mem::take(&mut self.reset_scroll) {
            area = area.vertical_scroll_offset(0.);
        }
        if self.rows.is_empty() {
            ui.weak(if self.entries.is_empty() {
                "当前单元没有子级"
            } else {
                "没有匹配的单元"
            });
        }
        area.show_rows(ui, 22., self.rows.len(), |ui, range| {
            for i in range {
                let (id, text, _) = &self.entries[self.rows[i]];
                if crate::panels::list_row(ui, text, id == cell).clicked() {
                    pick = Some(id.clone());
                }
            }
        });
        pick
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hierarchy_counts_array_and_returns_to_original_camera() {
        let mut app = App::demo();
        let top = app.cell.clone();
        let mut browser = Browser {
            children: true,
            ..Default::default()
        };
        browser.populate(app.editor.document(), &top);
        let count: u64 = app.editor.document().layout().cells[&top]
            .instances
            .iter()
            .map(|v| v.multiplicity())
            .sum();
        assert_eq!(
            browser
                .entries
                .iter()
                .map(|e| e
                    .1
                    .split_whitespace()
                    .next()
                    .unwrap()
                    .parse::<u64>()
                    .unwrap())
                .sum::<u64>(),
            count
        );
        assert!(!browser.entries.is_empty());
        app.fit = false;
        app.camera.zoom = 2.5;
        app.camera.center = [32., 64.];
        app.focus(browser.entries[0].0.clone());
        assert_ne!(app.cell, top);
        app.camera.zoom = 0.1;
        app.back();
        assert_eq!(app.cell, top);
        assert_eq!(app.camera.zoom, 2.5);
        assert_eq!(app.camera.center, [32., 64.]);
        assert!(!app.fit);
        browser.filter = "no-such-cell!!".into();
        browser.filter_rows();
        assert!(browser.rows.is_empty());
    }
}
