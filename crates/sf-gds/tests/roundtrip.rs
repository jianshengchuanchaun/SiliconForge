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

fn legacy_pair() -> Vec<u8> {
    let mut data = GDS.to_vec();
    data[4..6].copy_from_slice(&5_u16.to_be_bytes());
    data
}

#[test]
fn preserves_legacy_header_and_optional_final_block_fill() {
    let mut data = legacy_pair();
    let plain = decode(&data).unwrap();
    assert_eq!(plain.stream_version(), 5);
    assert!(!plain.block_padded());
    assert_eq!(plain.encode().len(), GDS.len());
    assert_eq!(decode(&plain.encode()).unwrap(), plain);

    data.resize(data.len().next_multiple_of(2048), 0);
    let padded = decode(&data).unwrap();
    assert!(padded.block_padded());
    assert_eq!(padded.layout(), plain.layout());
    let bytes = padded.encode();
    assert_eq!(&bytes[4..6], &5_u16.to_be_bytes());
    assert_eq!(&bytes[GDS.len()..], &data[GDS.len()..]);
    assert_eq!(decode(&bytes).unwrap(), padded);
}

#[test]
fn legacy_alignment_tracks_edits_and_undo() {
    let mut data = legacy_pair();
    data.resize(data.len().next_multiple_of(2048), 0);
    let mut editor = sf_gds::Editor::new(decode(&data).unwrap());
    let before = editor.document().encode();
    editor
        .apply(
            &CellId("TOP".into()),
            sf_gds::Edit::Box {
                layer: 1,
                datatype: 0,
                rect: Rect {
                    min: Point { x: -5, y: 0 },
                    max: Point { x: 8, y: 2 },
                },
            },
        )
        .unwrap();
    let after = editor.document().encode();
    assert_ne!(before, after);
    assert!(after.len().is_multiple_of(2048));
    let edited = decode(&after).unwrap();
    assert_eq!(edited.stream_version(), 5);
    assert!(edited.block_padded());
    assert!(editor.undo());
    assert_eq!(editor.document().encode(), before);
}

#[test]
fn rejects_unknown_versions_and_nonconforming_padding() {
    let mut invalid = legacy_pair();
    invalid[4..6].copy_from_slice(&7_u16.to_be_bytes());
    assert!(matches!(decode(&invalid), Err(Error::Unsupported(0, _))));

    for mut data in [legacy_pair(), GDS.to_vec()] {
        data.resize(data.len().next_multiple_of(2048), 0);
        assert!(decode(&data[..data.len() - 2]).is_err());
        let mut extra_block = data.clone();
        extra_block.resize(data.len() + 2048, 0);
        assert!(decode(&extra_block).is_err());
        for pos in [GDS.len(), data.len() - 1] {
            data[pos] = 1;
            assert!(decode(&data).is_err());
            data[pos] = 0;
        }
        data[GDS.len()..GDS.len() + 4].copy_from_slice(&[0, 4, 4, 0]); // second ENDLIB
        assert!(decode(&data).is_err());
    }
}

#[test]
fn v600_round_trip_preserves_only_final_block_zero_fill() {
    let mut data = GDS.to_vec();
    data.resize(data.len().next_multiple_of(2048), 0);
    let doc = decode(&data).unwrap();
    assert_eq!(doc.stream_version(), 600);
    assert!(doc.block_padded());
    assert_eq!(doc.layout(), decode(GDS).unwrap().layout());
    let encoded = doc.encode();
    assert_eq!(encoded.len(), data.len());
    assert!(encoded[GDS.len()..].iter().all(|b| *b == 0));
    assert_eq!(decode(&encoded).unwrap(), doc);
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
