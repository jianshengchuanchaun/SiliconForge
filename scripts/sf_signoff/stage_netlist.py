"""Shared sealed input and gate model loader for simulation and equivalence."""
import json
from pathlib import Path

from .formal import ID, library_models, require, sha, standalone_source, setup_engine
from .stage_route import reconstruct

__all__ = ['load_stage', 'setup_engine']


def _read(base, key, limit):
    path = (base / key).resolve(strict=True)
    require(path.is_relative_to(base) and path.is_file() and path.stat().st_size <= limit,
            'Invalid database asset')
    return path.read_bytes()


def _asset(root, rev, manifest, key):
    raw = _read(root, f'r{rev}/' + key, (512 if key == 'state.json' else 64) << 20)
    require(sha(raw) == manifest['files'][key], 'Content changed since sealing: ' + key)
    return raw


def _from_map(config):
    cells = {}
    for kind, spec in config['cells'].items():
        name, pins = spec['master'], spec['pins']
        require(name not in cells, 'Ambiguous master')
        if kind == 'DFF':
            cells[name] = dict(kind=kind, inputs=[pins['CLK'], pins['D']],
                               clock=pins['CLK'], data=pins['D'], output=pins['Q'],
                               complement=pins.get('QN'))
        else:
            cells[name] = dict(kind=kind, inputs=[pins['A']] if kind == 'INV' else
                               [pins['A'], pins['B']], output=pins['Y'])
    return cells


def _render(synth, instances, cells):
    """Match the scalar Verilog format of synthesis::mapping::render."""
    top, inputs, outputs = synth['top'], synth['inputs'], synth['outputs']
    ports = set(inputs + outputs)
    require(synth['ports'] == inputs + outputs and len(ports) == len(synth['ports'])
            and outputs and all(ID.fullmatch(n) for n in ports), 'Bad scalar interface')
    nets, seen, driven = set(), set(), set(inputs)
    lines = []
    for inst in instances:
        master, name, pins = inst['master'], inst['name'], inst['pins']
        cell = cells[master]
        required = set(cell['inputs']) | {cell['output']}
        if cell.get('complement'):
            required.add(cell['complement'])
        require(name not in seen and ID.fullmatch(name) and required == pins.keys()
                and all(ID.fullmatch(n) for n in pins.values()), 'Invalid active instance or pins')
        seen.add(name)
        nets.update(pins.values())
        for output in required - set(cell['inputs']):
            require(pins[output] not in driven, 'Multiple gate drivers')
            driven.add(pins[output])
        args = ', '.join(f'.{p}({pins[p]})' for p in sorted(pins))
        lines.append(f'  {master} {name} ({args});')
    require(nets == driven and ports <= nets, 'Undriven wire or incomplete interface')
    header = f"module {top}(input wire {', '.join(inputs)}, output wire {', '.join(outputs)});"
    wires = [f'  wire {n};' for n in sorted(nets - ports)]
    return '\n'.join([header, *wires, *lines, 'endmodule', '']).encode()


def load_stage(db: Path, stage: str, context=None):
    """Read r1 or independently reconstruct r3. No dependency on r4 exports."""
    root = Path(db).resolve(strict=True)
    revision = {'syn': 1, 'route': 3}[stage]
    head, manifests = None, []
    for i in range(revision + 1):
        raw = _read(root, f'r{i}/manifest.json', 2 << 20)
        m = json.loads(raw)
        require(m['schema'] == 'siliconforge.revision.v1' and m['revision'] == i
                and m['stage'] == ('init', 'synth', 'place', 'route')[i]
                and m.get('parent') == head, 'Broken database history')
        manifests.append(m)
        head = sha(raw)
    project_raw = _asset(root, 0, manifests[0], 'inputs/project.json')
    project = json.loads(project_raw)
    project_hash = sha(project_raw)
    require(all(m['data']['project_sha256'] == project_hash for m in manifests),
            'Mismatched project revisions')

    def project_input(field):
        name = project[field]
        data = _asset(root, 0, manifests[0], 'inputs/' + name)
        require(sha(data) == project['sha256'][name], 'Project input changed')
        return data

    rtl, mapping = project_input('rtl'), project_input('map')
    standalone_source(rtl)
    base = _from_map(json.loads(mapping))
    if project.get('timing'):
        library = _asset(root, 0, manifests[0], 'timing-library.json')
        require(sha(library) == project['timing']['library_sha256'], 'Invalid timing library')
        content = json.loads(library)
        corners = content['corners'] if 'corners' in content else [content]
        cells = corners[0]['cells']
        for name in base.keys() & cells.keys():
            a, b = base[name], cells[name]
            require(all(a.get(k) == b.get(k) for k in ('kind', 'output', 'clock', 'data'))
                    and set(a['inputs']) == set(b['inputs']), 'Conflicting cell declarations')
    else:
        library, cells = mapping, base
        corners = [dict(cells=cells)]
    models = library_models({'corners': corners}).encode()

    state = json.loads(_asset(root, revision, m, 'state.json'))
    require(state['schema'] == 'siliconforge.fabric-stage.v1' and state['phase'] == m['stage']
            and state['project_sha256'] == project_hash, 'Invalid implementation checkpoint')
    checksum = json.dumps([state[k] for k in ('schema', 'phase', 'project_sha256', 'synth', 'build')],
                          sort_keys=True, ensure_ascii=False, allow_nan=False, separators=(',', ':'))
    require(sha(checksum.encode()) == state['state_sha256'], 'Checkpoint checksum mismatch')
    del checksum
    synth = state['synth']
    top = synth['top']
    require(ID.fullmatch(top) and synth['schema'] == 'siliconforge.synthesis.v1'
            and synth['stage'] == 'mapped' and synth['rtl_sha256'] == sha(rtl)
            and synth['map_sha256'] == sha(mapping), 'Mismatched synthesis inputs')
    binding = dict(stage_head=head, revision=revision, project_sha256=project_hash,
                   state_sha256=m['files']['state.json'], rtl_sha256=sha(rtl),
                   library_sha256=sha(library), model_sha256=sha(models), map_sha256=sha(mapping))
    if context is not None:
        context.update(binding=binding, cells=cells, rtl_file=project['rtl'], rtl=rtl, synth=synth)
    if stage == 'syn':
        mapped = synth['mapped_verilog'].encode()
        require(sha(mapped) == synth['mapped_sha256'] and
                _render(synth, synth['instances'], cells) == mapped, 'Inconsistent mapped netlist')
        evidence = dict(source='r1.synth.mapped_verilog', active_instances=len(synth['instances']))
    else:
        build = state['build']
        tech = project_input('tech')
        require(build['top'] == top and build['project_sha256'] == project_hash
                and build['input_sha256'] == project['sha256'], 'Mismatched routed design')
        parsed_tech = json.loads(tech)
        if context is not None:
            context.update(build=build, tech=parsed_tech)
        instances, evidence = reconstruct(build, parsed_tech, synth['ports'])
        mapped = _render(synth, instances, cells)
        binding.update(tech_sha256=sha(tech))
    binding.update(mapped_sha256=sha(mapped))
    return dict(top=top, rtl=rtl, mapped=mapped, models=models, synth=synth,
                binding=binding, evidence=evidence)
