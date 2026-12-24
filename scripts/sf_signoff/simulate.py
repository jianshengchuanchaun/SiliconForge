"""Simulate self-contained RTL or compare a sealed gate netlist against its RTL."""

import argparse
import json
from pathlib import Path
import random
import re
import subprocess
import sys

if __package__ in ('', None):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from sf_signoff.formal import require, sha
from sf_signoff.sim_logic import Circuit, MAX_GATE, MAX_RTL, elaborate, validate_source

MAX_CYCLES = 4096
MAX_VECTORS = 4 << 20


def read_local(path, extensions, limit):
    require(not path.drive.startswith('\\\\') and ':' not in str(path)[len(path.drive):],
            'Network paths and data streams are disabled')
    require(path.suffix.lower() in extensions and path.is_file() and not path.is_symlink(),
            'Expected a local regular file of the specified type')
    require(0 < path.stat().st_size <= limit, 'Empty or oversized file')
    with path.open('rb') as handle:
        result = handle.read(limit + 1)
    require(0 < len(result) <= limit, 'Empty or oversized file')
    return result


def _unique(pairs):
    value = dict(pairs)
    require(len(value) == len(pairs), 'Duplicate JSON key')
    return value


def _values(data, ports, *, partial=False):
    require(isinstance(data, dict) and set(data) <= set(ports) and
            (partial or set(ports) == set(data)),
            'Each vector must assign all non-clock inputs. Check signal names and directions')
    result = {}
    for name, value in data.items():
        if isinstance(value, str):
            require(len(value) <= 320 and re.fullmatch(r'0[xX][0-9a-fA-F]+|[0-9]+', value),
                    'Expected unsigned decimal or 0x hexadecimal')
            value = int(value, 16 if value.lower().startswith('0x') else 10)
        require(type(value) is int and 0 <= value < 1 << len(ports[name]),
                'Invalid value or signal overflow on ' + name)
        result[name] = value
    return result


def stimuli(circuit, cycles=None, raw=None):
    """Use all supplied vectors, otherwise deterministic reset, corners and random data."""
    inputs = {k: bits for k, bits in circuit.inputs.items() if k != circuit.clock}
    if raw is not None:
        doc = json.loads(raw.decode('utf-8-sig'), object_pairs_hook=_unique)
        require(isinstance(doc, dict) and set(doc) == {'vectors'} and
                isinstance(doc['vectors'], list) and 1 <= len(doc['vectors']) <= MAX_CYCLES,
                'Expected {"vectors": [...]} with 1..4096 samples')
        require(cycles is None or cycles == len(doc['vectors']),
                'Cycle count must match the vector count')
        require(len(inputs) * len(doc['vectors']) <= 800_000, 'Too many input samples')
        for row in doc['vectors']:
            require(isinstance(row, dict) and set(row) in ({'inputs'}, {'inputs', 'expect'}),
                    'Each sample needs inputs and optional expect')
            yield (_values(row['inputs'], inputs),
                   _values(row.get('expect', {}), circuit.outputs, partial=True))
        return
    cycles = 32 if cycles is None else cycles
    require(type(cycles) is int and 1 <= cycles <= MAX_CYCLES, 'Expected 1..4096 cycles')
    require(len(inputs) * cycles <= 800_000, 'Too many input samples')
    bits = sum(len(v) for v in inputs.values())
    rng = random.Random(0)
    for index in range(cycles):
        if not circuit.clock and bits <= 12 and (1 << bits) <= cycles and index < 1 << bits:
            pattern = index
        elif index in (0, 1):
            pattern = 0 if index == 0 else (1 << bits) - 1
        else:
            pattern = rng.getrandbits(bits)
        values = {}
        for name, pins in inputs.items():
            value, pattern = pattern & ((1 << len(pins)) - 1), pattern >> len(pins)
            if circuit.clock and len(pins) == 1:
                if name.lower() in ('rst', 'reset', 'rst_i', 'reset_i'):
                    value = int(index == 0)
                elif name.lower() in ('rstn', 'rst_n', 'resetn', 'reset_n', 'rst_ni', 'reset_ni'):
                    value = int(index != 0)
            values[name] = value
        yield values, {}


def _hex(value, width):
    return format(value, '0%dx' % ((width + 3) // 4))


class Trace:
    """VCD with separate DUT and reference scopes and a small hexadecimal preview."""

    def __init__(self, stream, rtl, gate):
        self.stream, self.rows, self.preview = stream, [], []
        groups = [('output', rtl.outputs), ('input', rtl.inputs)]
        if gate:
            groups.insert(1, ('rtl', rtl.outputs))
        stream.write('$version SiliconForge functional simulation $end\n'
                     '$timescale 1ns $end\n')
        for direction, signals in groups:
            stream.write(f'$scope module {direction}_signals $end\n')
            for name, pins in signals.items():
                tag = 'v' + str(len(self.rows))
                size = len(pins)
                data = dict(name=name, direction=direction, width=size, values=[])
                if len(self.rows) < 24:
                    self.preview.append(data)
                self.rows.append((tag, data))
                bus = '' if size == 1 else f' [{size-1}:0]'
                stream.write(f'$var wire {size} {tag} {name}{bus} $end\n')
            stream.write('$upscope $end\n')
        stream.write('$enddefinitions $end\n')

    def record(self, time, inputs, outputs, reference, preview):
        sample = {'output': outputs, 'input': inputs, 'rtl': reference}
        self.stream.write(f'#{time}\n')
        for i, (tag, item) in enumerate(self.rows):
            size = item['width']
            value = sample[item['direction']][item['name']]
            if preview and i < 24 and len(item['values']) < 32:
                item['values'].append(_hex(value, size))
            if size == 1:
                self.stream.write(f'{value}{tag}\n')
            else:
                self.stream.write(f'b{value:0{size}b} {tag}\n')


def simulate(rtl, gate, vectors, stream):
    """Compare every output after settling. Explicit expectations are checked separately."""
    require(gate is None or gate.clock == rtl.clock, 'RTL and netlist clocks differ')
    size = sum(len(c.schedule) + len(c.flops) for c in (rtl, gate) if c is not None)
    require(size * len(vectors) <= 100_000_000, 'Too many gate evaluations. Reduce cycles')
    trace = Trace(stream, rtl, gate)
    require(sum(d['width'] + 16 for _, d in trace.rows) * 2 * len(vectors) <= 32 << 20,
            'Trace too large. Reduce cycles')
    checks, mismatches, first = 0, 0, None
    for i, (inputs, expected) in enumerate(vectors):
        reference = rtl.step(inputs)
        actual = gate.step(inputs) if gate else reference
        if rtl.clock:
            trace.record(10*i, {**inputs, rtl.clock: 0}, actual[0], reference[0], False)
            trace.record(10*i+5, {**inputs, rtl.clock: 1}, actual[1], reference[1], True)
        else:
            trace.record(10*i, inputs, actual[1], reference[1], True)
        targets = [('vector', expected)]
        if gate:
            targets.insert(0, ('rtl', reference[1]))
        for source, target in targets:
            for name, value in target.items():
                checks += 1
                if value != actual[1][name]:
                    mismatches += 1
                    if first is None:
                        width = len(rtl.outputs[name])
                        first = dict(cycle=i+1, signal=name, source=source,
                                     expected=_hex(value, width), actual=_hex(actual[1][name], width))
    stream.write(f'#{10*len(vectors)}\n')
    status = 'FAIL' if mismatches else ('PASS' if checks else 'SIMULATED')
    return dict(status=status, cycles=len(vectors), clock=rtl.clock, comparisons=checks,
                mismatches=mismatches, first_mismatch=first, preview=trace.preview)


def run(stage, source, out, top=None, cycles=None, vectors=None, route=False):
    from sf_signoff.stage_netlist import load_stage, setup_engine

    require(stage in ('rtl', 'gate') and (stage == 'gate' or not route), 'Invalid stage')
    require(not out.exists() and not out.is_symlink(), 'Choose a fresh simulation directory')
    raw = read_local(vectors, {'.json'}, MAX_VECTORS) if vectors is not None else None
    netlist, parameters = None, {}
    if stage == 'rtl':
        data = read_local(source, {'.v', '.sv'}, MAX_RTL)
        binding = dict(stage_head=None, rtl_sha256=sha(data))
    else:
        require(top is None, 'Gate simulation uses the database top')
        require(not out.resolve().is_relative_to(source.resolve(strict=True)),
                'Choose an output outside the design database')
        selected = load_stage(source, 'route' if route else 'syn')
        data, top = selected['rtl'], selected['top']
        parameters = selected['synth'].get('parameters', {})
        binding = dict(selected['binding'])
        require(binding['rtl_sha256'] == sha(data) and binding['stage_head'],
                'Missing simulation input binding')
        netlist = validate_source(selected['models'] + b'\n' + selected['mapped'], MAX_GATE)
    binding['vectors_sha256'] = sha(raw) if raw is not None else None
    source_bytes = validate_source(data)
    engine = setup_engine()
    top, module = elaborate(engine, source_bytes, top, parameters)
    rtl = Circuit(module)
    samples = list(stimuli(rtl, cycles, raw))
    gate = None
    if netlist is not None:
        _, mapped = elaborate(engine, netlist, top)
        gate = Circuit(mapped, module)
    out.mkdir(parents=True)
    wave = out / 'wave.vcd'
    with wave.open('x', encoding='ascii', newline='\n') as handle:
        result = simulate(rtl, gate, samples, handle)
    result.update(schema='siliconforge.simulation.v1', stage=stage, top=top,
                  netlist_stage=('route' if route else 'syn') if gate else None,
                  parameters=parameters, binding=binding, waveform=wave.name,
                  files={wave.name: sha(wave.read_bytes())},
                  engine=Path(engine).name, release_allowed=False,
                  stimulus='user' if raw is not None else 'deterministic',
                  sampling='post_rising_edge' if rtl.clock else 'combinational',
                  limitations=['Finite test vectors only. No formal proof.',
                               'Two-state zero-delay logic. Registers start at zero.',
                               'VCD time is illustrative. No SDF or timing simulation.'])
    with (out / 'manifest.json').open('x', encoding='utf-8') as handle:
        json.dump(result, handle, indent=2, sort_keys=True, allow_nan=False)
    return result


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('stage', choices=('rtl', 'gate'))
    cli.add_argument('source', type=Path, help='RTL source file or sealed design database')
    cli.add_argument('out', type=Path, help='Fresh output directory')
    cli.add_argument('--top')
    cli.add_argument('--cycles', type=int)
    cli.add_argument('--vectors', type=Path)
    cli.add_argument('--route', action='store_true', help='Use routed gates instead of synthesis')
    args = cli.parse_args()
    try:
        print(json.dumps(run(**vars(args)), allow_nan=False))
    except (KeyError, ValueError, TypeError, ImportError, OSError, RecursionError,
            OverflowError, subprocess.SubprocessError) as error:
        print('Simulation incomplete. ' + str(error)[:1200], file=sys.stderr)
        return 2
    return 0


if __name__ == '__main__':
    sys.exit(main())
