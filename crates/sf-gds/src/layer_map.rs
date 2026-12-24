//! Numeric Stream coverage and local layer labels. No electrical inference.
use crate::Document;
use std::collections::{BTreeMap, BTreeSet};
pub type Pair = [u16; 2];

pub fn used_pairs(doc: &Document) -> BTreeSet<Pair> {
    let mut layers = BTreeSet::new();
    for cell in doc.layout().cells.values() {
        layers.extend(cell.shapes.iter().map(|s| [s.layer, s.datatype]));
        layers.extend(cell.polygons.iter().map(|s| [s.layer, s.datatype]));
        layers.extend(cell.paths.iter().map(|s| [s.layer, s.datatype]));
        layers.extend(cell.texts.iter().map(|s| [s.layer, s.text_type]));
    }
    layers
}

pub struct StreamMap<'a> {
    pub rows: usize,
    bindings: BTreeMap<Pair, BTreeSet<(&'a str, &'a str)>>,
}

pub struct Coverage {
    pub used: usize,
    pub missing: Vec<Pair>,
    pub ambiguous: usize,
}
impl<'a> StreamMap<'a> {
    pub fn parse(text: &'a str) -> Result<Self, String> {
        let mut map = BTreeMap::<Pair, BTreeSet<(&str, &str)>>::new();
        let mut rows = 0usize;
        for (i, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let row = raw.split(['#', ';']).next().unwrap_or_default();
            let row = row.split("//").next().unwrap_or_default().trim();
            if row.is_empty() {
                continue;
            }
            let invalid = || format!("Expected layer purpose number type at line {}", i + 1);
            let fields: Vec<_> = row.split_whitespace().collect();
            let [name, purpose, layer, kind] = fields.as_slice() else {
                return Err(invalid());
            };
            let number = |s: &str| {
                if !s.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(invalid());
                }
                s.parse::<u16>().map_err(|_| invalid())
            };
            map.entry([number(layer)?, number(kind)?])
                .or_default()
                .insert((*name, *purpose));
            rows += 1;
        }
        if map.is_empty() {
            return Err("Layer map contains no data rows".into());
        }

        Ok(Self {
            rows,
            bindings: map,
        })
    }

    pub fn unique_pairs(&self) -> usize {
        self.bindings.len()
    }

    /// Same name with multiple purposes is safe to display. A name conflict is not.
    pub fn labels(&self) -> BTreeMap<(u16, u16), String> {
        self.bindings
            .iter()
            .filter_map(|(&[layer, kind], entries)| {
                let name = entries.first()?.0;
                (!name.chars().any(char::is_control) && entries.iter().all(|row| row.0 == name))
                    .then(|| ((layer, kind), name.to_owned()))
            })
            .collect()
    }

    pub fn coverage(&self, doc: &Document) -> Coverage {
        let used = used_pairs(doc);
        let mut missing = Vec::new();
        let mut ambiguous = 0usize;
        for pair in &used {
            match self.bindings.get(pair) {
                None => missing.push(*pair),
                Some(bindings) if bindings.len() > 1 => ambiguous += 1,
                Some(_) => {}
            }
        }

        Coverage {
            used: used.len(),
            missing,
            ambiguous,
        }
    }
}
