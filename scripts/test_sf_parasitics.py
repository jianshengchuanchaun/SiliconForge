"""Generated flat netlists only. No proprietary data or external checker."""
import math
from pathlib import Path
import tempfile
import unittest

from sf_signoff.parasitics import parse_netlist


SPEF = """*SPEF "IEEE 1481-1998"
*DESIGN "stage"
*DELIMITER :
*C_UNIT 0.5 PF
*R_UNIT 1 KOHM
*NAME_MAP
*1 src
*2 dst
*3 leaf
*PORTS
*1 I
*2 O
*D_NET *1 .005
*CONN
*P *1 I
*I *3:A I *C 10 2
*CAP
1 *3:A 1e-3
2 *1:2 *2:4 .004
*RES
1 *1 *1:2 .05
2 *1:2 *3:A .15
*END
*D_NET *2 .006
*CAP
1 *2:4 .002
2 *2:4 *1:2 .004
*RES
1 *2:4 *2 .01
*END
"""

DSPF = """*|DSPF 1.5
*|DESIGN "stage"
*|DELIMITER :
*|GROUND_NET VSS
.SUBCKT stage 4
+ 9 VSS
*|NODENAME 4 input_pin
*|NET 4 2.5ff
*|P (4 I 0 10 5)
*|S (4:3 12 5)
*|I (leaf:A leaf A I 0 14 2)
R1 4 4:3 .05k
+ $Layer=Metal
R2 4:3 leaf:A 150
C1 leaf:A VSS 5e-16
C2 4:3 9:2 0.002p
*|NET 9 3ff $NODENAME=output_pin
*|S (9:2 22 10)
C3 9:2 0 1f
R3 9:2 9 10
* Instance Section
M0 leaf:A 4 9 VSS placeholder W=5u
Rdevice 4 9 4k
.ENDS stage
.END
"""

SPICE = """* Two resistor-connected nets
.SUBCKT stage src dst
R1 src src:1 0.05kohm
R2 src:1 a 1.5e2
C1 a 0 5e-16
C2 a dst 2f
R3 dst dst:2 10
C3 DST:2 GND 1fF
.ENDS
"""


class RcParser(unittest.TestCase):
    def parse(self, body, fmt):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'fixture.rc'
            path.write_text(body, encoding='utf8')
            return parse_netlist(path, fmt)

    def test_spef_signed_review_preserves_scale_and_topology(self):
        body = SPEF.replace("2 *1:2 *3:A .15", "2 *1:2 *3:A .15\n3 *3:A *1:2 -.02")
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)/"audit.spef"
            path.write_text(body)
            self.assertRaises(ValueError, parse_netlist, path, "SPEF")
            data = parse_netlist(path, "SPEF", audit_signed=True)
            self.assertEqual(data["resistance_ohm"], 190.)
            self.assertEqual(data["negative_resistance_ohm"], -20.)
            src = data["by_net"]["src"]
            self.assertEqual(src["negative_endpoint_degrees"], {"2/3": 1})
            self.assertEqual(src["negative_parallel_branches"], {"2": 1})
            self.assertEqual(src["negative_terminal_count"], {"1": 1})
            self.assertEqual(src["negative_samples"][0]["line"], src["first_negative_line"])
            self.assertEqual(src["negative_samples"][0]["ohms"], -20.)
            for bad in ("-+2", "-0", "-NaN"):
                path.write_text(body.replace("-.02", bad))
                self.assertRaises(ValueError, parse_netlist, path, "SPEF", audit_signed=True)
            path.write_text(body.replace("1e-3", "-1e-3"))
            self.assertRaises(ValueError, parse_netlist, path, "SPEF", audit_signed=True)

    def test_spef_mirror_conflict_is_explicit_review_only(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)/"audit.spef"
            path.write_text(SPEF.replace("*2:4 *1:2 .004", "*2:4 *1:2 .008"))
            self.assertRaises(ValueError, parse_netlist, path, "SPEF", audit_signed=True)
            data = parse_netlist(path, "SPEF", audit_mirrors=True)
            self.assertEqual(data["mirrored_conflicts"], 1)
            self.assertEqual(data["raw_capacitor_records"], 4)
            self.assertIsNone(data["capacitance_ff"])
            for net in data["by_net"].values():
                self.assertEqual(net["mirrored_conflicts"], 1)
                self.assertIsNone(net["coupling_ff"])
                self.assertIsNone(net["capacitors"])
            path.write_text(SPEF.replace("*2:4 *1:2 .004", "*2:4 *3:2 .008"))
            self.assertRaises(ValueError, parse_netlist, path, "SPEF", audit_mirrors=True)

    def test_signed_dspf_is_explicit_review_only(self):
        body=DSPF.replace('*|DELIMITER :','*|DELIMITER :\n*|BUSBIT []').replace('leaf:A 150','leaf:A -15')
        with tempfile.TemporaryDirectory() as folder:
            p=Path(folder)/'audit.spf'
            p.write_text(body)
            self.assertRaises(ValueError,parse_netlist,p,'DSPF')
            values=parse_netlist(p,'DSPF',audit_signed=True)
            self.assertEqual(values['resistance_ohm'],45.)
            self.assertEqual(values['negative_resistors'],1)
            self.assertEqual(values['by_net']['input_pin']['negative_resistance_ohm'],-15.)
            p.write_text(body.replace('5e-16','-5e-16'))
            self.assertRaises(ValueError,parse_netlist,p,'DSPF',audit_signed=True)

    def same_values(self, rc):
        self.assertEqual((rc['nets'], rc['resistors'], rc['capacitors']), (2, 3, 3))
        self.assertEqual(rc['resistance_ohm'], 210.)
        self.assertAlmostEqual(rc['capacitance_ff'], 3.5)
        self.assertAlmostEqual(rc['coupling_ff'], 2.)
        self.assertEqual(rc['coupling_capacitors'], 1)
        rows = list(rc['by_net'].values())
        self.assertEqual(sorted(n['resistance_ohm'] for n in rows), [10, 200])
        self.assertEqual(sorted(n['capacitance_ff'] for n in rows), [1.5, 2.])
        self.assertAlmostEqual(sum(n['coupling_ff'] for n in rows), 2.)
        self.assertTrue(all(n['last_line'] >= n['first_line'] for n in rows))

    def test_spef_mirrors_and_units(self):
        r = self.parse(SPEF, "SPEF")
        self.same_values(r)
        self.assertEqual(r["by_net"]["src"]["raw_name"], "*1")
        self.assertEqual(r["by_net"]["dst"]["declared_ff"], 3.)

    def test_spef_single_sided_coupling_and_parallel_elements(self):
        once = SPEF.replace("2 *2:4 *1:2 .004\n", "")
        self.same_values(self.parse(once, "SPEF"))
        more = once.replace("2 *1:2 *2:4 .004", "2 *1:2 *2:4 .004\n3 *1:2 *2:4 .004")
        r = self.parse(more, "SPEF")
        self.assertEqual((r["capacitors"], r["coupling_capacitors"]), (4, 2))
        self.assertEqual(r["coupling_ff"], 4.)

    def test_dspf_terminals_instances_and_forward_reference(self):
        r = self.parse(DSPF, "DSPF")
        self.same_values(r)
        self.assertEqual(r["by_net"]["input_pin"]["raw_name"], "4")
        self.assertEqual(r["by_net"]["output_pin"]["raw_name"], "9")

    def test_spice_rc_components_case_insensitive(self):
        r = self.parse(SPICE, "SPICE")
        self.same_values(r)
        self.assertEqual(set(r["by_net"]), {"src", "dst"})

    def test_scalar_scales(self):
        r = self.parse("R1 a b 1MEG\nR2 b c 1m\nC1 b 0 2pF\nC2 a 0 50a\n.END\n", "SPICE")
        self.assertTrue(math.isclose(r["resistance_ohm"], 1e6+.001))
        self.assertAlmostEqual(r["capacitance_ff"], 2000.05)

    def test_bad_numbers_and_damaged_records(self):
        for v in ("-1", "NaN", "Inf", "1e9999", "1e-9999", "3:b:1", "{load}", "0.4foo"):
            for src, fmt in ((SPEF.replace(".05", v), "SPEF"),
                             (DSPF.replace("5e-16", v), "DSPF"),
                             (SPICE.replace("1.5e2", v), "SPICE")):
                with self.subTest(fmt=fmt, bad=v), self.assertRaises(ValueError):
                    self.parse(src, fmt)

    def test_reject_incomplete_and_unsupported(self):
        for bad, fmt in [
            (SPEF.rsplit("*END", 1)[0], "SPEF"),
            (SPEF.replace("2 *2:4 *1:2 .004", "2 *2:4 *1:2 .003"), "SPEF"),
            (SPEF.replace("*1:2 *2:4", "*8:2 *2:4"), "SPEF"),
            (SPEF.replace("*C_UNIT", "*UNKNOWN"), "SPEF"),
            (SPEF.replace("*D_NET *2", "*D_NET *1"), "SPEF"),
            (SPEF.replace("2 *1:2 *2:4", "1 *1:2 *2:4"), "SPEF"),
            (DSPF.split(".ENDS")[0], "DSPF"),
            (DSPF.replace(".ENDS stage", ".ENDS wrong"), "DSPF"),
            (DSPF.replace("*|S (4:3 12 5)", "*|S (4:3 12"), "DSPF"),
            (DSPF.replace("C2 4:3 9:2", "C2 4:3 floating"), "DSPF"),
            (SPICE.replace("R1 src", "R3 src"), "SPICE"),
            (SPICE.replace("C3 DST:2 GND 1fF", "C3 DST:2 GND"), "SPICE"),
            (SPICE.replace("R1", "L1"), "SPICE"),
            ("R1 a b 1\nC1 a 0 1p\n", "SPICE"),
            ("R1 a b 1\n.include example.lib\n.END\n", "SPICE"),
            ("*|NET a 1p\n.END\n", "DSPF"),
            ("*SPEF v\n*C_UNIT 1 PF\n*R_UNIT 1 OHM\n*D_NET a 0\n*END\n", "SPEF"),
            ("* header\n.END\n", "SPICE"), ("", "DSPF"), ("", "SPEF"), ("", "SPICE"),
            ("R0 a b 1\n.END\n", "UNKNOWN")
        ]:
            with self.subTest(fmt=fmt, case=bad[-32:]), self.assertRaises(ValueError):
                self.parse(bad, fmt)


if __name__ == "__main__":
    unittest.main()
