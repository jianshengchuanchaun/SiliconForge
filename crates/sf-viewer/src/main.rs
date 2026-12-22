#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod assistant;
mod canvas;
mod panels;
mod scene;

use eframe::egui::{self, Color32, Context, Key, ViewportCommand};
use scene::{Camera, Layer, Style};
use sf_core::{CellId, Point};
use sf_gds::{Document, Edit, Editor, Element, decode};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};

const DEMO: &[u8] = include_bytes!("../../../examples/array-core.gds");
const ACCENT: Color32 = Color32::from_rgb(71, 217, 187);
const MUTED: Color32 = Color32::from_rgb(147, 164, 184);
const BG: Color32 = Color32::from_rgb(24, 30, 41);
const CANVAS: Color32 = Color32::from_rgb(11, 16, 24);
const COLORS: [[u8; 3]; 10] = [
    [41, 206, 170],
    [251, 126, 98],
    [96, 165, 250],
    [195, 139, 255],
    [255, 206, 102],
    [232, 248, 252],
    [69, 203, 213],
    [255, 139, 186],
    [155, 199, 109],
    [120, 128, 247],
];
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Select,
    Pan,
    Ruler,
    Box,
    Move,
}

struct App {
    assistant: assistant::Assistant,
    editor: Editor,
    name: String,
    cell: CellId,
    layers: BTreeMap<Layer, Style>,
    layer: Layer,
    camera: Camera,
    tool: Tool,
    selected: Option<Element>,
    start: Option<Point>,
    ruler: Option<(Point, Point)>,
    dirty: bool,
    fit: bool,
    grid: bool,
    snap: i64,
    notice: String,
    error: Option<String>,
    position: Point,
    count: usize,
    limited: bool,
    layer_popup: bool,
    candidate: Layer,
    search: String,
    saved: Vec<u8>,
}

fn style(i: usize) -> Style {
    let [r, g, b] = COLORS[i % COLORS.len()];
    Style {
        visible: true,
        color: Color32::from_rgb(r, g, b),
    }
}

impl App {
    fn from_doc(doc: Document, name: String) -> Self {
        let cell = doc
            .summaries()
            .iter()
            .find(|(_, s)| s.top)
            .expect("loaded a non-empty library")
            .0
            .clone();
        let mut keys = BTreeSet::new();
        for c in doc.layout().cells.values() {
            keys.extend(c.shapes.iter().map(|s| (s.layer, s.datatype)));
            keys.extend(c.polygons.iter().map(|s| (s.layer, s.datatype)));
            keys.extend(c.paths.iter().map(|s| (s.layer, s.datatype)));
            keys.extend(c.texts.iter().map(|s| (s.layer, s.text_type)));
        }
        if keys.is_empty() {
            keys.insert((1, 0));
        }
        let layer = *keys.first().unwrap();
        let layers = keys
            .into_iter()
            .enumerate()
            .map(|(i, k)| (k, style(i)))
            .collect();
        let saved = doc.encode();
        Self {
            assistant: Default::default(),
            editor: Editor::new(doc),
            cell,
            name,
            layer,
            layers,
            camera: Camera::default(),
            tool: Tool::Select,
            selected: None,
            start: None,
            ruler: None,
            dirty: false,
            fit: true,
            grid: true,
            snap: 1,
            notice: String::new(),
            error: None,
            position: Point { x: 0, y: 0 },
            count: 0,
            limited: false,
            layer_popup: false,
            candidate: (8, 0),
            search: String::new(),
            saved,
        }
    }
    fn replace_doc(&mut self, mut next: Self) {
        next.assistant = self.assistant.fresh();
        *self = next;
    }
    fn demo() -> Self {
        Self::from_doc(decode(DEMO).expect("bundled GDS"), "array-core.gds".into())
    }
    fn um(&self) -> f64 {
        self.editor.document().dbu_m() * 1e6
    }
    fn can_discard(&self) -> bool {
        !self.dirty
            || rfd::MessageDialog::new()
                .set_title("SiliconForge")
                .set_description("Discard changes to the current layout?")
                .set_buttons(rfd::MessageButtons::YesNo)
                .set_level(rfd::MessageLevel::Warning)
                .show()
                == rfd::MessageDialogResult::Yes
    }
    fn load(&mut self, path: PathBuf) {
        let result = fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|d| decode(&d).map_err(|e| e.to_string()));
        match result {
            Err(e) => self.error = Some(format!("Could not open {}\n{e}", path.display())),
            Ok(doc) if doc.layout().cells.is_empty() => {
                self.error = Some("The library has no cells".into())
            }
            Ok(doc) => {
                if self.can_discard() {
                    self.replace_doc(Self::from_doc(
                        doc,
                        path.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                    ));
                }
            }
        }
    }
    fn open(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("GDSII", &["gds", "gdsii", "strm", "GDS"])
            .pick_file()
        {
            self.load(path);
        }
    }
    fn save(&mut self) {
        let suggested = format!(
            "{}-copy.gds",
            self.name
                .rsplit_once('.')
                .map_or(self.name.as_str(), |p| p.0)
        );
        if let Some(mut path) = rfd::FileDialog::new()
            .set_file_name(suggested)
            .add_filter("GDSII", &["gds"])
            .save_file()
        {
            if path.extension().is_none() {
                path.set_extension("gds");
            }
            match sf_gds::save_copy(self.editor.document(), &path) {
                Ok(_) => {
                    self.saved = self.editor.document().encode();
                    self.name = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    self.dirty = false;
                    self.notice = format!("Saved to {}", path.display());
                }
                Err(e) => self.error = Some(e),
            }
        }
    }
    fn set_tool(&mut self, tool: Tool) {
        self.start = None;
        self.tool = tool;
        self.notice.clear();
    }
    fn focus(&mut self, id: CellId) {
        self.cell = id;
        self.selected = None;
        self.ruler = None;
        self.fit = true;
        self.set_tool(Tool::Select);
    }
    fn changed(&mut self) {
        self.selected = None;
        self.start = None;
        self.dirty = self.editor.document().encode() != self.saved;
        self.notice.clear();
    }
    fn apply(&mut self, cmd: Edit) {
        match self.editor.apply(&self.cell, cmd) {
            Ok(()) => self.changed(),
            Err(e) => {
                self.error = Some(e);
                self.start = None;
            }
        }
    }
    fn undo(&mut self) {
        if self.editor.undo() {
            self.changed();
        }
    }
    fn redo(&mut self) {
        if self.editor.redo() {
            self.changed();
        }
    }
    fn delete(&mut self) {
        if let Some(e) = self.selected {
            self.apply(Edit::Delete(e));
        }
    }
    fn child(&self) -> Option<CellId> {
        if let Some(Element::Instance(i)) = self.selected {
            return Some(
                self.editor.document().layout().cells[&self.cell].instances[i]
                    .target
                    .clone(),
            );
        }
        None
    }
    fn shortcuts(&mut self, ctx: &Context) {
        if ctx.wants_keyboard_input() || self.error.is_some() || self.layer_popup {
            return;
        }
        let pressed = |k| ctx.input(|i| i.key_pressed(k));
        if ctx.input(|i| i.modifiers.command) {
            if pressed(Key::O) {
                self.open();
            }
            if pressed(Key::S) {
                self.save();
            }
            if pressed(Key::Z) {
                if ctx.input(|i| i.modifiers.shift) {
                    self.redo()
                } else {
                    self.undo()
                }
            }
            if pressed(Key::Y) {
                self.redo();
            }
        } else {
            if pressed(Key::F) {
                self.fit = true;
            }
            if pressed(Key::G) {
                self.grid = !self.grid;
            }
            if pressed(Key::Escape) {
                self.set_tool(Tool::Select);
                self.selected = None;
                self.ruler = None;
            }
            if pressed(Key::Delete) {
                self.delete();
            }
            if pressed(Key::Enter)
                && let Some(child) = self.child()
            {
                self.focus(child);
            }
            for (key, tool) in [
                (Key::V, Tool::Select),
                (Key::H, Tool::Pan),
                (Key::R, Tool::Ruler),
                (Key::B, Tool::Box),
                (Key::M, Tool::Move),
            ] {
                if pressed(key) {
                    self.set_tool(tool);
                }
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.can_discard() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        if let Some(path) = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()))
        {
            self.load(path);
        }
        self.shortcuts(ctx);
        self.panels(ctx);
        self.assistant.show(ctx, self.editor.document(), &self.cell);
        self.canvas(ctx);
        if let Some(msg) = &self.error {
            let mut open = true;
            egui::Window::new("SiliconForge · Notice")
                .open(&mut open)
                .resizable(false)
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, [0., 0.])
                .show(ctx, |ui| {
                    ui.set_max_width(430.);
                    ui.label(msg);
                });
            if !open || ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.error = None;
            }
        }
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280., 800.])
            .with_min_inner_size([940., 600.]),
        ..Default::default()
    };
    eframe::run_native(
        "SiliconForge  ·  Layout Editor",
        options,
        Box::new(|cc| {
            assistant::fonts(&cc.egui_ctx);
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            let mut style = (*cc.egui_ctx.style()).clone();
            style.visuals = egui::Visuals::dark();
            style.visuals.panel_fill = BG;
            style.visuals.window_fill = BG;
            style.visuals.extreme_bg_color = CANVAS;
            style.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(207, 218, 230);
            style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(42, 52, 68);
            style.visuals.selection.bg_fill = Color32::from_rgb(31, 84, 84);
            style.visuals.selection.stroke = egui::Stroke::new(1.0_f32, ACCENT);
            style.spacing.button_padding = egui::vec2(10., 6.);
            style.spacing.item_spacing = egui::vec2(6., 6.);
            style
                .text_styles
                .insert(egui::TextStyle::Body, egui::FontId::proportional(14.));
            style
                .text_styles
                .insert(egui::TextStyle::Button, egui::FontId::proportional(14.));
            cc.egui_ctx.set_style_of(egui::Theme::Dark, style);
            let mut app = App::demo();
            let mut args = std::env::args_os().skip(1);
            while let Some(arg) = args.next() {
                if arg == "--ai-config" {
                    app.assistant.open = true;
                    if let Some(p) = args.next() {
                        app.assistant.load(p.as_ref());
                    }
                } else {
                    app.load(arg.into());
                }
            }
            Ok(Box::new(app))
        }),
    )
}
