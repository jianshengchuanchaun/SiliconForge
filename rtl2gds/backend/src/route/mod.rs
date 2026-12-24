//! Bounded signal routing from a legal placement. No implicit PDK defaults.
//! Every grid coordinate, terminal, via and emitted rectangle uses integer DBU.
mod exchange;
mod grid;
mod verify;

use crate::{db::*, lexer::valid_name, Placement, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashSet};

type Rect = [Coord; 4];

/// A named plane is either metal (even number) or its cut to the next metal (odd).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Shape {
    plane: usize,
    rect: Rect,
}

#[derive(Debug)]
struct Terminal<'a> {
    instance: Option<&'a str>,
    pin: &'a str,
    rect: Rect,
}

#[derive(Debug)]
struct Signal<'a> {
    name: &'a str,
    terminals: Vec<Terminal<'a>>,
    shapes: BTreeSet<Shape>,
    length: i64,
}

impl Signal<'_> {
    fn geometry(&self) -> impl Iterator<Item = Shape> + '_ {
        self.terminals
            .iter()
            .map(|pin| Shape {
                plane: 0,
                rect: pin.rect,
            })
            .chain(self.shapes.iter().copied())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rules {
    schema: String,
    dbu_per_micron: i64,
    metals: Vec<String>,
    cuts: Vec<String>,
    wire_width: Coord,
    spacing: Coord,
    cut_size: Coord,
    enclosure: Coord,
    grid_step: Coord,
    #[serde(default = "unit_grid")]
    manufacturing_grid: Coord,
}

fn unit_grid() -> Coord {
    1
}

impl Rules {
    fn read(text: &str, lib: &Library) -> Result<Self> {
        let tech: Self = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("invalid routing configuration: {e}"))?;
        if tech.schema != "siliconforge.route.v1" || tech.dbu_per_micron != lib.dbu {
            return Err("routing schema or DBU does not match the library".into());
        }
        if !(2..=4).contains(&tech.metals.len())
            || tech.cuts.len() + 1 != tech.metals.len()
            || tech.metals[0] != lib.layer
        {
            return Err("expected 2–4 metal layers starting with the LEF pin layer and one cut per adjacent pair".into());
        }
        let mut names = HashSet::new();
        for name in tech.metals.iter().chain(&tech.cuts) {
            if !valid_name(name) || !names.insert(name) {
                return Err(format!("invalid or duplicate layer name {name}"));
            }
        }
        for dim in [
            tech.wire_width,
            tech.spacing,
            tech.cut_size,
            tech.enclosure,
            tech.grid_step,
            tech.manufacturing_grid,
        ] {
            if !(1..=i32::MAX as Coord).contains(&dim) {
                return Err("routing dimensions must be positive signed 32-bit DBU".into());
            }
        }
        if tech.wire_width % 2 != 0
            || tech.cut_size % 2 != 0
            || tech.cut_size + 2 * tech.enclosure > tech.wire_width
            || tech.wire_width != lib.pin_width
            || tech.spacing < lib.pin_spacing
            || tech.grid_step > tech.wire_width
        {
            return Err("require even LEF wire width and cut, sufficient enclosure, LEF spacing and grid step <= width".into());
        }
        if [tech.wire_width / 2, tech.cut_size / 2, tech.grid_step]
            .iter()
            .any(|n| n % tech.manufacturing_grid != 0)
        {
            return Err(
                "wire and cut half widths and grid_step must align with manufacturing_grid".into(),
            );
        }
        Ok(tech)
    }
    /// Snap only the access point. Compute from twice the exact center to
    /// avoid bias on odd-sized rectangles. A tie goes to the lower track.
    fn access(&self, [x, y, u, v]: Rect) -> Point {
        let g = self.manufacturing_grid;
        let snap = |twice: Coord| (twice + g - 1) / (2 * g) * g;
        (snap(x + u), snap(y + v))
    }
    fn layer(&self, plane: usize) -> &str {
        if plane.is_multiple_of(2) {
            &self.metals[plane / 2]
        } else {
            &self.cuts[plane / 2]
        }
    }
    fn width(&self, plane: usize) -> Coord {
        if plane.is_multiple_of(2) {
            self.wire_width
        } else {
            self.cut_size
        }
    }
}

fn center(r: Rect) -> Point {
    ((r[0] + r[2]) / 2, (r[1] + r[3]) / 2)
}

fn terminals(p: &Placement) -> Result<Vec<Signal<'_>>> {
    let lib = &p.design.lib;
    let fp = &p.floorplan;
    let mut signals = Vec::new();
    for (i, net) in p.design.nets.iter().enumerate() {
        let mut terminals = Vec::new();
        for (j, pin) in &net.pins {
            let inst = &p.design.cells[*j];
            let rects = &lib.masters[&inst.master].ports[pin];
            let &[[x1, y1, x2, y2]] = rects.as_slice() else {
                return Err(format!(
                    "routing requires a single access rectangle on {}.{pin}",
                    inst.name
                ));
            };
            if (x2 - x1).min(y2 - y1) < lib.pin_width {
                return Err(format!(
                    "narrower than the LEF routing width on {}.{pin}",
                    inst.name
                ));
            }
            let loc = p.locations[*j];
            let (x, y) = loc.lower_left(&p.design, fp);
            let (bot, top) = if loc.row % 2 == 0 {
                (y1, y2)
            } else {
                (lib.height - y2, lib.height - y1)
            };
            terminals.push(Terminal {
                instance: Some(&inst.name),
                pin,
                rect: [x + x1, y + bot, x + x2, y + top],
            });
        }
        if let Some((x, y)) = fp.ports[i] {
            let h = lib.pin_width / 2;
            terminals.push(Terminal {
                instance: None,
                pin: &net.name,
                rect: [x - h, y - h, x + h, y + h],
            });
        }
        signals.push(Signal {
            name: &net.name,
            terminals,
            shapes: BTreeSet::new(),
            length: 0,
        });
    }
    Ok(signals)
}

fn physical(p: &Placement, tech: &Rules, signals: &[Signal<'_>]) -> Value {
    let lib = &p.design.lib;
    let instances: Vec<_> = p
        .design
        .cells
        .iter()
        .zip(&p.locations)
        .map(|(cell, loc)| {
            let (x, y) = loc.lower_left(&p.design, &p.floorplan);
            json!({"name":cell.name,"master":cell.master,"x":x,"y":y,
            "width":cell.width_sites*lib.pitch,"height":lib.height,
            "orient": if loc.row%2==0 {"N"}else{"FS"}})
        })
        .collect();
    let nets: Vec<_> =
        signals
            .iter()
            .map(|signal| {
                let terminals:Vec<_>=signal.terminals.iter().map(|t|
            json!({"instance":t.instance,"pin":t.pin,"layer":lib.layer,"rect":t.rect})
        ).collect();
                let shapes: Vec<_> = signal
                    .shapes
                    .iter()
                    .map(|s| json!({"layer":tech.layer(s.plane),"rect":s.rect}))
                    .collect();
                json!({"name":signal.name,"terminals":terminals,"shapes":shapes})
            })
            .collect();
    let (w, h) = p.floorplan.die;
    json!({"schema":"siliconforge.physical.v1","top":p.design.name,"dbu_per_micron":lib.dbu,
           "die":[0,0,w,h],"routed":true,"instances":instances,"nets":nets})
}

/// Exchange files are produced only after geometric connectivity checks.
#[derive(Debug)]
pub struct Routed {
    pub physical_json: String,
    pub routed_def: String,
    pub upper_layers_lef: String,
    pub report_json: String,
}

impl Placement {
    pub fn route(&self, config: &str) -> Result<Routed> {
        let tech = Rules::read(config, &self.design.lib)?;
        let mut nets = terminals(self)?;
        let die = self.floorplan.die;
        let attempts = grid::route(&mut nets, die, &tech)?;
        verify::check(&nets, die, &tech)?;
        let layout = physical(self, &tech, &nets);
        let mut report: Value =
            serde_json::from_str(&self.report_json()).map_err(|e| e.to_string())?;
        report["stage"] = json!("routed");
        report["routed"] = json!(true);
        report["routed_nets"] = json!(nets.len());
        report["terminal_count"] = json!(nets.iter().map(|n| n.terminals.len()).sum::<usize>());
        report["wire_length_dbu"] = json!(nets.iter().map(|n| n.length).sum::<i64>());
        report["via_count"] = json!(nets
            .iter()
            .flat_map(|n| n.shapes.iter())
            .filter(|s| s.plane % 2 == 1)
            .count());
        report["route_attempts"] = json!(attempts);
        report["route_checks"] = json!({"scope":"signal_rectangles_only","open_nets":0,
            "shorts":0,"spacing_violations":0,"via_enclosure_violations":0,"out_of_die":0});
        report["verification"] = json!({"drc":"NOT_RUN","lvs":"NOT_RUN"});
        report["release_allowed"] = json!(false);
        Ok(Routed {
            routed_def: exchange::routed_def(self, &tech, &nets),
            upper_layers_lef: exchange::upper_layers_lef(&tech),
            physical_json: format!("{layout:#}\n"),
            report_json: format!("{report:#}\n"),
        })
    }
}
