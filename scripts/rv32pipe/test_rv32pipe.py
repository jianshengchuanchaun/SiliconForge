"""Fast cycle-reference tests. Run verify.py for the synthesized gate tests."""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from rv32pipe.pipe_model import WIDTHS, coverage, vectors


class PipelineTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = list(vectors(2048))

    def test_state_and_resets(self):
        self.assertEqual(sum(WIDTHS), 1345)
        reset_count = 0
        for edge, (rst, _, y, q, d, _) in enumerate(self.rows):
            if edge:
                self.assertEqual(q, self.rows[edge-1][4])
            self.assertEqual(len(d), len(WIDTHS))
            self.assertTrue(all(0 <= word < 1 << w for word, w in zip(d, WIDTHS)))
            if rst:
                self.assertFalse(any(d))
                self.assertFalse(any(y[3:]))
                reset_count += 1
        self.assertGreater(reset_count, 1)

    def test_forwarding_stalls_and_redirect(self):
        rows = self.rows
        self.assertTrue(rows[5][5]['same_dest'])
        self.assertEqual(rows[5][3][23:27], [1, 1, 1, 1])
        self.assertEqual(rows[7][4][-31:-29], [24, 48])
        for i in (8, 11, 14):
            self.assertTrue(rows[i][5]['stall'])
            self.assertEqual(rows[i][3][:4], rows[i][4][:4])
            self.assertIsNone(rows[i+1][5]['op'])
            self.assertEqual(rows[i+1][2][4], 1)
        self.assertEqual(rows[16][4][-31:-24], [24, 48, 9, 48, 48, 57, 48])
        self.assertTrue(rows[16][5]['flush'])
        self.assertEqual(rows[16][4][0], 52)
        self.assertTrue(all(r[5]['op'] is None and not any(r[2][3:]) for r in rows[17:19]))

    def test_precise_traps(self):
        causes = set()
        for _, _, y, q, d, _ in self.rows:
            if y[6]:
                causes.add(y[7])
                self.assertEqual(y[3:6], [0, 0, 0])
                self.assertEqual(q[0], d[0])
                self.assertEqual(q[-31:], d[-31:])
        self.assertEqual(causes, {0, 2, 3, 4, 6, 11})

    def test_coverage_rejects_incomplete_streams(self):
        with self.assertRaises(ValueError):
            coverage(self.rows[:10])
        with self.assertRaises(ValueError):
            coverage([row for row in self.rows if not row[2][6]])


if __name__ == '__main__':
    unittest.main()
