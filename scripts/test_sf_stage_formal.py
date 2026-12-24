"""Offline equivalence regressions. Build the CLI for checkpoint tests."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from sf_signoff import formal, stage_formal, stage_netlist
from sf_signoff.stage_route import _no_signal_shorts
from verify_counter import BINARY, DEFAULT, ROOT
from verify_rtl import prepare
from verify_db import invoke, read


class ProofInputs(unittest.TestCase):
    def test_forbid_external_input_before_compiling(self):
        with tempfile.TemporaryDirectory() as tmp, patch('subprocess.run') as compile_hdl:
            folder = Path(tmp)
            for body in (b'\x60include "other.v"', b'$readmemh(name, data)',
                         b'$system(task)', b'$fopen(name)', b'$display(42)'):
                (folder / 'gold.v').write_bytes(b'module dut; initial ' + body + b'; endmodule')
                with self.assertRaises(ValueError):
                    formal.lower('yosys', folder, 'gold', 'dut')
            compile_hdl.assert_not_called()

    def test_hierarchical_state_correspondence(self):
        synth = dict(top='dut', clock='clk', registers=[dict(name='sfh1_word', width=2,
                     q=['sf_q0', 'sf_q1'])], hierarchy=dict(instances=[
                         dict(path='dut'), dict(path='dut.bank')]))
        config, raw, names = stage_formal._state(synth, None)
        self.assertEqual(json.loads(raw), config)
        self.assertEqual(config['state_lsb_first'], ['bank.word'])
        self.assertEqual(names, ['sf_q0', 'sf_q1'])

    def test_detect_contacts_on_both_axes(self):
        traces = [((0, 0, 5, 4), 'n'), ((5, 2, 9, 5), 'm')]
        for vertical in (True, False):
            with self.assertRaisesRegex(ValueError, 'contact'):
                _no_signal_shorts(traces, vertical)
            _no_signal_shorts([(rect, 'n') for rect, _ in traces], vertical)


EXE = next((p for p in (ROOT / BINARY, ROOT / 'target/release' / BINARY, DEFAULT)
            if p.is_file()), None)


@unittest.skipUnless(EXE, 'Build SiliconForge for database tests')
class Checkpoints(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def build(self, top):
        project = prepare(self.root / 'project', top)
        invoke(EXE, 'db', 'build', project, self.root / 'flow')
        self.db = self.root / 'flow/db'

    def proof(self, stage, name):
        try:
            stage_netlist.setup_engine()
            __import__('z3')
        except (ValueError, ImportError):
            self.skipTest('Install yosys or yowasp-yosys and z3-solver for SAT tests')
        out = self.root / name
        result = stage_formal.run(self.db, stage, out)
        self.assertEqual(result, read(out / 'manifest.json'))
        self.assertFalse(result['release_allowed'])
        rev = 'r1' if stage == 'syn' else 'r3'
        self.assertEqual(result['binding']['stage_head'],
                         formal.sha((self.db / rev / 'manifest.json').read_bytes()))
        self.assertEqual(result['binding']['state_map_sha256'],
                         formal.sha((out / 'state-map.json').read_bytes()))
        return result

    def replace_route(self, build):
        # Re-seal a deliberately faulty synthetic r3, keeping the copied
        # synthesis text and the r4 stream export unchanged as controls.
        d = self.db / 'r3'
        state = read(d / 'state.json')
        state['build'] = build
        payload = [state[k] for k in ('schema', 'phase', 'project_sha256', 'synth', 'build')]
        state['state_sha256'] = formal.sha(json.dumps(payload, sort_keys=True,
                                                       separators=(',', ':')).encode())
        raw = json.dumps(state).encode()
        (d / 'state.json').write_bytes(raw)
        manifest = read(d / 'manifest.json')
        manifest['files']['state.json'] = formal.sha(raw)
        (d / 'manifest.json').write_text(json.dumps(manifest), encoding='utf8')

    def test_counter_proofs(self):
        self.build('counter32')
        for stage in ('syn', 'route'):
            result = self.proof(stage, stage)
            self.assertEqual(result['status'], 'EQUIVALENT', result)
            self.assertEqual(result['proved'], 64)
            self.assertEqual(result['comparisons'], 64)
            self.assertEqual(result['state_bits'], 32)

    def test_route_uses_actual_output_connections(self):
        self.build('alu8')
        control = self.proof('route', 'good')
        self.assertEqual(control['status'], 'EQUIVALENT', control)
        self.assertEqual(control['proved'], 8)
        build = read(self.db / 'r3/state.json')['build']
        swap = {'y0': 'y1', 'y1': 'y0'}
        for group, key in [('labels', 'text'), ('wires', 'net'), ('pin_access', 'net')]:
            for obj in build[group]:
                obj[key] = swap.get(obj[key], obj[key])
        self.replace_route(build)
        bad = self.proof('route', 'bad')
        self.assertEqual(bad['status'], 'DIFFERENT', bad)
        self.assertIn('port_y0', bad['mismatches'])
        self.assertIn('port_y1', bad['mismatches'])
        self.assertTrue(bad['counterexample'])
        self.assertEqual(self.proof('syn', 'control')['status'], 'EQUIVALENT')

    def test_missing_via_and_tampered_snapshot(self):
        self.build('alu8')
        build = read(self.db / 'r3/state.json')['build']
        first = build['pin_access'][0]['net']
        build['wires'].remove(next(w for w in build['wires']
                                   if w['net'] == first and w['kind'] == 'via'))
        self.replace_route(build)
        bad = stage_formal.run(self.db, 'route', self.root / 'open')
        self.assertEqual(bad['status'], 'INCONCLUSIVE')
        self.assertIn('via', bad['reason'])
        self.assertEqual(bad['proved'], 0)
        with (self.db / 'r1/state.json').open('ab') as f:
            f.write(b' ')
        with self.assertRaisesRegex(ValueError, 'sealing'):
            stage_netlist.load_stage(self.db, 'syn')


if __name__ == '__main__':
    unittest.main()
