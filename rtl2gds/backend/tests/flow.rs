use rtl2gds_backend::{check_placement, place, Location, Options, Placement};
use std::collections::{BTreeMap, BTreeSet};

const LEF: &str = include_str!("../examples/tiny.lef");
const V: &str = include_str!("../examples/tiny.v");
const ONE: &str = "module one(a,b,y); input a,b; output y; AND2_X1 g(.A(a),.B(b),.Y(y)); endmodule";

fn grid(c: usize, r: usize) -> Options {
    Options {
        grid: Some((c, r)),
        ..Default::default()
    }
}
fn demo() -> Placement {
    place(LEF, V, Options::default()).unwrap()
}
fn error(lef: &str, v: &str, options: Options, s: &str) {
    let err = place(lef, v, options).unwrap_err();
    assert!(err.contains(s), "expected {s}, got {err}");
}

#[test]
fn repeatable_automatic_flow() {
    let p = demo();
    let q = demo();
    assert_eq!(p.def(), q.def());
    assert_eq!(p.report_json(), q.report_json());
    assert_eq!((p.floorplan().cols, p.floorplan().rows), (18, 3));
    assert_eq!((p.design().cells.len(), p.design().nets.len()), (10, 15));
    assert!(p.report_json().contains("\"utilization_pct\": 62.962963"));
    assert!(p.report_json().contains("\"routed\": false"));
}

#[test]
fn non_ansi_and_bom_comments() {
    let v = format!("\u{feff}/* 中文注释 */ {ONE} // tail");
    let p = place(LEF, &v, grid(3, 1)).unwrap();
    assert_eq!(p.locations(), &[Location { row: 0, site: 0 }]);
    assert!(p.def().contains("- g AND2_X1 + PLACED ( 400 1000 ) N ;"));
    assert!(p.def().contains("- y ( PIN y ) ( g Y ) + USE SIGNAL ;"));
}

#[test]
fn validate_exported_geometry_independently() {
    let def = demo().def();
    assert!(def.ends_with("END NETS\n\nEND DESIGN\n"));
    assert!(def.contains("DIEAREA ( 0 0 ) ( 4400 5000 ) ;"));
    assert!(def.contains("ROW ROW_1 unit 400 2000 FS DO 18 BY 1 STEP 200 0 ;"));
    let components = def
        .split_once("COMPONENTS 10 ;\n")
        .unwrap()
        .1
        .split_once("END COMPONENTS")
        .unwrap()
        .0;
    let mut occupied = BTreeSet::new();
    let mut instances = BTreeSet::new();
    for line in components.lines() {
        let f: Vec<_> = line.split_whitespace().collect();
        assert_eq!(f.len(), 11);
        assert!(instances.insert(f[1]));
        let w = match f[2] {
            "XOR2_X1" => 800,
            "AND2_X1" | "OR2_X1" => 600,
            _ => panic!("unknown master"),
        };
        let x = f[6].parse::<i32>().unwrap();
        let y = f[7].parse::<i32>().unwrap();
        assert_eq!((x % 200, y % 1000), (0, 0));
        assert!(x >= 400 && x + w <= 4000 && (1000..=3000).contains(&y));
        assert_eq!(f[9], if y == 2000 { "FS" } else { "N" });
        for xx in (x..x + w).step_by(200) {
            assert!(occupied.insert((xx, y)));
        }
    }
    assert_eq!(occupied.len(), 34);
    assert_eq!(instances.len(), 10);
}

#[test]
fn validate_all_def_connections_against_fixture() {
    let def = demo().def();
    let section = def
        .split_once("\nNETS 15 ;\n")
        .unwrap()
        .1
        .split_once("END NETS")
        .unwrap()
        .0;
    let mut pins = BTreeMap::new();
    let mut io = BTreeSet::new();
    let mut nets = BTreeSet::new();
    for line in section.lines() {
        let net = line.split_whitespace().nth(1).unwrap();
        assert!(nets.insert(net));
        for group in line.split("( ").skip(1) {
            let mut iter = group.split_whitespace();
            let inst = iter.next().unwrap();
            let pin = iter.next().unwrap();
            if inst == "PIN" {
                assert_eq!(net, pin);
                assert!(io.insert(pin));
            } else {
                assert!(pins.insert((inst, pin), net).is_none());
            }
        }
    }
    assert_eq!(nets.len(), 15);
    assert_eq!(pins.len(), 30);
    assert_eq!(
        io,
        BTreeSet::from(["a0", "a1", "b0", "b1", "cin", "cout", "sum0", "sum1"])
    );
    for (i, a, b, y) in [
        ("u_p0", "a0", "b0", "p0"),
        ("u_g0", "a0", "b0", "g0"),
        ("u_s0", "p0", "cin", "sum0"),
        ("u_h0", "p0", "cin", "h0"),
        ("u_c1", "g0", "h0", "c1"),
        ("u_p1", "a1", "b1", "p1"),
        ("u_g1", "a1", "b1", "g1"),
        ("u_s1", "p1", "c1", "sum1"),
        ("u_h1", "p1", "c1", "h1"),
        ("u_co", "g1", "h1", "cout"),
    ] {
        assert_eq!(
            (pins[&(i, "A")], pins[&(i, "B")], pins[&(i, "Y")]),
            (a, b, y)
        );
    }
}

#[test]
fn io_rectangles_fit_die_and_do_not_overlap() {
    let lef = LEF.replace("WIDTH 0.08", "WIDTH 0.601");
    let p = place(&lef, V, grid(34, 1)).unwrap();
    let fp = p.floorplan();
    let mut pads = vec![];
    for &(x, y) in fp.ports.iter().flatten() {
        assert!(x >= 300 && y >= 300 && x + 301 <= fp.die.0 && y + 301 <= fp.die.1);
        for &(a, b) in &pads {
            assert!(x + 601 <= a || a + 601 <= x || y + 601 <= b || b + 601 <= y);
        }
        pads.push((x, y));
    }
    assert_eq!(pads.len(), 8);
}

#[test]
fn narrow_fixed_grid_can_improve_through_swaps() {
    let p = place(LEF, V, grid(17, 2)).unwrap();
    check_placement(p.design(), p.floorplan(), p.locations()).unwrap();
    let report = p.report_json();
    assert!(report.contains("\"hpwl_before_swaps_dbu\": 27480.0"));
    assert!(report.contains("\"hpwl_dbu\": 26680.0"));
    assert!(report.contains("\"accepted_swaps\": 2"));
}

#[test]
fn checker_rejects_corrupted_placement() {
    let p = demo();
    let mut loc = p.locations().to_vec();
    let f = |v: &[Location]| check_placement(p.design(), p.floorplan(), v).unwrap_err();
    assert!(f(&loc[1..]).contains("count"));
    loc[0] = loc[1];
    assert!(f(&loc).contains("overlap"));
    loc[0].site = -1;
    assert!(f(&loc).contains("outside"));
    loc[0].site = i64::MAX;
    assert!(f(&loc).contains("outside"));
    loc[0] = Location {
        site: 0,
        row: p.floorplan().rows,
    };
    assert!(f(&loc).contains("outside"));
}

#[test]
fn capacity_and_fragmentation_are_different_errors() {
    error(LEF, V, grid(3, 20), "widest cell");
    error(LEF, V, grid(10, 3), "insufficient capacity");
    error(LEF, V, grid(5, 7), "cannot pack");
    error(LEF, V, grid(100_000_000, 1), "coordinate range");
    for utilization in [0, 101] {
        error(
            LEF,
            V,
            Options {
                grid: None,
                utilization,
            },
            "1..100",
        );
    }
}

#[test]
fn malformed_netlists_do_not_silently_drop_connectivity() {
    for (v, why) in [
        (ONE.replace("AND2_X1", "FAKE"), "unknown cell master"),
        (ONE.replace(".B(b)", ".D(b)"), "unknown pin"),
        (ONE.replace(".B(b)", ".A(b)"), "duplicate connection"),
        (ONE.replace(",.B(b)", ""), "missing pin"),
        (ONE.replace(".B(b)", ".B(q)"), "undeclared net"),
        (ONE.replace("input a,b", "input a"), "missing direction"),
        (ONE.replace(".Y(y)", ".Y(b)"), "2 drivers"),
        (
            ONE.replace("output y;", "output y; wire spare;"),
            "0 drivers",
        ),
        (ONE.replace(".B(b)", ".B(a)"), "no load"),
        (ONE.replace("a,b,y", "a,a,y"), "duplicate port"),
        (V.replace("u_co", "u_s0"), "duplicate instance"),
        (
            ONE.replace("input a,b", "input [2:0] a,b"),
            "unsupported character",
        ),
        (ONE.replace(".B(b)", "b"), "expected '.'"),
        (format!("{ONE} {ONE}"), "only one module"),
        (format!("{ONE} /*"), "unterminated comment"),
    ] {
        error(LEF, &v, Options::default(), why);
    }
}

#[test]
fn lef_rejects_unsupported_or_inexact_geometry() {
    for (from, to, why) in [
        ("0.60 BY", "0.65 BY", "integer number"),
        ("0.60 BY 1.0", "0.60 BY 2.0", "one row"),
        ("0.20 BY", "0.2001 BY", "off-grid"),
        ("0.20 BY", "0 BY", "positive"),
        ("SYMMETRY X Y", "SYMMETRY Y", "SYMMETRY X"),
        ("0.46 0.46 0.54", "0.46 0.46 0.70", "invalid RECT"),
        ("ORIGIN 0 0", "ORIGIN 1 0", "ORIGIN"),
        ("END LIBRARY", "END LIBRARY extra", "trailing LEF"),
    ] {
        error(&LEF.replace(from, to), ONE, Options::default(), why);
    }
}

#[test]
fn generated_chains_at_multiple_utilizations() {
    for len in [1, 2, 3, 8, 17, 63, 128] {
        let mut netlist = String::from("module chain(input a, b, output y);\n");
        for i in 1..len {
            netlist.push_str(&format!("wire n{i};\n"));
        }
        for i in 0..len {
            let input = if i == 0 { "a".into() } else { format!("n{i}") };
            let output = if i + 1 == len {
                "y".into()
            } else {
                format!("n{}", i + 1)
            };
            let cell = if i % 3 == 0 { "XOR2_X1" } else { "AND2_X1" };
            netlist.push_str(&format!("{cell} u{i}(.A({input}),.B(b),.Y({output}));\n"));
        }
        netlist.push_str("endmodule");
        for utilization in [25, 65, 90, 100] {
            let p = place(
                LEF,
                &netlist,
                Options {
                    grid: None,
                    utilization,
                },
            )
            .unwrap();
            let fp = p.floorplan();
            let used: i64 = p.design().cells.iter().map(|c| c.width_sites).sum();
            assert!(100 * used <= fp.rows * fp.cols * i64::from(utilization));
            check_placement(p.design(), fp, p.locations()).unwrap();
        }
    }
}
