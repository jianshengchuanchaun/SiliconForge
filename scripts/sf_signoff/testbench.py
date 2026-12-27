"""Deterministic stimuli and standalone, self-checking Verilog testbenches."""

import json
from pathlib import Path
import re

from .formal import ID, require, sha
from .simulate import MAX_CYCLES, MAX_VECTORS, _unique, stimuli

ROOT = Path(__file__).resolve().parents[2]


def logic_bits(value, width):
    """Canonical vector representation is an MSB-first 01xz string."""
    if isinstance(value, str):
        require(len(value) <= 1030, 'Oversized vector value')
        value = value.lower()
        if value in ('x', 'z'):
            return value * width
        if re.fullmatch(r'0b[01xz]+', value):
            bits = value[2:]
            require(len(bits) <= width, 'Binary vector exceeds port width')
            return bits.zfill(width)
        if re.fullmatch(r'0x[0-9a-fxz]+', value):
            bits = ''.join(d * 4 if d in 'xz' else format(int(d, 16), '04b') for d in value[2:])
            require(len(bits) <= width + 3 and not bits[:-width].strip('0'),
                    'Hexadecimal value exceeds port width')
            return bits[-width:].zfill(width)
        require(re.fullmatch(r'[0-9]{1,309}', value), 'Use unsigned decimal, 0b, 0x, X or Z')
        value = int(value)
    require(type(value) is int and 0 <= value < 1 << width, 'Invalid or overflowing vector value')
    return format(value, f'0{width}b')


def _signals(obj, ports, *, partial=False):
    require(isinstance(obj, dict) and set(obj) <= ports.keys()
            and (partial or len(obj) == len(ports)),
            'Specify exactly the non-clock inputs and only declared expected outputs')
    return {name: logic_bits(value, len(ports[name])) for name, value in obj.items()}


def _encoded(row):
    # Numeric fields are compatible with the two-state and SDF input formats.
    return {n: '0b' + v if 'x' in v or 'z' in v else int(v, 2) for n, v in row.items()}


def _same_example(data, group, name):
    # Match the actual RTL, not just its name or interface.
    example = ROOT / 'examples' / group / (name + '.v')
    return example.is_file() and not example.is_symlink() and example.read_bytes() == data


def _automatic(circuit, top, data, cycles):
    if top == 'rv32pipe' and cycles <= 512 and _same_example(data, 'rv32pipe', top):
        from rv32pipe.pipe_model import simulation_vectors
        return simulation_vectors()['vectors'][:cycles], 'rv32pipe_reference'
    samples = [dict(inputs=inp) for inp, _ in stimuli(circuit, cycles)]
    if top == 'counter32' and _same_example(data, 'rtl', top):
        q = 0
        for row in samples:
            q = 0 if row['inputs']['rst'] else (q + 1) & 0xffffffff
            row['expect'] = {'q': q}
        return samples, 'counter_reference'
    if top == 'alu8' and _same_example(data, 'rtl', top):
        for row in samples:
            p = row['inputs']
            a, b = p['a'], p['b']
            row['expect'] = {'y': (a + b, a - b, a & b, a ^ b)[p['op']] & 255}
        return samples, 'alu_reference'
    return samples, 'structural'


def plan(circuit, top, data, cycles, raw, *, bench=False):
    inputs = {n: pins for n, pins in circuit.inputs.items() if n != circuit.clock}
    if raw is not None:
        parsed = json.loads(raw.decode('utf-8-sig'), object_pairs_hook=_unique)
        require(isinstance(parsed, dict) and set(parsed) == {'vectors'} and
                isinstance(parsed['vectors'], list), 'Expected a vectors list')
        rows, origin = parsed['vectors'], 'user'
        require(cycles is None or cycles == len(rows), 'Cycle count does not match vectors')
    else:
        cycles = 32 if cycles is None else cycles
        require(type(cycles) is int and 1 <= cycles <= MAX_CYCLES, 'Expected 1..4096 cycles')
        rows, origin = _automatic(circuit, top, data if bench else None, cycles)
    require(1 <= len(rows) <= MAX_CYCLES, 'Expected 1..4096 samples')
    signals = [*inputs.values(), *circuit.outputs.values()]
    require(len(rows) * sum(len(s) + 64 for s in signals) <= 12 << 20,
            'Excessive testbench size. Reduce cycles')
    result, encoded = [], []
    for row in rows:
        require(isinstance(row, dict) and set(row) in ({'inputs'}, {'inputs', 'expect'}),
                'Expected inputs and optional expect')
        incoming = _signals(row['inputs'], inputs)
        expected = _signals(row.get('expect', {}), circuit.outputs, partial=True)
        result.append((incoming, expected))
        sample = {'inputs': _encoded(incoming)}
        if expected:
            sample['expect'] = _encoded(expected)
        encoded.append(sample)
    content = (json.dumps({'vectors': encoded}, separators=(',', ':')) + '\n').encode('ascii')
    require(len(content) <= MAX_VECTORS, 'Generated vectors exceed replay budget')
    return result, content, origin


def _test_module(top, circuit, rows, gate_reference):
    """Only checked identifiers and normalized literals enter generated code."""
    bench_name = 'sf_tb' if top != 'sf_tb' else 'sf_tb_auto'
    require(ID.fullmatch(top) and len(top) <= 256, 'Invalid DUT name')
    yield '\x60timescale 1ns/1ps'
    yield f'module {bench_name};'
    yield '  integer checks, errors, unknowns;'
    connections, pins = [], {}
    for mode, signals in [('reg', circuit.inputs), ('wire', circuit.outputs)]:
        for name, port in signals.items():
            require(ID.fullmatch(name) and len(name) <= 256, 'Invalid DUT pin name')
            pin = pins[name] = 'p' + str(len(pins))
            width = len(port)
            bus = '' if width == 1 else f' [{width-1}:0]'
            yield f'  {mode}{bus} {pin};  // {name}'
            if gate_reference is not None and width > 1:
                connections.extend(f'.{name}{i}({pin}[{i}])' for i in range(width))
            else:
                connections.append(f'.{name}({pin})')
    yield f'  {top} dut(\n    ' + ',\n    '.join(connections) + '\n  );'
    yield '  initial begin'
    yield '    checks = 0; errors = 0; unknowns = 0;'
    clock = pins.get(circuit.clock)
    if clock:
        yield f"    {clock} = 1'b0;"
    for index, (inputs, expected) in enumerate(rows, 1):
        for name, value in inputs.items():
            yield f"    {pins[name]} = {len(value)}'b{value};"
        yield f"    #5 {clock} = 1'b1; #1;" if clock else '    #6;'
        for name in circuit.outputs:
            yield f"    if (^{pins[name]} === 1'bx) unknowns = unknowns + 1;"
        targets = [('vector', expected)]
        if gate_reference is not None:
            targets.insert(0, ('rtl', gate_reference[index-1]))
        for source, checks in targets:
            for name, value in checks.items():
                pin = pins[name]
                yield f"    checks = checks + 1; if ({pin} !== {len(value)}'b{value}) begin"
                yield f'      if (errors == 0) $display("SF_MISMATCH cycle={index} {name} ' \
                      f'{source}={value} actual=%b", {pin});'
                yield '      errors = errors + 1; end'
        yield f"    #4 {clock} = 1'b0;" if clock else '    #4;'
    for cond, status in [('if (errors > 0)', 'FAIL'),
                         ('else if (unknowns > 0)', 'INCONCLUSIVE'),
                         ('else if (checks > 0)', 'PASS'), ('else', 'SIMULATED')]:
        yield f'    {cond} $display("SF_TB {status} cycles={len(rows)} comparisons=%0d ' \
              'mismatches=%0d unknown_samples=%0d", checks, errors, unknowns);'
    yield '    $finish;'
    yield '  end'
    yield 'endmodule'


def write_bench(out, top, circuit, rows, encoded, gate_reference=None):
    with (out / 'tb.v').open('xb') as handle:
        for line in _test_module(top, circuit, rows, gate_reference):
            handle.write((line + '\n').encode('ascii'))
            require(handle.tell() <= 32 << 20, 'Generated testbench too large')
    with (out / 'vectors.json').open('xb') as handle:
        handle.write(encoded)
    return dict(testbench='tb.v', testbench_top='sf_tb' if top != 'sf_tb' else 'sf_tb_auto',
                testbench_target='gate' if gate_reference is not None else 'rtl',
                vectors='vectors.json', files={'tb.v': sha((out / 'tb.v').read_bytes()),
                                               'vectors.json': sha(encoded)})
