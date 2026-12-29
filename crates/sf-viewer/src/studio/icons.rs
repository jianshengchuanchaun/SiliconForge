//! Vector symbols in 24-point coordinates, also used on high-DPI displays.
use super::{
    Module::*,
    Tool::{self, *},
};
use eframe::egui::{Color32, Painter, Pos2, Shape, Stroke, vec2};

pub(crate) fn mark(p: &Painter, center: Pos2, ink: Color32, top: Color32) {
    for (dy, opacity) in [(6., 0.44), (0., 0.72), (-6., 1.)] {
        p.add(Shape::convex_polygon(
            [(0., -5.5), (12., 0.), (0., 5.5), (-12., 0.)]
                .map(|(x, y)| center + vec2(x, y + dy * 0.76))
                .to_vec(),
            if dy < 0. {
                top
            } else {
                ink.gamma_multiply(opacity)
            },
            Stroke::NONE,
        ));
    }
}
pub(super) fn draw(p: &Painter, center: Pos2, tool: Tool, col: Color32) {
    let point = |x: i16, y: i16| center + vec2(x as f32 - 12., y as f32 - 12.) * 0.76;
    let pen = Stroke::new(1.45_f32, col);
    let line = |points: &[(i16, i16)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| point(x, y)).collect(),
            pen,
        ));
    };
    let box_at = |x, y, w, h| line(&[(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]);
    let node = |x, y| {
        p.circle_filled(point(x, y), 1.8, col);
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
            p.circle_stroke(center, 7.6, pen);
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
        Db => {
            line(&[(3, 6), (3, 19), (7, 22), (17, 22), (21, 19), (21, 6)]);
            line(&[(3, 6), (7, 3), (17, 3), (21, 6), (17, 9), (7, 9), (3, 6)]);
            line(&[(3, 12), (7, 15), (17, 15), (21, 12)]);
        }
        Closure => {
            line(&[
                (3, 11),
                (6, 5),
                (12, 3),
                (18, 5),
                (21, 10),
                (21, 14),
                (18, 19),
                (12, 21),
                (6, 19),
            ]);
            line(&[(3, 5), (3, 11), (9, 11)]);
            line(&[(9, 13), (12, 16), (17, 10)]);
        }
        Flow | RtlFlow => line(&[(6, 3), (21, 12), (6, 21), (6, 3)]),
        Assistant => line(&[
            (12, 1),
            (15, 9),
            (23, 12),
            (15, 15),
            (12, 23),
            (9, 15),
            (1, 12),
            (9, 9),
            (12, 1),
        ]),
        Row => {
            box_at(2, 5, 20, 14);
            line(&[(8, 5), (8, 19)]);
            line(&[(16, 5), (16, 19)]);
        }
        Netlist => {
            box_at(2, 3, 7, 5);
            box_at(15, 16, 7, 5);
            line(&[(6, 8), (6, 12), (18, 12), (18, 16)]);
        }
        Module(Verification) => box_at(4, 2, 16, 20),
    }
}
