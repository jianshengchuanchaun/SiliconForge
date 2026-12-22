use sf_core::{CellId, Point, Rect};
use sf_gds::{Edit, Editor, Element, decode};

fn point(x: i64, y: i64) -> Point {
    Point { x, y }
}
fn top() -> CellId {
    CellId("TOP".into())
}
fn square() -> Edit {
    Edit::Box {
        layer: 42,
        datatype: 3,
        rect: Rect {
            min: point(10, 30),
            max: point(500, 800),
        },
    }
}
fn tagged() -> Editor {
    Editor::new(decode(include_bytes!("../../../examples/tagged.gds")).unwrap())
}

#[test]
fn blank_revision_roundtrip_history_and_branching() {
    let mut editor = Editor::blank();
    let initial = editor.document().encode();
    assert_eq!(decode(&initial).unwrap().dbu_m(), 1e-9);
    editor.apply(&top(), square()).unwrap();
    let edited = editor.document().encode();
    assert_eq!(editor.document().summaries()[&top()].occurrences, 1);
    assert!(editor.undo());
    assert_eq!(editor.document().encode(), initial);
    assert!(editor.redo());
    assert_eq!(editor.document().encode(), edited);
    assert!(editor.undo());
    editor.apply(&top(), square()).unwrap();
    assert!(!editor.redo());
}

#[test]
fn invalid_edits_leave_data_and_history_unchanged() {
    let mut e = Editor::blank();
    e.apply(&top(), square()).unwrap();
    let saved = e.document().encode();
    for cmd in [
        Edit::Delete(Element::Path(2)),
        Edit::Move {
            element: Element::Rectangle(0),
            delta: point(i32::MAX.into(), 0),
        },
        Edit::Box {
            layer: 0,
            datatype: 0,
            rect: Rect {
                min: point(0, 1),
                max: point(0, 2),
            },
        },
    ] {
        assert!(e.apply(&top(), cmd).is_err());
        assert_eq!(e.document().encode(), saved);
    }
    assert!(e.undo());
    assert!(!e.can_undo());
}

#[test]
fn array_moves_and_property_reindex_survive_export() {
    let mut e = tagged();
    let pins = CellId("PINS".into());
    e.apply(
        &pins,
        Edit::Move {
            element: Element::Instance(1),
            delta: point(10, -20),
        },
    )
    .unwrap();
    e.apply(&pins, Edit::Delete(Element::Instance(0))).unwrap();
    let copy = decode(&e.document().encode()).unwrap();
    let inst = &copy.layout().cells[&pins].instances[0];
    assert_eq!(inst.origin, point(10, -20));
    assert_eq!(inst.array.unwrap().column_end, point(1010, -20));
    assert_eq!(
        copy.properties(&pins, Element::Instance(0)),
        &[(7, "strip".into())]
    );
    assert_eq!(copy.summaries()[&pins].occurrences, 4);
}

#[test]
fn editing_master_updates_every_placement_and_remains_reversible() {
    let mut e = tagged();
    let initial = e.document().encode();
    let mark = CellId("MARK".into());
    let pins = CellId("PINS".into());
    for item in [
        Element::Polygon(0),
        Element::Path(0),
        Element::Text(0),
        Element::Rectangle(0),
    ] {
        e.apply(
            &mark,
            Edit::Move {
                element: item,
                delta: point(-500, 100),
            },
        )
        .unwrap();
        assert_ne!(e.document().encode(), initial);
        assert!(e.undo());
        assert_eq!(e.document().encode(), initial);
        e.apply(&mark, Edit::Delete(item)).unwrap();
        assert!(e.document().properties(&mark, item).is_empty());
        assert!(e.undo());
    }
    e.apply(&mark, square()).unwrap();
    assert_eq!(e.document().summaries()[&pins].occurrences, 10);
}
