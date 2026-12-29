"""Simulate a sealed routed gate checkpoint with a fully annotated SDF subset."""
import argparse
import json
from pathlib import Path
import subprocess
import sys

if __package__ in ('', None):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from sf_signoff.formal import require, setup_engine, sha
from sf_signoff.sim_logic import Circuit, elaborate, validate_source
from sf_signoff.simulate import read_local, stimuli, MAX_VECTORS
from sf_signoff import sdf_codec, sdf_events, sdf_model


def run(db, out, sdf=None, vectors=None, cycles=None, corner=None):
    db, out = Path(db).resolve(strict=True), Path(out)
    require(not out.exists() and not out.is_symlink() and not out.resolve().is_relative_to(db),
            'Choose a fresh output directory outside the database')
    require(vectors is None or cycles is None, 'Provide either cycles or a vector file')
    stimulus = read_local(vectors, {'.json'}, MAX_VECTORS) if vectors is not None else None
    data = read_local(sdf, {'.sdf'}, 64 << 20) if sdf is not None else None
    model, stage = sdf_model.load(db, corner)
    # Both modes go through the same parser. Nothing uses unparsed delay data.
    if data is None:
        data = sdf_codec.encode(model)
    arcs, wires, checks = sdf_codec.decode(model, data)
    rtl = validate_source(stage['rtl'])
    name, module = elaborate(setup_engine(), rtl, model.top, stage['synth'].get('parameters'))
    require(name == model.top, 'Wrong RTL top')
    reference = Circuit(module)
    samples = list(stimuli(reference, cycles, stimulus))
    out.mkdir(parents=True)
    with (out / 'design.sdf').open('xb') as handle:
        handle.write(data)
    vcd = out / 'wave.vcd'
    with vcd.open('x', encoding='ascii', newline='\n') as handle:
        result = sdf_events.simulate(model, (arcs, wires, checks), reference, samples, handle)
    mismatch = result.get('first_mismatch') or {}
    if mismatch.get('scalar_port'):
        # Reopen only for a failure. Keep the route geometry out of the
        # steady-state simulation footprint. This is an observation point.
        from sf_signoff import localize
        from sf_signoff.stage_netlist import load_stage
        context = {}
        load_stage(db, 'route', context)
        require(context['binding']['stage_head'] == model.binding['stage_head'],
                'Layout revision changed during cross-probing')
        failure = dict(stage='route', status='DIFFERENT',
                       mismatches=['port_' + mismatch['scalar_port']])
        result['findings'] = localize.analyze(context, failure, module)
        for row in result['findings']:
            row.update(confidence='timed_output', reason='First failing timed output endpoint')
    binding = model.binding.copy()
    binding.update(sdf_sha256=sha(data), vectors_sha256=sha(stimulus) if stimulus else None)
    for rev, pin in [(3, 'stage_head'), (5, 'timing_head')]:
        require(sha((db / f'r{rev}/manifest.json').read_bytes()) == binding[pin],
                'Design checkpoint changed during simulation')
    mode = 'routed_spef_elmore' if binding['spef_sha256'] else 'synthetic_lumped_capacitance'
    changed, paths = 0, []
    for kind, observed, baseline in [('IOPATH', arcs, model.arcs),
                                     ('INTERCONNECT', wires, model.wires),
                                     ('SETUPHOLD', checks, model.checks)]:
        for key, value in observed.items():
            if value != baseline[key]:
                changed += 1
                if len(paths) < 16:
                    paths.append(dict(kind=kind, path=key, estimated_fs=baseline[key],
                                      applied_fs=value))
    result.update(schema='siliconforge.sdf.v1', stage='sdf', top=model.top, corner=model.corner,
                  binding=binding, waveform=vcd.name, period_ns=model.period/1_000_000,
                  files={'design.sdf': sha(data), vcd.name: sha(vcd.read_bytes())},
                  annotation='imported' if sdf is not None else 'estimated',
                  coverage_pct=100., cells=len(model.masters), iopaths=len(arcs),
                  interconnects=len(wires), setupholds=2*len(checks),
                  delays_changed=changed, changed_paths=paths,
                  estimation=dict(model=mode, **model.stats),
                  max_cell_delay_ps=max(map(max, arcs.values())) / 1000,
                  max_wire_delay_ps=max(map(max, wires.values())) / 1000,
                  stimulus='user' if stimulus else 'deterministic', clock=model.clock,
                  sampling='Drive at falling edge. Sample 1 fs before next falling edge.',
                  release_allowed=False, limitations=[
                      'Selected corner, pre-fill routed database. No extracted GDS or signoff.',
                      'SDF 3.0 bound flat ABSOLUTE IOPATH, INTERCONNECT and SETUPHOLD only. '
                      '1ps units, 1fs precision, typical value of any triples.',
                      'Two-state inertial gates and wires. Registers start at zero. '
                      'Positive clock edges only. Violations are recorded without X injection.',
                      'Generated delays use worst conditional arcs and a common worst slew. '
                      'Negative setup or hold constraints are conservatively floored to zero.',
                      'Synthetic libraries without SPEF use wire capacitance and zero wire delay.'])
    # Normalize tuple keys and delay pairs for in-process and CLI callers.
    result = json.loads(json.dumps(result, allow_nan=False))
    with (out / 'manifest.json').open('x', encoding='utf8') as handle:
        json.dump(result, handle, indent=2, sort_keys=True, allow_nan=False)
    return result


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('db', type=Path)
    cli.add_argument('out', type=Path)
    cli.add_argument('--sdf', type=Path)
    cli.add_argument('--corner')
    group = cli.add_mutually_exclusive_group()
    group.add_argument('--vectors', type=Path)
    group.add_argument('--cycles', type=int)
    args = cli.parse_args()
    try:
        print(json.dumps(run(**vars(args)), allow_nan=False))
    except (KeyError, TypeError, ValueError, IndexError, ArithmeticError, OSError,
            AttributeError, ImportError, RecursionError, subprocess.SubprocessError) as error:
        print('SDF simulation incomplete. ' + str(error)[:400], file=sys.stderr)
        return 2
    return 0


if __name__ == '__main__':
    sys.exit(main())
