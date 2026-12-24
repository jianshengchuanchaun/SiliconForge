"""Offline checks for MiniSoC fixtures. Run verify.py for the full gate simulation."""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from minisoc.verify import Circuit, SOC, decode_frame, program, rom_listing


class MiniSoCTests(unittest.TestCase):
    def test_rom(self):
        words = [word for word, _ in program()]
        self.assertEqual(len(words), 29)
        self.assertEqual(words[0], 0x10000093)
        self.assertEqual(words[25], 0x00100073)
        self.assertEqual(words[28], 0x00000073)
        self.assertIn(rom_listing(), SOC.read_text(encoding="ascii"))

    def test_uart(self):
        for byte in range(256):
            bits = [0, *[(byte >> i) & 1 for i in range(8)], 1]
            self.assertEqual(decode_frame([b for b in bits for _ in range(4)], 4), byte)

    def test_reject_bad_frames(self):
        with self.assertRaises(ValueError):
            decode_frame([1]*40, 4)
        with self.assertRaises(ValueError):
            decode_frame([0]*40, 4)
        with self.assertRaises(ValueError):
            decode_frame([0]*35 + [1]*5, 4)
        with self.assertRaises(ValueError):
            decode_frame([0]*36 + [1]*3, 4)

    def test_reject_combinational_cycle(self):
        with self.assertRaisesRegex(ValueError, 'cycle'):
            Circuit("aag 3 1 1 1 1\n2\n4 6 4\n4\n6 6 2\ni0 rst\no0 trap\nc\n")


if __name__ == '__main__':
    unittest.main()
