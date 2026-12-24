//! Adaptive viewport for large hierarchical layouts. Spatial indices and
//! overview textures are disposable caches of immutable editor revisions.
mod index;
mod raster;

use crate::scene::{IDENTITY, Layer, Map, Scene, Style};
use eframe::egui::{self, Color32, Rect, TextureHandle};
use index::{Bounds, Index, placements};
use sf_core::{Cell, CellId};
use sf_gds::{Document, Element};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::Duration,
};

const MAX_VECTOR: usize = 8_000;
const MAX_VISITS: usize = 24_000;
const MAX_TEXTURE: usize = 2048;

fn heavy(doc: &Document, id: &CellId) -> bool {
    let s = doc.summaries()[id];
    let c = &doc.layout().cells[id];
    s.occurrences
        .saturating_add(s.polygon_occurrences)
        .saturating_add(s.path_occurrences)
        .saturating_add(s.text_occurrences)
        > 40_000
        || c.instances.len() > 12_000
}
fn element_layer(c: &Cell, e: Element) -> Layer {
    match e {
        Element::Rectangle(i) => (c.shapes[i].layer, c.shapes[i].datatype),
        Element::Polygon(i) => (c.polygons[i].layer, c.polygons[i].datatype),
        Element::Path(i) => (c.paths[i].layer, c.paths[i].datatype),
        Element::Text(i) => (c.texts[i].layer, c.texts[i].text_type),
        Element::Instance(_) => unreachable!("only leaf geometry has a layer"),
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Key {
    cell: CellId,
    styles: BTreeMap<Layer, Style>,
}

struct Frame {
    view: Bounds,
    texture: TextureHandle,
    limited: bool,
}
impl Frame {
    fn screen_rect(&self, scene: &Scene<'_>) -> Rect {
        let screen = |p| scene.camera.screen(scene.viewport, p);
        Rect::from_two_pos(screen(self.view.lo), screen(self.view.hi))
    }

    fn paint(&self, scene: &mut Scene<'_>, clip: Rect) {
        let dst = self.screen_rect(scene);
        // Clipping the destination also bounds GPU vertex coordinates at very high zoom.
        let clipped = dst.intersect(clip);
        if !clipped.is_positive() || !dst.is_positive() {
            return;
        }
        let uv = |p: egui::Pos2| ((p - dst.min) / dst.size()).to_pos2();
        scene.painter.image(
            self.texture.id(),
            clipped,
            Rect::from_min_max(uv(clipped.min), uv(clipped.max)),
            Color32::WHITE,
        );
        scene.limited |= self.limited;
    }
}

/// Keep the sharp part of the last viewport during a pan. Clip the overview
/// into disjoint strips so a transparent fine pixel can never reveal stale
/// coarse geometry beneath it. The inner rectangle is already clipped to outer.
fn uncovered(outer: Rect, inner: Rect) -> impl Iterator<Item = Rect> {
    use egui::pos2;
    [
        Rect::from_min_max(outer.min, pos2(outer.right(), inner.top())),
        Rect::from_min_max(pos2(outer.left(), inner.bottom()), outer.max),
        Rect::from_min_max(pos2(outer.left(), inner.top()), inner.left_bottom()),
        Rect::from_min_max(inner.right_top(), pos2(outer.right(), inner.bottom())),
    ]
    .into_iter()
    .filter(Rect::is_positive)
}

struct Job {
    rx: Receiver<Option<(raster::Image, bool)>>,
    cancel: Arc<AtomicBool>,
    global: bool,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct Cache {
    waiting: Option<Receiver<Arc<Index>>>,
    index: Option<Arc<Index>>,
    key: Option<Key>,
    global: Option<Frame>,
    zoomed: Option<Frame>,
    job: Option<Job>,
    status: Option<&'static str>,
}
impl Cache {
    pub fn new(doc: Arc<Document>) -> Self {
        if !doc.summaries().keys().any(|id| heavy(&doc, id)) {
            return Self::default();
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(Arc::new(Index::build(doc)));
        });
        Self {
            waiting: Some(rx),
            ..Self::default()
        }
    }
    pub fn status(&self) -> Option<&'static str> {
        self.status
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.waiting {
            match rx.try_recv() {
                Ok(index) => {
                    self.index = Some(index);
                    self.waiting = None;
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(16)),
                Err(TryRecvError::Disconnected) => self.waiting = None,
            }
        }
        if let Some(job) = &self.job {
            match job.rx.try_recv() {
                Ok(Some((image, limited))) => {
                    let frame = Frame {
                        view: image.view,
                        texture: ctx.load_texture(
                            "hierarchy",
                            image.into_color(),
                            egui::TextureOptions::LINEAR,
                        ),
                        limited,
                    };
                    if job.global {
                        self.global = Some(frame);
                    } else {
                        self.zoomed = Some(frame);
                    }
                    self.job = None;
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(16)),
                _ => self.job = None,
            }
        }
    }

    fn request(&mut self, index: Arc<Index>, view: Bounds, global: bool) {
        if self.job.is_some() {
            return;
        }
        let key = self.key.as_ref().unwrap().clone();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let scale = MAX_TEXTURE as f64 / view.span().max(1.);
        let size =
            [0, 1].map(|axis| ((view.size(axis) * scale).ceil() as usize).clamp(1, MAX_TEXTURE));
        std::thread::spawn(move || {
            let _ = tx.send(raster::render(&index, &key, view, size, &stop));
        });
        self.job = Some(Job { rx, cancel, global });
    }

    /// Returns false for ordinary layouts so the small-design painter is unchanged.
    pub fn draw(&mut self, scene: &mut Scene<'_>, cell: &CellId, clicked: bool) -> bool {
        self.status = None;
        if !heavy(scene.doc, cell) {
            return false;
        }
        let ctx = scene.painter.ctx().clone();
        self.poll(&ctx);
        let Some(index) = self.index.clone() else {
            if self.waiting.is_none() {
                return false;
            }
            self.status = Some("Building spatial index…");
            busy(scene, "Indexing hierarchy…");
            return true;
        };
        let Some(bounds) = index.trees[cell].bounds else {
            return true;
        };
        let bounds = bounds.expanded((bounds.span() * 0.001).max(1.));
        if !self
            .key
            .as_ref()
            .is_some_and(|k| k.cell == *cell && k.styles == *scene.styles)
        {
            self.key = Some(Key {
                cell: cell.clone(),
                styles: scene.styles.clone(),
            });
            self.global = None;
            self.zoomed = None;
            self.job = None;
        }
        let view = Bounds {
            lo: scene
                .camera
                .world(scene.viewport, scene.viewport.left_bottom()),
            hi: scene
                .camera
                .world(scene.viewport, scene.viewport.right_top()),
        };
        let summary = scene.doc.summaries()[cell];
        let total = (summary.occurrences as f64)
            + (summary.polygon_occurrences as f64)
            + (summary.text_occurrences as f64)
            + (summary.path_occurrences as f64);
        let area_ratio =
            (view.size(0) / bounds.size(0)).min(1.) * (view.size(1) / bounds.size(1)).min(1.);
        if total * area_ratio < 150_000.
            && draw_exact(&index, scene, cell, view.expanded(8. / scene.camera.zoom))
        {
            self.status = Some("Vector detail · indexed");
            return true;
        }

        let base_current = scene.camera.zoom * bounds.span() < MAX_TEXTURE as f64 * 1.15;
        let ready = self.zoomed.as_ref().is_some_and(|f| {
            f.view.covers(view.expanded(view.span() * 0.06)) && f.view.span() <= view.span() * 1.85
        });
        if self.global.is_none() {
            self.request(index.clone(), bounds, true);
        } else if !base_current && !ready && bounds.intersects(view) {
            self.request(index.clone(), view.expanded(view.span() * 0.18), false);
        }
        if self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        if let Some(global) = &self.global {
            let viewport = scene.viewport;
            let detail = self
                .zoomed
                .as_ref()
                .filter(|_| !base_current)
                .map(|f| (f, f.screen_rect(scene).intersect(viewport)))
                .filter(|(_, clip)| clip.is_positive());
            if let Some((zoomed, detail)) = detail {
                for clip in uncovered(viewport, detail) {
                    global.paint(scene, clip);
                }
                zoomed.paint(scene, detail);
            } else {
                global.paint(scene, viewport);
            }
            self.status = Some(if self.job.is_some() {
                "LOD · refining…"
            } else {
                "LOD overview · zoom for geometry"
            });
        } else {
            busy(scene, "Rendering overview…");
            self.status = Some("Rendering overview…");
        }
        // A click always uses the original geometry in a tiny local window.
        // Never infer object identity from the LOD bitmap.
        if clicked && let Some(p) = scene.cursor {
            let query = scene.camera.world(scene.viewport, p);
            let region = Bounds {
                lo: query,
                hi: query,
            }
            .expanded(3. / scene.camera.zoom);
            let old = scene.painter.clone();
            scene.painter = old.with_clip_rect(Rect::from_center_size(p, egui::vec2(2., 2.)));
            draw_exact(&index, scene, cell, region);
            scene.painter = old;
        }
        true
    }
}
fn busy(scene: &Scene<'_>, text: &str) {
    scene.painter.text(
        scene.viewport.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(16.),
        crate::ACCENT,
    );
}

struct Leaf<'a> {
    cell: &'a Cell,
    element: Element,
    map: Map,
    owner: Element,
}
struct Probe<'a> {
    index: &'a Index,
    styles: &'a BTreeMap<Layer, Style>,
    view: Bounds,
    leaves: Vec<Leaf<'a>>,
    remaining: usize,
}

impl<'a> Probe<'a> {
    fn collect(&mut self, id: &CellId, t: Map, owner: Option<Element>, depth: usize) -> bool {
        if depth > 128 || self.remaining == 0 {
            return false;
        }
        let cell = &self.index.doc.layout().cells[id];
        let local = self.view.mapped(t.inverse());
        let mut items = Vec::new();
        if !self.index.trees[id].visit(local, |row| {
            if self.remaining == 0 {
                return false;
            }
            self.remaining -= 1;
            if matches!(row.key, Element::Instance(_))
                || self
                    .styles
                    .get(&element_layer(cell, row.key))
                    .is_some_and(|s| s.visible)
            {
                items.push(row.key);
            }
            true
        }) {
            return false;
        }
        // Preserve the original painter order independently of BVH traversal.
        items.sort_unstable_by_key(|&e| (!matches!(e, Element::Instance(_)), e));
        for e in items {
            let owner = owner.unwrap_or(e);
            if let Element::Instance(i) = e {
                let inst = &cell.instances[i];
                let Some(bounds) = self.index.trees[&inst.target].bounds else {
                    continue;
                };
                if !placements(inst, bounds, local, 0., |offset| {
                    self.collect(
                        &inst.target,
                        t.child(inst.transform.unwrap_or_default(), offset),
                        Some(owner),
                        depth + 1,
                    )
                }) {
                    return false;
                }
            } else {
                if self.leaves.len() >= MAX_VECTOR {
                    return false;
                }
                self.leaves.push(Leaf {
                    cell,
                    element: e,
                    map: t,
                    owner,
                });
            }
        }
        true
    }
}

fn draw_exact(index: &Index, scene: &mut Scene<'_>, cell: &CellId, view: Bounds) -> bool {
    let mut probe = Probe {
        index,
        styles: scene.styles,
        view,
        leaves: Vec::new(),
        remaining: MAX_VISITS,
    };
    if !probe.collect(cell, IDENTITY, None, 0) {
        return false;
    }
    for leaf in probe.leaves {
        scene.primitive(leaf.cell, leaf.element, leaf.map, leaf.owner);
    }
    true
}

#[cfg(test)]
mod tests;
