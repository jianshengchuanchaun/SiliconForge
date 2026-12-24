//! Vector symbols in 24-point coordinates, also used on high-DPI displays.
use super::{
    Module::*,
    Tool::{self, *},
};
use eframe::egui::{Color32, Painter, Pos2, Shape, Stroke, vec2};

pub(super) fn mark(p: &Painter, center: Pos2) {
    for (dy, color) in [
        (6., [25, 112, 119]),
        (0., [39, 164, 154]),
        (-6., [76, 232, 198]),
    ] {
        p.add(Shape::convex_polygon(
            [(0., -7.), (16., 0.), (0., 7.), (-16., 0.)]
                .map(|(x, y)| center + vec2(x, y + dy))
                .to_vec(),
            Color32::from_rgb(color[0], color[1], color[2]),
            Stroke::NONE,
        ));
    }
}
pub(super) fn draw(p: &Painter, center: Pos2, tool: Tool, col: Color32) {
    let point = |x: i16, y: i16| center + vec2(x as f32 - 12., y as f32 - 12.);
    let pen = Stroke::new(1.65_f32, col);
    let line = |points: &[(i16, i16)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| point(x, y)).collect(),
            pen,
        ));
    };
    let box_at = |x, y, w, h| line(&[(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]);
    let node = |x, y| {
        p.circle_filled(point(x, y), 2.25, col);
    };
    match tool {
        Module(Rtl) => {
            line(&[(7, 6), (1, 12), (7, 18)]);
            line(&[(17, 6), (23, 12), (17, 18)]);
            line(&[(14, 3), (10, 21)]);
        }
        Module(Synthesis) => {
            box_at(7, 5, 10, 14);
            for y in [8, 12, 16] {
                line(&[(1, y), (7, y)]);
            }
            line(&[(17, 12), (23, 12)]);
            node(12, 12);
        }
        Module(Floorplan) => {
            box_at(2, 2, 20, 20);
            line(&[(10, 2), (10, 22)]);
            line(&[(10, 14), (22, 14)]);
            line(&[(2, 8), (10, 8)]);
        }
        Module(Placement) => {
            for (y, x) in [(3, 8), (10, 14), (17, 10)] {
                box_at(2, y, x - 2, 4);
                box_at(x + 3, y, 19 - x, 4);
            }
        }
        Module(Cts) => {
            node(12, 3);
            line(&[(12, 3), (12, 8)]);
            line(&[(6, 13), (6, 8), (18, 8), (18, 13)]);
            for x in [6, 18] {
                line(&[(x - 3, 20), (x - 3, 14), (x + 3, 14), (x + 3, 20)]);
                node(x - 3, 20);
                node(x + 3, 20);
            }
        }
        Module(Routing) => {
            line(&[(3, 19), (3, 11), (10, 11), (10, 4), (20, 4)]);
            node(3, 19);
            node(20, 4);
            line(&[(10, 20), (17, 13), (22, 13)]);
            node(10, 20);
            node(22, 13);
        }
        Layout => {
            line(&[(1, 8), (12, 2), (23, 8), (12, 14), (1, 8)]);
            for y in [12, 16] {
                line(&[(1, y), (12, y + 6), (23, y)]);
            }
        }
        Module(Timing) => {
            p.circle_stroke(center, 10., pen);
            line(&[(12, 5), (12, 12), (17, 15)]);
        }
        Verify => {
            line(&[
                (12, 1),
                (21, 5),
                (20, 15),
                (17, 19),
                (12, 22),
                (7, 19),
                (4, 15),
                (3, 5),
                (12, 1),
            ]);
            line(&[(7, 11), (11, 15), (17, 8)]);
        }
        Pdk => {
            box_at(5, 5, 14, 14);
            box_at(9, 9, 6, 6);
            for x in [8, 12, 16] {
                for (a, b) in [(1, 5), (19, 23)] {
                    line(&[(x, a), (x, b)]);
                    line(&[(a, x), (b, x)]);
                }
            }
        }
        Agent => {
            box_at(2, 6, 20, 14);
            line(&[(12, 6), (12, 2)]);
            node(12, 2);
            node(8, 13);
            node(16, 13);
        }
        Review => {
            box_at(4, 2, 16, 20);
            line(&[(8, 7), (16, 7)]);
            line(&[(8, 13), (11, 16), (16, 11)]);
        }
        _ => {}
    }
}
