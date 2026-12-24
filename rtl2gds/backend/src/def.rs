//! DEF 5.8 component placement, pin connectivity and optional route records.
use crate::{db::*, Placement};
use std::fmt::Write;

fn orient(row: Coord) -> &'static str {
    if row % 2 == 0 {
        "N"
    } else {
        "FS"
    }
}

pub(crate) fn render(p: &Placement) -> String {
    with_routes(p, "", &[])
}

pub(crate) fn with_routes(p: &Placement, vias: &str, routes: &[String]) -> String {
    let d = &p.design;
    let fp = &p.floorplan;
    let lib = &d.lib;
    let mut s = String::new();
    writeln!(
        s,
        "VERSION 5.8 ;\nDIVIDERCHAR \"/\" ;\nBUSBITCHARS \"[]\" ;"
    )
    .unwrap();
    writeln!(s, "DESIGN {} ;", d.name).unwrap();
    writeln!(s, "UNITS DISTANCE MICRONS {} ;", lib.dbu).unwrap();
    writeln!(s, "DIEAREA ( 0 0 ) ( {} {} ) ;", fp.die.0, fp.die.1).unwrap();
    for r in 0..fp.rows {
        writeln!(
            s,
            "ROW ROW_{r} {} {} {} {} DO {} BY 1 STEP {} 0 ;",
            lib.site,
            fp.origin.0,
            fp.origin.1 + r * lib.height,
            orient(r),
            fp.cols,
            lib.pitch
        )
        .unwrap();
    }
    s.push_str(vias);
    writeln!(s, "\nCOMPONENTS {} ;", d.cells.len()).unwrap();
    for (cell, loc) in d.cells.iter().zip(&p.locations) {
        let (x, y) = loc.lower_left(d, fp);
        writeln!(
            s,
            "- {} {} + PLACED ( {x} {y} ) {} ;",
            cell.name,
            cell.master,
            orient(loc.row)
        )
        .unwrap();
    }
    writeln!(
        s,
        "END COMPONENTS\n\nPINS {} ;",
        fp.ports.iter().flatten().count()
    )
    .unwrap();
    let lo = -(lib.pin_width / 2);
    let hi = lo + lib.pin_width;
    for (net, pad) in d.nets.iter().zip(&fp.ports) {
        if let (Some(dir), Some((x, y))) = (net.port, pad) {
            writeln!(
                s,
                "- {0} + NET {0} + DIRECTION {1} + USE SIGNAL",
                net.name,
                dir.keyword()
            )
            .unwrap();
            writeln!(s, "  + LAYER {} ( {lo} {lo} ) ( {hi} {hi} )", lib.layer).unwrap();
            writeln!(s, "  + FIXED ( {x} {y} ) N ;").unwrap();
        }
    }
    writeln!(s, "END PINS\n\nNETS {} ;", d.nets.len()).unwrap();
    for (net_id, net) in d.nets.iter().enumerate() {
        write!(s, "- {}", net.name).unwrap();
        if net.port.is_some() {
            write!(s, " ( PIN {} )", net.name).unwrap();
        }
        for (i, pin) in &net.pins {
            write!(s, " ( {} {pin} )", d.cells[*i].name).unwrap();
        }
        let routing = routes.get(net_id).map_or("", String::as_str);
        writeln!(s, " + USE SIGNAL{routing} ;").unwrap();
    }
    writeln!(s, "END NETS\n\nEND DESIGN").unwrap();
    s
}
