use super::*;

const RTL: &str = include_str!("../../../../examples/counter/counter.v");
const CONFIG: &str = include_str!("../../../../examples/counter/map.json");
const ALU: &str = include_str!("../../../../examples/rtl/alu8.v");
const WIDE: &str = include_str!("../../../../examples/rtl/counter32.v");

const PIPE32: &str = include_str!("../../../../examples/rtl/pipe32.v");
const RF32: &str = include_str!("../../../../examples/rtl/rf32.v");
const FIFO16: &str = include_str!("../../../../examples/rtl/fifo16.v");
const RVMINI: &str = include_str!("../../../../examples/rtl/rvmini.v");

#[test]
fn hierarchy_and_large_state_are_mapped_and_replayed() {
    for (rtl, name, bits, width, children) in [
        (PIPE32, "pipe32", 98, 32, 3),
        (RF32, "rf32", 1024, 64, 3),
        (FIFO16, "fifo16", 522, 34, 2),
        (RVMINI, "rvmini", 1024, 98, 4),
    ] {
        let r = synth(rtl, &config()).unwrap();
        assert_eq!(r["top"], name);
        assert_eq!(r["width"], width);
        assert_eq!(r["rtl_sha256"], digest(rtl.as_bytes()));
        assert_eq!(
            r["hierarchy"]["instances"].as_array().unwrap().len(),
            children
        );
        assert_eq!(r["hierarchy"]["instances"][0]["path"], name);
        assert_eq!(r["counts"]["DFF"], bits);
        assert_eq!(r["verification"]["transitions"], 1024);
        assert_eq!(r["verification"]["exhaustive"], false);
        assert_eq!(r["verification"]["state_bits"], bits);
        assert_eq!(r["verification"]["status"], "PASS");
        if name == "pipe32" {
            assert_eq!(
                r["hierarchy"]["instances"][2]["path"],
                "pipe32.execute.math"
            );
            assert_eq!(r["hierarchy"]["instances"][2]["connections"]["a"], "lhs");
        }
    }
}

#[test]
fn hierarchical_pipeline_crosses_thirty_thousand_cells() {
    use std::fmt::Write;
    let mut source = String::from("module stress(input clk,rst,input [31:0] d,output [31:0] y);");
    let mut prev = String::from("d");
    for i in 0..60 {
        write!(
            source,
            "wire [31:0] v{i}; lane u{i}(.clk(clk),.rst(rst),.d({prev}),.y(v{i}));"
        )
        .unwrap();
        prev = format!("v{i}");
    }
    write!(
        source,
        "assign y={prev}; endmodule
        module lane(input clk,rst,input [31:0] d,output [31:0] y);
        reg [31:0] q; assign y=q; always @(posedge clk)
        if(rst) begin q<=0; end else begin q<=((q+d)+(q&d))+(q^d); end endmodule"
    )
    .unwrap();
    let result = synth(&source, &config()).unwrap();
    assert_eq!(result["counts"]["DFF"], 1920);
    let gates = result["instances"].as_array().unwrap().len();
    assert!((30000..=32768).contains(&gates), "mapped cells: {gates}");
    assert_eq!(result["verification"]["status"], "PASS");
}

#[test]
fn named_children_are_isolated_and_order_independent() {
    let child = "module leaf(input [1:0] a,b,output [1:0] y); wire [1:0] t; assign y=~t; assign t=a^b; endmodule";
    let parent = "module top(input [1:0] a,b,c, output [1:0] y);
        wire [1:0] mid;
        leaf second(.b(c),.y(y),.a(mid));
        leaf first(.a(a),.y(mid),.b(b));
        endmodule";
    let a = synth(&format!("{child} {parent}"), &config()).unwrap();
    let b = synth(&format!("{parent} {child}"), &config()).unwrap();
    assert_eq!(a["mapped_verilog"], b["mapped_verilog"]);
    assert_eq!(a["verification"]["transitions"], 64);
    assert_eq!(a["counts"], json!({"XOR2":4,"INV":4}));
    let good = format!("{parent} {child}");
    for (src, bad) in [
        ("leaf first", "leaf second"),
        ("leaf first", "unknown first"),
        (".b(c)", ".bad(c)"),
        (".b(c),", ""),
        (".b(c)", ".b(c),.b(a)"),
        (".b(c)", "c"),
        (".a(mid)", ".a(absent)"),
        (".a(mid)", ".a(y)"),
        (".y(mid)", ".y(y)"),
        (".y(mid)", ".y(a)"),
        ("wire [1:0] mid", "wire mid"),
        ("assign y=~t", "assign y=~c"),
        ("assign y=~t;", ""),
        ("assign y=~t;", "assign a=~b; assign y=~t;"),
        ("assign y=~t;", "assign y=~t, a=b;"),
    ] {
        let wrong = good.replace(src, bad);
        assert!(synth(&wrong, &config()).is_err(), "accepted {wrong}");
    }
    for more in [
        "module leaf(input a,output y);assign y=a;endmodule",
        "module extra(input a, output y);assign y=a;endmodule",
        "module ring(input a,output y); ring loop1(.a(a),.y(y));endmodule",
    ] {
        assert!(synth(&format!("{good} {more}"), &config()).is_err());
    }
}

#[test]
fn merge_synchronous_children_and_reject_cross_domain_or_bad_connections() {
    let text = "module d(input c,r,i,output o); reg q; assign o=q;
        always @(posedge c) if(r) begin q<=0; end else begin q<=i; end endmodule
        module top(input clk,rst,x,output y); wire tmp;
        d u(.c(clk),.r(rst),.i(x),.o(tmp));
        d v(.c(clk),.r(rst),.i(tmp),.o(y)); endmodule";
    let data = synth(text, &config()).unwrap();
    assert_eq!(data["counts"]["DFF"], 2);
    assert_eq!(data["verification"]["transitions"], 16);
    for bad in [
        text.replace("v(.c(clk)", "v(.c(x)"),
        text.replace("v(.c(clk),.r(rst)", "v(.c(clk),.r(x)"),
        text.replace("q<=0;", ""),
        text.replace("q<=i;", "q<=i; q<=i;"),
        text.replace("q<=i;", "o<=i;"),
    ] {
        assert!(synth(&bad, &config()).is_err(), "accepted {bad}");
    }
}

#[test]
fn descending_selects_and_concatenations_follow_declared_significance() {
    let text = "module split(input [3:0] x,output [3:0] y);
        assign y={x[1:0],x[3:2]}; endmodule";
    let baseline = synth(text, &config()).unwrap();
    assert_eq!(baseline["verification"]["transitions"], 16);
    assert_eq!(baseline["instances"][0]["pins"]["A"], "x2");
    for broken in [
        "{x[0:1],x[3:2]}",
        "{x[1:0],x[4:3]}",
        "{x[1:0],x[2]}",
        "{x,32'd0}",
        "{x,}",
        "{x",
    ] {
        assert!(synth(&text.replace("{x[1:0],x[3:2]}", broken), &config()).is_err());
    }
}

const ALU32: &str = include_str!("../../../../examples/rtl/alu32.v");
const REGFILE: &str = include_str!("../../../../examples/rtl/regfile.v");
const FIFO: &str = include_str!("../../../../examples/rtl/fifo.v");

#[test]
fn wide_logic_and_explicit_state_have_reproducible_vector_evidence() {
    for (src, name, nin, nout, bits) in [
        (ALU32, "alu32", 66, 32, 0),
        (REGFILE, "regfile", 11, 4, 16),
        (FIFO, "fifo", 8, 6, 22),
    ] {
        let mut cfg = config();
        if bits > 0 {
            cfg["reset_fanout"] = json!(8);
        }
        let result = synth(src, &cfg).unwrap();
        assert_eq!(result["top"], name);
        assert_eq!(result["inputs"].as_array().unwrap().len(), nin);
        assert_eq!(result["width"], nout);
        assert_eq!(result["verification"]["exhaustive"], false);
        assert!(result["verification"]["transitions"].as_u64().unwrap() >= 16384);
        assert_eq!(result, synth(src, &cfg).unwrap());
        if bits > 0 {
            assert_eq!(result["counts"]["DFF"], bits);
            assert_eq!(result["design_kind"], "sequential");
            assert_eq!(result["clock"], "clk");
            assert_eq!(result["reset"], "rst");
            assert_eq!(result["registers"][0]["q"][0], "sf_q0");
            let dff = result["instances"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["kind"] == "DFF")
                .unwrap();
            assert_eq!(dff["pins"], json!({"CK":"clk","D":"sf_d0","Q":"sf_q0"}));
        }
        cfg["arithmetic"] = json!("prefix");
        let alternate = synth(src, &cfg).unwrap();
        assert_eq!(result["verification"], alternate["verification"]);
    }
}

#[test]
fn explicit_state_is_simultaneous_and_requires_complete_drivers() {
    let small = "module swap(input clear, c, data, output x,y);
        reg a,b; assign x=a,y=b;
        always_ff @(posedge c) if(clear) begin a<=0; b<=0; end
        else begin a<=b; b<=a^data; end endmodule";
    let report = synth(small, &config()).unwrap();
    assert_eq!(report["clock"], "c");
    assert_eq!(report["verification"]["transitions"], 16);
    assert_eq!(
        report["verification"]["method"],
        "exhaustive_mapped_state_transitions"
    );
    for (from, to) in [
        ("posedge", "negedge"),
        ("posedge c", "posedge c or posedge clear"),
        ("a<=0;", ""),
        ("b<=0;", "b<=1;"),
        ("a<=b;", "a=b;"),
        ("a<=b;", ""),
        ("a<=b;", "a<=b; a<=b;"),
        ("a^data", "a^data^c"),
        ("assign x=a", "assign a=b; assign x=a"),
        ("b<=a^data", "b<=a^data[3]"),
        ("if(clear)", "if(c)"),
        ("b<=a^data", "x<=a^data"),
    ] {
        let wrong = small.replace(from, to);
        assert!(synth(&wrong, &config()).is_err(), "accepted {wrong}");
    }
}

#[test]
fn opt_in_balanced_equality_preserves_odd_width_and_depth() {
    let rtl = "module eq(input [4:0] a,b, output y); assign y=(a==b); endmodule";
    let mut cfg = config();
    let default = synth(rtl, &cfg).unwrap();
    cfg["balanced_eq"] = json!(false);
    assert_eq!(
        synth(rtl, &cfg).unwrap()["mapped_verilog"],
        default["mapped_verilog"]
    );
    cfg["balanced_eq"] = json!(true);
    let tree = synth(rtl, &cfg).unwrap();
    assert_eq!(tree["verification"]["transitions"], 1024);
    assert_eq!(tree["verification"]["status"], "PASS");
    assert_ne!(default["mapped_verilog"], tree["mapped_verilog"]);
    assert_eq!(default["counts"], tree["counts"]);
    cfg["balanced_eq"] = json!("yes");
    assert!(synth(rtl, &cfg).is_err());
}

#[test]
fn multi_output_arithmetic_and_forward_dependencies() {
    let module = "module metric(input [3:0] a,b,input sel,output [3:0] y,z,output same);
 wire [3:0] sum,diff;
 logic [3:0] shared;
 assign y=sel?sum:diff;
 assign z=shared^y;
 assign same=(sum==diff);
 assign shared=a^b;
 assign sum=a+b;
 assign diff=a-b;
 endmodule";
    for arithmetic in ["ripple", "prefix"] {
        let mut cfg = config();
        cfg["arithmetic"] = json!(arithmetic);
        let result = synth(module, &cfg).unwrap();
        assert_eq!(
            result["outputs"],
            json!(["y0", "y1", "y2", "y3", "z0", "z1", "z2", "z3", "same"])
        );
        assert_eq!(result["verification"]["transitions"], 512);
        let reordered = module
            .replace("assign sum=a+b;", "")
            .replace("assign y=", "assign sum=a+b; assign y=");
        assert_eq!(
            synth(&reordered, &cfg).unwrap()["mapped_verilog"],
            result["mapped_verilog"]
        );
    }
}

#[test]
fn shared_logic_survives_forward_references_and_multiple_output_aliases() {
    let module = "module share(input a,b,c,output x,y);
 assign x=n&c,y=(a^b)^c; wire n=a^b; endmodule";
    let result = synth(module, &config()).unwrap();
    assert_eq!(result["counts"], json!({"XOR2":2,"AND2":1}));
    assert_eq!(result["verification"]["transitions"], 8);
    let module = "module alias_ports(input [1:0] a,b, output [1:0] x,y, output first);
 wire [1:0] mix=a+b; assign x=mix,y=x,first=mix[0]; endmodule";
    let data = synth(module, &config()).unwrap();
    assert_eq!(data["outputs"], json!(["x0", "x1", "y0", "y1", "first"]));
    assert_eq!(data["verification"]["transitions"], 16);
    let module = "module shared(input a,b,output x);
 wire n,p; assign x=n^p; assign p=a&b; assign n=a^b; endmodule";
    assert_eq!(
        synth(module, &config()).unwrap()["counts"],
        json!({"XOR2":2,"AND2":1})
    );
}

#[test]
fn reject_broken_assignment_graphs_and_excessive_expansion() {
    for body in [
        "wire x; assign x=x; assign y=a;",
        "wire x,z; assign x=z; assign z=x; assign y=x^a;",
        "wire x; assign y=a;",
        "assign y=unknown;",
        "wire x=a; assign x=a; assign y=x;",
        "wire x=a; assign y=x[1];",
        "logic x=a; assign y=x;",
        "wire a; assign y=a;",
        "wire x; logic x; assign x=a; assign y=x;",
        "assign a=y; assign y=a;",
        "assign y=a, y=a;",
        "assign y[0]=a;",
        "assign y=;",
        "wire [1:0] x; assign x=a; assign y=x[0];",
        "wire x; assign x=y; assign y=x;",
    ] {
        let rtl = format!("module bad(input a,output y); {body} endmodule");
        assert!(synth(&rtl, &config()).is_err(), "accepted {body}");
    }
    let many = (0..64).map(|i| format!("wire w{i}=a;")).collect::<String>();
    let rtl = format!("module bad(input a,output y); {many} assign y=a; endmodule");
    assert!(synth(&rtl, &config()).is_err());
    let excessive = (0..40)
        .map(|i| format!("wire w{i}=~~~~~~a;"))
        .collect::<String>();
    let rtl = format!("module bad(input a,output y); {excessive} assign y=a; endmodule");
    assert!(synth(&rtl, &config()).is_err());
}

#[test]
fn wide_counter_directed_and_symbolic_proof() {
    let baseline = synth(WIDE, &config()).unwrap();
    assert_eq!(
        baseline["counts"],
        json!({"DFF":32,"AND2":62,"XOR2":31,"INV":2})
    );
    assert_eq!(baseline["verification"]["transitions"], 248);
    assert_eq!(baseline["verification"]["symbolic_transitions"], 1u64 << 33);
    assert_eq!(
        baseline["verification"]["method"],
        "symbolic_counter_and_directed_transitions"
    );
    for width in [17, 20, 31, 32] {
        let mut cfg = config();
        cfg["arithmetic"] = json!("prefix");
        cfg["reset_fanout"] = json!(8);
        cfg["parameters"] = json!({"WIDTH":width});
        let result = synth(WIDE, &cfg).unwrap();
        let mut fanout = BTreeMap::new();
        for i in result["instances"].as_array().unwrap() {
            if i["kind"] == "AND2" && i["pins"]["B"].as_str().unwrap().starts_with("sf_run") {
                *fanout
                    .entry(i["pins"]["B"].as_str().unwrap())
                    .or_insert(0usize) += 1;
            }
        }
        assert_eq!(fanout.values().sum::<usize>(), width);
        assert!(fanout.values().all(|n| *n <= 8));
        assert_eq!(
            result["verification"]["symbolic_transitions"],
            2u64 << width
        );
        if width == 32 {
            assert_eq!(
                result["counts"],
                json!({"DFF":32,"AND2":84,"XOR2":31,"INV":5})
            );
        }
    }
    let map: Map = json_input(CONFIG.as_bytes()).unwrap();
    let c = elaborate::parse(WIDE, &map.parameters).unwrap();
    let mut wrong = mapping::lower(&c, &map);
    let g = wrong
        .iter_mut()
        .find(|g| g.kind == Kind::Xor2 && g.bit == Some(31))
        .unwrap();
    g.pins.insert("A".into(), "q30".into());
    assert!(
        verify::counter(&c, &map, &wrong)
            .unwrap_err()
            .contains("Symbolic transition mismatch")
    );
    for n in [0, 33] {
        let mut m = config();
        m["reset_fanout"] = json!(n);
        assert!(synth(WIDE, &m).is_err())
    }
}

#[test]
fn selectable_arithmetic_all_inputs_and_ordered_ports() {
    let data = synth(ALU, &config()).unwrap();
    assert_eq!(data["counts"], json!({"AND2":38,"XOR2":71}));
    assert_eq!(data["verification"]["transitions"], 262144);
    assert_eq!(
        data["verification"]["method"],
        "exhaustive_mapped_combinational"
    );
    assert_eq!(data["inputs"][0], "a0");
    assert_eq!(data["inputs"][17], "op1");
    assert_eq!(data["outputs"][7], "y7");
    assert_eq!(data["clock"], Value::Null);
    let mut cfg = config();
    cfg["arithmetic"] = json!("prefix");
    cfg["cells"].as_object_mut().unwrap().remove("DFF");
    let faster = synth(ALU, &cfg).unwrap();
    assert_eq!(faster["counts"], json!({"AND2":42,"XOR2":73}));
    assert_eq!(faster["verification"], data["verification"]);
    assert_ne!(faster["mapped_sha256"], data["mapped_sha256"]);
    assert!(synth(WIDE, &cfg).is_err());
}

#[test]
fn general_assignment_operators_aliases_and_mapping() {
    let text = "module mux #(parameter N=3) (input [N-1:0] lhs, rhs, input sw, output [N-1:0] z);
        assign z = sw == 1'b0 ? ~(lhs | rhs) : (lhs + rhs) ^ (lhs - rhs); endmodule";
    for strategy in ["ripple", "prefix"] {
        let mut cfg = config();
        cfg["arithmetic"] = json!(strategy);
        cfg["cells"] = json!({"NAND2":{"master":"NAND_X1","pins":{"A":"I0","B":"I1","Y":"ZN"}}});
        let n = synth(text, &cfg).unwrap();
        assert_eq!(n["top"], "mux");
        assert_eq!(n["verification"]["transitions"], 128);
        assert!(
            n["instances"]
                .as_array()
                .unwrap()
                .iter()
                .all(|g| g["kind"] == "NAND2")
        );
    }
    for expression in ["x", "x+3'd1", "~x-3'b101", "x[1] ? x : ~x"] {
        let module =
            format!("module t(input [2:0] x, output [2:0] d); assign d={expression}; endmodule");
        assert_eq!(
            synth(&module, &config()).unwrap()["verification"]["transitions"],
            8
        );
    }
}

#[test]
fn reject_unknown_or_ambiguous_assignments() {
    for wrong in [
        ALU.replace("op[1]", "op[2]"),
        ALU.replace("input wire [1:0] op", "input wire [2:0] op"),
        ALU.replace("input wire [7:0] a", "input wire signed [7:0] a"),
        ALU.replace("a ^ b", "a ^ unconnected"),
        ALU.replace("a ^ b", "a && b"),
        ALU.replace("a - b", "a - 4'd1"),
        ALU.replace("a + b", "a + 8'hxx"),
        ALU.replace("endmodule", "assign y = a; endmodule"),
        ALU.replace("assign y", "assign x"),
        ALU.replace("a ^ b", "y ^ b"),
    ] {
        assert!(synth(&wrong, &config()).is_err(), "accepted {wrong}");
    }
    let mut cfg = config();
    cfg["arithmetic"] = json!("unrecognized");
    assert!(synth(ALU, &cfg).is_err());
}

fn config() -> Value {
    serde_json::from_str(CONFIG).unwrap()
}

fn synth(rtl: &str, map: &Value) -> Result<Value> {
    compile(rtl.as_bytes(), &serde_json::to_vec(map).unwrap())
}

#[test]
fn public_example_checks_every_transition_through_the_mapped_pins() {
    let result = compile(RTL.as_bytes(), CONFIG.as_bytes()).unwrap();
    assert_eq!(result["verification"]["transitions"], 512);
    assert_eq!(result["verification"]["states"], 256);
    assert_eq!(
        result["counts"],
        json!({"DFF":8,"INV":2,"AND2":14,"XOR2":7})
    );
    assert_eq!(result["release_allowed"], false);
    assert_eq!(
        result["outputs"],
        json!(["q0", "q1", "q2", "q3", "q4", "q5", "q6", "q7"])
    );
    let verilog = result["mapped_verilog"].as_str().unwrap();
    assert!(verilog.contains("DFF_X1 u_dff_7 (.CK(clk), .D(sf_d7), .Q(q7));"));
    assert_eq!(result["mapped_sha256"], digest(verilog.as_bytes()));
    assert_eq!(result, compile(RTL.as_bytes(), CONFIG.as_bytes()).unwrap());
    let instances = result["instances"].as_array().unwrap();
    assert!(instances[0]["bit"].is_null());
    assert!(
        instances[1..]
            .iter()
            .map(|i| i["bit"].as_u64().unwrap())
            .is_sorted()
    );
}

#[test]
fn accepts_named_non_ansi_ports_block_branches_and_alternate_literals() {
    let source = "module countn(acc,ck,clear);
        parameter N=3;
        input ck,clear;
        output reg [N-1:0] acc;
        always @(posedge ck)
            if (clear==1'b1) begin acc <= 3'h0; end
            else begin acc <= (acc + /* one */ 3'b001); end
        endmodule";
    let r = synth(source, &config()).unwrap();
    assert_eq!(r["ports"], json!(["ck", "clear", "acc0", "acc1", "acc2"]));
    assert_eq!(r["verification"]["transitions"], 16);
    let source = "module next(input logic sf_run, clear, output logic [4:0] data);
        always_ff @(posedge sf_run) if (clear) data <= '0; else data <= data+1;
        endmodule";
    let r = synth(source, &config()).unwrap();
    assert_eq!(r["width"], 5);
    assert_eq!(r["verification"]["transitions"], 64);
    assert!(
        r["mapped_verilog"]
            .as_str()
            .unwrap()
            .contains("wire sf_run_;")
    );
}

#[test]
fn parameter_overrides_exhaustive_boundaries_and_physical_pin_names() {
    let mut map = config();
    map["cells"]["INV"]["pins"]["Y"] = json!("ZN");
    map["cells"]["DFF"]["pins"]["CLK"] = json!("CP");
    map["cells"]["DFF"]["pins"]["QN"] = json!("QB");
    for width in [1usize, 4, 16] {
        map["parameters"] = json!({"WIDTH":width});
        let r = synth(RTL, &map).unwrap();
        assert_eq!(r["width"], width);
        assert_eq!(r["counts"]["DFF"], width);
        assert_eq!(r["verification"]["transitions"], 2usize << width);
        let v = r["mapped_verilog"].as_str().unwrap();
        assert!(v.contains(".CP(clk)") && v.contains(".QB(sf_qn0)") && v.contains(".ZN(sf_run)"));
    }
}

#[test]
fn nand_substitution_including_nand_only_combinational_logic() {
    let mut map = config();
    let cells = map["cells"].as_object_mut().unwrap();
    cells.remove("AND2");
    cells.insert(
        "NAND2".into(),
        json!({"master":"NAND_X1","pins":{"A":"I0","B":"I1","Y":"ZN"}}),
    );
    let r = synth(RTL, &map).unwrap();
    assert_eq!(r["counts"], json!({"NAND2":14,"INV":16,"XOR2":7,"DFF":8}));
    let cells = map["cells"].as_object_mut().unwrap();
    cells.remove("XOR2");
    cells.remove("INV");
    let r = synth(RTL, &map).unwrap();
    assert_eq!(r["counts"], json!({"NAND2":58,"DFF":8}));
    assert_eq!(r["verification"]["transitions"], 512);
}

#[test]
fn rejects_unsupported_rtl_instead_of_guessing_a_transition_function() {
    for (before, after) in [
        ("posedge clk", "posedge clk or posedge rst"),
        ("posedge clk", "negedge clk"),
        ("if (rst)", "if (!rst)"),
        ("if (rst)", "if (rst==0)"),
        ("q <=", "other <="),
        ("q <=", "q ="),
        ("1'b1", "2'd2"),
        ("1'b1", "1'd3"),
        ("1'b1", "'1"),
        ("1'b1", "1'bx"),
        ("1'b0", "1'b1"),
        ("output reg", "output wire"),
        ("WIDTH = 8", "WIDTH = 33"),
        ("WIDTH = 8", "WIDTH = 0"),
        ("rst", "q0"),
        ("endmodule", "endmodule /*"),
        ("endmodule", "endmodule module b(); endmodule"),
    ] {
        let invalid = RTL.replace(before, after);
        assert!(synth(&invalid, &config()).is_err(), "accepted {invalid}");
    }
}

#[test]
fn rejects_invalid_mappings_and_aliases() {
    let duplicate = CONFIG.replace(r#""CLK": "CK""#, r#""CLK":"X","CLK":"CK""#);
    assert!(compile(RTL.as_bytes(), duplicate.as_bytes()).is_err());
    for (path, value) in [
        ("/cells/INV/master", "counter8"),
        ("/cells/INV/master", "DFF_X1"),
        ("/cells/INV/pins/Y", "A"),
        ("/cells/INV/pins/A", "B(.Q(clk))"),
        ("/cells/DFF/pins/CLK", "wire"),
        ("/schema", "other"),
    ] {
        let mut map = config();
        *map.pointer_mut(path).unwrap() = json!(value);
        assert!(synth(RTL, &map).is_err(), "accepted {path} = {value}");
    }
    let mut map = config();
    map["parameters"] = json!({"UNKNOWN":1});
    assert!(synth(RTL, &map).is_err());
    let mut map = config();
    map["cells"].as_object_mut().unwrap().remove("AND2");
    assert!(synth(RTL, &map).is_err());
}

#[test]
fn independent_evaluator_detects_miswiring_and_rejects_bad_clocks() {
    let map: Map = json_input(CONFIG.as_bytes()).unwrap();
    let c = elaborate::parse(RTL, &map.parameters).unwrap();
    let mut instances = mapping::lower(&c, &map);
    let gate = instances
        .iter_mut()
        .find(|g| g.kind == Kind::Xor2 && g.bit == Some(1))
        .unwrap();
    gate.pins.insert("B".into(), "q1".into());
    let err = verify::counter(&c, &map, &instances).unwrap_err();
    assert!(err.contains("Gate mismatch at state 1"), "{err}");
    let mut instances = mapping::lower(&c, &map);
    let register = instances.iter_mut().find(|g| g.kind == Kind::Dff).unwrap();
    register.pins.insert("CK".into(), "rst".into());
    assert!(
        verify::counter(&c, &map, &instances)
            .unwrap_err()
            .contains("Clock")
    );
}
