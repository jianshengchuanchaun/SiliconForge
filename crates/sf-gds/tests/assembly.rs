use sf_core::{CellId, Point, Rect};
use sf_gds::{Assembly, Editor, Element, Placed, StreamBox, StreamLabel, assemble, decode};

const PAIR: &[u8] = include_bytes!("../../../examples/pair.gds");

fn id(name: &str) -> CellId {
    CellId(name.to_owned())
}

fn pad(name: &str, x: i64, y: i64, orient: &str) -> Placed {
    Placed {
        name: name.into(),
        master: "PAD".into(),
        x,
        y,
        width: 1200,
        height: 800,
        orient: orient.into(),
    }
}

fn spec() -> Assembly {
    Assembly {
        top: "ROUTED".into(),
        dbu_per_micron: 1000,
        die: [0, 0, 2600, 1800],
        instances: vec![pad("u0", 100, 100, "N")],
        boxes: vec![StreamBox {
            layer: 15,
            datatype: 7,
            rect: [0, 1700, 2600, 1800],
        }],
        labels: vec![StreamLabel {
            layer: 15,
            texttype: 3,
            x: 2600,
            y: 1800,
            text: "Q[0]".into(),
        }],
    }
}

#[test]
fn routes_and_edge_pins_roundtrip_with_abutting_and_mirrored_sites() {
    let mut s = spec();
    s.instances.push(pad("u1", 1300, 100, "N"));
    s.instances.push(pad("u2", 100, 900, "FS"));
    let routed = assemble(decode(PAIR).unwrap(), s).unwrap();
    let reread = decode(&routed.encode()).unwrap();
    assert_eq!(reread, routed);
    let cells = &reread.layout().cells;
    assert_eq!(cells.len(), 2);
    assert!(!cells.contains_key(&id("TOP")));
    assert_eq!(
        cells[&id("PAD")],
        decode(PAIR).unwrap().layout().cells[&id("PAD")]
    );
    let top = id("ROUTED");
    assert!(reread.summaries()[&top].top);
    assert!(!reread.summaries()[&id("PAD")].top);
    let cell = &cells[&top];
    assert_eq!(cell.instances.len(), 3);
    for (i, (x, y, reflected)) in [(100, 100, false), (1300, 100, false), (100, 1700, true)]
        .into_iter()
        .enumerate()
    {
        let inst = &cell.instances[i];
        assert_eq!(inst.target, id("PAD"));
        assert_eq!(inst.origin, Point { x, y });
        assert_eq!(inst.transform.unwrap_or_default().reflected, reflected);
        assert_eq!(
            reread.properties(&top, Element::Instance(i)),
            &[(61, format!("u{i}"))]
        );
    }
    assert_eq!(cell.shapes.len(), 1);
    let wire = &cell.shapes[0];
    assert_eq!((wire.layer, wire.datatype), (15, 7));
    assert_eq!(
        wire.rect,
        Rect {
            min: Point { x: 0, y: 1700 },
            max: Point { x: 2600, y: 1800 }
        }
    );
    assert_eq!(cell.texts.len(), 1);
    let pin = &cell.texts[0];
    assert_eq!((pin.layer, pin.text_type), (15, 3));
    assert_eq!(pin.string, "Q[0]");
    assert_eq!(pin.origin, wire.rect.max);
}

#[test]
fn retains_referenced_arrays_and_all_original_element_properties() {
    let data = include_bytes!("../../../examples/tagged.gds");
    let original = decode(data).unwrap();
    let mut s = spec();
    s.instances[0].master = "PINS".into();
    s.instances[0].orient = "FS".into();
    let doc = assemble(decode(data).unwrap(), s).unwrap();
    assert_eq!(doc.layout().cells.len(), 3);
    for cell in [id("MARK"), id("PINS")] {
        assert_eq!(doc.layout().cells[&cell], original.layout().cells[&cell]);
        assert!(!doc.summaries()[&cell].top);
    }
    assert!(doc.layout().cells[&id("PINS")].instances[1].array.is_some());
    for (cell, el) in [
        ("PINS", Element::Instance(0)),
        ("PINS", Element::Instance(1)),
        ("MARK", Element::Rectangle(0)),
        ("MARK", Element::Path(0)),
        ("MARK", Element::Polygon(0)),
        ("MARK", Element::Text(0)),
    ] {
        let prev = original.properties(&id(cell), el);
        assert!(!prev.is_empty());
        assert_eq!(doc.properties(&id(cell), el), prev);
    }
}

#[test]
fn preserves_legacy_header_and_handles_a_new_exact_block_boundary() {
    let mut data = PAIR.to_vec();
    data[4..6].copy_from_slice(&5_u16.to_be_bytes());
    let plain = assemble(decode(&data).unwrap(), spec()).unwrap();
    data.resize(data.len().next_multiple_of(2048), 0);
    let padded = assemble(decode(&data).unwrap(), spec()).unwrap();
    assert_eq!(padded.stream_version(), 5);
    assert!(padded.block_padded());
    assert_eq!(padded.encode().len(), 2048);
    let mut s = spec();
    let fill = 2048 - plain.encode().len();
    s.labels[0].text.push_str(&"x".repeat(fill));
    let aligned = assemble(decode(&data).unwrap(), s).unwrap();
    assert_eq!(aligned.encode().len(), 2048);
    assert!(!aligned.block_padded());
    assert_eq!(aligned, decode(&aligned.encode()).unwrap());
}

fn rejects(reason: &str, update: impl FnOnce(&mut Assembly)) {
    let mut s = spec();
    update(&mut s);
    let err = assemble(decode(PAIR).unwrap(), s).unwrap_err();
    assert!(err.contains(reason), "expected {reason}, got {err}");
}

#[test]
fn rejects_mismatched_grids_missing_masters_and_ambiguous_names() {
    for dbu in [-1, 0, 999, 1001, i64::MAX] {
        rejects("DBU mismatch", |s| s.dbu_per_micron = dbu);
    }
    rejects("already exists", |s| s.top = "TOP".into());
    rejects("Invalid top", |s| s.top = "bad\0id".into());
    rejects("Missing physical instances", |s| s.instances.clear());
    rejects("Missing GDS master", |s| {
        s.instances[0].master = "unknown".into()
    });
    rejects("duplicate instance", |s| {
        s.instances.push(pad("u0", 1300, 100, "N"))
    });
    rejects("Invalid or duplicate", |s| s.instances[0].name = " ".into());
    rejects("Invalid text", |s| s.labels[0].text = "x".repeat(65531));
    rejects("Unsupported orientation", |s| {
        s.instances[0].orient = "S".into()
    });
    let mut s = spec();
    s.instances[0].master = "TOP".into();
    let err = assemble(Editor::blank().into_document(), s).unwrap_err();
    assert!(err.contains("no physical geometry"));
    let mut s = spec();
    s.instances[0].master = "ANGLES".into();
    let doc = decode(include_bytes!("../../../examples/angles.gds")).unwrap();
    assert!(assemble(doc, s).unwrap_err().contains("estimated bounds"));
}

#[test]
fn checks_geometry_and_placement_before_streaming() {
    rejects("outside die", |s| s.boxes[0].rect[0] -= 1);
    rejects("outside die", |s| s.labels[0].x += 1);
    rejects("outside die", |s| s.instances[0].x = -1);
    rejects("geometry outside die", |s| {
        // The abstract site fits, but the real referenced geometry does not.
        s.instances[0].width = 100;
        s.instances[0].x = 2500;
    });
    rejects("Overlapping", |s| {
        s.instances.push(pad("u1", 1299, 899, "FS"))
    });
    rejects("Inconsistent site sizes", |s| {
        let mut other = pad("u1", 1300, 100, "N");
        other.height += 1;
        s.instances.push(other);
    });
    rejects("Non-positive", |s| s.boxes[0].rect[1] = 1800);
    rejects("Non-positive", |s| s.instances[0].height = 0);
    rejects("Non-positive", |s| s.die[2] = -1);
    rejects("overflow", |s| s.instances[0].y = i64::MAX);
    rejects("32-bit", |s| s.die[0] = i64::from(i32::MIN) - 1);
    rejects("32-bit", |s| s.boxes[0].rect[2] = i64::from(i32::MAX) + 1);
}
