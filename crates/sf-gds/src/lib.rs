//! Strict GDSII subset for HEADER 600 and 5. Private metadata protects round trips.
mod assembly;
mod edit;
pub mod layer_map;
mod reader;
mod real;
mod writer;

use sf_core::{CellId, Layout, Summary};
use std::collections::BTreeMap;
use std::fmt;

pub use assembly::{Assembly, Placed, StreamBox, StreamLabel, assemble};
pub use edit::{Edit, Editor, save_copy};
pub use reader::decode;

/// Address within one immutable cell snapshot. Indexes refer to the respective
/// typed vectors in sf_core::Cell, independent of the order of element kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Element {
    Rectangle(usize),
    Polygon(usize),
    Path(usize),
    Text(usize),
    Instance(usize),
}

type Properties = BTreeMap<Element, Vec<(u16, String)>>;

const LEGACY_BLOCK_BYTES: usize = 2048;

#[derive(Debug, PartialEq, Eq)]
pub struct Document {
    version: u16,
    padded: bool,
    name: String,
    dates: [u8; 24],
    units: [u8; 16],
    cell_dates: BTreeMap<CellId, [u8; 24]>,
    properties: BTreeMap<CellId, Properties>,
    layout: Layout,
    summaries: BTreeMap<CellId, Summary>,
}

impl Document {
    /// Numeric value of the original GDSII HEADER field.
    pub fn stream_version(&self) -> u16 {
        self.version
    }

    /// Whether the source included zero fill up to the next 2048-byte block.
    pub fn block_padded(&self) -> bool {
        self.padded
    }

    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn layout(&self) -> &Layout {
        &self.layout
    }
    pub fn summaries(&self) -> &BTreeMap<CellId, Summary> {
        &self.summaries
    }

    /// Retain property order and repeated attribute numbers without interpreting them.
    pub fn properties(&self, id: &CellId, element: Element) -> &[(u16, String)] {
        self.properties
            .get(id)
            .and_then(|p| p.get(&element))
            .map_or(&[], Vec::as_slice)
    }

    /// Convert the second GDS REAL8 to metres for display only.
    pub fn dbu_m(&self) -> f64 {
        real::parse(self.units[8..].try_into().unwrap(), 0)
            .expect("validated unit")
            .value()
    }
}

#[derive(Debug)]
pub enum Error {
    Unsupported(usize, String),
    Invalid(usize, String),
    Hierarchy(sf_core::Error),
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unsupported(..) => "Unsupported",
            Self::Invalid(..) => "InvalidGds",
            Self::Hierarchy(_) => "InvalidHierarchy",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(pos, msg) | Self::Invalid(pos, msg) => write!(f, "byte {pos}: {msg}"),
            Self::Hierarchy(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

// Record type and data type, packed as a big-endian pair.
const HEADER: u16 = 0x0002;
const BGNLIB: u16 = 0x0102;
const LIBNAME: u16 = 0x0206;
const UNITS: u16 = 0x0305;
const ENDLIB: u16 = 0x0400;
const BGNSTR: u16 = 0x0502;
const STRNAME: u16 = 0x0606;
const ENDSTR: u16 = 0x0700;
const BOUNDARY: u16 = 0x0800;
const SREF: u16 = 0x0a00;
const LAYER: u16 = 0x0d02;
const DATATYPE: u16 = 0x0e02;
const XY: u16 = 0x1003;
const ENDEL: u16 = 0x1100;
const SNAME: u16 = 0x1206;
const PATH: u16 = 0x0900;
const AREF: u16 = 0x0b00;
const TEXT: u16 = 0x0c00;
const WIDTH: u16 = 0x0f03;
const COLROW: u16 = 0x1302;
const TEXTTYPE: u16 = 0x1602;
const PRESENTATION: u16 = 0x1701;
const STRING: u16 = 0x1906;
const STRANS: u16 = 0x1a01;
const MAG: u16 = 0x1b05;
const ANGLE: u16 = 0x1c05;
const PATHTYPE: u16 = 0x2102;
const BGNEXTN: u16 = 0x3003;
const ENDEXTN: u16 = 0x3103;
const PROPATTR: u16 = 0x2b02;
const PROPVALUE: u16 = 0x2c06;
