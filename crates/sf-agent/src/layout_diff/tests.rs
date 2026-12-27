use super::*;

fn mark(width: i32, layer: u16) -> Mark {
    Mark {
        kind: Kind::Trunk,
        layer: Some([layer, 0]),
        rect: [0, 1, width, 3],
    }
}

#[test]
fn order_invariant_and_multiplicity_sensitive() {
    let a = mark(20, 1);
    let b = mark(30, 1);
    let c = mark(20, 2);
    assert!(route_change("n".into(), vec![a, b], vec![b, a]).is_none());
    let changed = route_change("n".into(), vec![a, a], vec![c, b, a]).unwrap();
    assert_eq!(changed.common, [a]);
    assert_eq!(changed.removed, [a]);
    assert_eq!(changed.added, [b, c]);
    assert_eq!(changed.trunk_delta_dbu, 30);
}

fn design() -> Snapshot {
    Snapshot {
        top: "test".into(),
        rtl_sha256: "source".into(),
        dbu: 1000,
        design: Design {
            head: "a".into(),
            checked_sha256: "b".into(),
            layout_sha256: "c".into(),
            die: [0, 0, 100, 100],
            instances: 1,
            routes: 1,
            active_area_dbu2: 4,
        },
        nets: [("n".to_owned(), vec![mark(12, 1)])].into(),
        cells: [(
            "inst:u".to_owned(),
            Placement {
                master: "d".into(),
                role: "active".into(),
                fs: false,
                rect: [1, 2, 3, 4],
            },
        )]
        .into(),
    }
}
#[test]
fn instance_edits_survive_equal_bounds_and_new_net_is_distinct() {
    let mut b = design();
    b.cells.get_mut("inst:u").unwrap().fs = true;
    let old = b.nets.remove("n").unwrap();
    b.nets.insert("m".to_owned(), old);
    let d = calculate(design(), b).unwrap();
    assert_eq!((d.added, d.removed, d.changed_nets), (2, 2, 2));
    assert_eq!(d.summary()["changed_placements"], 1);
    assert_eq!(d.summary()["release_allowed"], false);
    assert_eq!(
        d.changes.iter().find(|q| q.id == "inst:u").unwrap().removed[0].rect,
        [1, 2, 3, 4]
    );
}
#[test]
fn incompatible_designs_are_rejected() {
    let mut b = design();
    b.rtl_sha256 = "other".into();
    assert!(calculate(design(), b).is_err());
    let mut b = design();
    b.dbu = 2000;
    assert!(calculate(design(), b).is_err());
    assert!(calculate(design(), design()).unwrap().changes.is_empty());
}

#[test]
#[ignore = "requires operator-selected verified baseline and ECO snapshot catalog"]
fn replay_pinned_layouts() {
    let file = std::env::var_os("SF_DIFF_CATALOG").expect("SF_DIFF_CATALOG");
    let cat = sf_db::read_json(Path::new(&file)).unwrap();
    let rows = cat["projects"].as_array().unwrap();
    assert!(rows.len() > 1);
    let get = |i: usize, k: &str| rows[i]["snapshot"][k].as_str().unwrap();
    let db = |i: usize| Path::new(rows[i]["db"].as_str().unwrap());
    assert!(
        compare(
            db(0),
            get(0, "head"),
            get(1, "gds_sha256"),
            db(1),
            get(1, "head"),
            get(1, "gds_sha256")
        )
        .is_err()
    );
    let j = rows.len() - 1;
    let d = compare(
        db(0),
        get(0, "head"),
        get(0, "gds_sha256"),
        db(j),
        get(j, "head"),
        get(j, "gds_sha256"),
    )
    .unwrap();
    assert!(d.added > 0 && d.removed > 0);
    println!(
        "Changed nets {} cells {} marks +{} −{} area {} → {}",
        d.changed_nets,
        d.changes.len() - d.changed_nets,
        d.added,
        d.removed,
        d.base.active_area_dbu2,
        d.candidate.active_area_dbu2
    );
}

#[test]
fn resizing_does_not_require_an_identical_outline_or_instance_count() {
    let mut b = design();
    b.design.die = [0, 0, 100, 101];
    b.design.instances += 1;
    b.design.active_area_dbu2 = 6;
    b.cells.insert(
        "site:7,7".to_owned(),
        Placement {
            master: "tap".into(),
            role: "tap".into(),
            fs: false,
            rect: [7, 7, 9, 10],
        },
    );
    let u = b.cells.get_mut("inst:u").unwrap();
    u.master = "larger".into();
    u.rect = [1, 2, 4, 4];
    let d = calculate(design(), b).unwrap();
    assert_eq!((d.changed_nets, d.active_swaps), (0, 1));
    assert_eq!(d.changes[0].id, "inst:u");
    assert_eq!(d.active_sites, vec![[1, 2, 3, 4]]);
    assert_eq!(d.candidate_active_sites, vec![[1, 2, 4, 4]]);
    assert_eq!(d.summary()["changed_placements"], 2);
    assert!((d.die_growth_pct() - 1.).abs() < 1e-9);
    assert_eq!(d.active_growth_pct(), Some(50.));
}

#[test]
fn renumbered_fillers_preserve_site_identity() {
    let mut p = Placement {
        master: "F".into(),
        role: "filler".into(),
        fs: true,
        rect: [10, 3, 14, 11],
    };
    assert_eq!(placement_id("filler42", &p), placement_id("filler760", &p));
    let old = placement_id("filler42", &p);
    p.rect[0] += 1;
    assert_ne!(old, placement_id("filler42", &p));
    p.role = "active".into();
    assert_ne!(placement_id("d1", &p), placement_id("d2", &p));
}
