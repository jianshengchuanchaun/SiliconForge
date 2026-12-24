"""Independent cycle oracle for the RV32I pipeline example.

The stimulus generator chooses instructions before encoding them. Execution
reuses the architectural model and checks all interstage fields, even for
bubbles. This leaves an independent check of decoding and of bypass priority.
"""
from collections import Counter
from pathlib import Path
from random import Random
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'rv32i'))
from reference import (ALL, BRANCH, INPUTS, LOAD, MASK, OUTPUTS, STORE, encode,
                       requests, signed, step)

WIDTHS = [32, 32, 32, 1, 32, 32, 32, 32, 1, 32, 32, 5, 3, 1, 1, 1, 1, 4,
          32, 5, 1, 1, 4, 1, 1, 1, 1] + [32] * 31

INVALID = ('ILLEGAL', 0, 0, 0, 0)
NO_WRITE = {*BRANCH, *STORE, 'ECALL', 'EBREAK', 'FENCE', 'ILLEGAL'}


def stream(seed):
    # Two writes to x1, an immediate consumer, WB-to-ID forwarding,
    # load-to-store, load-to-ALU, load-to-branch and a wrong-path store.
    yield from [
        ('ADDI', 1, 0, 0, 20), ('ADDI', 1, 1, 0, 4),
        ('ADD', 2, 1, 1, 0), ('ADDI', 3, 0, 0, 9),
        ('SW', 0, 1, 2, 0), ('LW', 4, 1, 0, 0),
        ('SW', 0, 1, 4, 4), ('LW', 5, 1, 0, 4),
        ('ADD', 6, 5, 3, 0), ('LW', 7, 1, 0, 0),
        ('BEQ', 0, 7, 4, 12), ('SW', 0, 1, 0, 0),
        ('EBREAK', 0, 0, 0, 0), ('ADDI', 0, 0, 0, 5),
    ]
    yield from requests(seed)


def vectors(n, seed=15122026):
    """Per-edge reset, inputs, outputs, state Q, state D, coverage.

    The external environment supplies a new speculative word for each fetch
    and may replace a faulting word. A separate ROM regression in verify.py
    tests stable instruction memory and precise traps in a closed loop.
    """
    feed = stream(seed)
    rng = Random(seed ^ 0x45A)
    q = [0] * len(WIDTHS)
    memory = {}
    d_op = x_op = INVALID
    pending = next(feed)
    expected_pc = 0
    for i in range(n):
        rst = int(i == 0 or (i > 600 and rng.randrange(183) == 0))
        ins = encode(*pending)
        (ip, dpc, di, dv, xpc, xi, xa, xb, xv, m, mb, md, mf, load, store,
         mw, fault, code, w, wd, ww, trap, cause, *forward) = q
        bank = forward[4:]
        if di != encode(*d_op) or xi != encode(*x_op):
            raise ValueError('bad instruction trace')
        if xv and xpc != expected_pc:
            raise ValueError('unexpected executed PC')
        # External memory is aligned, while the address bus includes the lane.
        base, lane = m & ~3, m & 3
        rdata = memory.get(base, rng.getrandbits(32))
        size = 4 if mf & 2 else 2 if mf & 1 else 1
        field = (1 << (8 * size)) - 1
        wdata = (mb & field) * (MASK // field)
        mask = ((1 << size) - 1) << lane if store and not rst else 0
        vis = [ip, m, wdata, int(store and not rst), int(load and not rst),
               mask, int(trap and not rst), cause if trap and not rst else 0]
        if trap and (store or load or ww or xv or dv):
            raise ValueError('imprecise exception')
        loaded = (rdata >> (lane * 8)) & field
        if not mf & 4:
            loaded = signed(loaded, 8 * size) & MASK
        if mask:
            bits = field << (lane * 8)
            memory[base] = (rdata & ~bits) | (wdata & bits)

        # Read the youngest available value before EX and the written RF at ID.
        regs = [0, *bank]
        if ww:
            regs[wd] = w
        rs1, rs2, rd = (xi >> 15) & 31, (xi >> 20) & 31, (xi >> 7) & 31
        def operand(src, original):
            if mw and not load and src == md:
                return m
            if ww and src == wd:
                return w
            return original
        a, b = operand(rs1, xa), operand(rs2, xb)
        # Use a synthetic nonzero destination to observe even discarded values.
        op = x_op[0]
        instr = (op, 1, *x_op[2:])
        effect, dest, writes, taken = step(xpc, [0]*32, instr, xi, a, b, 0, True)
        value = effect[1] if op in LOAD or op in STORE else writes[1]
        if op in ('JAL', 'JALR'):
            value = (xpc + 4) & MASK
        transfer = xv and (op in ('JAL', 'JALR') or taken)
        error = xv and effect[6]
        enable = xv and not error
        if xv:
            expected_pc = dest
        if rst:
            expected_pc = 0
        # The interlock uses primary opcodes, including reserved subtypes.
        first = (di >> 15) & 31
        second = (di >> 20) & 31
        family = di & 127
        sources = ([first, second] if family in (0x33, 0x63, 0x23) else
                   [first] if family in (0x03, 0x13, 0x67) else [])
        stall = bool(xv and op in LOAD and dv and rd and rd in sources)
        flush = error or transfer or fault or trap
        nip = (dest if error or transfer else
               ip if fault or trap or stall else (ip + 4) & MASK)
        after = [nip, dpc if stall else ip, di if stall else ins, int(not flush),
                 dpc, di, regs[first], regs[second], int(dv and not flush and not stall),
                 value, b, rd, (xi >> 12) & 7, int(enable and op in LOAD),
                 int(enable and op in STORE), int(enable and rd and op not in NO_WRITE),
                 int(error), effect[7], loaded if load else m, md, mw, fault, code, *regs[1:]]
        # Independently reconstruct the four forwarding flags from the
        # instruction entering EX and the two *new* producer stages.
        mem_rd, mem_load, mem_write = after[11], after[13], after[15]
        from_m = [int(mem_write and not mem_load and mem_rd == s) for s in (first, second)]
        from_w = [int(mw and md == s) for s in (first, second)]
        after[23:23] = from_m + from_w
        info = dict(op=op if xv and not rst else None, stall=stall and not flush and not rst,
                    flush=bool(transfer and not error and not rst),
                    taken=taken, readback=bool(vis[4] and base in memory),
                    same_dest=bool(xv and mw and ww and md == wd and md in (rs1, rs2)))
        x_op, d_op = d_op, (d_op if stall else pending)
        if rst:
            x_op = d_op = INVALID
            after = [0] * len(q)
        if not rst and (not stall or flush):
            pending = next(feed)
        yield rst, [ins, rdata], vis, q, after, info
        q = after


def coverage(rows):
    ops, exceptions, masks, branches, events = (Counter() for _ in range(5))
    for rst, _, y, _, _, info in rows:
        events['reset'] += rst
        for key in ('stall', 'flush', 'readback', 'same_dest'):
            events[key] += int(info[key])
        op = info['op']
        if op:
            ops[op] += 1
            if op in BRANCH:
                branches[op + ('_taken' if info['taken'] else '_not_taken')] += 1
        if y[3]:
            masks[y[5]] += 1
        if y[6]:
            exceptions[y[7]] += 1
    if set(ops) != set(ALL) | {'ILLEGAL'} or len(branches) != 12 or not all(events.values()):
        raise ValueError('missing operation, branch outcome or pipeline hazard')
    if set(exceptions) != {0, 2, 3, 4, 6, 11} or set(masks) != {1, 2, 4, 8, 3, 12, 15}:
        raise ValueError('missing trap or store mask')
    return dict(instruction_counts=dict(ops), synchronous_resets=events['reset'],
                trap_counts=dict(exceptions), branch_directions=dict(branches),
                store_masks=dict(masks), events=dict(events), rv32i_opcodes=len(ALL))


def simulation_vectors():
    """Reference-visible bus after each of the first 512 rising edges."""
    rows = list(vectors(513))
    # The oracle describes outputs before an edge. The following row observes
    # this edge's result. The first edge resets and there is no further reset
    # in this prefix. Other external inputs have no combinational path to a port.
    if not rows[0][0] or any(row[0] for row in rows[1:]):
        raise ValueError("reference reset changed")
    return {"vectors": [
        {"inputs": {"rst": rst, "instr": ins, "rdata": data},
         "expect": {name: int(v) for (name, _), v in zip(OUTPUTS, following[2], strict=True)}}
        for (rst, (ins, data), *_), following in zip(rows[:-1], rows[1:], strict=True)]}


if __name__ == "__main__":
    import argparse
    import json
    cli = argparse.ArgumentParser(description="Generate 512 reference cycles for Studio")
    cli.add_argument("output", type=Path)
    with cli.parse_args().output.open("x", encoding="utf8") as f:
        json.dump(simulation_vectors(), f, indent=2)
