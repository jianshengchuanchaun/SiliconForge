//! A repair is allowed only if a single, unambiguous edit restores the entire
//! trusted snapshot. Marker coordinates must already be in the selected cell's DBU.
use serde_json::{Value, json};
use sf_core::{CellId, Shape};
use sf_gds::{Document, Edit, Editor, Element, decode, save_copy};
use std::path::Path;

/// `long` has exactly one more rectangle than `short`. Preserve stream order:
/// a set comparison would hide duplicates, reordering and property index changes.
fn unique_delta(long: &[Shape], short: &[Shape]) -> Result<usize, String> {
    let index = long.iter().zip(short).take_while(|(a, b)| a == b).count();
    if long[index + 1..] != short[index..] || short.contains(&long[index]) {
        return Err("The rectangle difference is not unique".into());
    }
    Ok(index)
}

fn overlaps([x0, y0, x1, y1]: [i64; 4], [a, b, c, d]: [i64; 4]) -> bool {
    // Area markers need interior overlap. An edge marker can identify a
    // boundary segment, but a single point or a corner touch cannot.
    let dx = a.max(x0) < c.min(x1);
    let dy = b.max(y0) < d.min(y1);
    match (a == c, b == d) {
        (true, false) => dy && (x0..=x1).contains(&a),
        (false, true) => dx && (y0..=y1).contains(&b),
        _ => dx && dy,
    }
}

pub(super) fn propose(
    input: &Document,
    reference: &Document,
    cell: &str,
    allowed: &[[u16; 2]],
    markers: &[[i64; 4]],
    lvs_mismatch: bool,
    output: &Path,
) -> Result<Value, String> {
    let id = CellId(cell.to_owned());
    let actual = &input
        .layout()
        .cells
        .get(&id)
        .ok_or("Unknown input cell")?
        .shapes;
    let target = &reference
        .layout()
        .cells
        .get(&id)
        .ok_or("Unknown reference cell")?
        .shapes;
    if actual.len().abs_diff(target.len()) != 1 {
        return Err("Expected exactly one extra or missing rectangle".into());
    }
    let remove = actual.len() > target.len();
    let (long, short, source) = if remove {
        (actual, target, input)
    } else {
        (target, actual, reference)
    };
    let index = unique_delta(long, short)?;
    let element = Element::Rectangle(index);
    if !source.properties(&id, element).is_empty() {
        return Err("Refusing to edit a rectangle with properties".into());
    }
    let Shape {
        layer,
        datatype,
        rect,
    } = long[index];
    if !allowed.contains(&[layer, datatype]) {
        return Err("The changed layer and datatype are not authorized for repair".into());
    }
    let bbox = [rect.min.x, rect.min.y, rect.max.x, rect.max.y];
    let mut hits = vec![];
    for (i, &marker) in markers.iter().enumerate() {
        if marker[0] > marker[2] || marker[1] > marker[3] {
            return Err("Invalid DRC marker bounds".into());
        }
        if overlaps(bbox, marker) {
            hits.push(i);
        }
    }
    if hits.is_empty() && (!markers.is_empty() || !lvs_mismatch) {
        return Err("Need an overlapping DRC marker, or an LVS-only change".into());
    }
    let (action, edit) = if remove {
        ("delete_extra_box", Edit::Delete(element))
    } else {
        (
            "restore_missing_box",
            Edit::Box {
                layer,
                datatype,
                rect,
            },
        )
    };
    let snapshot = decode(&input.encode()).map_err(|_| "Cannot reconstruct input")?;
    if &snapshot != input {
        return Err("Input does not survive a GDS round trip".into());
    }
    let mut editor = Editor::new(snapshot);
    editor.apply(&id, edit)?;
    // Document equality includes every cell, unit encoding, stream attributes,
    // properties and section dates. Editorial changes or reordered objects fail.
    if editor.document() != reference {
        return Err("The proposed edit does not restore the full reference snapshot".into());
    }
    let bytes = save_copy(editor.document(), output)
        .map_err(|_| "A new writable output file is required")?;
    Ok(json!({
        "action":action,"cell":cell,"layer":[layer,datatype],"bbox_dbu":bbox,
        "evidence":{"drc_marker_indices":hits,"lvs_mismatch":lvs_mismatch},
        "reference_equal":true,"bytes_written":bytes,
        "requires_reverification":true,"release_allowed":false
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sf_core::{Point, Rect};
    use std::{env, fs, path::PathBuf};

    const LAYERS: &[[u16; 2]] = &[[12, 3]];
    fn path(name: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        env::temp_dir().join(format!(
            "sf-repair-{}-{nonce}-{name}.gds",
            std::process::id()
        ))
    }
    fn sample() -> Document {
        decode(include_bytes!("../../../examples/tagged.gds")).unwrap()
    }
    fn add(doc: &Document) -> Document {
        let mut e = Editor::new(decode(&doc.encode()).unwrap());
        e.apply(
            &CellId("MARK".into()),
            Edit::Box {
                layer: 12,
                datatype: 3,
                rect: Rect {
                    min: Point { x: -8, y: 5 },
                    max: Point { x: 25, y: 7 },
                },
            },
        )
        .unwrap();
        e.into_document()
    }

    #[test]
    fn marker_deletion_restores_reference_without_overwrite() {
        let good = sample();
        let bad = add(&good);
        let out = path("remove");
        let markers = [[25, 7, 30, 16], [-1, 4, 6, 9]];
        let result = propose(&bad, &good, "MARK", LAYERS, &markers, false, &out).unwrap();
        assert_eq!(result["action"], "delete_extra_box");
        assert_eq!(result["bbox_dbu"], json!([-8, 5, 25, 7]));
        assert_eq!(result["evidence"]["drc_marker_indices"], json!([1]));
        assert_eq!(result["release_allowed"], false);
        assert!(propose(&bad, &good, "MARK", LAYERS, &markers, false, &out).is_err());
        assert_eq!(decode(&fs::read(&out).unwrap()).unwrap(), good);
        fs::remove_file(out).unwrap();
    }

    #[test]
    fn explicit_lvs_mismatch_restores_missing_box() {
        let bad = sample();
        let good = add(&bad);
        let out = path("restore");
        let r = propose(&bad, &good, "MARK", LAYERS, &[], true, &out).unwrap();
        assert_eq!(r["action"], "restore_missing_box");
        assert_eq!(r["requires_reverification"], true);
        assert_eq!(decode(&fs::read(&out).unwrap()).unwrap(), good);
        fs::remove_file(out).unwrap();
    }

    #[test]
    fn no_unrelated_ambiguous_or_unauthorized_changes() {
        let good = sample();
        let bad = add(&good);
        let out = path("refuse");
        assert!(propose(&bad, &good, "MARK", LAYERS, &[], false, &out).is_err());
        for marker in [
            [25, 7, 30, 16],
            [3, 5, 4, 4],
            [0, 6, 0, 6],
            [30, 5, 32, 7],
            [25, 5, 29, 7],
        ] {
            for mismatch in [true, false] {
                assert!(propose(&bad, &good, "MARK", LAYERS, &[marker], mismatch, &out).is_err());
            }
        }
        assert!(propose(&bad, &good, "MARK", &[[12, 2]], &[], true, &out).is_err());
        assert!(propose(&bad, &good, "PINS", LAYERS, &[], true, &out).is_err());
        assert!(propose(&good, &good, "MARK", LAYERS, &[], true, &out).is_err());
        assert!(propose(&add(&bad), &bad, "MARK", LAYERS, &[], true, &out).is_err());
        assert!(propose(&add(&bad), &good, "MARK", LAYERS, &[], true, &out).is_err());
        // Geometrically equal but a different stream revision is not a match.
        let mut bytes = good.encode();
        bytes[4..6].copy_from_slice(&5_u16.to_be_bytes());
        let legacy = decode(&bytes).unwrap();
        assert!(propose(&bad, &legacy, "MARK", LAYERS, &[], true, &out).is_err());
        // Deleting a tagged shape would discard its properties even when
        // the reference could otherwise be restored exactly.
        let id = CellId("MARK".into());
        let tagged = Element::Rectangle(0);
        assert!(!good.properties(&id, tagged).is_empty());
        let shape = &good.layout().cells[&id].shapes[0];
        let allowed = [[shape.layer, shape.datatype]];
        let mut reduced = Editor::new(sample());
        reduced.apply(&id, Edit::Delete(tagged)).unwrap();
        assert!(propose(&good, reduced.document(), "MARK", &allowed, &[], true, &out).is_err());
        let mut edited = Editor::new(bad);
        edited
            .apply(&CellId("PINS".into()), Edit::Delete(Element::Instance(0)))
            .unwrap();
        assert!(propose(edited.document(), &good, "MARK", LAYERS, &[], true, &out).is_err());
        assert!(!out.exists());
    }
}
