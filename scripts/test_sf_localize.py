"""Cross-probe and repair regressions on synthetic, isolated checkpoints."""
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from sf_signoff import localize, logic_repair as repair, stage_netlist
from sf_signoff.formal import sha
from verify_counter import DEFAULT, BINARY, ROOT
from verify_rtl import prepare
from verify_db import invoke, read


class EndpointTests(unittest.TestCase):
    def test_assignment_line_and_scope(self):
        text = """// module dut; assign y = x; endmodule
module earlier; assign y = 0; endmodule
module dut;
   /* 中文 assign y = other; */
   assign y[3:2] = x[1:0];
   assign y[1:0] = x[3:2];
endmodule"""
        for bit, line in [(3, 5), (1, 6)]:
            hit = localize._source(text, 'dut', 'y', bit)
            self.assertEqual((hit['rtl_line'], hit['rtl_column']), (line, 11))
            self.assertEqual(hit['rtl_source_kind'], 'assignment')
        self.assertFalse(localize._source(text, 'dut', 'no_match', 1))

    def test_hierarchical_register(self):
        rtl = b'module top; endmodule\nmodule bank;\n  always @(posedge clk) count <= d;\nendmodule'
        state = dict(top='top', ports=['clk'], instances=[
            dict(master='ff', name='u1', pins={'Q': 'q', 'D': 'next'})],
            registers=[dict(name='sfh1_count', q=['q'])],
            hierarchy=dict(instances=[dict(module='top', path='top'), dict(module='bank', path='top.u')]))
        context = dict(binding={'stage_head':'a'}, rtl=rtl, cells={'ff': {'output': 'Q'}},
                       synth=state, rtl_file='count.v')
        data = localize.analyze(context, dict(stage='syn', status='DIFFERENT', mismatches=['next_0']))
        row, = data
        self.assertEqual((row['rtl_line'], row['rtl_column'], row['rtl_path']), (3, 25, 'top.u'))
        self.assertIsNone(row['bbox_dbu'])

    def test_missing_coordinates_are_not_marked_localized(self):
        proof = dict(status='DIFFERENT', findings=[dict(rtl_line=17, bbox_dbu=None)],
                     top='alu8', stage='syn', binding={})
        self.assertEqual(localize.report(proof, b'{}')['status'], 'PARTIAL')

    def test_unrecognized_damage_never_patches(self):
        candidate = {'synth': {'outputs': ['y']}, 'build': {}}
        with self.assertRaises(ValueError):
            repair._patch(candidate, 3, dict(status='LOCALIZED', proof_status='DIFFERENT',
                                              findings=[{'confidence': 'mismatch_endpoint'}]), {})
        self.assertEqual(candidate['build'], {})


EXE = next((p for p in (ROOT/BINARY, ROOT/'target/release'/BINARY, DEFAULT) if p.is_file()), None)


@unittest.skipUnless(EXE, 'Build the SiliconForge CLI to exercise isolated copies')
class RepairTests(unittest.TestCase):
    def setUp(self):
        try:
            stage_netlist.setup_engine()
            __import__('z3')
        except (ValueError, ImportError):
            self.skipTest('Yosys and Z3 required')
        sandbox = tempfile.TemporaryDirectory()
        self.addCleanup(sandbox.cleanup)
        self.root = Path(sandbox.name)
        project = prepare(self.root/'project', 'alu8')
        invoke(EXE, 'db', 'build', project, self.root/'flow')
        self.db = self.root/'flow/db'
        self.initial = self.inventory(self.db)

    @staticmethod
    def inventory(db):
        return {p.relative_to(db): sha(p.read_bytes()) for p in db.rglob('*') if p.is_file()}

    def test_all_faults_and_exact_repair(self):
        for case in repair.FAULTS:
            with self.subTest(case=case):
                dest = self.root/case
                result = repair.run(self.db, dest, case, restore_db=True)
                self.assertEqual(read(dest/'manifest.json'), result)
                self.assertEqual(result['status'], 'REPAIRED', result)
                expected = 'INCONCLUSIVE' if case == 'missing-via' else 'DIFFERENT'
                self.assertEqual(result['before_status'], expected)
                self.assertEqual(result['after_status'], 'EQUIVALENT')
                self.assertEqual(result['proved'], 8)
                self.assertEqual(result['localization'], 'LOCALIZED')
                for hit in result['findings']:
                    self.assertEqual((hit['rtl_file'], hit['rtl_line']), ('alu8.v', 8))
                    self.assertEqual(hit['dbu_per_micron'], 2000)
                    x, y, right, top = hit['bbox_dbu']
                    self.assertTrue(x < right and y < top and hit['instance'])
                self.assertFalse(result['release_allowed'])
                self.assertEqual(result['physical_verification'], 'NOT_RUN')
                self.assertEqual(self.inventory(self.db), self.initial)
                restored = dest/'repaired'
                self.assertEqual(self.inventory(restored),
                                 {k:h for k,h in self.initial.items() if k.parts[0] in {'r0','r1','r2','r3'}})
                status = invoke(EXE, 'db', 'status', restored)
                self.assertEqual(status['revision'], 3)
                if case == 'missing-via':
                    invoke(EXE, 'db', 'step', restored, 'stream', status['head'], 'repair-test')
                    self.assertEqual((restored/'r4/artifacts/layout.gds').read_bytes(),
                                     (self.db/'r4/artifacts/layout.gds').read_bytes())

    def test_external_proof_and_stale_checkpoint(self):
        dest = self.root/'exchange'
        repair.run(self.db, dest, 'swap-outputs')
        result = localize.run(dest/'faulty', dest/'before', self.root/'trace')
        self.assertEqual(result['status'], 'LOCALIZED')
        self.assertEqual({i['net'] for i in result['findings']}, {'y0', 'y1'})
        self.assertEqual(result['binding']['proof_sha256'], sha((dest/'before/manifest.json').read_bytes()))
        self.assertTrue(result['witness_replayed'])
        forged = self.root/'forged'
        forged.mkdir()
        report = read(dest/'before/manifest.json')
        report['mismatches'] = ['port_fabricated']
        localize.save(forged/'manifest.json', report)
        with self.assertRaisesRegex(ValueError, 'Invalid SAT witness'):
            localize.run(dest/'faulty', forged, self.root/'untrusted')
        self.assertFalse((self.root/'untrusted/manifest.json').exists())
        with self.assertRaisesRegex(ValueError, 'different checkpoint'):
            localize.run(self.db, dest/'before', self.root/'wrong')
        with self.assertRaises((OSError, ValueError)):
            repair.run(self.db, dest, 'swap-outputs')
        with self.assertRaises(ValueError):
            repair.run(self.db, self.db/'sub', 'swap-outputs')
        second = repair.run(dest/'faulty', self.root/'independent', reference=self.db)
        self.assertEqual((second['injection'], second['status']), (None, 'REPAIRED'))
        self.assertEqual(self.inventory(self.db), self.initial)

    def test_unrelated_change_is_not_accepted(self):
        out = self.root/'subset'
        h = repair._history(self.db)
        state = repair._state(self.db, h, 3)
        repair._challenge(state, 'swap-outputs', repair._inputs(self.db, h))
        state['build']['counts']['extra'] = 1
        repair._snapshot(self.db, h, out, 3, repair._serialized(state), fault=True)
        result = repair.run(out, self.root/'refusal', reference=self.db)
        self.assertEqual(result['status'], 'INCONCLUSIVE')
        self.assertIn('Additional differences', result['reason'])
        self.assertFalse((self.root/'refusal/repaired').exists())
        self.assertEqual(self.inventory(self.db), self.initial)


if __name__ == '__main__':
    unittest.main()
