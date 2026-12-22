use sf_core::{CellId, Point, Rect};
use sf_gds::{Error, decode};

const GDS: &[u8] = include_bytes!("../../../examples/pair.gds");

#[test]
fn reads_forward_references_units_and_layers() {
    let doc = decode(GDS).unwrap();
    assert_eq!(doc.name(), "SF_DEMO");
    assert!((doc.dbu_m() - 1e-9).abs() < 1e-22);
    assert_eq!(doc.layout().cells.len(), 2);
    let top = CellId("TOP".into());
    let pad = CellId("PAD".into());
    assert!(doc.summaries()[&top].top);
    assert!(!doc.summaries()[&pad].top);
    assert_eq!(doc.summaries()[&top].occurrences, 3);
    assert_eq!(
        doc.summaries()[&top].bbox,
        Some(Rect {
            min: Point { x: -2000, y: 0 },
            max: Point { x: 3200, y: 800 }
        })
    );
    let bridge = &doc.layout().cells[&top].shapes[0];
    assert_eq!((bridge.layer, bridge.datatype), (2, 7));
    assert_eq!(doc.layout().cells[&top].instances[0].target, pad);
}

#[test]
fn preserves_snapshot_and_stabilizes_after_one_export() {
    let doc = decode(GDS).unwrap();
    let bytes = doc.encode();
    let copy = decode(&bytes).unwrap();
    assert_eq!(doc, copy);
    assert_eq!(bytes, copy.encode());
    assert_ne!(
        bytes, GDS,
        "fixture is intentionally out of alphabetical order"
    );
}

#[test]
fn rejects_every_truncated_prefix_and_trailing_bytes() {
    for i in 0..GDS.len() {
        assert!(decode(&GDS[..i]).is_err(), "prefix {i}");
    }
    assert!(decode(&[GDS, &[0, 0]].concat()).is_err());
}

fn offset(data: &[u8], marker: &[u8]) -> usize {
    data.windows(marker.len())
        .position(|raw| raw == marker)
        .unwrap()
}

#[test]
fn rejects_unknown_records_and_accepts_slanted_boundaries() {
    let mut data = GDS.to_vec();
    let start = offset(GDS, &[0, 4, 8, 0]);
    data[start + 2] = 0x15; // NODE
    assert!(matches!(decode(&data),Err(Error::Unsupported(pos,_)) if pos==start));
    let mut data = GDS.to_vec();
    let xy = offset(GDS, &[0, 44, 16, 3]);
    data[xy + 4 + 8 + 7] ^= 1; // a single slanted edge
    let doc = decode(&data).unwrap();
    assert_eq!(doc.layout().cells[&CellId("TOP".into())].polygons.len(), 1);
    assert_eq!(doc, decode(&doc.encode()).unwrap());
}

#[test]
fn rejects_bad_lengths_units_and_unclosed_geometry() {
    for length in [0, 2, 5, 8, u16::MAX] {
        let mut data = GDS.to_vec();
        data[..2].copy_from_slice(&length.to_be_bytes());
        assert!(decode(&data).is_err());
    }
    let mut data = GDS.to_vec();
    let units = offset(GDS, &[0, 20, 3, 5]);
    data[units + 4..units + 12].fill(0);
    assert!(matches!(decode(&data), Err(Error::Invalid(..))));
    let mut data = GDS.to_vec();
    let xy = offset(GDS, &[0, 44, 16, 3]);
    data[xy + 43] ^= 1;
    assert!(matches!(decode(&data), Err(Error::Invalid(..))));
}

#[test]
fn rejects_duplicate_cell_and_unresolved_reference() {
    let mut data = GDS.to_vec();
    let pad = offset(GDS, &[0, 8, 6, 6, b'P', b'A', b'D']);
    data[pad + 4..pad + 7].copy_from_slice(b"TOP");
    assert!(matches!(decode(&data), Err(Error::Invalid(..))));
    data[pad + 4..pad + 7].copy_from_slice(b"NEW");
    assert!(matches!(
        decode(&data),
        Err(Error::Hierarchy(sf_core::Error::MissingCell(_)))
    ));
}
