"""Independent legality masks for the 40 basic RV32I instructions."""

# Values are (mask, match), including the canonical SYSTEM words. The fixed
# single-word interface implements every legal FENCE as a full memory barrier.
TABLE = {
    'LUI':   (0x0000007f, 0x00000037), 'AUIPC': (0x0000007f, 0x00000017),
    'JAL':   (0x0000007f, 0x0000006f), 'JALR':  (0x0000707f, 0x00000067),
    'BEQ':   (0x0000707f, 0x00000063), 'BNE':   (0x0000707f, 0x00001063),
    'BLT':   (0x0000707f, 0x00004063), 'BGE':   (0x0000707f, 0x00005063),
    'BLTU':  (0x0000707f, 0x00006063), 'BGEU':  (0x0000707f, 0x00007063),
    'LB':    (0x0000707f, 0x00000003), 'LH':    (0x0000707f, 0x00001003),
    'LW':    (0x0000707f, 0x00002003), 'LBU':   (0x0000707f, 0x00004003),
    'LHU':   (0x0000707f, 0x00005003), 'SB':    (0x0000707f, 0x00000023),
    'SH':    (0x0000707f, 0x00001023), 'SW':    (0x0000707f, 0x00002023),
    'ADDI':  (0x0000707f, 0x00000013), 'SLTI':  (0x0000707f, 0x00002013),
    'SLTIU': (0x0000707f, 0x00003013), 'XORI':  (0x0000707f, 0x00004013),
    'ORI':   (0x0000707f, 0x00006013), 'ANDI':  (0x0000707f, 0x00007013),
    'SLLI':  (0xfe00707f, 0x00001013), 'SRLI':  (0xfe00707f, 0x00005013),
    'SRAI':  (0xfe00707f, 0x40005013), 'ADD':   (0xfe00707f, 0x00000033),
    'SUB':   (0xfe00707f, 0x40000033), 'SLL':   (0xfe00707f, 0x00001033),
    'SLT':   (0xfe00707f, 0x00002033), 'SLTU':  (0xfe00707f, 0x00003033),
    'XOR':   (0xfe00707f, 0x00004033), 'SRL':   (0xfe00707f, 0x00005033),
    'SRA':   (0xfe00707f, 0x40005033), 'OR':    (0xfe00707f, 0x00006033),
    'AND':   (0xfe00707f, 0x00007033), 'FENCE': (0x0000707f, 0x0000000f),
    'ECALL': (0xffffffff, 0x00000073), 'EBREAK':(0xffffffff, 0x00100073),
}


def decode(word):
    return next((name for name, (mask, bits) in TABLE.items() if word & mask == bits), 'ILLEGAL')


def signatures():
    """One encoding per opcode/funct3/funct7, plus SYSTEM field perturbations."""
    for upper in range(128):
        for fn in range(8):
            for opcode in range(128):
                yield (upper << 25) | (fn << 12) | opcode
    for base in (0x73, 0x100073):
        yield base
        for i in range(7, 32):
            yield base ^ (1 << i)
