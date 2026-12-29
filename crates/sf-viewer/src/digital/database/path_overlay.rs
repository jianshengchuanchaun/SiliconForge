//! Read-only geometry overlay. Highlight the actual rectangles of each net,
//! including fanout branches. Never interpolate missing routes between pins.
use super::{Camera, Color32, Rect, Value, egui, valid_id};
use egui::{FontId, Painter, Pos2, Stroke, vec2};
use serde::{Deserialize, Serialize};
use sf_agent::trace::PathTrace;
use std::collections::BTreeSet;

const INK: Color32 = Color32::from_rgb(31, 33, 40);
const CLOCK: Color32 = Color32::from_rgb(117, 211, 255);
const DATA: Color32 = Color32::from_rgb(255, 111, 182);

#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct PathOverlay {
    pub(super) description: String,
    #[serde(default)]
    node: Option<usize>,
    clock: Vec<[i64; 4]>,
    data: Vec<[i64; 4]>,
    pins: Vec<Pin>,
}

impl super::Probe {
    pub(crate) fn individual_pin(&self) -> bool {
        self.path.as_ref().is_some_and(|p| p.pins.len() == 1)
    }
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Pin {
    at: [i64; 2],
    clock: bool,
    // Show labels only at the data path endpoints to keep the route legible.
    endpoint: Option<(bool, String)>,
}

impl PathOverlay {
    pub(crate) fn from_trace(
        trace: &PathTrace,
        single: Option<&String>,
        ordinal: Option<usize>,
        description: String,
    ) -> Result<Self, String> {
        let mut seen = BTreeSet::new();
        let mut markers = Self {
            description,
            node: ordinal,
            clock: Vec::new(),
            data: Vec::new(),
            pins: Vec::new(),
        };
        let mut clock = true;
        for node in &trace.nodes {
            let start = node.id == trace.startpoint;
            if start {
                clock = false;
            }
            if single.is_some_and(|id| node.id != *id) {
                continue;
            }
            if let Some(at) = node.anchor {
                let endpoint = (ordinal.is_some() || start || node.id == trace.endpoint)
                    .then(|| (start, node.id.clone()));
                markers.pins.push(Pin {
                    at,
                    clock,
                    endpoint,
                });
            }
            if (single.is_none() || ordinal.is_some()) && seen.insert(node.net.as_str()) {
                let group = if clock {
                    &mut markers.clock
                } else {
                    &mut markers.data
                };
                group.extend_from_slice(&node.boxes);
            }
        }
        if markers.clock.is_empty() && markers.data.is_empty() && markers.pins.is_empty() {
            return Err("关键路径没有有效的几何位置。".into());
        }
        Ok(markers)
    }
    pub(super) fn checked(v: &Value, [l, b, r, t]: [i64; 4]) -> Option<Self> {
        let path: Self = serde_json::from_value(v.clone()).ok()?;
        let inside = |x, y| (l..=r).contains(&x) && (b..=t).contains(&y);
        let shapes = path.clock.len().checked_add(path.data.len())?;
        if shapes > 100_000
            || path.pins.len() > 4096
            || path
                .node
                .is_some_and(|n| !(1..=4096).contains(&n) || path.pins.len() != 1)
            || (shapes == 0 && path.pins.is_empty())
            || path.description.is_empty()
            || path.description.len() > 8192
            || path
                .clock
                .iter()
                .chain(&path.data)
                .any(|&[x, y, u, v]| x >= u || y >= v || !inside(x, y) || !inside(u, v))
            || path.pins.iter().any(|pin| {
                !inside(pin.at[0], pin.at[1])
                    || pin.endpoint.as_ref().is_some_and(|(_, id)| !valid_id(id))
            })
        {
            return None;
        }
        Some(path)
    }

    pub(super) fn paint(&self, p: &Painter, view: Rect, camera: Camera, label: &str) -> bool {
        let visible = view.intersect(p.clip_rect());
        let project = |xy: [i64; 2]| camera.screen(view, xy.map(|v| v as f64));
        let mut drawn = false;
        // Dim the full-color background only while at least one marker is on screen.
        let mut begin = || {
            if !drawn {
                p.rect_filled(view, 0., Color32::from_black_alpha(110));
                drawn = true;
            }
        };
        for (group, color) in [(&self.clock, CLOCK), (&self.data, DATA)] {
            for &[l, b, r, t] in group {
                let rect = Rect::from_two_pos(project([l, b]), project([r, t]));
                if !rect.intersects(visible) {
                    continue;
                }
                begin();
                let mark = Rect::from_center_size(rect.center(), rect.size().max(vec2(2.5, 2.5)));
                p.rect_filled(mark.expand(1.25), 0., INK);
                p.rect_filled(mark, 0., color);
            }
        }
        let mut endpoints = Vec::new();
        for pin in &self.pins {
            let pos = project(pin.at);
            if !visible.contains(pos) {
                continue;
            }
            begin();
            let color = if pin.clock { CLOCK } else { DATA };
            if let Some((start, id)) = &pin.endpoint {
                endpoints.push((pos, *start, id, color));
            } else {
                p.circle_filled(pos, 4.7, INK);
                p.circle_filled(pos, 3., color);
                p.circle_filled(pos, 1.15, INK);
            }
        }
        for (pos, start, id, color) in endpoints {
            let direction = if self.node.is_some() {
                if pos.y > view.center().y { -1. } else { 1. }
            } else if start {
                -1.
            } else {
                1.
            };
            let offset = vec2(0., 30. * direction);
            p.line_segment([pos, pos + offset], Stroke::new(3.0_f32, INK));
            p.line_segment([pos, pos + offset], Stroke::new(1.0_f32, Color32::WHITE));
            p.circle_filled(pos, 7., INK);
            p.circle_filled(pos, 5., color);
            p.circle_filled(pos, 2.75, Color32::WHITE);
            let name = id.strip_prefix("pin:").unwrap_or(id);
            let tag = match self.node {
                Some(n) => format!("NODE {n}"),
                None if start => "START".to_owned(),
                None => "END".to_owned(),
            };
            Self::label(
                p,
                view,
                pos + offset,
                &format!("{tag}   {name}"),
                Color32::WHITE,
            );
        }
        if drawn {
            Self::label(
                p,
                view,
                view.center_top() + vec2(0., 24.),
                label,
                Color32::WHITE,
            );
        }
        drawn
    }

    fn label(p: &Painter, view: Rect, center: Pos2, label: &str, color: Color32) {
        if view.width() < 100. || view.height() < 60. {
            return;
        }
        let width = view.width() - 36.;
        let mut job =
            egui::text::LayoutJob::simple(label.to_owned(), FontId::monospace(12.5), color, width);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        let text = p.layout_job(job);
        let size = text.size();
        let center = view.shrink2(size * 0.5 + vec2(12., 11.)).clamp(center);
        let rect = Rect::from_center_size(center, size);
        p.rect_filled(rect.expand2(vec2(7., 4.)), 4., INK);
        p.galley(rect.min, text, color);
    }
}
