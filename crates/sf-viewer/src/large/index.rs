//! Per-master spatial index. References are indexed once, never flattened.
use super::*;
use crate::scene::xy;
use sf_core::{Instance, Point};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Bounds {
    pub lo: [f64; 2],
    pub hi: [f64; 2],
}

impl Bounds {
    pub fn point(p: Point) -> Self {
        Self {
            lo: xy(p),
            hi: xy(p),
        }
    }
    pub fn rect(b: sf_core::Rect) -> Self {
        Self {
            lo: xy(b.min),
            hi: xy(b.max),
        }
    }
    pub fn size(self, axis: usize) -> f64 {
        self.hi[axis] - self.lo[axis]
    }
    pub fn span(self) -> f64 {
        self.size(0).max(self.size(1))
    }
    pub fn union(self, other: Self) -> Self {
        Self {
            lo: [self.lo[0].min(other.lo[0]), self.lo[1].min(other.lo[1])],
            hi: [self.hi[0].max(other.hi[0]), self.hi[1].max(other.hi[1])],
        }
    }
    pub fn intersects(self, other: Self) -> bool {
        self.lo[0] <= other.hi[0]
            && self.lo[1] <= other.hi[1]
            && self.hi[0] >= other.lo[0]
            && self.hi[1] >= other.lo[1]
    }
    pub fn covers(self, other: Self) -> bool {
        self.lo[0] <= other.lo[0]
            && self.lo[1] <= other.lo[1]
            && self.hi[0] >= other.hi[0]
            && self.hi[1] >= other.hi[1]
    }
    pub fn expanded(self, amount: f64) -> Self {
        Self {
            lo: self.lo.map(|x| x - amount),
            hi: self.hi.map(|x| x + amount),
        }
    }
    pub fn mapped(self, t: Map) -> Self {
        let center = t.at([
            (self.lo[0] + self.hi[0]) * 0.5,
            (self.lo[1] + self.hi[1]) * 0.5,
        ]);
        let dx = self.size(0) * 0.5;
        let dy = self.size(1) * 0.5;
        let w = t.x[0].abs() * dx + t.y[0].abs() * dy;
        let h = t.x[1].abs() * dx + t.y[1].abs() * dy;
        Self {
            lo: [center[0] - w, center[1] - h],
            hi: [center[0] + w, center[1] + h],
        }
    }
}
impl Map {
    pub(super) fn inverse(self) -> Self {
        let det = self.x[0] * self.y[1] - self.x[1] * self.y[0];
        let mut t = Self {
            base: [0., 0.],
            x: [self.y[1] / det, -self.x[1] / det],
            y: [-self.y[0] / det, self.x[0] / det],
        };
        t.base = t.vector([-self.base[0], -self.base[1]]);
        t
    }
}

#[derive(Clone, Copy)]
pub(super) struct Row {
    pub bounds: Bounds,
    pub key: Element,
}
struct Node {
    bounds: Bounds,
    start: usize,
    end: usize,
    children: Option<[usize; 2]>,
}
pub(super) struct Tree {
    pub rows: Vec<Row>,
    nodes: Vec<Node>,
    pub bounds: Option<Bounds>,
}
impl Tree {
    fn build(mut rows: Vec<Row>) -> Self {
        let mut nodes = Vec::new();
        if !rows.is_empty() {
            Self::split(&mut rows, &mut nodes, 0);
        }
        let bounds = nodes.first().map(|n| n.bounds);
        Self {
            rows,
            nodes,
            bounds,
        }
    }
    fn split(rows: &mut [Row], nodes: &mut Vec<Node>, start: usize) -> usize {
        let bounds = rows
            .iter()
            .map(|row| row.bounds)
            .reduce(Bounds::union)
            .unwrap();
        let id = nodes.len();
        nodes.push(Node {
            bounds,
            start,
            end: start + rows.len(),
            children: None,
        });
        if rows.len() > 24 {
            let axis = usize::from(bounds.size(1) > bounds.size(0));
            let mid = rows.len() / 2;
            let center = |r: &Row| r.bounds.lo[axis] + r.bounds.hi[axis];
            rows.select_nth_unstable_by(mid, |a, b| center(a).total_cmp(&center(b)));
            let (left, right) = rows.split_at_mut(mid);
            let a = Self::split(left, nodes, start);
            let b = Self::split(right, nodes, start + mid);
            nodes[id].children = Some([a, b]);
        }
        id
    }
    pub fn visit(&self, view: Bounds, mut f: impl FnMut(&Row) -> bool) -> bool {
        self.rows.is_empty() || self.query(0, view, &mut f)
    }
    fn query(&self, n: usize, view: Bounds, f: &mut impl FnMut(&Row) -> bool) -> bool {
        let node = &self.nodes[n];
        if !view.intersects(node.bounds) {
            return true;
        }
        let rows = &self.rows[node.start..node.end];
        if view.covers(node.bounds) {
            return rows.iter().all(f);
        }
        if let Some([a, b]) = node.children {
            self.query(a, view, f) && self.query(b, view, f)
        } else {
            rows.iter()
                .all(|row| !view.intersects(row.bounds) || f(row))
        }
    }
}

/// Parent-frame step vectors retain fractional and skewed GDS array pitch.
struct Lattice {
    origin: [f64; 2],
    col: [f64; 2],
    row: [f64; 2],
    cols: u32,
    rows: u32,
}
impl Lattice {
    fn of(i: &Instance) -> Self {
        let a = i.array.expect("array lattice");
        let origin = xy(i.origin);
        let step = |p: Point, n: u16| {
            [
                (p.x as f64 - origin[0]) / n as f64,
                (p.y as f64 - origin[1]) / n as f64,
            ]
        };
        Self {
            origin,
            col: step(a.column_end, a.columns),
            row: step(a.row_end, a.rows),
            cols: a.columns.into(),
            rows: a.rows.into(),
        }
    }
    fn at(&self, i: u32, j: u32) -> [f64; 2] {
        std::array::from_fn(|k| {
            self.origin[k] + f64::from(i) * self.col[k] + f64::from(j) * self.row[k]
        })
    }
    fn band(&self, child: Bounds, range: [u32; 4]) -> Bounds {
        let [i, j, w, h] = range;
        let a = self.at(i, j);
        let b = self.at(i + w - 1, j);
        let c = self.at(i, j + h - 1);
        let d = self.at(i + w - 1, j + h - 1);
        Bounds {
            lo: std::array::from_fn(|k| child.lo[k] + a[k].min(b[k]).min(c[k]).min(d[k])),
            hi: std::array::from_fn(|k| child.hi[k] + a[k].max(b[k]).max(c[k]).max(d[k])),
        }
    }
}

/// Split an array by its major span. Coalesce placements only for raster LOD,
/// when every origin of a block falls within one output pixel.
pub(super) fn placements(
    inst: &Instance,
    child: Bounds,
    view: Bounds,
    pixel: f64,
    mut f: impl FnMut([f64; 2]) -> bool,
) -> bool {
    if inst.array.is_none() {
        return f(xy(inst.origin));
    }
    let lattice = Lattice::of(inst);
    let oriented = child.mapped(IDENTITY.child(inst.transform.unwrap_or_default(), [0., 0.]));
    let mut parts = vec![[0, 0, lattice.cols, lattice.rows]];
    while let Some(range @ [i, j, w, h]) = parts.pop() {
        let band = lattice.band(oriented, range);
        if !band.intersects(view) {
            continue;
        }
        if (w == 1 && h == 1)
            || (pixel > 0.
                && band.size(0) - oriented.size(0) < pixel
                && band.size(1) - oriented.size(1) < pixel)
        {
            if !f(lattice.at(i, j)) {
                return false;
            }
        } else if w >= h {
            let a = w / 2;
            parts.extend([[i + a, j, w - a, h], [i, j, a, h]]);
        } else {
            let a = h / 2;
            parts.extend([[i, j + a, w, h - a], [i, j, w, a]]);
        }
    }
    true
}

pub(super) struct Index {
    pub doc: Arc<Document>,
    pub trees: BTreeMap<CellId, Tree>,
}

impl Index {
    pub fn build(doc: Arc<Document>) -> Self {
        let mut trees = BTreeMap::new();
        for (id, c) in &doc.layout().cells {
            let mut rows = Vec::with_capacity(
                c.shapes.len()
                    + c.polygons.len()
                    + c.paths.len()
                    + c.texts.len()
                    + c.instances.len(),
            );
            let mut push = |key, bounds| rows.push(Row { key, bounds });
            for (i, s) in c.shapes.iter().enumerate() {
                push(Element::Rectangle(i), Bounds::rect(s.rect));
            }
            for (i, s) in c.polygons.iter().enumerate() {
                if let Ok(r) = s.bounds() {
                    push(Element::Polygon(i), Bounds::rect(r));
                }
            }
            for (i, s) in c.paths.iter().enumerate() {
                if let Ok((r, _)) = s.bounds() {
                    push(Element::Path(i), Bounds::rect(r));
                }
            }
            for (i, s) in c.texts.iter().enumerate() {
                push(Element::Text(i), Bounds::point(s.origin));
            }
            for (i, s) in c.instances.iter().enumerate() {
                let Some(b) = doc.summaries()[&s.target].bbox else {
                    continue;
                };
                let child = Bounds::rect(b);
                let tr = s.transform.unwrap_or_default();
                let bounds = if s.array.is_none() {
                    child.mapped(IDENTITY.child(tr, xy(s.origin)))
                } else {
                    let grid = Lattice::of(s);
                    grid.band(
                        child.mapped(IDENTITY.child(tr, [0., 0.])),
                        [0, 0, grid.cols, grid.rows],
                    )
                };
                push(Element::Instance(i), bounds.expanded(1.));
            }
            trees.insert(id.clone(), Tree::build(rows));
        }
        Self { doc, trees }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_beyond_legacy_visit_limit_reaches_last_shape() {
        let point = |i: usize| Bounds::point(Point { x: i as i64, y: 0 });
        let last = 120_100;
        let tree = Tree::build(
            (0..=last)
                .map(|i| Row {
                    bounds: point(i),
                    key: Element::Rectangle(i),
                })
                .collect(),
        );
        let mut found = Vec::new();
        assert!(tree.visit(point(last), |r| {
            found.push(r.key);
            true
        }));
        assert_eq!(found, [Element::Rectangle(last)]);
    }

    #[test]
    fn skew_array_visits_only_the_visible_placement() {
        let origin = Point { x: -1, y: -2 };
        let mut inst = Instance::new(CellId("UNIT".into()), origin);
        let n = 32_767;
        inst.array = Some(sf_core::Array {
            columns: n as u16,
            rows: n as u16,
            column_end: Point {
                x: origin.x + n * 4,
                y: origin.y + n,
            },
            row_end: Point {
                x: origin.x - n,
                y: origin.y + n * 4,
            },
        });
        let end = Point {
            x: origin.x + (n - 1) * 3,
            y: origin.y + (n - 1) * 5,
        };
        let mut found = Vec::new();
        assert!(placements(
            &inst,
            Bounds::point(Point { x: 0, y: 0 }).expanded(1.),
            Bounds::point(end),
            0.,
            |p| {
                found.push(p);
                true
            }
        ));
        assert_eq!(found, [xy(end)]);
    }
}
