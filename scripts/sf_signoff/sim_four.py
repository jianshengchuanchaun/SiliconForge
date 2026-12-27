"""Simulate four-state RTLIL combinational logic and single rising-edge registers."""

import argparse
from collections import defaultdict, deque
import json
from pathlib import Path
import subprocess
import sys

if __package__ in ('', None):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from sf_signoff.formal import require, sha
from sf_signoff.sim_logic import MAX_GATE, MAX_RTL, _port_bits, elaborate, validate_source
from sf_signoff.simulate import MAX_VECTORS, Trace, read_local
from sf_signoff.stage_netlist import load_stage, setup_engine
from sf_signoff.testbench import plan, write_bench

STATES = '01xz'
INVERT = str.maketrans('01xz', '10xx')
# Row and column order 0,1,X,Z. Operators consume Z as unknown, while direct
# connections and selected mux branches retain Z.
TABLES = {
    op: {a + b: table[4 * i + j] for i, a in enumerate(STATES) for j, b in enumerate(STATES)}
    for op, table in {
        '$and': '0000' '01xx' '0xxx' '0xxx',
        '$or':  '01xx' '1111' 'x1xx' 'x1xx',
        '$xor': '01xx' '10xx' 'xxxx' 'xxxx',
        '$xnor': '10xx' '01xx' 'xxxx' 'xxxx',
        '$not': '1111' '0000' 'xxxx' 'xxxx',
    }.items()
}
UNARY = {'$not', '$pos', '$neg', '$logic_not', '$reduce_bool', '$reduce_and',
         '$reduce_or', '$reduce_xor', '$reduce_xnor'}
BINARY = {'$and', '$or', '$xor', '$xnor', '$add', '$sub', '$mul', '$div', '$mod',
          '$lt', '$le', '$gt', '$ge', '$eq', '$ne', '$eqx', '$nex', '$logic_and',
          '$logic_or', '$shl', '$shr', '$sshl', '$sshr'}


def _wire(v):
    if isinstance(v, str) and len(v) == 1 and v in STATES:
        return STATES.index(v)
    require(type(v) is int and 2 <= v <= 2_000_000, 'Malformed four-state net identifier')
    return v + 2


def _unknown(v):
    return 'x' in v or 'z' in v


def _truth(v):
    return '1' if '1' in v else 'x' if _unknown(v) else '0'


def _extend(v, width, signed):
    return v[-width:].rjust(width, v[0] if signed else '0')


def _integer(v, signed):
    return int(v, 2) - ((1 << len(v)) if signed and v[0] == '1' else 0)


def _format(n, width):
    return format(n & ((1 << width) - 1), f'0{width}b')


def _mux(a, b, selector):
    if selector in ('0', '1'):
        return a if selector == '0' else b
    return ''.join(x if x == y else 'x' for x, y in zip(a, b, strict=True))


def word(op, a, b, selector, width, a_signed=False, b_signed=False):
    """Evaluate one validated word cell on MSB-first input strings."""
    if op == '$mux':
        return _mux(a, b, selector)
    if op == '$pmux':
        if _unknown(selector) or selector.count('1') > 1:
            return 'x' * width
        if '1' not in selector:
            return a
        i = selector.index('1') * width
        return b[i:i + width]
    if op.startswith('$reduce_') or op == '$logic_not':
        if op == '$reduce_and':
            bit = '0' if '0' in a else 'x' if _unknown(a) else '1'
        elif op in ('$reduce_xor', '$reduce_xnor'):
            bit = 'x' if _unknown(a) else str((a.count('1') + (op == '$reduce_xnor')) % 2)
        else:
            bit = _truth(a)
            if op == '$logic_not':
                bit = bit.translate(INVERT)
        return bit.zfill(width)
    if op in ('$logic_and', '$logic_or'):
        return TABLES['$' + op[7:]][_truth(a) + _truth(b)].zfill(width)
    if op in ('$shl', '$sshl', '$shr', '$sshr'):
        if _unknown(b):
            return 'x' * width
        n = min(int(b, 2), max(width, len(a)))
        v = _extend(a, max(len(a), width), a_signed)
        if op in ('$shl', '$sshl'):
            return (v + '0' * n)[-width:]
        fill = v[0] if op == '$sshr' and a_signed else '0'
        return (fill * n + v[:len(v)-n])[-width:]
    signed = a_signed and (b_signed or not b)
    bits = max(width, len(a), len(b))
    a = _extend(a, bits, signed)
    if b:
        b = _extend(b, bits, signed)
    if op == '$not':
        return a.translate(INVERT)[-width:]
    if op == '$pos':
        return a[-width:]
    if op in TABLES:
        table = TABLES[op]
        return ''.join(table[x + y] for x, y in zip(a, b, strict=True))[-width:]
    if op in ('$eqx', '$nex'):
        return str(int((a == b) == (op == '$eqx'))).zfill(width)
    if op in ('$eq', '$ne'):
        if _unknown(a) or _unknown(b):
            unequal = any(x + y in ('01', '10') for x, y in zip(a, b, strict=True))
            if not unequal:
                return 'x'.zfill(width)
        return str(int((a == b) == (op == '$eq'))).zfill(width)
    if _unknown(a) or _unknown(b):
        return 'x' * width
    x = _integer(a, signed)
    if op == '$neg':
        return _format(-x, width)
    y = _integer(b, signed)
    if op in ('$lt', '$le', '$gt', '$ge'):
        return _format(int({'$lt': x < y, '$le': x <= y, '$gt': x > y, '$ge': x >= y}[op]), width)
    if op in ('$div', '$mod'):
        if y == 0:
            return 'x' * width
        quotient = (abs(x) // abs(y)) * (-1 if (x < 0) != (y < 0) else 1)
        return _format(quotient if op == '$div' else x - y * quotient, width)
    require(op in ('$add', '$sub', '$mul'), 'Unsupported arithmetic cell')
    return _format(x + y if op == '$add' else x - y if op == '$sub' else x * y, width)


def _read(nets, wires):
    return ''.join(nets[w] for w in wires)


class Circuit4:
    """Keep each multi-bit cell intact. Assign all DFFs simultaneously."""

    def __init__(self, module, reference=None):
        reference = reference or module
        self.inputs = _port_bits(module, reference, 'input', _wire)
        self.outputs = _port_bits(module, reference, 'output', _wire)
        require(self.outputs, 'No outputs to observe')
        require(not any('init' in n.get('attributes', {}) for n in module['netnames'].values()),
                'Explicit register initialization is unsupported')
        pins = [w for port in self.inputs.values() for w in port]
        defined = {0, 1, 2, 3, *pins}
        require(len(defined) == len(pins) + 4, 'Invalid or aliased input pins')
        require(len(module['cells']) <= 400_000, 'Excessive cell count')
        self.flops = []
        clocks, drivers, nodes, inverters = set(), set(), [], {}
        for cell in module['cells'].values():
            op = cell['type']
            if op == '$scopeinfo':
                continue
            params = cell.get('parameters', {})
            p = {k: tuple(_wire(w) for w in reversed(bits))
                 for k, bits in cell['connections'].items()}
            require(all(1 <= len(v) <= 8192 for v in p.values()), 'Unsupported word width')
            require(op in UNARY | BINARY | {'$dff', '$mux', '$pmux'}, 'Unsupported cell ' + op)
            target = p['Q' if op == '$dff' else 'Y']
            require(len(set(target)) == len(target) and not drivers.intersection(target)
                    and not defined.intersection(target), 'Multiple drivers or input alias')
            drivers.update(target)
            if op == '$dff':
                require(set(p) == {'CLK', 'Q', 'D'} and len(p['CLK']) == 1 and
                        params['CLK_POLARITY'] == '1' and len(p['D']) == len(target),
                        'Only positive-edge DFFs are supported')
                self.flops.extend(zip(target, p['D']))
                defined.update(target)
                clocks.add(p['CLK'][0])
                continue
            keys = {'A', 'Y'} if op in UNARY else {'A', 'B', 'Y'} if op in BINARY else {'A', 'B', 'S', 'Y'}
            require(set(p) == keys, 'Bad cell ports')
            a, b, s = p['A'], p.get('B', ()), p.get('S', ())
            if s:
                require(len(a) == len(target) and len(b) == len(s) * len(target)
                        and (op == '$pmux' or len(s) == 1), 'Malformed mux')
            if op == '$not' and len(target) == len(a) == 1:
                inverters[target[0]] = a[0]
            sa = int(params.get('A_SIGNED', '0'), 2) == 1
            sb = int(params.get('B_SIGNED', '0'), 2) == 1
            nodes.append((target, a, b, s, op, sa, sb))

        self.clock, clock_cone = None, set()
        for clock in clocks:
            visited = set()
            while clock in inverters:
                require(clock not in visited, 'Clock feedback')
                visited.add(clock)
                clock = inverters[clock]
            names = [n for n, bits in self.inputs.items() if bits == (clock,)]
            require(len(names) == 1 and not len(visited) % 2 and self.clock in (None, names[0]),
                    'Expected a single rising-edge input clock')
            self.clock = names[0]
            clock_cone.update(visited)
            clock_cone.add(clock)
        require(not any(d in clock_cone for _, d in self.flops), 'Clock sampled as data')
        pending, consumers, ready = [], defaultdict(list), deque()
        for index, (y, a, b, s, *_) in enumerate(nodes):
            deps = set(a + b + s)
            require(not deps.intersection(clock_cone) or y[0] in clock_cone, 'Clock as data')
            missing = deps - defined
            pending.append(len(missing))
            for w in missing:
                consumers[w].append(index)
            if not missing:
                ready.append(index)
        self.schedule = []
        while ready:
            y, a, b, s, op, sa, sb = nodes[ready.popleft()]
            if op in TABLES and len(y) == len(a) == 1 and len(b) <= 1:
                self.schedule.append((TABLES[op], y[0], a[0], b[0] if b else 0))
            else:
                self.schedule.append((None, y, (a, b, s), (op, sa, sb)))
            for w in y:
                defined.add(w)
                for i in consumers[w]:
                    pending[i] -= 1
                    if pending[i] == 0:
                        ready.append(i)
        require(len(nodes) == len(self.schedule) and all(d in defined for _, d in self.flops)
                and all(w in defined for wires in self.outputs.values() for w in wires),
                'Combinational cycle or undriven net')
        self.nets = ['x'] * (max(defined) + 1)
        self.nets[:4] = STATES

    def settle(self):
        nets = self.nets
        for table, y, left, right in self.schedule:
            if table is not None:
                nets[y] = table[nets[left] + nets[right]]
                continue
            a, b, s = left
            op, sa, sb = right
            value = word(op, _read(nets, a), _read(nets, b), _read(nets, s), len(y), sa, sb)
            for target, bit in zip(y, value, strict=True):
                nets[target] = bit
        return {n: _read(nets, reversed(w)) for n, w in self.outputs.items()}

    def step(self, inputs):
        for name, word_bits in inputs.items():
            for w, bit in zip(self.inputs[name], reversed(word_bits), strict=True):
                self.nets[w] = bit
        if self.clock:
            self.nets[self.inputs[self.clock][0]] = '0'
        before = self.settle()
        if not self.clock:
            return before, before
        pending = [self.nets[d] for _, d in self.flops]
        for (q, _), bit in zip(self.flops, pending, strict=True):
            self.nets[q] = bit
        self.nets[self.inputs[self.clock][0]] = '1'
        return before, self.settle()


def _preview(bits):
    """Use compact hex for known buses and exact bitstrings for mixed X/Z."""
    if not _unknown(bits):
        return format(int(bits, 2), f'0{(len(bits) + 3)//4}x')
    return bits if len(bits) == 1 else '0b' + bits


class Trace4(Trace):
    def record(self, time, inputs, outputs, reference, preview):
        sample = {'output': outputs, 'input': inputs, 'rtl': reference}
        self.stream.write(f'#{time}\n')
        for i, (tag, item) in enumerate(self.rows):
            bits = sample[item['direction']][item['name']]
            if preview and i < 24 and len(item['values']) < 32:
                item['values'].append(_preview(bits))
            if len(bits) == 1:
                self.stream.write(f'{bits}{tag}\n')
            else:
                self.stream.write(f'b{bits} {tag}\n')


def evaluate(rtl, gate, rows, stream):
    require(gate is None or gate.clock == rtl.clock, 'Clock mismatch')
    cost = sum(len(c.schedule) + len(c.flops) for c in (rtl, gate) if c is not None)
    require(cost * len(rows) <= 100_000_000, 'Excessive evaluation count')
    trace = Trace4(stream, rtl, gate)
    require(sum(d['width'] + 16 for _, d in trace.rows) * 2 * len(rows) <= 32 << 20,
            'Trace too large')
    checks = unknowns = mismatches = x_bits = z_bits = 0
    unknown = first = None
    expected_rtl = [] if gate else None
    for i, (inputs, expected) in enumerate(rows):
        ref = rtl.step(inputs)
        actual = gate.step(inputs) if gate else ref
        if rtl.clock:
            trace.record(10*i, {**inputs, rtl.clock: '0'}, actual[0], ref[0], False)
            trace.record(10*i+5, {**inputs, rtl.clock: '1'}, actual[1], ref[1], True)
        else:
            trace.record(10*i, inputs, actual[1], ref[1], True)
        for name, bits in actual[1].items():
            if _unknown(bits):
                x_bits += bits.count('x')
                z_bits += bits.count('z')
                unknowns += 1
                if unknown is None:
                    unknown = dict(cycle=i+1, signal=name, value=_preview(bits))
        targets = [('vector', expected)]
        if gate:
            expected_rtl.append(ref[1])
            targets.insert(0, ('rtl', ref[1]))
        for origin, target in targets:
            for name, required in target.items():
                observed = actual[1][name]
                checks += 1
                if required != observed:
                    mismatches += 1
                    if first is None:
                        first = dict(cycle=i+1, signal=name, expected=_preview(required),
                                     actual=_preview(observed), source=origin)
    stream.write(f'#{10*len(rows)}\n')
    status = ('FAIL' if mismatches else 'INCONCLUSIVE' if unknowns else
              'PASS' if checks else 'SIMULATED')
    report = dict(status=status, comparisons=checks, mismatches=mismatches,
                  unknown_samples=unknowns, x_bits=x_bits, z_bits=z_bits,
                  first_unknown=unknown, first_mismatch=first, waveform='wave.vcd',
                  preview=trace.preview)
    if unknowns and not mismatches:
        report['reason'] = 'Output contains X or Z, including intentionally requested unknowns'
    return report, expected_rtl


def run(stage, source, out, top=None, cycles=None, vectors=None):
    require(stage in ('rtl', 'gate', 'bench'), 'Invalid four-state operation')
    require(not out.exists() and not out.is_symlink(), 'Choose a fresh output directory')
    raw = read_local(vectors, {'.json'}, MAX_VECTORS) if vectors is not None else None
    gate_source, parameters = None, {}
    if stage == 'gate':
        require(top is None and not out.resolve().is_relative_to(source.resolve(strict=True)),
                'Use database top and a separate simulation directory')
        selected = load_stage(source, 'syn')
        data, top = selected['rtl'], selected['top']
        parameters = selected['synth'].get('parameters', {})
        binding = dict(selected['binding'])
        require(binding['rtl_sha256'] == sha(data) and binding['stage_head'], 'Missing gate binding')
        gate_source = validate_source(selected['models'] + b'\n' + selected['mapped'],
                                      MAX_GATE, four=True)
    else:
        data = read_local(source, {'.v', '.sv'}, MAX_RTL)
        binding = dict(rtl_sha256=sha(data), stage_head=None)
    binding['vectors_sha256'] = sha(raw) if raw is not None else None
    code = validate_source(data, four=True)
    engine = setup_engine()
    top, module = elaborate(engine, code, top, parameters, four=True)
    dut = Circuit4(module)
    rows, encoded, origin = plan(dut, top, data, cycles, raw, bench=(stage == 'bench'))
    gate = None
    if gate_source is not None:
        _, mapped = elaborate(engine, gate_source, top, four=True)
        gate = Circuit4(mapped, module)
    out.mkdir(parents=True)
    report = dict(schema='siliconforge.four.v1', stage=stage, top=top, cycles=len(rows),
                  clock=dut.clock, parameters=parameters, stimulus=origin,
                  expected_samples=sum(len(y) for _, y in rows),
                  engine=Path(engine).name, release_allowed=False, binding=binding,
                  state_model='four_state', register_initial='x',
                  sampling='post_rising_edge' if dut.clock else 'combinational',
                  limitations=['Single-driver RTLIL logic, 0/1/X/Z, no drive strengths or inouts',
                               'Combinational or single rising-edge clock. Zero delay, no SDF.',
                               'Finite samples only. Generation itself performs no verification.'])
    replay = None
    if stage == 'bench':
        report.update(status='GENERATED', comparisons=0, simulated=False)
    else:
        with (out / 'wave.vcd').open('x', encoding='ascii', newline='\n') as stream:
            metrics, replay = evaluate(dut, gate, rows, stream)
        report.update(metrics, simulated=True)
    report.update(write_bench(out, top, dut, rows, encoded, replay))
    if stage != 'bench':
        report['files']['wave.vcd'] = sha((out / 'wave.vcd').read_bytes())
    with (out / 'manifest.json').open('x', encoding='utf8') as f:
        json.dump(report, f, indent=2, sort_keys=True, allow_nan=False)
    return report


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('stage', choices=('rtl', 'gate', 'bench'))
    cli.add_argument('source', type=Path, help='Standalone RTL or sealed database for gate')
    cli.add_argument('out', type=Path, help='New results directory')
    cli.add_argument('--top')
    group = cli.add_mutually_exclusive_group()
    group.add_argument('--cycles', type=int)
    group.add_argument('--vectors', type=Path)
    try:
        print(json.dumps(run(**vars(cli.parse_args())), allow_nan=False))
    except (KeyError, IndexError, ValueError, TypeError, ImportError, OSError,
            OverflowError, RecursionError, subprocess.SubprocessError) as e:
        print('Four-state check incomplete. ' + str(e)[:1000], file=sys.stderr)
        return 2
    return 0


if __name__ == '__main__':
    sys.exit(main())
