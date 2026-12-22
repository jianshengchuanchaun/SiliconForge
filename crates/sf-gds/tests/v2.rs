use sf_core::{CellId, Point, Rect};
use sf_gds::{Error, decode};

const MATRIX: &[u8] = include_bytes!("../../../examples/matrix.gds");
const ANGLES: &[u8] = include_bytes!("../../../examples/angles.gds");

fn id(s: &str) -> CellId {
    CellId(s.into())
}
fn p(x: i64, y: i64) -> Point {
    Point { x, y }
}

/// Locate real record boundaries, never byte patterns inside payloads.
fn record(data: &[u8], tag: u16, mut which: usize) -> usize {
    let mut pos = 0;
    while pos < data.len() {
        let n = u16::from_be_bytes(data[pos..pos + 2].try_into().unwrap()) as usize;
        if data[pos + 2..pos + 4] == tag.to_be_bytes() {
            if which == 0 {
                return pos;
            }
            which -= 1;
        }
        pos += n;
    }
    panic!("missing record {tag:x}")
}

fn changed(data: &[u8], tag: u16, which: usize, bytes: &[u8]) -> Vec<u8> {
    let mut v = data.to_vec();
    let pos = record(data, tag, which) + 4;
    v[pos..pos + bytes.len()].copy_from_slice(bytes);
    v
}

#[test]
fn preserves_mixed_hierarchy_and_stable_second_encoding() {
    for bytes in [MATRIX, ANGLES] {
        let src = decode(bytes).unwrap();
        let encoded = src.encode();
        let copy = decode(&encoded).unwrap();
        assert_eq!(src, copy);
        assert_eq!(copy.encode(), encoded);
        for end in 0..bytes.len() {
            assert!(decode(&bytes[..end]).is_err(), "truncated prefix {end}");
        }
    }
}

#[test]
fn concave_ring_and_triangle_retain_vertices() {
    let doc = decode(MATRIX).unwrap();
    let cell = &doc.layout().cells[&id("TILE")];
    assert_eq!(cell.shapes.len(), 1);
    assert_eq!(cell.polygons.len(), 2);
    assert_eq!(
        cell.polygons[0].vertices,
        vec![
            p(-50, -30),
            p(-50, 230),
            p(130, 230),
            p(130, 90),
            p(320, 90),
            p(360, -30)
        ]
    );
    assert_eq!(cell.polygons[1].twice_signed_area().unwrap(), -3250);
    assert_eq!(
        cell.polygons[0].bounds().unwrap(),
        Rect {
            min: p(-50, -30),
            max: p(360, 230)
        }
    );
}

#[test]
fn all_four_path_styles_and_extensions() {
    let doc = decode(MATRIX).unwrap();
    let paths = &doc.layout().cells[&id("TILE")].paths;
    let styles: Vec<_> = paths
        .iter()
        .map(|s| (s.path_type.unwrap(), s.width.unwrap()))
        .collect();
    assert_eq!(styles, [(0, 40), (1, 30), (2, 60), (4, 24)]);
    assert_eq!(paths[3].extensions, Some((18, 32)));
    for (path, (min, max)) in paths.iter().zip([
        (p(-90, -20), p(80, 300)),
        (p(55, 95), p(215, 125)),
        (p(190, 100), p(440, 160)),
        (p(-58, -82), p(332, -58)),
    ]) {
        assert_eq!(path.bounds().unwrap(), (Rect { min, max }, false));
    }
}

#[test]
fn omitted_and_negative_path_width_are_distinct() {
    let mut data = changed(MATRIX, 0x0f03, 0, &(-45_i32).to_be_bytes());
    let at = record(&data, 0x0f03, 1);
    data.drain(at..at + 8);
    let doc = decode(&data).unwrap();
    let paths = &doc.layout().cells[&id("TILE")].paths;
    assert_eq!(paths[0].width, Some(-45));
    assert_eq!(paths[1].width, None);
    assert_eq!(decode(&doc.encode()).unwrap(), doc);
}

#[test]
fn text_roundtrips_presentation_style_odd_bytes_and_transform() {
    let mut data = changed(MATRIX, 0x1701, 0, &[0, 0x29]);
    let at = record(&data, 0x1a01, 0);
    data.splice(at..at, [0, 6, 0x21, 2, 0, 2, 0, 8, 0x0f, 3, 0, 0, 0, 42]);
    let doc = decode(&data).unwrap();
    let t = &doc.layout().cells[&id("TILE")].texts[0];
    assert_eq!(t.string, "PIN_A");
    assert_eq!((t.layer, t.text_type, t.origin), (12, 5, p(75, 230)));
    assert_eq!(
        (t.presentation, t.path_type, t.width),
        (Some(41), Some(2), Some(42))
    );
    let tr = t.transform.unwrap();
    assert!(tr.reflected);
    assert_eq!(tr.degrees(), 90.0);
    assert!((tr.scale() - 0.15).abs() < 1e-15);
    assert_eq!(decode(&doc.encode()).unwrap(), doc);
}

#[test]
fn eight_orientations_and_nested_skew_arrays() {
    let doc = decode(MATRIX).unwrap();
    let block = &doc.layout().cells[&id("BLOCK")];
    assert_eq!(block.instances.len(), 8);
    for (index, i) in block.instances.iter().enumerate() {
        let transform = i.transform.unwrap_or_default();
        assert_eq!(transform.reflected, index >= 4);
        assert_eq!(transform.degrees(), (90 * (index % 4)) as f64);
    }
    let chip = &doc.layout().cells[&id("CHIP")];
    assert_eq!(chip.instances.len(), 2);
    let arr = chip.instances[1].array.unwrap();
    assert_eq!((arr.columns, arr.rows), (3, 2));
    assert_eq!(
        (arr.column_end, arr.row_end),
        (p(-2140, 4800), p(-4300, 1300))
    );
    let s = doc.summaries()[&id("CHIP")];
    assert_eq!(
        (
            s.occurrences,
            s.polygon_occurrences,
            s.path_occurrences,
            s.text_occurrences
        ),
        (54, 108, 216, 55)
    );
    assert_eq!(
        s.bbox,
        Some(Rect {
            min: p(-3482, -500),
            max: p(6590, 14100)
        })
    );
    assert!(!s.bbox_estimated);
}

#[test]
fn arbitrary_rotation_magnification_and_mirrored_array() {
    let doc = decode(ANGLES).unwrap();
    let refs = &doc.layout().cells[&id("ANGLES")].instances;
    let tr = refs[0].transform.unwrap();
    assert_eq!(tr.degrees(), 45.0);
    assert!(tr.reflected);
    let tr = refs[1].transform.unwrap();
    assert!((tr.degrees() + 30.0).abs() < 1e-12);
    assert_eq!(tr.scale(), 1.5);
    assert_eq!(refs[2].multiplicity(), 6);
    let s = doc.summaries()[&id("ANGLES")];
    assert!(s.bbox_estimated);
    assert_eq!(
        (
            s.polygon_occurrences,
            s.path_occurrences,
            s.text_occurrences
        ),
        (8, 8, 8)
    );
    assert_eq!(
        s.bbox,
        Some(Rect {
            min: p(-3400, -1820),
            max: p(2820, 1600)
        })
    );
}

#[test]
fn fractional_pitch_is_preserved_and_explicitly_estimated() {
    let mut data = MATRIX.to_vec();
    let col = record(&data, 0x1302, 0);
    let start = col + 8 + 4 + 8;
    data[start..start + 4].copy_from_slice(&751i32.to_be_bytes());
    let doc = decode(&data).unwrap();
    assert!(doc.summaries()[&id("CHIP")].bbox_estimated);
    assert_eq!(decode(&doc.encode()).unwrap(), doc);
}

#[test]
fn rejects_malformed_v2_records_before_export() {
    let mut open = MATRIX.to_vec();
    let start = record(MATRIX, 0x1003, 0);
    open[start + 4] ^= 1;
    let mut short_path = MATRIX.to_vec();
    let start = record(MATRIX, 0x1003, 4);
    short_path[start + 1] = 12;
    let mut bad_array = MATRIX.to_vec();
    let first = record(MATRIX, 0x1302, 0);
    bad_array[first + 8 + 1] = 12;
    for input in [
        open,
        short_path,
        bad_array,
        changed(MATRIX, 0x1302, 0, &[0, 0]),
        changed(MATRIX, 0x1302, 0, &[0, 1, 0xff, 0xff]),
        changed(MATRIX, 0x1b05, 0, &[0; 8]),
        changed(MATRIX, 0x1c05, 0, &[0x42, 0]),
        changed(MATRIX, 0x1701, 0, &[0, 3]),
        changed(MATRIX, 0x1906, 0, b"X\0Y"),
        changed(MATRIX, 0x1003, 1, &[0; 32]),
    ] {
        assert!(matches!(decode(&input), Err(Error::Invalid(..))));
    }
    let mut missing = MATRIX.to_vec();
    let at = record(MATRIX, 0x3103, 0);
    missing.drain(at..at + 8);
    assert!(matches!(decode(&missing), Err(Error::Invalid(..))));
    for input in [
        changed(MATRIX, 0x1a01, 0, &[0, 2]),
        changed(MATRIX, 0x2102, 0, &[0, 3]),
        changed(MATRIX, 0x1906, 0, &[0xff]),
    ] {
        assert!(matches!(decode(&input), Err(Error::Unsupported(..))));
    }
}

#[test]
fn keeps_properties_attached_when_element_order_changes() {
    use sf_gds::Element::*;
    let bytes = include_bytes!("../../../examples/tagged.gds");
    let doc = decode(bytes).unwrap();
    let copy = decode(&doc.encode()).unwrap();
    assert_eq!(doc, copy);
    let mark = id("MARK");
    assert_eq!(
        copy.properties(&mark, Rectangle(0)),
        &[(1, "BOX".into()), (2, "corner".into())]
    );
    for (element, attr, value) in [
        (Polygon(0), 3, "TRI"),
        (Path(0), 4, "wire"),
        (Text(0), 5, "label"),
    ] {
        assert_eq!(copy.properties(&mark, element), &[(attr, value.into())]);
    }
    assert_eq!(
        copy.properties(&id("PINS"), Instance(0)),
        &[(6, "single".into())]
    );
    assert_eq!(
        copy.properties(&id("PINS"), Instance(1)),
        &[(7, "strip".into())]
    );
    let mut malformed = bytes.to_vec();
    let at = record(bytes, 0x2c06, 0);
    malformed.drain(at..at + 8);
    assert!(matches!(decode(&malformed), Err(Error::Invalid(..))));
}

#[test]
fn large_array_count_is_checked_without_flattening() {
    let bytes = include_bytes!("../../../examples/tagged.gds");
    let data = changed(bytes, 0x1302, 0, &[0x7f, 0xff, 0x7f, 0xff]);
    let doc = decode(&data).unwrap();
    let top = id("PINS");
    assert_eq!(doc.layout().cells[&top].instances.len(), 2);
    assert_eq!(
        doc.summaries()[&top].polygon_occurrences,
        1 + 32767_u64.pow(2)
    );
    assert_eq!(doc, decode(&doc.encode()).unwrap());
}
