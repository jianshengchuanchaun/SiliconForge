"""Compare the public synthetic RV32I gate netlist against a separate ISA model.

Standard library only. This regression exercises the synthesized circuit.
It is neither an exhaustive proof nor a physical verification.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from reference import INPUTS, OUTPUTS, coverage, encode, vectors
from decode import decode, signatures

ROOT = Path(__file__).resolve().parents[2]
RTL = ROOT / "examples/rv32i/rv32i.v"
MAPPING = ROOT / "examples/counter/map.json"


def ensure(test, msg):
    if not test:
        raise ValueError(msg)


def digest(b):
    return hashlib.sha256(b).hexdigest()


def flatten(spec):
    return [name if width == 1 else name + str(i) for name, width in spec for i in range(width)]


def circuit(synth):
    """Return the topological data cone and latch inputs of the public four-cell map."""
    ensure(synth["top"] == "rv32i", "wrong top")
    ensure(synth["inputs"] == ['clk', 'rst'] + flatten(INPUTS)
           and synth["outputs"] == flatten(OUTPUTS), "unexpected external port order")
    all_q = ['sf_q' + str(i) for i in range(1024)]
    known = set(synth['inputs'][1:] + all_q)
    dffs, comb = {}, []
    for gate in synth["instances"]:
        p = gate["pins"]
        k = gate["kind"]
        if k == 'DFF':
            ensure(gate["master"] == 'DFF_X1' and set(p) == {'D', 'Q', 'CK'}
                   and p['CK'] == 'clk' and p['Q'] not in dffs, "unexpected DFF")
            dffs[p['Q']] = p['D']
        else:
            ensure(k in ('XOR2', 'INV', 'AND2') and gate["master"] == k + '_X1',
                   "unsupported gate in public netlist")
            ensure(set(p) == ({'A', 'Y'} if k == 'INV' else {'A', 'B', 'Y'}), "wrong ports")
            a, b, y = p['A'], p.get('B', p['A']), p['Y']
            ensure(a in known and b in known and y not in known, "undriven or duplicate gate")
            comb.append((k, a, b, y))
            known.add(y)
    ensure(set(dffs) == set(all_q), "state must contain pc and x1 through x31")
    fields = synth["registers"]
    ensure([r['name'] for r in fields] == ['ip'] + ['sfh1_word' + str(i) for i in range(1, 32)]
           and [q for r in fields for q in r['q']] == all_q, "state order mismatch")
    observe = synth['outputs'] + [dffs[q] for q in all_q]
    ensure(set(observe) <= known, "observation bit has no driver")
    return comb, synth['inputs'][1:] + all_q, observe


def evaluate(net, values, mask):
    gates, inputs, outputs = net
    bits = dict(zip(inputs, values, strict=True))
    for k, a, b, y in gates:
        bits[y] = ((mask ^ bits[a]) if k == 'INV' else bits[a] & bits[b]
                   if k == 'AND2' else bits[a] ^ bits[b])
    return [bits[y] for y in outputs]


def pack(rows, widths):
    # Transpose into a bit-parallel binary simulation. LSB is the first edge.
    n = len(rows)
    for words, width in zip(zip(*rows), widths, strict=True):
        for j in range(width):
            buf = bytearray((n + 7) // 8)
            for i, value in enumerate(words):
                buf[i >> 3] |= ((value >> j) & 1) << (i & 7)
            yield int.from_bytes(buf, "little")


def unpack(bits, widths):
    out, pos = [], 0
    for w in widths:
        out.append(sum(bits[pos+i] << i for i in range(w)))
        pos += w
    ensure(pos == len(bits), "invalid interface")
    return out


def replay(net, n, seed):
    rows = list(vectors(n, seed))
    info = coverage(rows)
    stimuli = [[rst, *a, *q] for rst, a, _, q, _, _ in rows]
    expected = [[*y, *d] for _, _, y, _, d, _ in rows]
    xw = [1] + [w for _, w in INPUTS] + [32]*32
    yw = [w for _, w in OUTPUTS] + [32]*32
    got = evaluate(net, pack(stimuli, xw), (1 << n)-1)
    checksum = hashlib.sha256()
    for name, actual, want in zip(net[2], got, pack(expected, yw), strict=True):
        delta = actual ^ want
        if delta:
            edge = (delta & -delta).bit_length() - 1
            raise ValueError(f"{name} differs at edge {edge} during {rows[edge][-1]['op']}")
        checksum.update(actual.to_bytes((n + 7)//8, 'little'))
    return dict(**info, seed=seed, transitions=n, compared_bits=len(got),
                mismatches=0, output_vector_sha256=checksum.hexdigest())


def legality(net):
    """Cover the decoder field grid. Operand bits are fixed on this grid."""
    words = list(signatures())
    names = {name: i for i, name in enumerate(net[2])}
    rejected = checked = 0
    for i in range(0, len(words), 4096):
        group = words[i:i+4096]
        bad = sum((decode(word) == 'ILLEGAL') << j for j, word in enumerate(group))
        bits = [0, *pack([[word] for word in group], [32]), *([0]*(32+1024))]
        got = evaluate(net, bits, (1 << len(group))-1)
        raw = [got[names['cause' + str(j)]] for j in range(4)]
        detected = got[names['trap']] & ~raw[0] & raw[1] & ~raw[2] & ~raw[3]
        ensure(detected == bad, f"illegal encoding mismatch in group {i}")
        ensure(not any(bad & got[names[n]] for n in ['mem_we', 'mem_re']),
               "illegal instruction starts a memory transaction")
        ensure(not any(bad & v for v in got[-1024:]), "illegal instruction changes reset state")
        rejected += bad.bit_count()
        checked += len(group)
    return dict(samples=checked, opcode_funct3_funct7=128*8*128, illegal=rejected)


def program(net):
    """Run an instruction ROM directly against the mapped gates with byte-addressable RAM."""
    image = {
        0x00: ('ADDI', 1, 0, 0, 64),
        0x04: ('ADDI', 2, 0, 0, -1),
        0x08: ('SB', 0, 1, 2, 3),
        0x0c: ('SH', 0, 1, 2, 0),
        0x10: ('LB', 3, 1, 0, 3),
        0x14: ('LHU', 4, 1, 0, 0),
        0x18: ('BEQ', 0, 2, 3, 8),
        0x20: ('ADDI', 5, 0, 0, 4),
        0x24: ('ADDI', 5, 5, 0, -1),
        0x28: ('BNE', 0, 5, 0, -4),
        0x2c: ('JAL', 6, 0, 0, 8),
        0x34: ('AUIPC', 7, 0, 0, 0),
        0x38: ('ADDI', 7, 7, 0, 13),
        0x3c: ('JALR', 8, 7, 0, 0),
        0x40: ('ADDI', 0, 0, 0, 1),
        0x44: ('SW', 0, 1, 4, 4),
        0x48: ('LW', 9, 1, 0, 4),
        0x4c: ('FENCE',),
        0x50: ('EBREAK',),
    }
    ram, q, history = {}, [0xffffffff]*32, []
    def comb(reset, word, data):
        packed = [(val >> i) & 1 for val in [word, data] + q for i in range(32)]
        return unpack(evaluate(net, [reset, *packed], 1),
                      [w for _, w in OUTPUTS] + [32]*32)
    first = comb(1, 0x00002023, 0)
    ensure(not any(first[3:]) and first[0] == 0xffffffff, "synchronous reset failed")
    q = first[8:]
    for _ in range(64):
        ip = q[0]
        ensure(ip in image, f"unexpected fetch at 0x{ip:08x}")
        history.append(ip)
        instr = encode(*image[ip])
        addr = comb(0, instr, 0)[1]
        resp = sum(ram.get((addr & ~3) + i, 0) << (8*i) for i in range(4))
        pc, loc, data, wr, rd, mask, trap, cause, *q = comb(0, instr, resp)
        ensure(pc == ip and loc == addr and not (wr and rd), "unstable or conflicting access")
        ensure(bool(wr) == bool(mask), "missing write strobe")
        for lane in range(4):
            if mask & (1 << lane):
                ram[(addr & ~3) + lane] = (data >> (8*lane)) & 255
        if trap:
            ensure(ip == q[0] == 0x50 and cause == 3 and not (wr or rd), "unexpected trap")
            break
    else:
        raise ValueError("ROM did not reach its breakpoint")
    ensure(history == list(range(0, 28, 4)) + [32] + [36, 40]*4 + [44]
           + list(range(52, 84, 4)), "incorrect control flow")
    ensure(q[1:10] == [64, 0xffffffff, 0xffffffff, 65535, 0, 48, 65, 64, 65535]
           and not any(q[10:]), "wrong architectural state at breakpoint")
    ensure(ram == {64:255, 65:255, 67:255, 68:255, 69:255, 70:0, 71:0}, "wrong RAM contents")
    return dict(executed=len(history), pc=q[0], trap_cause=3, writes=len(ram), status='PASS')


def compile_rtl(cli):
    p = subprocess.run([str(cli.resolve(strict=True)), 'synth', str(RTL), str(MAPPING)],
                       check=True, capture_output=True, timeout=120)
    s = json.loads(p.stdout)
    ensure(s["rtl_sha256"] == digest(RTL.read_bytes())
           and s["map_sha256"] == digest(MAPPING.read_bytes())
           and s["mapped_sha256"] == digest(s["mapped_verilog"].encode("ascii")),
           "inconsistent synthesis result")
    return s


def main():
    exe = 'siliconforge.exe' if os.name == 'nt' else 'siliconforge'
    default = next((p for p in [ROOT/exe, ROOT/'target/release'/exe, ROOT/'target/debug'/exe]
                    if p.is_file()), ROOT/exe)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cli', type=Path, default=default)
    args = parser.parse_args()
    s = compile_rtl(args.cli)
    net = circuit(s)
    summary = dict(top=s['top'], rtl_sha256=s['rtl_sha256'], mapped_sha256=s['mapped_sha256'],
                   synthetic=True, release_allowed=False, exhaustive=False, formal='NOT_RUN',
                   status='PASS', decoder=legality(net), program=program(net), **replay(net, 16384, 15122026))
    print(json.dumps(summary, indent=2))


if __name__ == '__main__':
    main()
