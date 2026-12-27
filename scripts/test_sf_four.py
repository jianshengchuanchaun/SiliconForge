"""Four-state and generated-testbench regressions on public synthetic designs."""

from io import StringIO
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from sf_signoff.formal import sha
from sf_signoff.sim_four import Circuit4, evaluate, run, word
from sf_signoff.sim_logic import validate_source
from sf_signoff.testbench import logic_bits, plan, write_bench
from verify_counter import DEFAULT, ROOT
from verify_rtl import prepare


def shift():
    ports = {k: dict(direction=direction, bits=bits)
             for k, direction, bits in [('clk', 'input', [2]), ('d', 'input', [3]),
                                        ('q', 'output', [4, 5])]}
    return dict(ports=ports, netnames={}, cells={
        'bank': dict(type='$dff', parameters=dict(CLK_POLARITY='1'),
                     connections=dict(CLK=[2], D=[3, 4], Q=[4, 5]))})


class FourState(unittest.TestCase):
    def test_bits_and_ambiguous_input(self):
        self.assertEqual(logic_bits('0b1_xz'.replace('_', ''), 5), '001xz')
        self.assertEqual(logic_bits('0XfZ', 8), '1111zzzz')
        self.assertEqual(logic_bits('Z', 3), 'zzz')
        self.assertEqual(logic_bits('0xa', 4), '1010')
        self.assertEqual(logic_bits('10', 4), '1010')
        for arg in ('0b2', '0xza', '0b11111', '0x10', -1, 16, False, 'X; endmodule'):
            self.assertRaises(ValueError, logic_bits, arg, 4)
        for data in (b'{"vectors":[{"inputs":{"d":1,"d":0}}]}',
                     b'{"vectors":[{"inputs":{"clk":0,"d":1}}]}',
                     b'{"vectors":[{"inputs":{"d":1},"expect":{"bad":"z"}}]}'):
            self.assertRaises(ValueError, plan, Circuit4(shift()), 'dut', b'', None, data)

    def test_four_state_operators(self):
        def calc(op, a, b='', w=1, s=''):
            return word('$' + op, a, b, s, w)
        for other in '01xz':
            self.assertEqual(calc('and', '0', other), '0')
            self.assertEqual(calc('or', '1', other), '1')
            self.assertEqual(calc('xor', 'z', other), 'x')
        self.assertEqual(calc('not', '10xz', w=4), '01xx')
        self.assertEqual(calc('add', '010z', '0000', 4), 'xxxx')
        self.assertEqual(calc('eq', 'x1', '00'), '0')
        self.assertEqual(calc('ne', '10', '1z'), 'x')
        self.assertEqual(calc('eqx', 'x1', 'x1'), '1')
        self.assertEqual(calc('nex', 'x1', 'z1'), '1')
        self.assertEqual(calc('logic_and', '1z', '01'), '1')
        self.assertEqual(calc('logic_or', '0x', '00'), 'x')
        self.assertEqual(calc('mux', 'z0x1', 'z111', 4, 'x'), 'zxx1')
        self.assertEqual(calc('mux', 'xz', '10', 2, '0'), 'xz')
        self.assertEqual(calc('reduce_or', 'z0'), 'x')
        self.assertEqual(calc('reduce_and', 'z0'), '0')
        self.assertEqual(calc('shl', 'xz01', '01', 4), 'z010')
        self.assertEqual(calc('shr', 'xz01', '00', 4), 'xz01')
        self.assertEqual(word('$sshr', '1001', '10', '', 4, True), '1110')
        self.assertEqual(calc('div', '11', '00', 2), 'xx')
        self.assertEqual(word('$div', '1001', '0010', '', 4, True, True), '1101')

    def test_unknown_register_and_literal_high_impedance(self):
        vcd = StringIO()
        rows = [({'d': '1'}, {'q': 'x1'}), ({'d': 'z'}, {'q': '1z'}),
                ({'d': '0'}, {'q': 'z0'})]
        result, _ = evaluate(Circuit4(shift()), None, rows, vcd)
        self.assertEqual(result['status'], 'INCONCLUSIVE')
        self.assertEqual((result['mismatches'], result['unknown_samples']), (0, 3))
        self.assertEqual((result['x_bits'], result['z_bits']), (1, 2))
        self.assertEqual(result['first_unknown']['cycle'], 1)
        self.assertIn('#0\nbxx v0\n', vcd.getvalue())
        self.assertIn('#15\nb1z v0\n', vcd.getvalue())
        result, _ = evaluate(Circuit4(shift()), Circuit4(shift()), rows, StringIO())
        self.assertEqual(result['status'], 'INCONCLUSIVE')
        rows[0][1]['q'] = '01'
        result, _ = evaluate(Circuit4(shift()), None, rows, StringIO())
        self.assertEqual(result['status'], 'FAIL')
        self.assertEqual(result['first_mismatch']['actual'], '0bx1')

    def test_no_external_tasks_or_ambiguous_drivers(self):
        for data in (b'\x60include "untrusted.v"', b'$readmemh(name,a)', b'initial q=0;',
                     b'always @(x) #1 q=d;', b'casex (v)', b'wire [999999:0] bus;'):
            self.assertRaises(ValueError, validate_source, data, four=True)
        self.assertRaises(ValueError, validate_source, b"assign z=1'bz;")
        validate_source(b"assign z=1'bz;", four=True)
        duplicate = shift()
        duplicate['cells']['extra'] = duplicate['cells']['bank']
        self.assertRaises(ValueError, Circuit4, duplicate)
        inverted = shift()
        inverted['cells']['bank']['parameters']['CLK_POLARITY'] = '0'
        self.assertRaises(ValueError, Circuit4, inverted)
        unexpected = shift()
        unexpected['cells']['bank']['type'] = '$adlatch'
        self.assertRaises(ValueError, Circuit4, unexpected)

    def test_generic_testbench_never_invents_reference(self):
        with tempfile.TemporaryDirectory() as tmp:
            c = Circuit4(shift())
            rows, encoded, origin = plan(c, 'counter32', b'different', 8, None, bench=True)
            self.assertEqual(origin, 'structural')
            self.assertFalse(any(expected for _, expected in rows))
            report = write_bench(Path(tmp), 'counter32', c, rows, encoded)
            bench = (Path(tmp) / 'tb.v').read_text()
            self.assertIn('SF_TB SIMULATED', bench)
            self.assertIn('unknowns = unknowns + 1', bench)
            self.assertEqual(report['files']['vectors.json'], sha(encoded))
            self.assertRaises(FileExistsError, write_bench, Path(tmp), 'counter32', c, rows, encoded)


@unittest.skipUnless(shutil.which('yosys') or shutil.which('yowasp-yosys'), 'Yosys required')
class FourStateIntegration(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def test_real_xz_if_and_ternary(self):
        design = self.root / 'd.v'
        design.write_text("""module d(input clk, en, d, output reg q, output z, isp);
          always @(posedge clk) if(en) q<=d;
          assign z = en ? d : 1'bz;
          assign isp = (d === 1'bx);
        endmodule""", encoding='ascii')
        vectors = self.root / 'stim.json'
        vectors.write_text(json.dumps(dict(vectors=[
            dict(inputs=dict(en=0, d='x'), expect=dict(q='x', z='z', isp=1)),
            dict(inputs=dict(en=1, d=1), expect=dict(q=1, z=1, isp=0)),
            dict(inputs=dict(en='x', d=0), expect=dict(q=1, z='x', isp=0))])), encoding='ascii')
        r = run('rtl', design, self.root/'four', vectors=vectors)
        self.assertEqual((r['status'], r['mismatches'], r['unknown_samples']), ('INCONCLUSIVE', 0, 3))
        self.assertEqual(r['binding']['vectors_sha256'], sha(vectors.read_bytes()))
        self.assertRaises(ValueError, run, 'rtl', design, self.root/'four')

    def test_cli_generates_and_replays_checked_counter(self):
        design = ROOT / 'examples/rtl/counter32.v'
        out = self.root / 'bench'
        proc = subprocess.run([sys.executable, '-I', '-B', ROOT/'scripts/sf_signoff/sim_four.py',
                               'bench', design, out, '--cycles', '8'],
                              capture_output=True, check=True, timeout=180)
        b = json.loads(proc.stdout)
        self.assertEqual(b, json.loads((out/'manifest.json').read_bytes()))
        self.assertEqual(b['status'], 'GENERATED')
        self.assertEqual((b['comparisons'], b['expected_samples']), (0, 8))
        self.assertFalse(b['simulated'] or b['release_allowed'])
        self.assertIsNone(b['binding']['vectors_sha256'])
        self.assertIn("!== 32'b", (out/'tb.v').read_text())
        for name, digest in b['files'].items():
            self.assertEqual(sha((out/name).read_bytes()), digest)
        r = run('rtl', design, self.root/'rtl', vectors=out/'vectors.json')
        self.assertEqual((r['status'], r['comparisons'], r['unknown_samples']), ('PASS', 8, 0))
        self.assertEqual(r['files']['tb.v'], b['files']['tb.v'])
        self.assertIn('b' + ('x'*32), (self.root/'rtl/wave.vcd').read_text())
        if shutil.which('iverilog') and shutil.which('vvp'):
            exe = self.root/'test.vvp'
            subprocess.run(['iverilog', '-g2012', '-s', 'sf_tb', '-o', exe, design, out/'tb.v'],
                           check=True, timeout=60)
            result = subprocess.check_output(['vvp', exe], timeout=60)
            self.assertIn(b'SF_TB PASS cycles=8 comparisons=8 mismatches=0 unknown_samples=0', result)

    @unittest.skipUnless(DEFAULT.is_file(), 'Build sf-cli for database checks')
    def test_gate_from_mapped_checkpoint(self):
        project = prepare(self.root/'project', 'counter32')
        subprocess.run([DEFAULT, 'db', 'build', project, self.root/'run'], capture_output=True,
                       check=True, timeout=120)
        db = self.root/'run/db'
        vectors = ROOT/'examples/rtl/counter-vectors.json'
        result = run('gate', db, self.root/'gate', vectors=vectors)
        self.assertEqual((result['status'], result['comparisons']), ('PASS', 12))
        self.assertEqual(result['unknown_samples'], 0)
        self.assertEqual(result['binding']['stage_head'], sha((db/'r1/manifest.json').read_bytes()))
        self.assertEqual(result['testbench_target'], 'gate')
        self.assertIn('.q0(', (self.root/'gate/tb.v').read_text())


if __name__ == '__main__':
    unittest.main()
