//! Physical layout snapshots. All positions and extents are integer DBU.
use std::collections::{BTreeMap, VecDeque};
use std::fmt;

mod geometry;
mod placement;
pub mod sha256;
pub use geometry::{Path, Polygon, Text};
pub use placement::{Array, BinaryReal, Transform};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CellId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    pub x: i64,
    pub y: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub min: Point,
    pub max: Point,
}

impl Rect {
    fn translated(self, by: Point) -> Result<Self, Error> {
        let shift = |point: Point| -> Result<Point, Error> {
            Ok(Point {
                x: point.x.checked_add(by.x).ok_or(Error::Overflow)?,
                y: point.y.checked_add(by.y).ok_or(Error::Overflow)?,
            })
        };
        Ok(Self {
            min: shift(self.min)?,
            max: shift(self.max)?,
        })
    }

    fn union(self, other: Self) -> Self {
        Self {
            min: Point {
                x: self.min.x.min(other.min.x),
                y: self.min.y.min(other.min.y),
            },
            max: Point {
                x: self.max.x.max(other.max.x),
                y: self.max.y.max(other.max.y),
            },
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Shape {
    pub layer: u16,
    pub datatype: u16,
    pub rect: Rect,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Instance {
    pub target: CellId,
    pub origin: Point,
    pub transform: Option<Transform>,
    pub array: Option<Array>,
}

impl Instance {
    pub fn new(target: CellId, origin: Point) -> Self {
        Self {
            target,
            origin,
            transform: None,
            array: None,
        }
    }

    pub fn multiplicity(&self) -> u64 {
        self.array
            .map_or(1, |a| u64::from(a.columns) * u64::from(a.rows))
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// Axis-aligned rectangles, retained for compatibility with 0.1.
    pub shapes: Vec<Shape>,
    pub polygons: Vec<Polygon>,
    pub paths: Vec<Path>,
    pub texts: Vec<Text>,
    pub instances: Vec<Instance>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub cells: BTreeMap<CellId, Cell>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub bbox: Option<Rect>,
    /// Rectangle occurrences only, as in 0.1.
    pub occurrences: u64,
    pub polygon_occurrences: u64,
    pub path_occurrences: u64,
    pub text_occurrences: u64,
    pub bbox_estimated: bool,
    pub top: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    MissingCell(CellId),
    InvalidRectangle,
    InvalidGeometry,
    InvalidArray,
    InvalidTransform,
    Cycle,
    Overflow,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingCell(id) => write!(f, "missing reference target {}", id.0),
            Self::InvalidRectangle => f.write_str("rectangle has non-positive extent"),
            Self::InvalidGeometry => f.write_str("invalid polygon or path"),
            Self::InvalidArray => f.write_str("array dimensions must be positive"),
            Self::InvalidTransform => f.write_str("invalid magnification or transform"),
            Self::Cycle => f.write_str("cyclic cell hierarchy"),
            Self::Overflow => f.write_str("DBU or occurrence count overflow"),
        }
    }
}

impl std::error::Error for Error {}

impl Summary {
    fn add_instance(&mut self, child: Self, instance: &Instance) -> Result<(), Error> {
        let n = instance.multiplicity();
        if n == 0 {
            return Err(Error::InvalidArray);
        }
        let add = |total: u64, count: u64| {
            count
                .checked_mul(n)
                .and_then(|v| total.checked_add(v))
                .ok_or(Error::Overflow)
        };
        self.occurrences = add(self.occurrences, child.occurrences)?;
        self.polygon_occurrences = add(self.polygon_occurrences, child.polygon_occurrences)?;
        self.path_occurrences = add(self.path_occurrences, child.path_occurrences)?;
        self.text_occurrences = add(self.text_occurrences, child.text_occurrences)?;
        if let Some(rect) = child.bbox {
            let (placed, estimated) = instance.bounds(rect)?;
            self.bbox_estimated |= child.bbox_estimated || estimated;
            self.include(placed);
        }
        Ok(())
    }

    fn include(&mut self, rect: Rect) {
        self.bbox = Some(self.bbox.map_or(rect, |prev| prev.union(rect)));
    }
}

impl Layout {
    /// Resolve each cell once, even for deep hierarchies and shared children.
    pub fn inspect(&self) -> Result<BTreeMap<CellId, Summary>, Error> {
        let mut parents: BTreeMap<&CellId, Vec<(&CellId, &Instance)>> = BTreeMap::new();
        let mut pending = BTreeMap::new();
        let mut ready = VecDeque::new();
        let mut summaries = BTreeMap::new();
        for (id, cell) in &self.cells {
            let mut summary = Summary {
                occurrences: cell.shapes.len() as u64,
                polygon_occurrences: cell.polygons.len() as u64,
                path_occurrences: cell.paths.len() as u64,
                text_occurrences: cell.texts.len() as u64,
                ..Default::default()
            };
            for shape in &cell.shapes {
                let Rect { min, max } = shape.rect;
                if min.x >= max.x || min.y >= max.y {
                    return Err(Error::InvalidRectangle);
                }
                summary.include(shape.rect);
            }
            for polygon in &cell.polygons {
                summary.include(polygon.bounds()?);
            }
            for path in &cell.paths {
                let (bounds, estimated) = path.bounds()?;
                summary.bbox_estimated |= estimated;
                summary.include(bounds);
            }
            for text in &cell.texts {
                summary.include(Rect::at(text.origin));
            }
            for instance in &cell.instances {
                if !self.cells.contains_key(&instance.target) {
                    return Err(Error::MissingCell(instance.target.clone()));
                }
                parents
                    .entry(&instance.target)
                    .or_default()
                    .push((id, instance));
            }
            summaries.insert(id.clone(), summary);
            pending.insert(id, cell.instances.len());
            if cell.instances.is_empty() {
                ready.push_back(id);
            }
        }

        let mut visited = 0;
        while let Some(id) = ready.pop_front() {
            visited += 1;
            let child = summaries[id];
            let Some(edges) = parents.get(id) else {
                summaries.get_mut(id).unwrap().top = true;
                continue;
            };
            for &(parent, instance) in edges {
                // Every parent and pending counter was inserted in the first pass.
                let current = summaries.get_mut(parent).unwrap();
                current.add_instance(child, instance)?;
                let remaining = pending.get_mut(parent).unwrap();
                *remaining -= 1;
                if *remaining == 0 {
                    ready.push_back(parent);
                }
            }
        }
        if visited != self.cells.len() {
            return Err(Error::Cycle);
        }
        Ok(summaries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(name: &str, x: i64) -> Instance {
        Instance::new(CellId(name.into()), Point { x, y: 0 })
    }

    fn leaf() -> Cell {
        Cell {
            shapes: vec![Shape {
                layer: 1,
                datatype: 0,
                rect: Rect {
                    min: Point { x: 0, y: 0 },
                    max: Point { x: 1, y: 1 },
                },
            }],
            ..Default::default()
        }
    }

    #[test]
    fn rejects_cycles_and_missing_targets() {
        let mut layout = Layout::default();
        layout.cells.insert(
            CellId("a".into()),
            Cell {
                instances: vec![reference("b", 0)],
                ..Default::default()
            },
        );
        assert_eq!(
            layout.inspect(),
            Err(Error::MissingCell(CellId("b".into())))
        );
        layout.cells.insert(
            CellId("b".into()),
            Cell {
                instances: vec![reference("a", 0)],
                ..Default::default()
            },
        );
        assert_eq!(layout.inspect(), Err(Error::Cycle));
    }

    #[test]
    fn detects_coordinate_overflow() {
        let mut layout = Layout::default();
        layout.cells.insert(CellId("c".into()), leaf());
        layout.cells.insert(
            CellId("p".into()),
            Cell {
                instances: vec![reference("c", i64::MAX)],
                ..Default::default()
            },
        );
        assert_eq!(layout.inspect(), Err(Error::Overflow));
    }

    #[test]
    fn detects_exponential_count_without_flattening() {
        let mut layout = Layout::default();
        layout.cells.insert(CellId("0".into()), leaf());
        for i in 1..=64 {
            let prev = (i - 1).to_string();
            let cell = Cell {
                instances: vec![reference(&prev, 0), reference(&prev, 1)],
                ..Default::default()
            };
            layout.cells.insert(CellId(i.to_string()), cell);
        }
        assert_eq!(layout.inspect(), Err(Error::Overflow));
    }

    #[test]
    fn empty_top_has_no_invented_origin() {
        let id = CellId("empty".into());
        let mut layout = Layout::default();
        layout.cells.insert(id.clone(), Cell::default());
        assert_eq!(
            layout.inspect().unwrap()[&id],
            Summary {
                bbox: None,
                occurrences: 0,
                top: true,
                ..Default::default()
            }
        );
    }
}
