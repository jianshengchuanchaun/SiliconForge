//! CPU overview generated from the current layout. Repeated small masters share
//! an image at the projected resolution, including layer visibility and colors.
use super::*;
use eframe::egui::ColorImage;
use std::collections::HashMap;

const MASTER_PIXELS: usize = 8_000_000;
const MAX_STAMP_SIDE: f64 = 256.0;

pub(super) struct Image {
    pub view: Bounds,
    pub width: usize,
    pub height: usize,
    pixels: Vec<Color32>,
    scale: [f64; 2],
}
impl Image {
    fn new(view: Bounds, w: usize, h: usize) -> Self {
        Self {
            view,
            width: w,
            height: h,
            pixels: vec![Color32::TRANSPARENT; w * h],
            scale: [w as f64 / view.size(0), h as f64 / view.size(1)],
        }
    }
    fn project(&self, b: Bounds) -> [f64; 4] {
        [
            (b.lo[0] - self.view.lo[0]) * self.scale[0],
            (self.view.hi[1] - b.hi[1]) * self.scale[1],
            (b.hi[0] - self.view.lo[0]) * self.scale[0],
            (self.view.hi[1] - b.lo[1]) * self.scale[1],
        ]
    }
    fn clip(&self, b: [f64; 4]) -> [usize; 4] {
        [
            (b[0] as usize).min(self.width),
            (b[1] as usize).min(self.height),
            (b[2].ceil() as usize).min(self.width),
            (b[3].ceil() as usize).min(self.height),
        ]
    }
    fn screen(&self, p: [f64; 2]) -> [f64; 2] {
        [
            (p[0] - self.view.lo[0]) * self.scale[0],
            (self.view.hi[1] - p[1]) * self.scale[1],
        ]
    }
    /// Even-odd scan conversion of concave rings. Work is clipped to this
    /// texture, regardless of the original DBU coordinates or zoom.
    fn polygon(&mut self, points: &[[f64; 2]], color: Color32) {
        let mut ymin = f64::INFINITY;
        let mut ymax = f64::NEG_INFINITY;
        for p in points {
            ymin = ymin.min(p[1]);
            ymax = ymax.max(p[1]);
        }
        let y0 = (ymin as usize).min(self.height);
        let y1 = (ymax.ceil() as usize).min(self.height);
        let fill = color.gamma_multiply(if y1.saturating_sub(y0) > 14 {
            0.15
        } else {
            0.36
        });
        let edge = color.gamma_multiply(0.78);
        let mut cuts = Vec::new();
        for y in y0..y1 {
            let line = y as f64 + 0.5;
            cuts.clear();
            let mut a = points[points.len() - 1];
            for &b in points {
                if (a[1] > line) != (b[1] > line) {
                    cuts.push(a[0] + (b[0] - a[0]) * (line - a[1]) / (b[1] - a[1]));
                }
                a = b;
            }
            cuts.sort_unstable_by(f64::total_cmp);
            let row = &mut self.pixels[y * self.width..(y + 1) * self.width];
            for pair in cuts.chunks_exact(2) {
                let x0 = (pair[0] as usize).min(self.width);
                let x1 = (pair[1].ceil() as usize).min(self.width);
                if x0 >= x1 {
                    continue;
                }
                for (k, p) in row[x0..x1].iter_mut().enumerate() {
                    let border = (k == 0 && pair[0] >= 0.)
                        || (x0 + k + 1 == x1 && pair[1] <= self.width as f64)
                        || (y == y0 && ymin >= 0.)
                        || (y + 1 == y1 && ymax <= self.height as f64);
                    *p = p.blend(if border { edge } else { fill });
                }
            }
        }
    }
    fn stroke(&mut self, path: &sf_core::Path, t: Map, color: Color32) {
        let scale = if path.width.unwrap_or_default() < 0 {
            1.
        } else {
            t.x[0].hypot(t.x[1])
        };
        let unit = self.scale[0] * scale;
        let half = (f64::from(path.width.unwrap_or_default().unsigned_abs()) * unit / 2.).max(0.6);
        let (start, stop) = match path.path_type {
            Some(1 | 2) => (half, half),
            Some(4) => path.extensions.map_or((0., 0.), |(x, y)| {
                (f64::from(x) * unit, f64::from(y) * unit)
            }),
            _ => (0., 0.),
        };
        for (i, pair) in path.points.windows(2).enumerate() {
            let mut a = self.screen(t.at(crate::scene::xy(pair[0])));
            let mut b = self.screen(t.at(crate::scene::xy(pair[1])));
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = dx.hypot(dy);
            if len <= f64::EPSILON {
                continue;
            }
            let (dx, dy) = (dx / len, dy / len);
            let begin = if i == 0 { start } else { half };
            let end = if i + 2 == path.points.len() {
                stop
            } else {
                half
            };
            a[0] -= dx * begin;
            a[1] -= dy * begin;
            b[0] += dx * end;
            b[1] += dy * end;
            let offset = |p: [f64; 2], r: f64| [p[0] - dy * r, p[1] + dx * r];
            self.polygon(
                &[
                    offset(a, half),
                    offset(b, half),
                    offset(b, -half),
                    offset(a, -half),
                ],
                color,
            );
        }
    }
    fn paint(&mut self, b: Bounds, c: Color32) {
        let p = self.project(b);
        let [x0, y0, x1, y1] = self.clip(p);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let long = (p[2] - p[0]).max(p[3] - p[1]);
        let thin = (p[2] - p[0]).min(p[3] - p[1]);
        let alpha = if thin < 0.2 {
            0.28
        } else if thin < 2.0 {
            0.62
        } else {
            0.78
        };
        let edge = c.gamma_multiply(alpha);
        let body = c.gamma_multiply(if long > 14. { 0.13 } else { 0.32 });
        for y in y0..y1 {
            let row = &mut self.pixels[y * self.width..(y + 1) * self.width];
            for (dx, pixel) in row[x0..x1].iter_mut().enumerate() {
                let x = x0 + dx;
                let border = (x == x0 && p[0] >= 0.)
                    || (x + 1 == x1 && p[2] <= self.width as f64)
                    || (y == y0 && p[1] >= 0.)
                    || (y + 1 == y1 && p[3] <= self.height as f64);
                *pixel = pixel.blend(if border { edge } else { body });
            }
        }
    }
    fn place(&mut self, t: Map, stamp: &Self, region: Bounds) {
        let p = self.project(region);
        let [x0, y0, x1, y1] = self.clip(p);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        if stamp.width == 1 && stamp.height == 1 {
            let c = stamp.pixels[0];
            if c == Color32::TRANSPARENT {
                return;
            }
            for y in y0..y1 {
                for pixel in &mut self.pixels[y * self.width + x0..y * self.width + x1] {
                    *pixel = pixel.blend(c);
                }
            }
            return;
        }
        let inv = t.inverse();
        let center = |v: usize, a: f64, b: f64| (v as f64 + 0.5).clamp(a, b);
        let orthogonal = (t.x[0] == 0. || t.x[1] == 0.) && (t.y[0] == 0. || t.y[1] == 0.);
        let max_x = stamp.width - 1;
        let max_y = stamp.height - 1;
        for y in y0..y1 {
            let yr = self.view.hi[1] - center(y, p[1], p[3]) / self.scale[1];
            for x in x0..x1 {
                let xr = self.view.lo[0] + center(x, p[0], p[2]) / self.scale[0];
                let [a, b] = inv.at([xr, yr]);
                let u = (a - stamp.view.lo[0]) * stamp.scale[0];
                let v = (stamp.view.hi[1] - b) * stamp.scale[1];
                if !orthogonal
                    && (u < 0. || v < 0. || u > stamp.width as f64 || v > stamp.height as f64)
                {
                    continue;
                }
                let color =
                    stamp.pixels[(v as usize).min(max_y) * stamp.width + (u as usize).min(max_x)];
                let pixel = &mut self.pixels[y * self.width + x];
                *pixel = pixel.blend(color);
            }
        }
    }
    pub fn into_color(self) -> ColorImage {
        ColorImage {
            size: [self.width, self.height],
            pixels: self.pixels,
        }
    }
}

type StampCache<'a> = HashMap<(&'a str, usize, usize), Arc<Image>>;

struct Renderer<'a> {
    index: &'a Index,
    styles: &'a BTreeMap<Layer, Style>,
    stamps: StampCache<'a>,
    cached_pixels: usize,
    stopped: &'a AtomicBool,
    visits: usize,
    depth_limit: bool,
}
impl<'a> Renderer<'a> {
    fn cell(&mut self, id: &'a CellId, t: Map, image: &mut Image, depth: usize) -> bool {
        if depth > 128 {
            self.depth_limit = true;
            return true;
        }
        let tree = &self.index.trees[id];
        let cell = &self.index.doc.layout().cells[id];
        let view = image.view.mapped(t.inverse());
        let pixel = 1. / (image.scale[0].max(image.scale[1]) * t.x[0].hypot(t.x[1]));
        tree.visit(view, |row| {
            self.visits += 1;
            if self.visits.is_multiple_of(2048) && self.stopped.load(Ordering::Relaxed) {
                return false;
            }
            let e = row.key;
            if let Element::Instance(i) = e {
                let inst = &cell.instances[i];
                let Some(bounds) = self.index.trees[&inst.target].bounds else {
                    return true;
                };
                let transform = inst.transform.unwrap_or_default();
                return placements(inst, bounds, view, pixel, |offset| {
                    let m = t.child(transform, offset);
                    let area = bounds.mapped(m);
                    if !image.view.intersects(area) {
                        return true;
                    }
                    let scale = image.scale[0].max(image.scale[1]) * m.x[0].hypot(m.x[1]);
                    if bounds.span() * scale > MAX_STAMP_SIDE {
                        return self.cell(&inst.target, m, image, depth + 1);
                    }
                    let w = (bounds.size(0) * scale).ceil().max(1.) as usize;
                    let h = (bounds.size(1) * scale).ceil().max(1.) as usize;
                    let key = (inst.target.0.as_str(), w, h);
                    if let Some(stamp) = self.stamps.get(&key) {
                        image.place(m, stamp, area);
                    } else {
                        let bounds = if bounds.size(0) == 0. || bounds.size(1) == 0. {
                            bounds.expanded(0.5)
                        } else {
                            bounds
                        };
                        let mut sub = Image::new(bounds, w, h);
                        if !self.cell(&inst.target, IDENTITY, &mut sub, depth + 1) {
                            return false;
                        }
                        image.place(m, &sub, area);
                        if self.cached_pixels + w * h <= MASTER_PIXELS {
                            self.cached_pixels += w * h;
                            self.stamps.insert(key, Arc::new(sub));
                        }
                    }
                    true
                });
            }
            let layer = element_layer(cell, e);
            if let Some(style) = self.styles.get(&layer).filter(|x| x.visible) {
                let b = row.bounds.mapped(t);
                let large = b.size(0) * image.scale[0] > 3. && b.size(1) * image.scale[1] > 3.;
                match e {
                    Element::Text(_) => {
                        // Use a small anchor instead of overlapping glyphs.
                        image.paint(
                            b.expanded(0.36 / image.scale[0]),
                            style.color.gamma_multiply(0.35),
                        );
                    }
                    Element::Polygon(i) if large => {
                        let ring = cell.polygons[i]
                            .vertices
                            .iter()
                            .map(|p| image.screen(t.at(crate::scene::xy(*p))))
                            .collect::<Vec<_>>();
                        image.polygon(&ring, style.color);
                    }
                    Element::Rectangle(_) if large && t.x[0].abs().min(t.x[1].abs()) > 1e-9 => {
                        let Bounds {
                            lo: [x0, y0],
                            hi: [x1, y1],
                        } = row.bounds;
                        let ring =
                            [[x0, y0], [x0, y1], [x1, y1], [x1, y0]].map(|p| image.screen(t.at(p)));
                        image.polygon(&ring, style.color);
                    }
                    Element::Path(i) => image.stroke(&cell.paths[i], t, style.color),
                    _ => image.paint(b, style.color),
                }
            }
            true
        })
    }
}

/// Subpixel geometry, path caps and label anchors are approximate at overview
/// resolution. At fine zoom the same tree dispatches original
/// polygons, paths and text to the vector painter and its precise hit tests.
pub(super) fn render(
    index: &Index,
    key: &Key,
    view: Bounds,
    size: [usize; 2],
    stop: &AtomicBool,
) -> Option<(Image, bool)> {
    let mut renderer = Renderer {
        index,
        styles: &key.styles,
        stamps: HashMap::new(),
        cached_pixels: 0,
        stopped: stop,
        visits: 0,
        depth_limit: false,
    };
    let mut image = Image::new(view, size[0], size[1]);
    renderer
        .cell(&key.cell, IDENTITY, &mut image, 0)
        .then_some((image, renderer.depth_limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concave_raster_keeps_the_cutout_empty() {
        let mut im = Image::new(
            Bounds {
                lo: [0., 0.],
                hi: [16., 16.],
            },
            16,
            16,
        );
        let ring = [
            [-1., -1.],
            [10., -1.],
            [10., 4.],
            [4., 4.],
            [4., 10.],
            [-1., 10.],
        ];
        im.polygon(&ring, Color32::WHITE);
        assert!(im.pixels[2 * 16 + 8].a() > 0);
        assert!(im.pixels[8 * 16 + 2].a() > 0);
        assert_eq!(im.pixels[8 * 16 + 8].a(), 0);
    }
}
