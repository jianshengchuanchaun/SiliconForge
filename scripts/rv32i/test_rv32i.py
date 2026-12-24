"""Small regression tests. Run verify.py for gate-level coverage."""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from decode import TABLE, decode
from reference import ALL, MASK, encode, step


class IsaTests(unittest.TestCase):
    def test_encoding_and_reserved_space(self):
        self.assertEqual(set(TABLE), set(ALL))
        for name in ALL:
            self.assertEqual(decode(encode(name, 7, 9, 29, -4)), name)
        for word in [0, MASK, 0x02000033, 0x40001013, 0x02005013, 0x100f, 0x1073, 0x1067]:
            self.assertEqual(decode(word), "ILLEGAL")
        self.assertEqual(encode('ADDI', 2, 0, 0, -1), 0xfff00113)
        self.assertEqual(encode('BNE', 0, 5, 0, -4), 0xfe029ee3)
        self.assertEqual(encode('JAL', 6, 0, 0, 8), 0x0080036f)

    def run_op(self, name, x, y, offset=0, d=3):
        op = (name, d, 1, 2, offset)
        return step(0, [0, x, y] + [0]*29, op, encode(*op), x, y, 0x80000000, True)

    def test_sign_overflow_and_zero(self):
        for name, x, y, result in [('SLT', 1 << 31, 1, 1), ('SLTU', 1 << 31, 1, 0),
                                   ('ADD', MASK, 1, 0), ('SUB', 0, 1, MASK),
                                   ('SRA', 1 << 31, 63, MASK), ('SRL', 1 << 31, 63, 1),
                                   ('SLL', 5, 32, 5)]:
            self.assertEqual(self.run_op(name, x, y)[2][3], result)
        self.assertEqual(self.run_op('ADDI', 0, 0, 1, d=0)[2][0], 0)
        self.assertEqual(self.run_op('LB', 3, 0)[2][3], 0xffffff80)
        self.assertEqual(self.run_op('LBU', 3, 0)[2][3], 128)

    def test_traps_cancel_all_side_effects(self):
        for name, x, y, k, code in [('BEQ', 0, 0, 2, 0), ('JALR', 3, 1, 0, 0),
                                     ('SH', 1, 0, 0, 6), ('LH', 1, 0, 0, 4),
                                     ('ILLEGAL', 0, 0, -1, 2), ('EBREAK', 0, 0, 0, 3),
                                     ('ECALL', 0, 0, 0, 11)]:
            out, pc, regs, _ = self.run_op(name, x, y, k)
            self.assertEqual(out[3:], [0, 0, 0, 1, code])
            self.assertEqual([pc, regs], [0, [0, x, y] + [0]*29])
        self.assertEqual(self.run_op('BNE', 0, 0, 2)[1], 4)
        self.assertEqual(self.run_op('JALR', 5, 0)[1], 4)


if __name__ == '__main__':
    unittest.main()
