"""Finite functional simulation, input bounds and synthetic mismatches."""

from io import StringIO
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from sf_signoff.formal import sha
from sf_signoff.sim_logic import Circuit, elaborate, validate_source
from sf_signoff.simulate import simulate, stimuli
from verify_counter import DEFAULT, ROOT
from verify_rtl import prepare

ENGINE = shutil.which('yosys') or shutil.which('yowasp-yosys')


def cell(op, **pins):
    return dict(type='$_' + op + '_', connections={k: [v] for k, v in pins.items()})


def shift():
    ports = {k: dict(direction=direction, bits=bits)
             for k, direction, bits in [('clk', 'input', [2]), ('d', 'input', [3]),
                                        ('q', 'output', [4, 5])]}
    return dict(ports=ports, netnames={}, cells={
        'first': cell('DFF_P', C=2, D=3, Q=4), 'second': cell('DFF_P', C=2, D=4, Q=5)})


class FunctionalSimulation(unittest.TestCase):
    def test_state_updates_and_vcd(self):
        rtl, vcd = Circuit(shift()), StringIO()
        rows = [({'d': 1}, {}), ({'d': 0}, {}), ({'d': 1}, {})]
        result = simulate(rtl, None, rows, vcd)
        self.assertEqual(result['status'], 'SIMULATED')
        self.assertEqual(result['comparisons'], 0)
        self.assertEqual(result['preview'][0]['values'], ['1', '2', '1'])
        self.assertIn('$var wire 2 v0 q [1:0] $end', vcd.getvalue())
        self.assertIn('#5\nb01 v0\n', vcd.getvalue())

    def test_mutated_gate_and_expected_values(self):
        flipped = shift()
        flipped['cells']['inv'] = cell('NOT', A=3, Y=6)
        flipped['cells']['first'] = cell('DFF_P', C=2, D=6, Q=4)
        rows = [({'d': 1}, {}), ({'d': 0}, {})]
        result = simulate(Circuit(shift()), Circuit(flipped), rows, StringIO())
        self.assertEqual((result['status'], result['mismatches']), ('FAIL', 2))
        self.assertEqual(result['first_mismatch'],
                         dict(source='rtl', cycle=1, signal='q', expected='1', actual='0'))
        rows = [({'d': 1}, {'q': 1}), ({'d': 0}, {'q': 0})]
        result = simulate(Circuit(shift()), None, rows, StringIO())
        self.assertEqual((result['status'], result['mismatches']), ('FAIL', 1))
        self.assertEqual(result['first_mismatch']['source'], 'vector')
        self.assertEqual(result['first_mismatch']['cycle'], 2)

    def test_flattens_gate_buses_and_accepts_even_inverter_tree(self):
        gate = shift()
        del gate['ports']['q']
        gate['ports']['q0'] = dict(direction='output', bits=[4])
        gate['ports']['q1'] = dict(direction='output', bits=[5])
        gate['cells'].update(m=cell('NOT', A=2, Y=6), n=cell('NOT', A=6, Y=7))
        gate['cells']['first']['connections']['C'] = [7]
        rtl = Circuit(shift())
        result = simulate(rtl, Circuit(gate, shift()), list(stimuli(rtl, 64)), StringIO())
        self.assertEqual(result['status'], 'PASS')
        self.assertEqual(result['comparisons'], 64)
        self.assertEqual(len(result['preview'][0]['values']), 32)
        gate['cells']['first']['connections']['C'] = [6]
        self.assertRaises(ValueError, Circuit, gate, shift())

    def test_invalid_sources_and_graphs(self):
        for code in (b'initial q=0;', b'\x60include "path"', b'$readmemh(path,mem);',
                     b'\\escaped', b'wire [999999:0] y;', b"assign y=1'bx;",
                     b'assume(q);', b'assign #5 y=a;', b'/* unterminated', b'\x00',
                     b'// synopsys translate_off', b'assign q=8\x27b10??_0100;'):
            with self.subTest(code=code):
                self.assertRaises(ValueError, validate_source, code)
        validate_source(b'// $readmemh\nmodule a; /* "x" */ endmodule')
        validate_source(b"assign y = a == 2'd1 ? x : b;")
        for bad in (cell('DFF_P', C=3, D=3, Q=4), cell('DFF_P', C=2, D='x', Q=4),
                    cell('DFF_P', C=2, D=2, Q=4),
                    cell('DFF_N', C=2, D=3, Q=4), cell('NOT', A=4, Y=4),
                    cell('AND', A=2, B=3, Y=5), cell('NOT', A=6, Y=4)):
            graph = shift()
            graph['cells']['first'] = bad
            self.assertRaises(ValueError, Circuit, graph)
        self.assertRaises(ValueError, elaborate, 'unused', b'', 'a; script injected')
        self.assertRaises(ValueError, elaborate, 'unused', b'', 'a', {'x': '2; script'})

    def test_strict_vectors(self):
        dut = Circuit(shift())
        row = b'{"vectors":[{"inputs":{"d":"0x1"},"expect":{"q":"01"}}]}'
        self.assertEqual(list(stimuli(dut, raw=row)), [({'d': 1}, {'q': 1})])
        for raw in (row.replace(b'0x1', b'0x2'), row.replace(b'"d"', b'"clk"'),
                    row.replace(b'"q"', b'"d"'), row.replace(b'"01"', b'true'),
                    row.replace(b'"d"', b'"d":0,"d"'), b'{"vectors":[]}',
                    b'{"vectors":[{"inputs":{}}]}', b'{}'):
            with self.assertRaises(ValueError):
                list(stimuli(dut, raw=raw))
        for cycles in (0, 4097):
            with self.assertRaises(ValueError):
                list(stimuli(dut, cycles))
        with self.assertRaises(ValueError):
            list(stimuli(dut, 2, row))


@unittest.skipUnless(ENGINE, 'Yosys or YoWASP-Yosys required for integration')
class SimulationCli(unittest.TestCase):
    def invoke(self, stage, source, out, *args):
        command = [sys.executable, '-I', '-B', ROOT/'scripts/sf_signoff/simulate.py',
                   stage, source, out, *args]
        run = subprocess.run(command, capture_output=True, timeout=180)
        self.assertEqual(run.returncode, 0, run.stderr.decode('utf-8', 'replace'))
        result = json.loads(run.stdout)
        self.assertEqual(result, json.loads((out/'manifest.json').read_bytes()))
        self.assertFalse(result['release_allowed'])
        self.assertEqual(result['files']['wave.vcd'], sha((out/'wave.vcd').read_bytes()))
        return result

    def test_alu_expectations_and_counter(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            rtl = ROOT/'examples/rtl'
            result = self.invoke('rtl', rtl/'counter32.v', base/'ctr', '--cycles', '4')
            self.assertEqual(result['status'], 'SIMULATED')
            self.assertEqual(result['preview'][0]['values'], ['%08x' % i for i in range(4)])
            path = base/'stimuli.json'
            vectors = [dict(inputs=dict(a=255, b=2, op=i), expect=dict(y=y))
                       for i, y in enumerate((1, 253, 2, 253))]
            for idx, status in enumerate(('PASS', 'FAIL')):
                path.write_text(json.dumps(dict(vectors=vectors)), encoding='utf-8')
                result = self.invoke('rtl', rtl/'alu8.v', base/str(idx), '--vectors', path,
                                     '--top', 'alu8')
                self.assertEqual(result['binding']['vectors_sha256'], sha(path.read_bytes()))
                self.assertEqual(result['status'], status)
                vectors[0]['expect']['y'] = 0

    def test_parameter_overrides_and_gate_mutation(self):
        src = validate_source(b'module inc #(parameter W=4)(input [W-1:0] x, '
                              b'output [W-1:0] y); assign y=x+1; endmodule')
        _, ref = elaborate(ENGINE, src, 'inc', {'W': 2})
        self.assertEqual(len(ref['ports']['y']['bits']), 2)
        _, mutated = elaborate(ENGINE, src.replace(b'x+1', b'x-1'), 'inc', {'W': 2})
        gold = Circuit(ref)
        result = simulate(gold, Circuit(mutated, ref), list(stimuli(gold, 4)), StringIO())
        self.assertEqual(result['status'], 'FAIL')
        self.assertEqual(result['mismatches'], 4)

    @unittest.skipUnless(DEFAULT.is_file(), 'Build sf-cli to check database handoff')
    def test_synthesis_and_routed_database(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            project = prepare(base/'input', 'counter32')
            subprocess.run([DEFAULT, 'db', 'build', project, base/'run'],
                           check=True, capture_output=True, timeout=120)
            db = base/'run/db'
            for revision, args in ((1, []), (3, ['--route'])):
                result = self.invoke('gate', db, base/f'out{revision}', *args)
                self.assertEqual(result['status'], 'PASS')
                self.assertEqual(result['comparisons'], 32)
                self.assertEqual(result['binding']['stage_head'],
                                 sha((db/f'r{revision}/manifest.json').read_bytes()))
                self.assertEqual(result['preview'][0]['values'], result['preview'][1]['values'])


if __name__ == '__main__':
    unittest.main()
