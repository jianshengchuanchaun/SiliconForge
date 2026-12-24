use super::*;
use sf_core::{Array, Cell, Instance, Path, Point, Polygon, Rect, Shape, Text, Transform};

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn peek(&self) -> Result<(u16, usize), Error> {
        let remaining = &self.bytes[self.pos..];
        let [a, b, kind, dtype, ..] = *remaining else {
            return Err(Error::Invalid(self.pos, "truncated record header".into()));
        };
        let len = u16::from_be_bytes([a, b]) as usize;
        if len < 4 || !len.is_multiple_of(2) || len > remaining.len() {
            return Err(Error::Invalid(
                self.pos,
                format!("invalid record length {len}"),
            ));
        }
        let tag = u16::from_be_bytes([kind, dtype]);
        match tag {
            HEADER | BGNLIB | LIBNAME | UNITS | ENDLIB | BGNSTR | STRNAME | ENDSTR | BOUNDARY
            | SREF | LAYER | DATATYPE | XY | ENDEL | SNAME | PATH | AREF | TEXT | TEXTTYPE
            | STRING | PRESENTATION | WIDTH | STRANS | MAG | ANGLE | COLROW | PATHTYPE
            | BGNEXTN | ENDEXTN | PROPATTR | PROPVALUE => Ok((tag, len)),
            _ => Err(Error::Unsupported(
                self.pos,
                format!("unsupported GDS record 0x{tag:04x}"),
            )),
        }
    }

    fn take(&mut self, expected: u16) -> Result<&'a [u8], Error> {
        let (tag, len) = self.peek()?;
        if tag != expected {
            return Err(Error::Invalid(
                self.pos,
                format!("expected 0x{expected:04x}, got 0x{tag:04x}"),
            ));
        }
        let start = self.pos + 4;
        self.pos += len;
        Ok(&self.bytes[start..self.pos])
    }

    fn fixed<const N: usize>(&mut self, tag: u16) -> Result<[u8; N], Error> {
        let pos = self.pos;
        self.take(tag)?
            .try_into()
            .map_err(|_| Error::Invalid(pos, format!("expected {N} payload bytes")))
    }

    fn name(&mut self, tag: u16) -> Result<String, Error> {
        let pos = self.pos;
        let bytes = self.take(tag)?;
        let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
        if bytes.is_empty() || !bytes.iter().all(|x| x.is_ascii_graphic() || *x == b' ') {
            return Err(Error::Invalid(pos, "invalid or empty ASCII name".into()));
        }
        Ok(String::from_utf8(bytes.to_vec()).unwrap())
    }

    fn optional<const N: usize>(&mut self, tag: u16) -> Result<Option<[u8; N]>, Error> {
        if self.peek()?.0 == tag {
            Ok(Some(self.fixed(tag)?))
        } else {
            Ok(None)
        }
    }

    fn points(&mut self, min: usize) -> Result<Vec<Point>, Error> {
        let pos = self.pos;
        let bytes = self.take(XY)?;
        let (coords, partial) = bytes.as_chunks::<8>();
        if !partial.is_empty() || coords.len() < min {
            return Err(Error::Invalid(
                pos,
                format!("expected at least {min} XY pairs"),
            ));
        }
        Ok(coords.iter().map(|pair| point(pair)).collect())
    }

    fn boundary(&mut self, cell: &mut Cell) -> Result<Element, Error> {
        self.fixed::<0>(BOUNDARY)?;
        let layer = u16::from_be_bytes(self.fixed(LAYER)?);
        let datatype = u16::from_be_bytes(self.fixed(DATATYPE)?);
        let pos = self.pos;
        let mut vertices = self.points(4)?;
        if vertices.pop() != vertices.first().copied() {
            return Err(Error::Invalid(pos, "open BOUNDARY".into()));
        }
        if let [a, b, c, d] = vertices.as_slice()
            && a.x != c.x
            && a.y != c.y
            && ((a.x == b.x && b.y == c.y && c.x == d.x && d.y == a.y)
                || (a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x))
        {
            let min = Point {
                x: a.x.min(c.x),
                y: a.y.min(c.y),
            };
            let max = Point {
                x: a.x.max(c.x),
                y: a.y.max(c.y),
            };
            cell.shapes.push(Shape {
                layer,
                datatype,
                rect: Rect { min, max },
            });
            Ok(Element::Rectangle(cell.shapes.len() - 1))
        } else {
            let polygon = Polygon {
                layer,
                datatype,
                vertices,
            };
            if !matches!(polygon.twice_signed_area(),Ok(area) if area!=0) {
                return Err(Error::Invalid(pos, "degenerate BOUNDARY".into()));
            }
            cell.polygons.push(polygon);
            Ok(Element::Polygon(cell.polygons.len() - 1))
        }
    }

    fn path_type(&mut self, custom: bool) -> Result<Option<u16>, Error> {
        let pos = self.pos;
        let kind = self.optional(PATHTYPE)?.map(u16::from_be_bytes);
        match kind {
            Some(0..=2) | None => Ok(kind),
            Some(4) if custom => Ok(kind),
            Some(k) => Err(Error::Unsupported(pos, format!("unsupported PATHTYPE {k}"))),
        }
    }

    fn path(&mut self) -> Result<Path, Error> {
        self.fixed::<0>(PATH)?;
        let layer = u16::from_be_bytes(self.fixed(LAYER)?);
        let datatype = u16::from_be_bytes(self.fixed(DATATYPE)?);
        let path_type = self.path_type(true)?;
        let width = self.optional(WIDTH)?.map(i32::from_be_bytes);
        let extensions = if path_type == Some(4) {
            Some((
                i32::from_be_bytes(self.fixed(BGNEXTN)?),
                i32::from_be_bytes(self.fixed(ENDEXTN)?),
            ))
        } else {
            None
        };
        let pos = self.pos;
        let points = self.points(2)?;
        if points.windows(2).any(|p| p[0] == p[1]) {
            return Err(Error::Invalid(pos, "zero-length PATH segment".into()));
        }
        Ok(Path {
            layer,
            datatype,
            path_type,
            width,
            extensions,
            points,
        })
    }

    fn transform(&mut self) -> Result<Option<Transform>, Error> {
        let pos = self.pos;
        let Some(bits) = self.optional(STRANS)? else {
            return Ok(None);
        };
        let flags = u16::from_be_bytes(bits);
        if flags & !0x8000 != 0 {
            return Err(Error::Unsupported(
                pos,
                format!("absolute or reserved STRANS bits 0x{flags:04x}"),
            ));
        }
        let pos = self.pos;
        let magnification = self
            .optional(MAG)?
            .map(|v| real::parse(v, pos))
            .transpose()?;
        if magnification.is_some_and(|mag| mag.significand <= 0) {
            return Err(Error::Invalid(pos, "expected positive MAG".into()));
        }
        let pos = self.pos;
        let angle = self
            .optional(ANGLE)?
            .map(|v| real::parse(v, pos))
            .transpose()?;
        Ok(Some(Transform {
            reflected: flags & 0x8000 != 0,
            angle,
            magnification,
        }))
    }

    fn text(&mut self) -> Result<Text, Error> {
        self.fixed::<0>(TEXT)?;
        let layer = u16::from_be_bytes(self.fixed(LAYER)?);
        let text_type = u16::from_be_bytes(self.fixed(TEXTTYPE)?);
        let pos = self.pos;
        let presentation = self.optional(PRESENTATION)?.map(u16::from_be_bytes);
        if presentation.is_some_and(|p| p & !0x3f != 0 || p & 3 == 3 || p & 12 == 12) {
            return Err(Error::Invalid(pos, "invalid TEXT presentation bits".into()));
        }
        let path_type = self.path_type(false)?;
        let width = self.optional(WIDTH)?.map(i32::from_be_bytes);
        let transform = self.transform()?;
        let origin = point(&self.fixed::<8>(XY)?);
        let string = self.string(STRING)?;
        Ok(Text {
            layer,
            text_type,
            string,
            origin,
            presentation,
            path_type,
            width,
            transform,
        })
    }

    fn instance(&mut self, tag: u16) -> Result<Instance, Error> {
        self.fixed::<0>(tag)?;
        let target = CellId(self.name(SNAME)?);
        let transform = self.transform()?;
        let (origin, array) = if tag == AREF {
            let pos = self.pos;
            let [a, b, c, d] = self.fixed(COLROW)?;
            let columns = u16::from_be_bytes([a, b]);
            let rows = u16::from_be_bytes([c, d]);
            if !(1..=32767).contains(&columns) || !(1..=32767).contains(&rows) {
                return Err(Error::Invalid(pos, "COLROW values must be 1..32767".into()));
            }
            let xy = self.fixed::<24>(XY)?;
            (
                point(&xy[..8]),
                Some(Array {
                    columns,
                    rows,
                    column_end: point(&xy[8..16]),
                    row_end: point(&xy[16..]),
                }),
            )
        } else {
            (point(&self.fixed::<8>(XY)?), None)
        };
        Ok(Instance {
            target,
            origin,
            transform,
            array,
        })
    }

    fn string(&mut self, tag: u16) -> Result<String, Error> {
        let pos = self.pos;
        let bytes = self.take(tag)?;
        let content = bytes.strip_suffix(&[0]).unwrap_or(bytes);
        if content.contains(&0) {
            return Err(Error::Invalid(pos, "embedded NUL in string".into()));
        }
        std::str::from_utf8(content)
            .map(str::to_owned)
            .map_err(|_| Error::Unsupported(pos, "non-UTF8 string".into()))
    }

    fn cell(&mut self) -> Result<(Cell, Properties), Error> {
        let mut cell = Cell::default();
        let mut props = Properties::new();
        loop {
            let key = match self.peek()?.0 {
                BOUNDARY => self.boundary(&mut cell)?,
                PATH => {
                    cell.paths.push(self.path()?);
                    Element::Path(cell.paths.len() - 1)
                }
                TEXT => {
                    cell.texts.push(self.text()?);
                    Element::Text(cell.texts.len() - 1)
                }
                tag @ (SREF | AREF) => {
                    cell.instances.push(self.instance(tag)?);
                    Element::Instance(cell.instances.len() - 1)
                }
                ENDSTR => {
                    self.fixed::<0>(ENDSTR)?;
                    return Ok((cell, props));
                }
                _ => {
                    return Err(Error::Invalid(
                        self.pos,
                        "expected element or ENDSTR".into(),
                    ));
                }
            };
            while self.peek()?.0 == PROPATTR {
                let attr = u16::from_be_bytes(self.fixed(PROPATTR)?);
                let value = self.string(PROPVALUE)?;
                props.entry(key).or_default().push((attr, value));
            }
            self.fixed::<0>(ENDEL)?;
        }
    }
}

// Called only on a validated eight-byte pair of signed GDS coordinates.
fn point(bytes: &[u8]) -> Point {
    Point {
        x: i32::from_be_bytes(bytes[..4].try_into().unwrap()).into(),
        y: i32::from_be_bytes(bytes[4..].try_into().unwrap()).into(),
    }
}

pub fn decode(bytes: &[u8]) -> Result<Document, Error> {
    let mut r = Reader { bytes, pos: 0 };
    let version = u16::from_be_bytes(r.fixed(HEADER)?);
    if !matches!(version, 5 | 600) {
        return Err(Error::Unsupported(
            0,
            format!("unsupported GDS version {version}"),
        ));
    }
    let dates = r.fixed(BGNLIB)?;
    let name = r.name(LIBNAME)?;
    let pos = r.pos;
    let units = r.fixed::<16>(UNITS)?;
    // A positive normalized REAL8 has a clear sign and a nonzero leading hex digit.
    if units
        .as_chunks::<8>()
        .0
        .iter()
        .any(|u| u[0] & 0x80 != 0 || u[1] & 0xf0 == 0)
    {
        return Err(Error::Invalid(
            pos,
            "expected two positive normalized units".into(),
        ));
    }
    let mut layout = Layout::default();
    let mut cell_dates = BTreeMap::new();
    let mut properties = BTreeMap::new();
    while r.peek()?.0 == BGNSTR {
        let pos = r.pos;
        let timestamps = r.fixed(BGNSTR)?;
        let id = CellId(r.name(STRNAME)?);
        if layout.cells.contains_key(&id) {
            return Err(Error::Invalid(pos, format!("duplicate cell {}", id.0)));
        }
        cell_dates.insert(id.clone(), timestamps);
        let (cell, props) = r.cell()?;
        if !props.is_empty() {
            properties.insert(id.clone(), props);
        }
        layout.cells.insert(id, cell);
    }
    r.fixed::<0>(ENDLIB)?;
    // Both supported headers can end on a padded physical stream block.
    // Only unused bytes of the last block may follow ENDLIB, all zero.
    let tail = &bytes[r.pos..];
    if !tail.is_empty()
        && (tail.len() >= LEGACY_BLOCK_BYTES
            || !bytes.len().is_multiple_of(LEGACY_BLOCK_BYTES)
            || tail.iter().any(|&b| b != 0))
    {
        return Err(Error::Unsupported(
            r.pos,
            "trailing data after ENDLIB".into(),
        ));
    }
    let summaries = layout.inspect().map_err(Error::Hierarchy)?;
    Ok(Document {
        version,
        padded: !tail.is_empty(),
        name,
        dates,
        units,
        cell_dates,
        properties,
        layout,
        summaries,
    })
}
