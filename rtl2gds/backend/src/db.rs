//! Physical library, linked logical netlist, and the site grid.
use std::collections::BTreeMap;

pub type Coord = i64;
pub type Point = (Coord, Coord);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
}

impl Direction {
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Input => "INPUT",
            Self::Output => "OUTPUT",
        }
    }
}

#[derive(Debug)]
pub struct Master {
    pub width_sites: Coord,
    pub pins: BTreeMap<String, Direction>,
    /// All LEF rectangles in the master's own coordinates, before row reflection.
    pub ports: BTreeMap<String, Vec<[Coord; 4]>>,
}

#[derive(Debug)]
pub struct Library {
    pub dbu: Coord,
    pub site: String,
    pub pitch: Coord,
    pub height: Coord,
    pub layer: String,
    pub pin_width: Coord,
    pub pin_spacing: Coord,
    pub masters: BTreeMap<String, Master>,
}

#[derive(Debug)]
pub struct Instance {
    pub name: String,
    pub master: String,
    pub width_sites: Coord,
}

#[derive(Debug)]
pub struct Net {
    pub name: String,
    pub port: Option<Direction>,
    pub pins: Vec<(usize, String)>,
}

#[derive(Debug)]
pub struct Design {
    pub name: String,
    pub lib: Library,
    pub cells: Vec<Instance>,
    pub nets: Vec<Net>,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub utilization: u32,
    /// Explicit (sites per row, row count), overriding automatic sizing.
    pub grid: Option<(usize, usize)>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            utilization: 65,
            grid: None,
        }
    }
}

#[derive(Debug)]
pub struct Floorplan {
    pub cols: Coord,
    pub rows: Coord,
    pub origin: Point,
    pub die: Point,
    /// Indexed by net. Internal wires have no pad location.
    pub ports: Vec<Option<Point>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Location {
    pub site: Coord,
    pub row: Coord,
}

impl Location {
    pub fn lower_left(self, d: &Design, fp: &Floorplan) -> Point {
        (
            fp.origin.0 + self.site * d.lib.pitch,
            fp.origin.1 + self.row * d.lib.height,
        )
    }
}
