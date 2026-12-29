use super::*;
use sf_agent::layout_diff::{Design, Kind, Mark};

fn fixture() -> View {
    let design = |s: &str| Design {
        head: s.repeat(64),
        checked_sha256: s.repeat(64),
        layout_sha256: s.repeat(64),
        die: [0, 0, 1600, 1000],
        instances: 2,
        routes: 2,
        active_area_dbu2: 5000,
    };
    let mut changes = vec![];
    for (name, y) in [("alpha", 100), ("data", 400)] {
        let mark = |x| Mark {
            kind: Kind::Trunk,
            layer: Some([4, 0]),
            rect: [125, y, x, y + 50],
        };
        changes.push(Change {
            id: format!("net:{name}"),
            removed: vec![mark(850)],
            added: vec![mark(1250)],
            common: vec![],
            placement: None,
            active_swap: false,
            trunk_delta_dbu: 400,
        });
    }
    View::new(Diff {
        top: "toy".into(),
        dbu_per_micron: 1000,
        base: design("a"),
        candidate: design("b"),
        changes,
        changed_nets: 2,
        changed_active: 0,
        active_swaps: 0,
        active_sites: vec![],
        candidate_active_sites: vec![],
        added: 2,
        removed: 2,
    })
}
#[test]
fn selection_uses_unfiltered_indices_and_fit_covers_both_versions() {
    let mut v = fixture();
    v.query = "DATA".into();
    v.filter();
    assert_eq!(v.index, [1]);
    v.select(v.index[0], true);
    assert_eq!(v.fit, Some([125, 400, 1250, 450]));
    v.select(0, false);
    assert_eq!(v.index, [0, 1]);
    assert_eq!(v.selected, Some(0));
    v.fit_all();
    assert!(v.selected.is_none());
    assert_eq!(v.fit, Some(v.data.base.die));
}

#[test]
fn switch_group_filter_swaps_and_fit_changed_die() {
    let mut v = fixture();
    let data = &mut v.data;
    data.candidate.die[3] += 8;
    data.active_swaps = 1;
    data.changed_active = 2;
    for (id, swapped) in [
        ("inst:old", false),
        ("inst:changed", true),
        ("site:20,40", false),
    ] {
        data.changes.push(Change {
            id: id.into(),
            removed: vec![],
            added: vec![Mark {
                kind: Kind::Cell,
                layer: None,
                rect: [20, 40, 50, 60],
            }],
            common: vec![],
            placement: Some("old → new".into()),
            active_swap: swapped,
            trunk_delta_dbu: 0,
        });
    }
    v.group = Group::Cell;
    v.filter();
    assert_eq!(v.index, [2, 3]);
    v.select(2, true);
    v.swaps = true;
    v.filter();
    assert!(v.selected.is_none());
    assert_eq!(v.index, [3]);
    assert_eq!(v.fit, Some([0, 0, 1600, 1008]));
    v.select(4, false);
    assert!(v.group == Group::Site && !v.swaps);
    assert_eq!(v.index, [4]);
    assert_eq!(v.scroll_to, Some(0));
}

#[test]
fn dialog_renders_both_palettes_and_compact_workspace() {
    let ctx = Context::default();
    for (width, dark) in [(1240., false), (680., true)] {
        let mut d = Dialog {
            open: true,
            candidate: "C".into(),
            view: Some(fixture()),
            ..Dialog::default()
        };
        ctx.set_visuals(if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        });
        for _ in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(width, 680.),
                )),
                ..Default::default()
            };
            let out = ctx.run(raw, |ctx| d.show(ctx));
            assert!(!out.shapes.is_empty());
        }
        assert!(d.view.unwrap().camera.zoom.is_finite());
    }
}
