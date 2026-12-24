"""Exercise the synthesized five-stage RV32I example with the public cell map."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
RTL = ROOT / 'examples/rv32pipe/rv32pipe.v'
MAP = ROOT / 'examples/counter/map.json'
sys.path.insert(0, str(ROOT / 'scripts'))
from rv32pipe.pipe_model import WIDTHS, INPUTS, OUTPUTS, coverage, encode, vectors
from rv32i.verify import digest, ensure, evaluate, flatten, pack, unpack
from rv32i.decode import decode, signatures


def synthesize(cli):
    proc = subprocess.run([cli.resolve(strict=True), 'synth', RTL, MAP],
                          capture_output=True, check=True, timeout=180)
    s = json.loads(proc.stdout)
    ensure(s['rtl_sha256'] == digest(RTL.read_bytes())
           and s['map_sha256'] == digest(MAP.read_bytes())
           and s['mapped_sha256'] == digest(s['mapped_verilog'].encode('ascii')),
           'synthesis checksum mismatch')
    return s


def circuit(s):
    """Check the register map, port order and all gates before replay."""
    state = json.loads(RTL.with_name('state-map.json').read_bytes())
    ensure(s['top'] == state['top'] == 'rv32pipe' and state['clock'] == 'clk'
           and s['inputs'] == ['clk', 'rst'] + flatten(INPUTS)
           and s['outputs'] == flatten(OUTPUTS), 'incorrect interface')
    expected = [n.replace('registers.', 'sfh1_') for n in state['state_lsb_first']]
    q = ['sf_q' + str(i) for i in range(sum(WIDTHS))]
    ensure([r['name'] for r in s['registers']] == expected
           and [r['width'] for r in s['registers']] == WIDTHS
           and [name for r in s['registers'] for name in r['q']] == q,
           'incomplete or reordered state')
    source = s['inputs'][1:] + q
    known, d, gates = set(source), {}, []
    for g in s['instances']:
        kind, pins = g['kind'], g['pins']
        ensure(g['master'] == kind + '_X1', 'unexpected public cell')
        if kind == 'DFF':
            ensure(set(pins) == {'D', 'Q', 'CK'} and pins['CK'] == 'clk'
                   and pins['Q'] not in d, 'unexpected state bit')
            d[pins['Q']] = pins['D']
            continue
        ensure(kind in ('XOR2', 'AND2', 'INV')
               and set(pins) == ({'A', 'Y'} if kind == 'INV' else {'A', 'B', 'Y'}),
               'unsupported logic gate')
        a, b, y = pins['A'], pins.get('B', pins['A']), pins['Y']
        ensure(a in known and b in known and y not in known, 'unresolved or duplicate net')
        known.add(y)
        gates.append((kind, a, b, y))
    ensure(set(q) == set(d) and set(d.values()) <= known
           and set(s['outputs']) <= known, 'missing state or output driver')
    observe = s['outputs'] + [d[name] for name in q]
    return gates, source, observe


def replay(net, n=16384, seed=15122026):
    """Replay all active and inactive data at the gate level in parallel."""
    traces = list(vectors(n, seed))
    check = coverage(traces)
    stimulus = [[rst, *ins, *q] for rst, ins, _, q, _, _ in traces]
    expected = [[*y, *d] for _, _, y, _, d, _ in traces]
    inputs = pack(stimulus, [1, 32, 32, *WIDTHS])
    outputs = pack(expected, [w for _, w in OUTPUTS] + WIDTHS)
    values = evaluate(net, inputs, (1 << n)-1)
    checksum = hashlib.sha256()
    for label, actual, wanted in zip(net[2], values, outputs, strict=True):
        delta = actual ^ wanted
        if delta:
            raise ValueError(f"{label} differs at edge {(delta & -delta).bit_length()-1}")
        checksum.update(actual.to_bytes((n+7)//8, 'little'))
    return dict(**check, transitions=n, mismatches=0, seed=seed,
                compared_bits=len(values), output_vector_sha256=checksum.hexdigest())


def encoding_grid(net):
    """Inject a valid EX instruction with zero operands and inspect the next MEM state."""
    words = list(signatures())
    out_bits = sum(w for _, w in OUTPUTS)
    ex_ir = 1 + 64 + sum(WIDTHS[:5])
    ex_valid = 1 + 64 + sum(WIDTHS[:8])
    controls = out_bits + sum(WIDTHS[:13])
    rejected = 0
    for pos in range(0, len(words), 4096):
        group = words[pos:pos+4096]
        bad = sum((decode(word) == 'ILLEGAL') << j for j, word in enumerate(group))
        x = [0] * len(net[1])
        x[ex_ir:ex_ir+32] = pack([[word] for word in group], [32])
        x[ex_valid] = (1 << len(group))-1
        y = evaluate(net, x, x[ex_valid])
        rd, wr, rf, fault, a, b, c, d = y[controls:controls+8]
        ensure((fault & ~a & b & ~c & ~d) == bad, f'decoder mismatch at block {pos}')
        ensure(not fault & (rd | wr | rf), 'exception started a transaction')
        rejected += bad.bit_count()
    return dict(samples=len(words), illegal=rejected)


def program(net):
    """Run a stable instruction ROM and a byte-write RAM directly against the gates.

    An external supervisor replaces a misaligned load with ADDI after
    observing the precise trap. Verify that the squashed store executes once.
    """
    image = {
        0x00: ('ADDI', 1, 0, 0, 64),
        0x04: ('ADDI', 2, 0, 0, 20),
        0x08: ('ADDI', 2, 2, 0, -1),
        0x0c: ('ADD', 3, 2, 2, 0),
        0x10: ('SW', 0, 1, 3, 0),
        0x14: ('LW', 4, 1, 0, 0),
        0x18: ('SW', 0, 1, 4, 4),
        0x1c: ('LW', 5, 1, 0, 4),
        0x20: ('BEQ', 0, 5, 3, 12),
        0x24: ('SW', 0, 1, 0, 0),
        0x28: ('EBREAK',),
        0x2c: ('ADDI', 6, 0, 0, 4),
        0x30: ('ADDI', 6, 6, 0, -1),
        0x34: ('BNE', 0, 6, 0, -4),
        0x38: ('JAL', 7, 0, 0, 12),
        0x3c: ('SW', 0, 1, 0, 4),
        0x40: ('EBREAK',),
        0x44: ('AUIPC', 8, 0, 0, 0),
        0x48: ('ADDI', 8, 8, 0, 21),
        0x4c: ('JALR', 9, 8, 0, 0),
        0x50: ('SW', 0, 1, 0, 0),
        0x54: ('EBREAK',),
        0x58: ('ADDI', 0, 0, 0, 99),
        0x5c: ('ADDI', 10, 0, 0, -1),
        0x60: ('SB', 0, 1, 10, 3),
        0x64: ('LB', 11, 1, 0, 3),
        0x68: ('LW', 12, 1, 0, 2),
        0x6c: ('SH', 0, 1, 12, 4),
        0x70: ('LHU', 31, 1, 0, 4),
        0x74: ('ADDI', 13, 31, 0, 1),
        0x78: ('FENCE',),
        0x7c: ('EBREAK',),
        0x80: ('SW', 0, 1, 0, 0),
    }
    ram, traps, bus, q = {}, [], [], [(1 << w)-1 for w in WIDTHS]

    def cycle(reset, ir, data):
        stimulus = [reset, ir, data, *q]
        flat = [(word >> bit) & 1 for word, width in zip(stimulus, [1, 32, 32, *WIDTHS], strict=True)
                for bit in range(width)]
        return unpack(evaluate(net, flat, 1), [w for _, w in OUTPUTS] + WIDTHS)

    clear = cycle(1, 0, 0)
    ensure(not any(clear[3:]), 'incomplete reset or reset side effect')
    q = clear[8:]
    for tick in range(1, 100):
        ip = q[0]
        ir = encode(*image.get(ip, ('EBREAK',)))
        address = cycle(0, ir, 0)[1]
        base = address & ~3
        word = sum(ram.get(base+i, 0) << (8*i) for i in range(4))
        pc, addr, data, wr, rd, strobes, trap, cause, *q = cycle(0, ir, word)
        ensure(addr == address and pc == ip and not (wr and rd)
               and bool(wr) == bool(strobes), 'incorrect bus handshake')
        if wr or rd:
            bus.append((addr, strobes))
        for i in range(4):
            if strobes & (1 << i):
                ram[base+i] = (data >> (8*i)) & 255
        if trap:
            traps.append((ip, cause))
            ensure(not (rd or wr) and q[0] == ip, 'trap issued a transaction or moved PC')
            if len(traps) == 1:
                ensure(traps == [(0x68, 4)] and q[-21] == 0xffffffff and q[-20] == 0
                       and ram.get(68) == 38, 'failed to retire older instructions precisely')
                image[0x68] = ('ADDI', 12, 0, 0, -2)
            else:
                break
    ensure(traps == [(0x68, 4), (0x7c, 3)], 'unexpected trap history')
    ensure(q[-31:] == [64, 19, 38, 38, 38, 0, 60, 89, 80, 0xffffffff, 0xffffffff,
                       0xfffffffe, 65535] + [0]*17 + [65534], 'incorrect architectural state')
    ensure(bus == [(64, 15), (64, 0), (68, 15), (68, 0), (67, 8), (67, 0), (68, 3), (68, 0)],
           'unexpected access, wrong flush or repeated store')
    ensure(ram == {64:38, 65:0, 66:0, 67:255, 68:254, 69:255, 70:0, 71:0}, 'wrong RAM')
    return dict(cycles=tick, traps=traps, transactions=len(bus), status='PASS')


def main():
    name = 'siliconforge.exe' if os.name == 'nt' else 'siliconforge'
    default = next((p/name for p in (ROOT, ROOT/'target/release', ROOT/'target/debug')
                    if (p/name).is_file()), ROOT/name)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cli', type=Path, default=default)
    args = parser.parse_args()
    s = synthesize(args.cli)
    net = circuit(s)
    result = dict(top=s['top'], rtl_sha256=s['rtl_sha256'], mapped_sha256=s['mapped_sha256'],
                  synthetic=True, release_allowed=False, exhaustive=False, formal='NOT_RUN',
                  status='PASS', registers=sum(WIDTHS), instances=len(s['instances']),
                  decoder=encoding_grid(net), program=program(net), **replay(net))
    print(json.dumps(result, indent=2))


if __name__ == '__main__':
    main()
