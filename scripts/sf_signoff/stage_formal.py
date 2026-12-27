"""Prove RTL against a sealed synthesis checkpoint or reconstructed route."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import sys

if __package__ in (None, ''):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from sf_signoff.formal import lower, prove, require, sha
from sf_signoff.stage_netlist import load_stage, setup_engine


def _state(synth, profile):
    # Counter lowering drives scalar output ports directly. General RTL
    # lowering emits an ordered list of registers with explicit Q bits.
    regs = synth.get('registers') or []
    clock = synth.get('clock')
    names, bits = [], []
    hierarchy = synth.get('hierarchy', {}).get('instances', [])
    for reg in regs:
        name = reg['name']
        match = re.fullmatch(r'sfh([0-9]+)_(.+)', name)
        if match and int(match[1]) < len(hierarchy):
            path = hierarchy[int(match[1])]['path']
            name = path.removeprefix(synth['top'] + '.') + '.' + match[2]
        names.append(name)
        require(len(reg['q']) == reg['width'], 'Incomplete state vector')
        bits.extend(reg['q'])
    if not regs and synth.get('register'):
        names = [synth['register']]
        bits = synth['outputs']
    if profile is None:
        config = dict(schema='siliconforge.state-map.v1', top=synth['top'],
                      clock=clock, state_lsb_first=names)
        raw = (json.dumps(config, indent=2, allow_nan=False) + '\n').encode()
    else:
        require(profile.is_file() and profile.stat().st_size <= 1 << 20, 'Invalid state map')
        raw = profile.read_bytes()
        config = json.loads(raw)
        require(config['schema'] == 'siliconforge.state-map.v1' and config['top'] == synth['top']
                and config['clock'] == clock and isinstance(config['state_lsb_first'], list)
                and all(isinstance(n, str) and n for n in config['state_lsb_first']),
                'State map does not match the design')
    return config, raw, bits


def run(db, stage, out, profile=None, *, layout_reference=None):
    db = Path(db).resolve(strict=True)
    out = Path(out).resolve()
    require(not out.is_relative_to(db), 'Choose a separate proof directory')
    out.mkdir(parents=True)
    result = dict(schema='siliconforge.stage-formal.v1', stage=stage, top=None,
                  status='INCONCLUSIVE', comparisons=0, proved=0, binding={},
                  release_allowed=False)
    context, gold = {}, None
    try:
        checkpoint = load_stage(db, stage, context)
        top, synth, binding = checkpoint['top'], checkpoint['synth'], checkpoint['binding']
        result.update(top=top, binding=binding, evidence=checkpoint['evidence'])
        config, raw, bits = _state(synth, profile)
        binding['state_map_sha256'] = sha(raw)
        (out / 'state-map.json').write_bytes(raw)
        (out / 'gold.v').write_bytes(checkpoint['rtl'])
        (out / 'gate.v').write_bytes(checkpoint['models'] + checkpoint['mapped'])
        engine = setup_engine()
        import z3
        result.update(yosys=Path(engine).name, z3=z3.get_version_string(),
                      state_map='automatic' if profile is None else 'explicit',
                      domain='two_state_single_clock_transition' if bits else 'two_state_combinational',
                      limitations=['Declared cell functions and positive-edge DFFs only',
                                   'No X/Z, initialization, timing, power or transistor behavior',
                                   'Routed signal paths are checked at r3, not extracted from GDS'
                                   if stage == 'route' else 'Synthesis checkpoint only'])
        gold = lower(engine, out, 'gold', top, synth.get('parameters'))
        gate = lower(engine, out, 'gate', top)
        result.update(prove(gold, gate, config, 300, z3, mapped_state=bits))
        if result['status'] == 'NOT_EQUIVALENT':
            result['status'] = 'DIFFERENT'
    except (KeyError, IndexError, ValueError, TypeError, AttributeError, ArithmeticError,
            RecursionError, ImportError, OSError, subprocess.SubprocessError) as error:
        result.update(status='INCONCLUSIVE', reason=f'{type(error).__name__}: {str(error)[:240]}')
    if context.get('binding') and result['status'] != 'EQUIVALENT':
        # A failed reconstruction can still expose the validated stage and the missing cut.
        result.update(top=context['synth']['top'], binding=context['binding'])
        try:
            from sf_signoff.localize import analyze
            result['findings'] = analyze(context, result, gold, layout_reference or db)
        except (ValueError, OSError, TypeError, KeyError, IndexError, AttributeError,
                ArithmeticError, RecursionError) as error:
            result['localization_error'] = str(error)[:240]
    with (out / 'manifest.json').open('x', encoding='utf8') as f:
        json.dump(result, f, indent=2, sort_keys=True, allow_nan=False)
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('db', type=Path)
    parser.add_argument('stage', choices=('syn', 'route'))
    parser.add_argument('out', type=Path)
    parser.add_argument('--map', type=Path, dest='profile')
    args = parser.parse_args()
    try:
        proof = run(args.db, args.stage, args.out, args.profile)
    except (OSError, ValueError) as error:
        print('Cannot create proof: ' + str(error)[:240], file=sys.stderr)
        sys.exit(2)
    print(json.dumps(proof, allow_nan=False))
    sys.exit({'EQUIVALENT': 0, 'DIFFERENT': 1, 'INCONCLUSIVE': 2}[proof['status']])
