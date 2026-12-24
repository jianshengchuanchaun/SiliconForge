//! Transient viewport coordinates. No display coordinate is written back until
//! it has been snapped to integer DBU and validated by sf_gds::Editor.
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2, vec2};
use sf_core::{CellId, Point, Transform};
use sf_gds::{Document, Element};
use std::collections::BTreeMap;

pub type Layer = (u16, u16);
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub visible: bool,
    pub color: Color32,
}

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub center: [f64; 2],
    pub zoom: f64,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            center: [0., 0.],
            zoom: 1.0,
        }
    }
}
impl Camera {
    pub fn fit(&mut self, bbox: Option<sf_core::Rect>, size: Vec2) {
        let (lo, hi) = bbox.map_or(([-5000., -3000.], [5000., 3000.]), |r| {
            (xy(r.min), xy(r.max))
        });
        self.center = [(lo[0] + hi[0]) / 2., (lo[1] + hi[1]) / 2.];
        self.zoom = 0.86
            * (f64::from(size.x) / (hi[0] - lo[0]).max(1.))
                .min(f64::from(size.y) / (hi[1] - lo[1]).max(1.));
    }
    pub fn world(&self, canvas: Rect, screen: Pos2) -> [f64; 2] {
        let d = screen - canvas.center();
        [
            self.center[0] + f64::from(d.x) / self.zoom,
            self.center[1] - f64::from(d.y) / self.zoom,
        ]
    }
    pub fn screen(&self, canvas: Rect, pt: [f64; 2]) -> Pos2 {
        canvas.center()
            + vec2(
                ((pt[0] - self.center[0]) * self.zoom) as f32,
                ((self.center[1] - pt[1]) * self.zoom) as f32,
            )
    }
    pub fn zoom_at(&mut self, canvas: Rect, anchor: Pos2, ratio: f64) {
        let before = self.world(canvas, anchor);
        self.zoom = (self.zoom * ratio).clamp(1e-12, 1e4);
        let after = self.world(canvas, anchor);
        for i in 0..2 {
            self.center[i] += before[i] - after[i];
        }
    }
    pub fn pan(&mut self, delta: Vec2) {
        self.center[0] -= f64::from(delta.x) / self.zoom;
        self.center[1] += f64::from(delta.y) / self.zoom;
    }
}

pub fn xy(p: Point) -> [f64; 2] {
    [p.x as f64, p.y as f64]
}

#[derive(Clone, Copy)]
pub(crate) struct Map {
    pub(crate) base: [f64; 2],
    pub(crate) x: [f64; 2],
    pub(crate) y: [f64; 2],
}
pub(crate) const IDENTITY: Map = Map {
    base: [0., 0.],
    x: [1., 0.],
    y: [0., 1.],
};
impl Map {
    pub(crate) fn vector(self, [x, y]: [f64; 2]) -> [f64; 2] {
        [x * self.x[0] + y * self.y[0], x * self.x[1] + y * self.y[1]]
    }
    pub(crate) fn at(self, p: [f64; 2]) -> [f64; 2] {
        let v = self.vector(p);
        [self.base[0] + v[0], self.base[1] + v[1]]
    }
    pub(crate) fn child(self, tr: Transform, offset: [f64; 2]) -> Self {
        let (s, c) = tr.degrees().rem_euclid(360.0).to_radians().sin_cos();
        let k = tr.scale();
        let m = if tr.reflected { -k } else { k };
        Self {
            base: self.at(offset),
            x: self.vector([k * c, k * s]),
            y: self.vector([-m * s, m * c]),
        }
    }
}

fn contains(poly: &[Pos2], p: Pos2) -> bool {
    let mut inside = false;
    let mut a = poly[poly.len() - 1];
    for &b in poly {
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        a = b;
    }
    inside
}

pub struct Scene<'a> {
    pub doc: &'a Document,
    pub styles: &'a BTreeMap<Layer, Style>,
    pub camera: Camera,
    pub painter: egui::Painter,
    pub viewport: Rect,
    pub selected: Option<Element>,
    pub cursor: Option<Pos2>,
    pub hit: Option<Element>,
    pub count: usize,
    pub remaining: usize,
    pub limited: bool,
}

impl Scene<'_> {
    fn point(&self, t: Map, p: Point) -> Pos2 {
        self.camera.screen(self.viewport, t.at(xy(p)))
    }

    fn selection_color(&self) -> Color32 {
        if self.painter.ctx().style().visuals.dark_mode {
            Color32::WHITE
        } else {
            Color32::from_rgb(13, 24, 44)
        }
    }

    fn color(&self, layer: Layer) -> Option<Color32> {
        self.styles
            .get(&layer)
            .filter(|s| s.visible)
            .map(|s| s.color)
    }
    fn budget(&mut self) -> bool {
        if self.remaining == 0 {
            self.limited = true;
            return false;
        }
        self.remaining -= 1;
        true
    }
    fn ring(&mut self, pts: Vec<Pos2>, element: Element, color: Color32, convex: bool) {
        let bounds = Rect::from_points(&pts);
        if !bounds.intersects(self.viewport) {
            return;
        }
        self.count += 1;
        if self
            .cursor
            .is_some_and(|p| bounds.contains(p) && contains(&pts, p))
        {
            self.hit = Some(element);
        }
        let selected = self.selected == Some(element);
        let stroke = if selected {
            Stroke::new(1.8_f32, self.selection_color())
        } else {
            Stroke::new(1.0_f32, color)
        };
        let fill = color.gamma_multiply(if selected { 0.84 } else { 0.48 });
        if convex {
            self.painter
                .add(egui::Shape::convex_polygon(pts, fill, stroke));
        } else {
            let flat: Vec<f64> = pts
                .iter()
                .flat_map(|v| [f64::from(v.x), f64::from(v.y)])
                .collect();
            if let Ok(indices) = earcutr::earcut(&flat, &[], 2) {
                let mut mesh = egui::Mesh::default();
                for &p in &pts {
                    mesh.colored_vertex(p, fill);
                }
                mesh.indices = indices.into_iter().map(|i| i as u32).collect();
                self.painter.add(egui::Shape::mesh(mesh));
            }
            self.painter.add(egui::Shape::closed_line(pts, stroke));
        }
    }

    fn path(&mut self, path: &sf_core::Path, t: Map, element: Element, color: Color32) {
        let scale = if path.width.unwrap_or(0) < 0 {
            1.
        } else {
            t.x[0].hypot(t.x[1])
        };
        let px = (self.camera.zoom * scale) as f32;
        let width = (path.width.unwrap_or_default().unsigned_abs() as f32 * px).max(1.);
        let half = width / 2.;
        let (start, end) = match path.path_type {
            Some(2) => (half, half),
            Some(4) => path
                .extensions
                .map_or((0., 0.), |(b, e)| (b as f32 * px, e as f32 * px)),
            _ => (0., 0.),
        };
        let mut points: Vec<_> = path.points.iter().map(|p| self.point(t, *p)).collect();
        let n = points.len() - 1;
        let a = (points[0] - points[1]).normalized();
        let b = (points[n] - points[n - 1]).normalized();
        points[0] += a * start;
        points[n] += b * end;
        if !Rect::from_points(&points)
            .expand(half)
            .intersects(self.viewport)
        {
            return;
        }
        self.count += 1;
        let c = if self.selected == Some(element) {
            self.selection_color()
        } else {
            color.gamma_multiply(0.88)
        };
        for pair in points.windows(2) {
            let line = pair[1] - pair[0];
            let norm = line.normalized().rot90() * half;
            if let Some(p) = self.cursor {
                let s = ((p - pair[0]).dot(line) / line.length_sq().max(1e-10)).clamp(0., 1.);
                if (pair[0] + s * line).distance(p) <= half.max(3.) {
                    self.hit = Some(element);
                }
            }
            self.painter.add(egui::Shape::convex_polygon(
                vec![
                    pair[0] + norm,
                    pair[1] + norm,
                    pair[1] - norm,
                    pair[0] - norm,
                ],
                c,
                Stroke::NONE,
            ));
        }
        for (i, p) in points.iter().enumerate() {
            if i != 0 && i != n || path.path_type == Some(1) {
                self.painter.circle_filled(*p, half, c);
            }
        }
    }

    pub fn draw(&mut self, root: &CellId) {
        self.cell(root, IDENTITY, None, 0);
    }
    fn cell(&mut self, id: &CellId, t: Map, owner: Option<Element>, depth: usize) {
        if depth > 128 || !self.budget() {
            self.limited = true;
            return;
        }
        let doc = self.doc;
        let c = &doc.layout().cells[id];
        for (index, inst) in c.instances.iter().enumerate() {
            if !self.budget() {
                return;
            }
            let key = owner.unwrap_or(Element::Instance(index));
            let tr = inst.transform.unwrap_or_default();
            let base = xy(inst.origin);
            let (cols, rows, dc, dr) = if let Some(a) = inst.array {
                let step = |end: Point, n: u16| {
                    [
                        (end.x as f64 - base[0]) / f64::from(n),
                        (end.y as f64 - base[1]) / f64::from(n),
                    ]
                };
                (
                    u32::from(a.columns),
                    u32::from(a.rows),
                    step(a.column_end, a.columns),
                    step(a.row_end, a.rows),
                )
            } else {
                (1, 1, [0.; 2], [0.; 2])
            };
            let offset = |i: u32, j: u32| {
                [
                    base[0] + f64::from(i) * dc[0] + f64::from(j) * dr[0],
                    base[1] + f64::from(i) * dc[1] + f64::from(j) * dr[1],
                ]
            };
            let summary = doc.summaries()[&inst.target];
            let Some(bounds) = summary.bbox else { continue };
            let mut blocks = vec![(0, cols, 0, rows)];
            while let Some((x0, x1, y0, y1)) = blocks.pop() {
                if !self.budget() {
                    return;
                }
                // Split index ranges so a zoomed view can skip whole rows and columns.
                if !summary.bbox_estimated {
                    let mut region = Rect::NOTHING;
                    for i in [x0, x1 - 1] {
                        for j in [y0, y1 - 1] {
                            let m = t.child(tr, offset(i, j));
                            for x in [bounds.min.x, bounds.max.x] {
                                for y in [bounds.min.y, bounds.max.y] {
                                    region.extend_with(self.point(m, Point { x, y }));
                                }
                            }
                        }
                    }
                    if !region.expand(60.).intersects(self.viewport) {
                        continue;
                    }
                }
                if x1 - x0 > 1 && x1 - x0 >= y1 - y0 {
                    let mid = (x0 + x1) / 2;
                    blocks.extend([(mid, x1, y0, y1), (x0, mid, y0, y1)]);
                } else if y1 - y0 > 1 {
                    let mid = (y0 + y1) / 2;
                    blocks.extend([(x0, x1, mid, y1), (x0, x1, y0, mid)]);
                } else {
                    self.cell(
                        &inst.target,
                        t.child(tr, offset(x0, y0)),
                        Some(key),
                        depth + 1,
                    );
                }
            }
        }
        let elements = (0..c.shapes.len())
            .map(Element::Rectangle)
            .chain((0..c.polygons.len()).map(Element::Polygon))
            .chain((0..c.paths.len()).map(Element::Path))
            .chain((0..c.texts.len()).map(Element::Text));
        for e in elements {
            if !self.budget() {
                return;
            }
            self.primitive(c, e, t, owner.unwrap_or(e));
        }
    }
    pub(crate) fn primitive(&mut self, c: &sf_core::Cell, element: Element, t: Map, key: Element) {
        match element {
            Element::Rectangle(i) => {
                let s = &c.shapes[i];
                if let Some(color) = self.color((s.layer, s.datatype)) {
                    let (a, b) = (s.rect.min, s.rect.max);
                    self.ring(
                        [a, Point { x: b.x, y: a.y }, b, Point { x: a.x, y: b.y }]
                            .iter()
                            .map(|p| self.point(t, *p))
                            .collect(),
                        key,
                        color,
                        true,
                    );
                }
            }
            Element::Polygon(i) => {
                let s = &c.polygons[i];
                if let Some(color) = self.color((s.layer, s.datatype)) {
                    self.ring(
                        s.vertices.iter().map(|p| self.point(t, *p)).collect(),
                        key,
                        color,
                        false,
                    );
                }
            }
            Element::Path(i) => {
                let s = &c.paths[i];
                if let Some(color) = self.color((s.layer, s.datatype)) {
                    self.path(s, t, key, color);
                }
            }
            Element::Text(i) => {
                let s = &c.texts[i];
                if let Some(color) = self.color((s.layer, s.text_type)) {
                    let pos = self.point(t, s.origin);
                    if !self.viewport.expand(60.).contains(pos) {
                        return;
                    }

                    let m = t.child(s.transform.unwrap_or_default(), xy(s.origin));
                    let size =
                        (self.camera.zoom * 1e-6 / self.doc.dbu_m() * m.x[0].hypot(m.x[1])) as f32;
                    let size = size.clamp(10., 24.);
                    let color = if self.selected == Some(key) {
                        self.selection_color()
                    } else {
                        color
                    };
                    let galley = self.painter.layout_no_wrap(
                        s.string.clone(),
                        egui::FontId::monospace(size),
                        color,
                    );
                    let bits = s.presentation.unwrap_or(5);
                    let shift = vec2(
                        f32::from(bits & 3) * 0.5 * galley.size().x,
                        f32::from((bits >> 2) & 3) * 0.5 * galley.size().y,
                    );
                    let angle = (-m.x[1].atan2(m.x[0])) as f32;
                    let at = pos - egui::emath::Rot2::from_angle(angle) * shift;
                    if let Some(p) = self.cursor {
                        let local = egui::emath::Rot2::from_angle(-angle) * (p - at);
                        if Rect::from_min_size(Pos2::ZERO, galley.size()).contains(local.to_pos2())
                        {
                            self.hit = Some(key);
                        }
                    }
                    self.painter
                        .add(egui::epaint::TextShape::new(at, galley, color).with_angle(angle));
                    self.count += 1;
                }
            }
            Element::Instance(_) => unreachable!("only leaves may be painted directly"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_mapping_follows_local_x_reflection_before_rotation() {
        let tr = Transform {
            reflected: true,
            angle: Some(sf_core::BinaryReal {
                significand: 90,
                exponent: 0,
            }),
            magnification: None,
        };
        let a = IDENTITY
            .child(tr, [10., 20.])
            .child(Transform::default(), [-5., 11.]);
        assert_eq!(a.at([1., 2.]), [23., 16.]);
    }

    #[test]
    fn cursor_is_fixed_during_zoom() {
        let mut c = Camera::default();
        let r = Rect::from_min_size(egui::pos2(50., 60.), vec2(1024., 600.));
        let p = egui::pos2(130., 270.);
        let world = c.world(r, p);
        c.zoom_at(r, p, 5.);
        assert!(c.screen(r, world).distance(p) < 0.01);
    }

    #[test]
    fn polygon_hit_test_uses_edges_instead_of_bounding_box() {
        let ring = [egui::pos2(0., 0.), egui::pos2(30., 0.), egui::pos2(0., 30.)];
        assert!(contains(&ring, egui::pos2(5., 5.)));
        assert!(!contains(&ring, egui::pos2(26., 26.)));
    }
}
