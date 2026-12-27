//! Local-only, hash-bound results browser. No changes to the physical design.
use super::{ACCENT, App, BG, Camera, Color32, egui};
use crate::markers::{self, Markers, Sample, Shape};
use egui::{Rect, Stroke};
use std::{
    collections::BTreeMap,
    io::Read,
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    time::Duration,
};

#[derive(Default)]
pub(super) struct Locator {
    task: Option<Receiver<Result<Markers, String>>>,
    expected: Option<(u64, BTreeMap<String, u64>)>,
    db: Option<Markers>,
    error: String,
    open: bool,
    request: Option<String>,
    filter: String,
    rule: usize,
    selected: usize,
    jump: bool,
    scroll: bool,
}

fn bounds(s: &Shape) -> ([f64; 2], [f64; 2]) {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    let mut add = |x: i64, y: i64| {
        for (i, v) in [x, y].iter().enumerate() {
            lo[i] = lo[i].min(*v as f64);
            hi[i] = hi[i].max(*v as f64);
        }
    };
    match s {
        Shape::Polygon(points) => {
            for &[x, y] in points {
                add(x, y)
            }
        }
        Shape::Edges(edges) => {
            for &[x, y, u, v] in edges {
                add(x, y);
                add(u, v)
            }
        }
    }
    (lo, hi)
}
fn frame(shape: &Shape, units: f64, um: f64, rect: Rect) -> Camera {
    let (a, b) = bounds(shape);
    let scale = units * um;
    let span = ((b[0] - a[0]).max(b[1] - a[1]) / scale).max(0.23 / um);
    Camera {
        center: [(a[0] + b[0]) / (2. * scale), (a[1] + b[1]) / (2. * scale)],
        zoom: (rect.width().min(rect.height()) as f64 / (span * 3.6)).clamp(1e-12, 1e4),
    }
}
fn read(
    path: PathBuf,
    hash: String,
    top: String,
    count: u64,
    sample: Option<Sample>,
) -> Result<Markers, String> {
    let mut raw = Vec::new();
    let max = 64 * 1024 * 1024;
    crate::signoff::local_file(&path)?
        .take(max + 1)
        .read_to_end(&mut raw)
        .map_err(|_| "Cannot read local DRC results.")?;
    if raw.len() as u64 > max || crate::sha256::digest(&raw) != hash {
        return Err("DRC results too large or SHA-256 mismatch.".into());
    }
    if let Some(sample) = sample {
        return markers::parse_sample(&raw, &top, sample);
    }
    let mut db = markers::parse(&raw, &top, count)?;
    db.rules.retain(|r| !r.shapes.is_empty());
    if db.rules.is_empty() {
        return Err("No markers to display".into());
    }
    db.rules.sort_by_key(|r| std::cmp::Reverse(r.shapes.len()));
    Ok(db)
}

fn sample_banner(ui: &mut egui::Ui, sample: &Sample) {
    ui.colored_label(
        crate::theme::color(ui, Color32::LIGHT_YELLOW),
        egui::RichText::new(format!(
            "Sample only · {} / {} markers",
            sample.sample_count, sample.source_count
        ))
        .strong(),
    );
    ui.small(format!(
        "First {} per rule · Navigation only. Source geometry not independently verified.",
        sample.per_rule
    ));
}

impl Locator {
    /// A completed module stage also declares the RDB scale and a complete
    /// positive rule table. Reject stale units and redistributed counts.
    pub(super) fn expect_module(&mut self, units: u64, rules: BTreeMap<String, u64>) {
        self.expected = Some((units, rules));
    }

    pub fn load(path: PathBuf, hash: String, top: String, count: u64) -> Self {
        Self::start(path, hash, top, count, None)
    }
    pub fn load_sample(path: PathBuf, hash: String, top: String, sample: Sample) -> Self {
        Self::start(path, hash, top, sample.sample_count, Some(sample))
    }
    pub fn unavailable(reason: &str) -> Self {
        Self {
            error: reason.into(),
            ..Self::default()
        }
    }
    fn start(path: PathBuf, hash: String, top: String, count: u64, sample: Option<Sample>) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(read(path, hash, top, count, sample));
        });
        Self {
            task: Some(rx),
            ..Self::default()
        }
    }
    pub fn available(&self) -> bool {
        self.db.is_some()
    }
    pub fn can_locate(&self, name: &str) -> bool {
        self.available()
            && self.db.as_ref().is_some_and(|db| {
                db.sample.as_ref().map_or_else(
                    || {
                        db.rules
                            .iter()
                            .any(|rule| rule.name == name && !rule.shapes.is_empty())
                    },
                    |sample| sample.rule_counts.contains_key(name),
                )
            })
    }
    pub fn hint(&self) -> &'static str {
        if self.db.as_ref().is_some_and(|db| db.sample.is_some()) {
            "Sample only · Locate the first sampled marker in the open run."
        } else {
            "Locate the first marker for this rule in the open run."
        }
    }
    pub fn visible(&self) -> bool {
        self.open
    }
    pub fn request(&mut self, name: String) {
        self.request = Some(name);
        self.open = true;
        self.filter.clear();
        self.jump = false;
        self.scroll = false;
    }
    pub fn launcher(&mut self, ui: &mut egui::Ui) {
        if self.task.is_some() {
            ui.label("Checking DRC results and indexing coordinates…");
        } else if let Some(db) = &self.db {
            if let Some(sample) = &db.sample {
                sample_banner(ui, sample);
            }
            if ui
                .button(format!(
                    "Locate DRC markers…   ·   {} rules",
                    db.rules.len()
                ))
                .clicked()
            {
                self.request(db.rules[self.rule].name.clone());
            }
        } else if !self.error.is_empty() {
            ui.colored_label(crate::theme::color(ui, Color32::LIGHT_RED), &self.error);
        }
    }
    pub(super) fn tick(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.task {
            match rx.try_recv() {
                Ok(Ok(db)) => {
                    if self.expected.take().is_some_and(|(units, rules)| {
                        db.units as u64 != units
                            || db.rules.len() != rules.len()
                            || db
                                .rules
                                .iter()
                                .any(|r| rules.get(&r.name).copied() != Some(r.shapes.len() as u64))
                    }) {
                        self.error =
                            "Module marker units or rule counts differ from the checked report."
                                .into();
                    } else {
                        self.db = Some(db);
                    }
                }
                Ok(Err(e)) => self.error = e,
                Err(mpsc::TryRecvError::Disconnected) => self.error = "Read interrupted".into(),
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(25));
                    return;
                }
            }
            self.task = None;
        }
        if let Some(name) = self.request.take() {
            if let Some(i) = self
                .db
                .as_ref()
                .and_then(|db| db.rules.iter().position(|r| r.name == name))
            {
                self.rule = i;
                self.selected = 0;
                self.jump = true;
                self.scroll = true;
                self.error.clear();
            } else if self.error.is_empty() {
                self.error = if self.db.as_ref().is_some_and(|db| db.sample.is_some()) {
                    "No sample for the requested rule."
                } else {
                    "Rule unavailable for the linked layout."
                }
                .into()
            }
        }
    }
    pub fn focus(&mut self, r: Rect, um: f64) -> Option<Camera> {
        if !self.open || !self.error.is_empty() || !std::mem::take(&mut self.jump) {
            return None;
        }
        let db = self.db.as_ref()?;
        Some(frame(
            &db.rules[self.rule].shapes[self.selected],
            db.units,
            um,
            r,
        ))
    }
    fn panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("DRC markers");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Close").clicked() {
                    self.open = false
                }
            });
        });
        if !self.error.is_empty() {
            ui.colored_label(crate::theme::color(ui, Color32::LIGHT_RED), &self.error);
        }
        let Some(db) = &self.db else {
            if self.task.is_some() {
                ui.spinner();
            }
            return;
        };
        if let Some(sample) = &db.sample {
            sample_banner(ui, sample);
        } else {
            ui.small(format!(
                "{} rules   ·   {} results",
                db.rules.len(),
                db.rules.iter().map(|v| v.shapes.len()).sum::<usize>()
            ));
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .hint_text("Filter rule names")
                .desired_width(f32::INFINITY),
        );
        let q = self.filter.to_ascii_lowercase();
        let ids: Vec<_> = db
            .rules
            .iter()
            .enumerate()
            .filter(|(_, r)| q.is_empty() || r.name.to_ascii_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect();
        let height = ui.available_height();
        egui::ScrollArea::vertical()
            .id_salt("drc-rules")
            .max_height((height * 0.36).max(74.))
            .auto_shrink([false, false])
            .show_rows(ui, 22., ids.len(), |ui, range| {
                for row in range {
                    let i = ids[row];
                    let rule = &db.rules[i];
                    let mut title = format!("{}  ·  {}", rule.name, rule.shapes.len());
                    if let Some(sample) = &db.sample {
                        title.push_str(&format!(" / {}", sample.rule_counts[&rule.name]));
                    }
                    if ui
                        .add_sized(
                            [ui.available_width(), 22.],
                            egui::SelectableLabel::new(
                                i == self.rule,
                                egui::RichText::new(&title).monospace(),
                            ),
                        )
                        .on_hover_text(&title)
                        .clicked()
                    {
                        self.error.clear();
                        self.rule = i;
                        self.selected = 0;
                        self.jump = true;
                        self.scroll = true;
                    }
                }
            });
        if !self.error.is_empty() {
            return;
        }
        ui.separator();
        let rule = &db.rules[self.rule];
        ui.colored_label(crate::theme::color(ui, ACCENT), &rule.name);
        let count = rule.shapes.len();
        if let Some(sample) = &db.sample {
            ui.small(format!(
                "Sample only · {count} / {} for this rule",
                sample.rule_counts[&rule.name]
            ));
        }
        ui.horizontal_wrapped(|ui| {
            let mut number = self.selected + 1;
            if ui.add_enabled(number > 1, egui::Button::new("‹")).clicked() {
                number -= 1;
            }
            ui.add(
                egui::DragValue::new(&mut number)
                    .range(1..=count)
                    .prefix("#"),
            );
            ui.label(format!("/ {count}"));
            if ui
                .add_enabled(number < count, egui::Button::new("›"))
                .clicked()
            {
                number += 1;
            }
            if ui.button("Focus").clicked() || number != self.selected + 1 {
                self.selected = number - 1;
                self.jump = true;
                self.scroll = true;
            }
        });
        ui.small("Result      X / Y center in µm");
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("drc-shapes", self.rule))
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.scroll) {
            area = area.vertical_scroll_offset(
                (self.selected.saturating_sub(2) as f32) * (22. + ui.spacing().item_spacing.y),
            );
        }
        area.show_rows(ui, 22., count, |ui, range| {
            for i in range {
                let (a, b) = bounds(&rule.shapes[i]);
                let label = format!(
                    "#{:<5}  {:.4}  {:.4}",
                    i + 1,
                    (a[0] + b[0]) / (2. * db.units),
                    (a[1] + b[1]) / (2. * db.units)
                );
                if ui
                    .add_sized(
                        [ui.available_width(), 22.],
                        egui::SelectableLabel::new(
                            i == self.selected,
                            egui::RichText::new(&label).monospace(),
                        ),
                    )
                    .on_hover_text(&label)
                    .clicked()
                {
                    self.selected = i;
                    self.jump = true;
                }
            }
        });
    }
    pub fn paint(&self, p: &egui::Painter, r: Rect, camera: Camera, um: f64) {
        let Some(db) = self
            .db
            .as_ref()
            .filter(|_| self.open && self.error.is_empty())
        else {
            return;
        };
        let rule = &db.rules[self.rule];
        let shape = &rule.shapes[self.selected];
        let scale = db.units * um;
        let map = |x: i64, y: i64| camera.screen(r, [x as f64 / scale, y as f64 / scale]);
        let (a, b) = bounds(shape);
        let box_ = Rect::from_two_pos(
            camera.screen(r, [a[0] / scale, a[1] / scale]),
            camera.screen(r, [b[0] / scale, b[1] / scale]),
        );
        if !r.intersects(box_.expand(10.)) {
            return;
        }
        let color = Color32::from_rgb(255, 71, 101);
        let yellow = Color32::from_rgb(255, 241, 115);
        p.rect_filled(
            box_.expand(5.),
            3.,
            Color32::from_rgba_unmultiplied(250, 26, 66, 44),
        );
        p.rect_stroke(
            box_.expand(8.),
            3.,
            Stroke::new(1.4_f32, color),
            egui::StrokeKind::Middle,
        );
        for stroke in [
            Stroke::new(5.0_f32, Color32::from_rgb(56, 8, 30)),
            Stroke::new(2.5_f32, yellow),
        ] {
            match shape {
                Shape::Polygon(pts) => {
                    p.add(egui::Shape::closed_line(
                        pts.iter().map(|v| map(v[0], v[1])).collect(),
                        stroke,
                    ));
                }
                Shape::Edges(lines) => {
                    for &[x, y, u, v] in lines {
                        p.line_segment([map(x, y), map(u, v)], stroke);
                    }
                }
            }
        }
        let prefix = if db.sample.is_some() {
            "Sample only · "
        } else {
            ""
        };
        let label = format!(
            "{prefix}{}   #{} / {}",
            rule.name,
            self.selected + 1,
            rule.shapes.len()
        );
        let g = p.layout_no_wrap(label, egui::FontId::monospace(13.), yellow);
        let pos = egui::pos2(
            (box_.center().x - g.size().x / 2.).clamp(
                r.left() + 6.,
                (r.right() - g.size().x - 6.).max(r.left() + 6.),
            ),
            (box_.top() - g.size().y - 19.).max(r.top() + 40.),
        );
        p.rect_filled(Rect::from_min_size(pos, g.size()).expand(5.), 3., BG);
        p.galley(pos, g, yellow);
    }
}
impl App {
    pub(super) fn marker_panel(&mut self, ctx: &egui::Context) {
        self.review.locator.tick(ctx);
        if self.review.open {
            self.review.locator.open = false;
        }
        if self.review.locator.open {
            egui::SidePanel::right("DRC locations")
                .default_width(310.)
                .width_range(265.0..=(ctx.available_rect().width() - 300.).clamp(265., 520.))
                .show(ctx, |ui| self.review.locator.panel(ui));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_wrong_module_grid_and_rule_distribution_before_navigation() {
        for (units, name, expected) in [(10000, "A", true), (1000, "A", false), (10000, "B", false)]
        {
            let data =
                markers::parse(b"TOP 10000\nA\n1 1 0\ne 1 1\n0 0 10 10\n", "TOP", 1).unwrap();
            let (tx, rx) = mpsc::channel();
            let mut locator = Locator {
                task: Some(rx),
                ..Default::default()
            };
            locator.expect_module(units, BTreeMap::from([(name.into(), 1)]));
            tx.send(Ok(data)).unwrap();
            locator.tick(&egui::Context::default());
            assert_eq!(locator.can_locate("A"), expected);
        }
    }
    #[test]
    fn signed_edge_and_sub_dbu_center() {
        let s = Shape::Edges(vec![[-100, -101, 105, 100]]);
        let r = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400., 300.));
        let c = frame(&s, 10000., 0.001, r);
        assert_eq!(c.center, [0.25, -0.05]);
        assert!(c.zoom.is_finite() && c.zoom > 0.);
    }
    #[test]
    fn reselecting_marker_requests_a_fresh_camera() {
        let r = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640., 400.));
        let mut loc = Locator {
            db: Some(Markers {
                units: 10000.,
                sample: None,
                rules: vec![markers::Rule {
                    name: "TEST".into(),
                    shapes: vec![Shape::Polygon(vec![
                        [7500, 2647500],
                        [7900, 2647500],
                        [7900, 2647900],
                        [7500, 2647900],
                    ])],
                }],
            }),
            ..Default::default()
        };
        for _ in 0..2 {
            loc.request("TEST".into());
            loc.tick(&egui::Context::default());
            let c = loc.focus(r, 0.001).unwrap();
            assert_eq!(c.center, [770., 264770.]);
            assert!(loc.focus(r, 0.001).is_none());
        }
    }
}
