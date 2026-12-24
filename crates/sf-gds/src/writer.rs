use super::*;
use sf_core::{Point, Transform};

struct Writer(Vec<u8>);

impl Writer {
    fn record(&mut self, tag: u16, data: &[u8]) {
        let pad = data.len() % 2;
        let len = u16::try_from(4 + data.len() + pad).expect("validated record length");
        self.0.extend(len.to_be_bytes());
        self.0.extend(tag.to_be_bytes());
        self.0.extend(data);
        if pad != 0 {
            self.0.push(0);
        }
    }

    fn finish(&mut self, properties: &[(u16, String)]) {
        for (attr, value) in properties {
            self.record(PROPATTR, &attr.to_be_bytes());
            self.record(PROPVALUE, value.as_bytes());
        }
        self.record(ENDEL, &[]);
    }

    fn transform(&mut self, transform: Option<Transform>) {
        if let Some(t) = transform {
            let bits: u16 = if t.reflected { 0x8000 } else { 0 };
            self.record(STRANS, &bits.to_be_bytes());
            if let Some(mag) = t.magnification {
                self.record(MAG, &real::encode(mag));
            }
            if let Some(angle) = t.angle {
                self.record(ANGLE, &real::encode(angle));
            }
        }
    }

    fn style(&mut self, path_type: Option<u16>, width: Option<i32>) {
        if let Some(kind) = path_type {
            self.record(PATHTYPE, &kind.to_be_bytes());
        }
        if let Some(width) = width {
            self.record(WIDTH, &width.to_be_bytes());
        }
    }

    fn element(&mut self, tag: u16, layer: u16, datatype: u16) {
        self.record(tag, &[]);
        self.record(LAYER, &layer.to_be_bytes());
        self.record(
            if tag == TEXT { TEXTTYPE } else { DATATYPE },
            &datatype.to_be_bytes(),
        );
    }

    fn points(&mut self, points: &[Point]) {
        let mut data = Vec::with_capacity(points.len() * 8);
        for p in points {
            for coordinate in [p.x, p.y] {
                let value = i32::try_from(coordinate).expect("unchanged GDS coordinate");
                data.extend(value.to_be_bytes());
            }
        }
        self.record(XY, &data);
    }
}

impl Document {
    /// Reconstruct from the immutable snapshot, preserving units and timestamps.
    /// Cell order and the first vertex of a rectangle are canonicalized.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer(Vec::new());
        w.record(HEADER, &self.version.to_be_bytes());
        w.record(BGNLIB, &self.dates);
        w.record(LIBNAME, self.name.as_bytes());
        w.record(UNITS, &self.units);
        for (id, cell) in &self.layout.cells {
            w.record(BGNSTR, &self.cell_dates[id]);
            w.record(STRNAME, id.0.as_bytes());
            for (index, shape) in cell.shapes.iter().enumerate() {
                let min = shape.rect.min;
                let max = shape.rect.max;
                w.element(BOUNDARY, shape.layer, shape.datatype);
                w.points(&[
                    min,
                    Point { x: max.x, y: min.y },
                    max,
                    Point { x: min.x, y: max.y },
                    min,
                ]);
                w.finish(self.properties(id, Element::Rectangle(index)));
            }
            for (index, polygon) in cell.polygons.iter().enumerate() {
                w.element(BOUNDARY, polygon.layer, polygon.datatype);
                let mut ring = polygon.vertices.clone();
                ring.push(ring[0]);
                w.points(&ring);
                w.finish(self.properties(id, Element::Polygon(index)));
            }
            for (index, path) in cell.paths.iter().enumerate() {
                w.element(PATH, path.layer, path.datatype);
                w.style(path.path_type, path.width);
                if let Some((begin, end)) = path.extensions {
                    w.record(BGNEXTN, &begin.to_be_bytes());
                    w.record(ENDEXTN, &end.to_be_bytes());
                }
                w.points(&path.points);
                w.finish(self.properties(id, Element::Path(index)));
            }
            for (index, text) in cell.texts.iter().enumerate() {
                w.element(TEXT, text.layer, text.text_type);
                if let Some(bits) = text.presentation {
                    w.record(PRESENTATION, &bits.to_be_bytes());
                }
                w.style(text.path_type, text.width);
                w.transform(text.transform);
                w.points(&[text.origin]);
                w.record(STRING, text.string.as_bytes());
                w.finish(self.properties(id, Element::Text(index)));
            }
            for (index, instance) in cell.instances.iter().enumerate() {
                w.record(if instance.array.is_some() { AREF } else { SREF }, &[]);
                w.record(SNAME, instance.target.0.as_bytes());
                w.transform(instance.transform);
                if let Some(a) = instance.array {
                    let [a0, a1] = a.columns.to_be_bytes();
                    let [b0, b1] = a.rows.to_be_bytes();
                    w.record(COLROW, &[a0, a1, b0, b1]);
                    w.points(&[instance.origin, a.column_end, a.row_end]);
                } else {
                    w.points(&[instance.origin]);
                }
                w.finish(self.properties(id, Element::Instance(index)));
            }
            w.record(ENDSTR, &[]);
        }
        w.record(ENDLIB, &[]);
        if self.padded {
            // An edit can change the amount of zero fill needed.
            w.0.resize(w.0.len().next_multiple_of(LEGACY_BLOCK_BYTES), 0);
        }
        w.0
    }
}
