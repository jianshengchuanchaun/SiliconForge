"""Delay replay regressions using only synthetic cells and pinned sample designs."""
from collections import Counter
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

from sf_signoff import sdf, sdf_codec, sdf_model
from sf_signoff.formal import sha
from verify_counter import DEFAULT, ROOT
from verify_rtl import prepare

ENGINE = shutil.which('yosys') or shutil.which('yowasp-yosys')


class DelayMath(unittest.TestCase):
    def test_loaded_fork(self):
        total, delays = sdf_model.elmore('a', {'b': 3, 'c': 4},
            {'a': 1, 'n': 2, 'b': 1, 'c': 1}, [('a', 'n', 100), ('n', 'b', 20), ('n', 'c', 40)])
        self.assertEqual(total, 12)
        self.assertAlmostEqual(delays['b'], 1.18)
        self.assertAlmostEqual(delays['c'], 1.30)
        with self.assertRaises(ValueError):
            sdf_model.elmore('a', {'b': 3}, {'a': 1, 'b': 2, 'n': 1},
                             [('a', 'n', 10), ('n', 'a', 20)])

    def test_slew_and_load(self):
        stats = Counter()
        lut = dict(x=[1, 5], y=[10, 20], values=[10, 30, 50, 70])
        self.assertEqual(sdf_model.lut(lut, 2, 15, stats), 30)
        self.assertEqual(sdf_model.lut(lut, 0, 50, stats), 30)
        self.assertEqual(stats['clamped_axes'], 2)

    def test_picosecond_fields(self):
        self.assertEqual(sdf_codec._value(['1.234:2.001:3']), 2001)
        for value in ('-2', '0.0001', '3:2:1', '1::2', 'NaN'):
            with self.assertRaises(ValueError):
                sdf_codec._value([value])


@unittest.skipUnless(DEFAULT.is_file(), 'Build sf-cli for checkpoint tests')
class Annotation(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        cls.work = Path(tmp.name)
        p = prepare(cls.work / 'source', 'counter32')
        subprocess.run([DEFAULT, 'db', 'build', p, cls.work/'flow'],
                       capture_output=True, check=True, timeout=120)
        cls.db = cls.work/'flow/db'
        cls.model, _ = sdf_model.load(cls.db)
        cls.data = sdf_codec.encode(cls.model)

    def test_full_roundtrip_and_rejections(self):
        m, raw = self.model, self.data
        self.assertEqual((m.arcs, m.wires, m.checks), sdf_codec.decode(m, raw))
        self.assertEqual(len(m.checks), 32)
        first = next(line for line in raw.splitlines() if b'INTERCONNECT' in line)
        for alternate in [b'', first + b'\n' + first, first.replace(b'clk', b'unknown')]:
            with self.assertRaises(ValueError):
                sdf_codec.decode(m, raw.replace(first, alternate))
        for before, after in [(b'1ps', b'1ns'), (b'sf-', b'other-'),
                              (b'counter32', b'other'), (b'ABSOLUTE', b'INCREMENT'),
                              (b'IOPATH', b'UNKNOWN'), (b'SETUPHOLD', b'HOLD')]:
            with self.assertRaises(ValueError):
                sdf_codec.decode(m, raw.replace(before, after, 1))
        for data in [raw.rstrip()[:-1], raw + b' garbage', raw + raw, b'(' * 1000]:
            with self.assertRaises(ValueError):
                sdf_codec.decode(m, data)
        with self.assertRaises(ValueError):
            sdf_model.load(self.db, 'nonexistent')

    @unittest.skipUnless(ENGINE, 'Yosys or YoWASP-Yosys required')
    def test_cli_and_timed_changes(self):
        trace = ROOT/'examples/rtl/counter-vectors.json'
        out = self.work/'actual'
        result = subprocess.run([sys.executable, '-I', '-B', ROOT/'scripts/sf_signoff/sdf.py',
                                 self.db, out, '--vectors', trace], capture_output=True, timeout=180)
        self.assertEqual(result.returncode, 0, result.stderr.decode(errors='replace'))
        manifest = json.loads(result.stdout)
        self.assertEqual(manifest, json.loads((out/'manifest.json').read_bytes()))
        self.assertEqual((out/'design.sdf').read_bytes(), self.data)
        self.assertEqual(manifest['status'], 'PASS')
        self.assertEqual(manifest['coverage_pct'], 100.)
        self.assertEqual(manifest['clock_edges'], 32*6)
        self.assertFalse(manifest['release_allowed'])
        self.assertEqual(manifest['binding']['vectors_sha256'], sha(trace.read_bytes()))
        self.assertEqual(manifest['binding']['stage_head'], sha((self.db/'r3/manifest.json').read_bytes()))
        for n, h in manifest['files'].items():
            self.assertEqual(sha((out/n).read_bytes()), h)
        with self.assertRaises(ValueError):
            sdf.run(self.db, out)
        original = self.data
        slow = re.sub(rb'(INTERCONNECT \S+ q0) \([^)]+\) \([^)]+\)',
                      rb'\1 (1500) (1500)', original)
        self.assertNotEqual(slow, original)
        delay = self.work/'slow.sdf'
        delay.write_bytes(slow)
        bad = sdf.run(self.db, self.work/'late', sdf=delay, vectors=trace)
        self.assertEqual(bad['annotation'], 'imported')
        self.assertEqual(bad['delays_changed'], 1)
        self.assertEqual(bad['status'], 'FAIL')
        self.assertEqual(bad['first_mismatch']['cycle'], 2)
        self.assertEqual(bad['first_mismatch']['signal'], 'q')
        self.assertEqual(bad['first_mismatch']['bit'], 0)
        self.assertEqual(bad['first_mismatch']['scalar_port'], 'q0')
        self.assertEqual(bad['first_mismatch']['driver_pin'], 'u_dff_0/Q')
        self.assertEqual(bad['first_mismatch']['output_wire_fs'], [1500000, 1500000])
        self.assertEqual(bad['changed_paths'][0]['kind'], 'INTERCONNECT')
        self.assertEqual(bad['changed_paths'][0]['path'], ['u_dff_0/Q', 'q0'])
        # In this fixture q0 is driven by the first DFF. The output transition
        # must shift by the full 1.5 ns while the input stimulus stays unchanged.
        def first_high(path):
            for row in path.read_text().splitlines():
                if row.startswith('#'):
                    t = int(row[1:])
                elif row.endswith('1 v0'):
                    return t
            raise AssertionError('missing rising output')
        self.assertEqual(first_high(self.work/'late/wave.vcd') - first_high(out/'wave.vcd'), 1500000)
        # A setup check can fail even with the correct sampled Boolean values.
        violation = re.sub(rb'(SETUPHOLD \(\w+ D\) \(posedge CK\)) \([^)]+\)',
                           rb'\1 (5000)', original)
        delay.write_bytes(violation)
        bad = sdf.run(self.db, self.work/'setup', sdf=delay, vectors=trace)
        self.assertEqual(bad['status'], 'FAIL')
        self.assertEqual(bad['mismatches'], 0)
        self.assertGreater(bad['timing_violations'], 0)
        self.assertEqual(bad['first_violation']['check'], 'setup')
        fixed = sdf.run(self.db, self.work/'repaired', sdf=out/'design.sdf', vectors=trace)
        self.assertEqual(fixed['status'], 'PASS')
        self.assertEqual(fixed['files'], manifest['files'])


if __name__ == '__main__':
    unittest.main()
