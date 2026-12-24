//! Checked edits to an immutable stream snapshot. Each revision is encoded
//! and decoded before publication so invalid edits cannot change the session.
use super::{CellId, Document, Element, decode};
use sf_core::{Cell, Layout, Point, Rect, Shape};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::File,
    io::Write,
    path::Path,
    sync::Arc,
};

const HISTORY_BYTES: usize = 64 * 1024 * 1024;
const HISTORY_COUNT: usize = 64;

#[derive(Debug, Clone, Copy)]
pub enum Edit {
    Box {
        layer: u16,
        datatype: u16,
        rect: Rect,
    },
    Move {
        element: Element,
        delta: Point,
    },
    Delete(Element),
}

pub struct Editor {
    doc: Arc<Document>,
    undo: VecDeque<Vec<u8>>,
    redo: Vec<Vec<u8>>,
}

impl Editor {
    pub fn new(doc: Document) -> Self {
        Self {
            doc: Arc::new(doc),
            undo: VecDeque::new(),
            redo: Vec::new(),
        }
    }

    /// One empty top cell, 1 nm DBU, 1 µm user unit.
    pub fn blank() -> Self {
        let top = CellId("TOP".into());
        let layout = Layout {
            cells: BTreeMap::from([(top.clone(), Cell::default())]),
        };
        Self::new(Document {
            version: 600,
            padded: false,
            name: "UNTITLED".into(),
            dates: [0; 24],
            units: [
                0x3e, 0x41, 0x89, 0x37, 0x4b, 0xc6, 0xa7, 0xf0, 0x39, 0x44, 0xb8, 0x2f, 0xa0, 0x9b,
                0x5a, 0x54,
            ],
            cell_dates: BTreeMap::from([(top, [0; 24])]),
            properties: BTreeMap::new(),
            summaries: layout.inspect().expect("empty cell"),
            layout,
        })
    }

    pub fn into_document(self) -> Document {
        Arc::try_unwrap(self.doc).unwrap_or_else(|shared| {
            decode(&shared.encode()).expect("previously validated revision")
        })
    }
    /// Share the immutable revision with background readers without cloning the layout.
    pub fn snapshot(&self) -> Arc<Document> {
        Arc::clone(&self.doc)
    }
    pub fn document(&self) -> &Document {
        &self.doc
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn apply(&mut self, cell: &CellId, edit: Edit) -> Result<(), String> {
        let before = self.doc.encode();
        let mut next = decode(&before).map_err(|e| e.to_string())?;
        let c = next.layout.cells.get_mut(cell).ok_or("Cell not found")?;
        match edit {
            Edit::Box {
                layer,
                datatype,
                rect,
            } => {
                if rect.min.x >= rect.max.x || rect.min.y >= rect.max.y {
                    return Err("Box needs positive width and height".into());
                }
                check(rect.min)?;
                check(rect.max)?;
                c.shapes.push(Shape {
                    layer,
                    datatype,
                    rect,
                });
            }
            Edit::Move { element, delta } => move_element(c, element, delta)?,
            Edit::Delete(element) => {
                delete_element(c, element)?;
                if let Some(values) = next.properties.get_mut(cell) {
                    *values = std::mem::take(values)
                        .into_iter()
                        .filter_map(|(key, p)| reindex(key, element).map(|new| (new, p)))
                        .collect();
                }
            }
        }
        let after = next.encode();
        if before == after {
            return Err("No change".into());
        }
        let verified = decode(&after).map_err(|e| e.to_string())?;
        if verified.layout != next.layout || verified.properties != next.properties {
            return Err("The edited layout did not survive GDS round-trip".into());
        }
        self.undo.push_back(before);
        self.redo.clear();
        while self.undo.len() > 1
            && (self.undo.len() > HISTORY_COUNT
                || self.undo.iter().map(Vec::len).sum::<usize>() > HISTORY_BYTES)
        {
            self.undo.pop_front();
        }
        self.doc = Arc::new(verified);
        Ok(())
    }

    pub fn undo(&mut self) -> bool {
        let Some(bytes) = self.undo.pop_back() else {
            return false;
        };
        self.redo.push(self.doc.encode());
        self.doc = Arc::new(decode(&bytes).expect("previously validated revision"));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(bytes) = self.redo.pop() else {
            return false;
        };
        self.undo.push_back(self.doc.encode());
        self.doc = Arc::new(decode(&bytes).expect("previously validated revision"));
        true
    }
}

fn check(p: Point) -> Result<(), String> {
    if i32::try_from(p.x).is_err() || i32::try_from(p.y).is_err() {
        return Err("Position outside signed 32-bit GDSII coordinates".into());
    }
    Ok(())
}

fn move_element(c: &mut Cell, e: Element, delta: Point) -> Result<(), String> {
    let shift = |p: &mut Point| -> Result<(), String> {
        p.x = p.x.checked_add(delta.x).ok_or("X overflow")?;
        p.y = p.y.checked_add(delta.y).ok_or("Y overflow")?;
        check(*p)
    };
    let missing = "No such local object";
    match e {
        Element::Rectangle(i) => {
            let r = &mut c.shapes.get_mut(i).ok_or(missing)?.rect;
            shift(&mut r.min)?;
            shift(&mut r.max)?;
        }
        Element::Polygon(i) => {
            for p in &mut c.polygons.get_mut(i).ok_or(missing)?.vertices {
                shift(p)?;
            }
        }
        Element::Path(i) => {
            for p in &mut c.paths.get_mut(i).ok_or(missing)?.points {
                shift(p)?;
            }
        }
        Element::Text(i) => shift(&mut c.texts.get_mut(i).ok_or(missing)?.origin)?,
        Element::Instance(i) => {
            let instance = c.instances.get_mut(i).ok_or(missing)?;
            shift(&mut instance.origin)?;
            if let Some(a) = &mut instance.array {
                shift(&mut a.column_end)?;
                shift(&mut a.row_end)?;
            }
        }
    }
    Ok(())
}

fn delete_element(c: &mut Cell, element: Element) -> Result<(), String> {
    fn remove<T>(v: &mut Vec<T>, i: usize) -> Result<(), String> {
        if i >= v.len() {
            return Err("No such local object".into());
        }
        v.remove(i);
        Ok(())
    }
    match element {
        Element::Rectangle(i) => remove(&mut c.shapes, i),
        Element::Polygon(i) => remove(&mut c.polygons, i),
        Element::Path(i) => remove(&mut c.paths, i),
        Element::Text(i) => remove(&mut c.texts, i),
        Element::Instance(i) => remove(&mut c.instances, i),
    }
}

fn reindex(key: Element, removed: Element) -> Option<Element> {
    use Element::*;
    if key == removed {
        return None;
    }
    Some(match (key, removed) {
        (Rectangle(i), Rectangle(j)) if i > j => Rectangle(i - 1),
        (Polygon(i), Polygon(j)) if i > j => Polygon(i - 1),
        (Path(i), Path(j)) if i > j => Path(i - 1),
        (Text(i), Text(j)) if i > j => Text(i - 1),
        (Instance(i), Instance(j)) if i > j => Instance(i - 1),
        _ => key,
    })
}

/// Write only to a fresh path, never overwrite the source or an existing file.
pub fn save_copy(doc: &Document, path: &Path) -> Result<usize, String> {
    let bytes = doc.encode();
    let copy = decode(&bytes).map_err(|e| e.to_string())?;
    if copy != *doc {
        return Err("Round-trip mismatch".into());
    }
    let mut file = File::create_new(path).map_err(|e| format!("Choose a new filename. {e}"))?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(bytes.len())
}
