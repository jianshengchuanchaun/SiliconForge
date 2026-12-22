use crate::{Error, Point, Rect, Transform, placement::rounded};

#[derive(Debug, PartialEq, Eq)]
pub struct Polygon {
    pub layer: u16,
    pub datatype: u16,
    /// Ring without the redundant closing point.
    pub vertices: Vec<Point>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Path {
    pub layer: u16,
    pub datatype: u16,
    pub points: Vec<Point>,
    /// A negative width is absolute under instance scaling.
    pub width: Option<i32>,
    pub path_type: Option<u16>,
    pub extensions: Option<(i32, i32)>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Text {
    pub layer: u16,
    pub text_type: u16,
    pub string: String,
    pub origin: Point,
    pub presentation: Option<u16>,
    pub path_type: Option<u16>,
    pub width: Option<i32>,
    pub transform: Option<Transform>,
}

impl Rect {
    pub(crate) fn at(p: Point) -> Self {
        Self { min: p, max: p }
    }
}

impl Polygon {
    /// Signed double area in DBU², also valid for odd half-unit areas.
    pub fn twice_signed_area(&self) -> Result<i128, Error> {
        if self.vertices.len() < 3 {
            return Err(Error::InvalidGeometry);
        }
        let mut prev = *self.vertices.last().unwrap();
        let mut sum = 0i128;
        for &p in &self.vertices {
            if prev == p {
                return Err(Error::InvalidGeometry);
            }
            let a = i128::from(prev.x) * i128::from(p.y);
            let b = i128::from(prev.y) * i128::from(p.x);
            sum = a
                .checked_sub(b)
                .and_then(|term| sum.checked_add(term))
                .ok_or(Error::Overflow)?;
            prev = p;
        }
        Ok(sum)
    }

    pub fn bounds(&self) -> Result<Rect, Error> {
        if self.twice_signed_area()? == 0 {
            return Err(Error::InvalidGeometry);
        }
        Ok(self
            .vertices
            .iter()
            .copied()
            .map(Rect::at)
            .reduce(Rect::union)
            .unwrap())
    }
}

impl Path {
    pub fn bounds(&self) -> Result<(Rect, bool), Error> {
        if self.points.len() < 2 {
            return Err(Error::InvalidGeometry);
        }
        let width = self.width.unwrap_or(0);
        let half = (i64::from(width).abs() + 1) / 2;
        let (begin, end) = match (self.path_type.unwrap_or(0), self.extensions) {
            (0, None) => (0, 0),
            (1 | 2, None) => (half, half),
            (4, Some((b, e))) => (i64::from(b), i64::from(e)),
            _ => return Err(Error::InvalidGeometry),
        };
        let mut bounds: Option<Rect> = None;
        let mut estimated = width < 0 || width % 2 != 0;
        for (i, pair) in self.points.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            let dx = i128::from(b.x) - i128::from(a.x);
            let dy = i128::from(b.y) - i128::from(a.y);
            if dx == 0 && dy == 0 {
                return Err(Error::InvalidGeometry);
            }
            let start = if i == 0 { begin } else { 0 };
            let stop = if i + 2 == self.points.len() { end } else { 0 };
            let segment = if dx == 0 || dy == 0 {
                let ux = dx.signum() as i64;
                let uy = dy.signum() as i64;
                let first = Rect::at(a).translated(Point {
                    x: -start * ux,
                    y: -start * uy,
                })?;
                let last = Rect::at(b).translated(Point {
                    x: stop * ux,
                    y: stop * uy,
                })?;
                let axis = first.union(last);
                let x = half * uy.abs();
                let y = half * ux.abs();
                axis.translated(Point { x: -x, y: -y })?
                    .union(axis.translated(Point { x, y })?)
            } else {
                // Estimate oblique strokes from their normal and cap extents.
                // This is not a polygonization of acute joins or round caps.
                estimated = true;
                let length = (dx as f64).hypot(dy as f64);
                let (ux, uy) = (dx as f64 / length, dy as f64 / length);
                let radius = f64::from(width).abs() / 2.0;
                let endpoint = |p: Point, extension: i64| -> Result<Rect, Error> {
                    let corner = |r: f64| {
                        Rect::at(p).translated(Point {
                            x: rounded(ux * extension as f64 - uy * r)?,
                            y: rounded(uy * extension as f64 + ux * r)?,
                        })
                    };
                    Ok(corner(-radius)?.union(corner(radius)?))
                };
                endpoint(a, -start)?.union(endpoint(b, stop)?)
            };
            bounds = Some(bounds.map_or(segment, |prev| prev.union(segment)));
        }
        Ok((bounds.unwrap(), estimated))
    }
}
