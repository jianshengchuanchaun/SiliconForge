//! Translate checked rectangles to ordinary DEF wires and named, fixed vias.
//! The companion LEF supplies only the extra layers absent from the input.
use super::*;
use std::fmt::Write;

pub(super) fn routed_def(p: &Placement, rules: &Rules, signals: &[Signal<'_>]) -> String {
    let mut vias = format!("\nVIAS {} ;\n", rules.cuts.len());
    for i in 0..rules.cuts.len() {
        writeln!(vias, "- SF_VIA_{i}").unwrap();
        for plane in 2 * i..=2 * i + 2 {
            let layer = rules.layer(plane);
            let h = rules.width(plane) / 2;
            writeln!(vias, "  + RECT {layer} ( -{h} -{h} ) ( {h} {h} )").unwrap();
        }
        writeln!(vias, "  ;").unwrap();
    }
    writeln!(vias, "END VIAS").unwrap();
    let mut paths = Vec::new();
    let h = rules.wire_width / 2;
    for net in signals {
        let mut route = String::new();
        for s in &net.shapes {
            let keyword = if route.is_empty() {
                "+ ROUTED"
            } else {
                "  NEW"
            };
            if s.plane % 2 == 1 {
                let (x, y) = center(s.rect);
                let bottom = s.plane / 2;
                let layer = &rules.metals[bottom];
                write!(route, "\n  {keyword} {layer} ( {x} {y} ) SF_VIA_{bottom}").unwrap();
            } else {
                let [l, b, r, t] = s.rect;
                let (x, y, u, v) = (l + h, b + h, r - h, t - h);
                // Square landing pads are already part of the named via.
                if x == u && y == v {
                    continue;
                }
                let layer = rules.layer(s.plane);
                write!(route, "\n  {keyword} {layer} ( {x} {y} ) ( {u} {v} )").unwrap();
            }
        }
        paths.push(route);
    }
    crate::def::with_routes(p, &vias, &paths)
}

pub(super) fn upper_layers_lef(rules: &Rules) -> String {
    // Six decimal places cover all exact DBU choices accepted by the LEF parser.
    let um = |n: Coord| format!("{:.6}", n as f64 / rules.dbu_per_micron as f64);
    let width = um(rules.wire_width);
    let spacing = um(rules.spacing);
    let pitch = um(rules.wire_width + rules.spacing);
    let mut lef = format!(
        "VERSION 5.8 ;\nUNITS\n  DATABASE MICRONS {} ;\nEND UNITS\n",
        rules.dbu_per_micron
    );
    for (i, cut) in rules.cuts.iter().enumerate() {
        let metal = &rules.metals[i + 1];
        let direction = if i % 2 == 0 { "VERTICAL" } else { "HORIZONTAL" };
        writeln!(
            lef,
            "\nLAYER {cut}\n  TYPE CUT ;\n  SPACING {spacing} ;\nEND {cut}"
        )
        .unwrap();
        writeln!(lef,"\nLAYER {metal}\n  TYPE ROUTING ;\n  DIRECTION {direction} ;\n  PITCH {pitch} ;\n  WIDTH {width} ;\n  SPACING {spacing} ;\nEND {metal}").unwrap();
    }
    writeln!(lef, "\nEND LIBRARY").unwrap();
    lef
}
