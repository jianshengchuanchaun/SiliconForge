use crate::{Error, Instance, Point, Rect};

/// Exact value = significand * 2^exponent. No f64 conversion on export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BinaryReal {
    pub significand: i64,
    pub exponent: i16,
}

impl BinaryReal {
    pub fn value(self) -> f64 {
        self.significand as f64 * 2.0_f64.powi(self.exponent.into())
    }

    /// Exact integer remainder when the binary fraction has no fractional part.
    /// Using f64 equality here would misclassify near-orthogonal REAL8 values.
    fn integer_mod(self, modulus: i64) -> Option<i64> {
        if self.significand == 0 {
            return Some(0);
        }
        if self.exponent < 0 {
            let bits = u32::from(self.exponent.unsigned_abs());
            if self.significand.trailing_zeros() < bits {
                return None;
            }
            return Some((self.significand >> bits).rem_euclid(modulus));
        }
        let mut rem = self.significand.rem_euclid(modulus);
        for _ in 0..self.exponent {
            rem = (rem * 2) % modulus;
        }
        Some(rem)
    }

    fn is_one(self) -> bool {
        self.exponent <= 0
            && 1_i64.checked_shl(u32::from(self.exponent.unsigned_abs())) == Some(self.significand)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Transform {
    /// Reflect across the local x axis before counterclockwise rotation.
    pub reflected: bool,
    pub angle: Option<BinaryReal>,
    pub magnification: Option<BinaryReal>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Array {
    pub columns: u16,
    pub rows: u16,
    /// Parent-frame endpoints span count pitches, not count - 1.
    pub column_end: Point,
    pub row_end: Point,
}

pub(crate) fn rounded(value: f64) -> Result<i64, Error> {
    let v = value.round();
    if v.is_finite() && v >= i64::MIN as f64 && v < -(i64::MIN as f64) {
        Ok(v as i64)
    } else {
        Err(Error::Overflow)
    }
}

impl Transform {
    pub fn degrees(self) -> f64 {
        self.angle.map_or(0.0, BinaryReal::value)
    }

    pub fn scale(self) -> f64 {
        self.magnification.map_or(1.0, BinaryReal::value)
    }

    fn apply(self, rect: Rect) -> Result<(Rect, bool), Error> {
        let degrees = self.angle.map_or(Some(0), |a| a.integer_mod(360));
        let angle = degrees.map_or_else(|| self.degrees().rem_euclid(360.0), |n| n as f64);
        let scale = self.scale();
        if scale <= 0.0 || !scale.is_finite() || !angle.is_finite() {
            return Err(Error::InvalidTransform);
        }
        let quarter = degrees.filter(|n| n % 90 == 0).map(|n| n / 90);
        let exact = quarter.is_some() && self.magnification.is_none_or(BinaryReal::is_one);
        let (sin, cos) = match quarter {
            Some(0) => (0.0, 1.0),
            Some(1) => (1.0, 0.0),
            Some(2) => (0.0, -1.0),
            Some(3) => (-1.0, 0.0),
            _ => angle.to_radians().sin_cos(),
        };
        let project = |x: i64, y: i64| -> Result<Rect, Error> {
            let y = if self.reflected {
                y.checked_neg().ok_or(Error::Overflow)?
            } else {
                y
            };
            let neg = |v: i64| v.checked_neg().ok_or(Error::Overflow);
            let (x, y) = if exact {
                match quarter.unwrap() {
                    0 => (x, y),
                    1 => (neg(y)?, x),
                    2 => (neg(x)?, neg(y)?),
                    _ => (y, neg(x)?),
                }
            } else {
                // Derived display bounds only. Persistent points remain integer DBU.
                let (x, y) = (x as f64, y as f64);
                (
                    rounded(scale * (x * cos - y * sin))?,
                    rounded(scale * (x * sin + y * cos))?,
                )
            };
            Ok(Rect::at(Point { x, y }))
        };
        let Rect { min, max } = rect;
        let bbox = project(min.x, min.y)?
            .union(project(max.x, max.y)?)
            .union(project(max.x, min.y)?)
            .union(project(min.x, max.y)?);
        Ok((bbox, !exact))
    }
}

impl Instance {
    pub(crate) fn bounds(&self, rect: Rect) -> Result<(Rect, bool), Error> {
        let (rect, mut estimated) = self.transform.unwrap_or_default().apply(rect)?;
        let first = rect.translated(self.origin)?;
        let Some(a) = self.array else {
            return Ok((first, estimated));
        };
        // The GDS endpoints already incorporate the array orientation. Only the
        // child is transformed. Evaluate extremal indices without expanding it.
        let mut last = |origin: i64, end: i64, count: u16| -> Result<i64, Error> {
            if count == 0 {
                return Err(Error::InvalidArray);
            }
            let span = i128::from(end) - i128::from(origin);
            let n = i128::from(count);
            estimated |= span % n != 0;
            let num = span * (n - 1);
            let nearest = (num + num.signum() * (n / 2)) / n;
            i64::try_from(nearest).map_err(|_| Error::Overflow)
        };
        let col = Point {
            x: last(self.origin.x, a.column_end.x, a.columns)?,
            y: last(self.origin.y, a.column_end.y, a.columns)?,
        };
        let row = Point {
            x: last(self.origin.x, a.row_end.x, a.rows)?,
            y: last(self.origin.y, a.row_end.y, a.rows)?,
        };
        let band = first.union(first.translated(col)?);
        Ok((band.union(band.translated(row)?), estimated))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_low_bit_does_not_become_exact_after_rounding() {
        let mut tr = Transform {
            angle: Some(BinaryReal {
                significand: 90_i64 << 48,
                exponent: -48,
            }),
            ..Default::default()
        };
        let bbox = Rect {
            min: Point { x: -2, y: 1 },
            max: Point { x: 5, y: 6 },
        };
        assert!(!tr.apply(bbox).unwrap().1);
        tr.angle.as_mut().unwrap().significand += 1;
        assert!(tr.apply(bbox).unwrap().1);
    }

    #[test]
    fn reflection_precedes_rotation_in_all_octants() {
        let point = Rect::at(Point { x: 2, y: 5 });
        for (i, (x, y)) in [
            (2, 5),
            (-5, 2),
            (-2, -5),
            (5, -2),
            (2, -5),
            (5, 2),
            (-2, 5),
            (-5, -2),
        ]
        .into_iter()
        .enumerate()
        {
            let tr = Transform {
                reflected: i >= 4,
                angle: Some(BinaryReal {
                    significand: (i as i64 % 4) * 90 - 360,
                    exponent: 0,
                }),
                magnification: None,
            };
            assert_eq!(tr.apply(point).unwrap(), (Rect::at(Point { x, y }), false));
        }
    }
}
