"""RV32I executable specification and legal/illegal instruction streams.

The oracle chooses operations before encoding them. It checks the complete
D-input vector, not just architectural output ports. No simulator, foundry
library or connection to the physical implementation is required here.
"""
from collections import Counter
from random import Random

MASK = (1 << 32) - 1
REG = ("ADD", "SLL", "SLT", "SLTU", "XOR", "SRL", "OR", "AND")
IMM = ("ADDI", "SLLI", "SLTI", "SLTIU", "XORI", "SRLI", "ORI", "ANDI")
LOAD = {"LB": 0, "LH": 1, "LW": 2, "LBU": 4, "LHU": 5}
STORE = {"SB": 0, "SH": 1, "SW": 2}
BRANCH = {"BEQ": 0, "BNE": 1, "BLT": 4, "BGE": 5, "BLTU": 6, "BGEU": 7}
FIXED = {"FENCE": 0x0ff0000f, "ECALL": 0x73, "EBREAK": 0x100073}
ALL = (*REG, *IMM, *LOAD, *STORE, *BRANCH, *FIXED, "SUB", "SRA", "SRAI",
       "LUI", "AUIPC", "JAL", "JALR")
assert len(set(ALL)) == len(ALL) == 40
INPUTS = [('instr', 32), ('rdata', 32)]
OUTPUTS = [('pc', 32), ('addr', 32), ('wdata', 32), ('mem_we', 1),
           ('mem_re', 1), ('wstrb', 4), ('trap', 1), ('cause', 4)]


def signed(v, width=32):
    sign = 1 << (width - 1)
    return (v & (sign - 1)) - (v & sign)


def encode(op, d=0, a=0, b=0, k=0):
    """U immediates use the raw high 20 bits. Other offsets are bytes."""
    if op in FIXED:
        return FIXED[op]
    if op == 'ILLEGAL':
        return k & MASK
    if op in ('LUI', 'AUIPC'):
        return ((k & 0xfffff) << 12) | (d << 7) | (0x37 if op == 'LUI' else 0x17)
    if op == 'JAL':
        return (0x6f | (d << 7) | (k & 0xff000) | ((k & 0x800) << 9)
                | ((k & 0x7fe) << 20) | ((k & 0x100000) << 11))
    if op in BRANCH:
        return (0x63 | (BRANCH[op] << 12) | (a << 15) | (b << 20)
                | ((k & 0x800) >> 4) | ((k & 0x1e) << 7)
                | ((k & 0x7e0) << 20) | ((k & 0x1000) << 19))
    if op in STORE:
        return (0x23 | (STORE[op] << 12) | (a << 15) | (b << 20)
                | ((k & 31) << 7) | ((k & 0xfe0) << 20))
    dr = (d << 7) | (a << 15)
    if op in REG or op in ('SUB', 'SRA'):
        fn = REG.index({'SUB': 'ADD', 'SRA': 'SRL'}.get(op, op))
        return 0x33 | dr | (fn << 12) | (b << 20) | (int(op in ('SUB', 'SRA')) << 30)
    if op in LOAD:
        opcode, fn = 0x03, LOAD[op]
    elif op == 'JALR':
        opcode, fn = 0x67, 0
    else:
        opcode = 0x13
        fn = IMM.index('SRLI' if op == 'SRAI' else op)
        if fn in (1, 5):
            k = (k & 31) | (0x400 if op == 'SRAI' else 0)
    return opcode | dr | (fn << 12) | ((k & 4095) << 20)


def requests(seed):
    # Directed control, alignment, byte lanes, sign extension and wrap cases.
    yield ('ADDI', 1, 0, 0, -1)
    yield ('LUI', 2, 0, 0, 0x80000)
    yield ('ADDI', 3, 2, 0, -1)
    yield ('ADDI', 4, 0, 0, 31)
    yield ('ADDI', 0, 0, 0, 1)
    for op in (*REG, 'SRA', 'SUB'):
        yield (op, 5, 2, 4, 0)
        yield (op, 5, 3, 1, 0)
    for op in (*IMM, 'SRAI'):
        for k in ([0, 1, 31] if op in ('SRAI', 'SRLI', 'SLLI') else [-2048, 2047, -1]):
            yield (op, 5, 2, 0, k)
    for op in BRANCH:
        for a, b, offset in ((0, 0, 2), (2, 3, 2), (2, 3, -4096), (3, 2, 4092), (2, 2, 8)):
            yield (op, 0, a, b, offset)
    for op in ('SW', 'SB', 'SH'):
        for lane in range(4):
            yield (op, 0, 0, 1, lane)
            for load in LOAD:
                yield (load, 5, 0, 0, lane)
    for k in (-1048576, 1048572, 2):
        yield ('JAL', 6, 0, 0, k)
    for k in (0, 1, 2, 3):
        yield ('JALR', 7, 1, 0, k)
    for op in (*FIXED, 'AUIPC'):
        yield (op, 6, 0, 0, 0x80000)
    for raw in (0, MASK, 0x2000033, 0x2001013, 0x40001013, 0x2005013, 0x3023,
                0x3003, 0x6003, 0x2063, 0x3063, 0x1067, 0x1073, 0x100f):
        yield ('ILLEGAL', 0, 0, 0, raw)
    rng = Random(seed)
    while True:
        op = rng.choice((*ALL, 'ILLEGAL'))
        a, b, d = [rng.randrange(32) for _ in range(3)]
        k = rng.randrange(-2048, 2048)
        if op in STORE or op in LOAD:
            if rng.randrange(4):
                a = 0
                k = rng.randrange(-32, 32)
        elif op in BRANCH:
            k = rng.randrange(-2048, 2048) * 2
            if rng.randrange(3) == 0:
                b = a
        elif op in ('LUI', 'AUIPC'):
            k = rng.getrandbits(20)
        elif op == 'JAL':
            k = rng.randrange(-524288, 524288) * 2
        elif op in ('SLLI', 'SRLI', 'SRAI'):
            k &= 31
        elif op == 'ILLEGAL':
            k = rng.getrandbits(25) << 7 | 0x7f
        yield (op, d, a, b, k)


def step(pc, regs, op_tuple, ir, x, y, rdata, enable):
    """Calculate old outputs and new architectural state from one operation."""
    op, d, _, _, k = op_tuple
    pc4 = (pc + 4) & MASK
    dest, value, cause, taken = pc4, None, None, False
    # The inactive buses have deterministic values too.
    fn = (ir >> 12) & 7
    addr = (x + (k if op in STORE else signed(ir >> 20, 12))) & MASK
    size = 4 if fn & 2 else 2 if fn & 1 else 1
    lane = addr & 3
    wdata = (y & ((1 << (8 * size)) - 1)) * (MASK // ((1 << (8 * size)) - 1))
    if op in IMM or op == 'SRAI':
        left, right = x, k & MASK
        func = 'SRA' if op == 'SRAI' else REG[IMM.index(op)]
    else:
        left, right, func = x, y, op
    if func in REG or func in ('SRA', 'SUB'):
        amount = right & 31
        value = {'ADD': left+right, 'SUB': left-right, 'SLL': left << amount,
                 'SLT': int(signed(left) < signed(right)), 'SLTU': int(left < right),
                 'XOR': left ^ right, 'OR': left | right, 'AND': left & right,
                 'SRL': left >> amount, 'SRA': signed(left) >> amount}[func]
    elif op in ('LUI', 'AUIPC'):
        value = (k << 12) + (pc if op == 'AUIPC' else 0)
    elif op in LOAD or op in STORE:
        if addr % size:
            cause = 4 if op in LOAD else 6
        elif op in LOAD:
            value = (rdata >> (lane * 8)) & ((1 << (size * 8)) - 1)
            if op in ('LB', 'LH'):
                value = signed(value, size * 8)
    elif op in BRANCH:
        taken = {'BEQ': x == y, 'BNE': x != y, 'BLT': signed(x) < signed(y),
                 'BGE': signed(x) >= signed(y), 'BLTU': x < y, 'BGEU': x >= y}[op]
        if taken:
            dest = (pc + k) & MASK
    elif op in ('JAL', 'JALR'):
        value = pc4
        dest = ((x + k) & ~1 if op == 'JALR' else pc + k) & MASK
    elif op != 'FENCE':
        cause = {'ECALL': 11, 'EBREAK': 3, 'ILLEGAL': 2}[op]
    if dest & 3:
        cause = 0
    commit = enable and cause is None
    wr, rd = int(commit and op in STORE), int(commit and op in LOAD)
    mask = ((1 << size)-1) << lane if wr else 0
    trap = int(enable and cause is not None)
    outputs = [pc, addr, wdata, wr, rd, mask, trap, (cause or 0) if trap else 0]
    new = regs.copy()
    if commit and value is not None and d:
        new[d] = value & MASK
    return outputs, dest if commit else pc, new, taken


def vectors(cycles, seed=15122026, mode='single'):
    """Return per-edge (reset, inputs, outputs, current state, next state)."""
    if mode not in ('single', 'dual', 'dual2'):
        raise ValueError('unknown issue mode')
    rand = Random(seed ^ 0x1234)
    feed = requests(seed)
    memory = {}
    regs, pc, ir, lhs, rhs, run = [0] * 32, 0, 0, 0, 0, 0
    decoded = ('ILLEGAL', 0, 0, 0, 0)
    dual = mode != 'single'
    def state():
        return [pc] + ([ir, lhs, rhs, run] if dual else []) + regs[1:]
    for i in range(cycles):
        before = state()
        rst = int(i == 0 or (i > 600 and rand.randrange(173) == 0))
        incoming = next(feed) if not (run or rst) else ('ILLEGAL', 0, 0, 0, (rand.getrandbits(25) << 7) | 127)
        ins = encode(*incoming)
        a, b = regs[(ins >> 15) & 31], regs[(ins >> 20) & 31]
        if not dual:
            ir, lhs, rhs, decoded = ins, a, b, incoming
        op = decoded[0]
        execute = (not dual or run) and not rst
        # Fetch cycles use the actual encoding on inactive address wires.
        addr = (lhs + (decoded[-1] if op in STORE else signed(ir >> 20, 12))) & MASK
        location = addr & ~3
        rdata = memory.get(location, rand.getrandbits(32))
        out, pc, regs, taken = step(pc, regs, decoded, ir, lhs, rhs, rdata, execute)
        if out[3]:
            bits = sum(255 << (8*s) for s in range(4) if (out[5] >> s) & 1)
            memory[location] = (rdata & ~bits) | (out[2] & bits)
        info = dict(op=op, execute=bool(execute), taken=taken,
                    x0=decoded[1] == 0, readback=out[4] and location in memory)
        if dual:
            if not run or mode == 'dual':
                ir, decoded = ins, incoming
            lhs, rhs, run = a, b, 1 - run
        if rst:
            regs, pc, ir, lhs, rhs, run = [0] * 32, 0, 0, 0, 0, 0
            decoded = ('ILLEGAL', 0, 0, 0, 0)
        yield rst, [ins, rdata], out, before, state(), info


def coverage(rows):
    stats, exceptions, masks, branches, shifts = (Counter() for _ in range(5))
    for rst, inputs, out, before, after, info in rows:
        op = info['op']
        if rst:
            stats['reset'] += 1
        if not info['execute']:
            continue
        stats[op] += 1
        if out[6]:
            exceptions[out[7]] += 1
        if out[3]:
            masks[out[5]] += 1
        if info['readback']:
            stats['readback'] += 1
        if op in BRANCH:
            branches[op + ('_taken' if info['taken'] else '_not_taken')] += 1
            stats['branch_taken' if info['taken'] else 'branch_fallthrough'] += 1
        elif op in (*REG, *IMM, 'SUB', 'SRA', 'SRAI', *LOAD, 'JAL', 'JALR', 'LUI', 'AUIPC') and info['x0'] and not out[6]:
            stats['x0_write_ignored'] += 1
        if op in ('SRAI', 'SRLI', 'SLLI'):
            ins = before[1] if len(before) > 32 else inputs[0]
            shifts[str((ins >> 20) & 31)] += 1
    if not all(stats[k] for k in (*ALL, 'ILLEGAL', 'readback', 'x0_write_ignored')):
        raise ValueError('missing operation class or side effect')
    if not ({0, 2, 3, 4, 6, 11} == set(exceptions) and len(branches) == 12 and
            set(masks) == {1, 2, 4, 8, 3, 12, 15} and len(shifts) == 32):
        raise ValueError('missing trap, branch direction, shift count or store lane')
    return dict(instruction_counts=dict(stats), synchronous_resets=stats['reset'],
                trap_counts=dict(exceptions), branch_directions=dict(branches),
                store_masks=dict(masks), shift_amounts=dict(shifts), rv32i_opcodes=len(ALL))
