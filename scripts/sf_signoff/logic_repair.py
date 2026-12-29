"""Diagnose a bounded implementation fault and re-prove a separate repaired checkpoint.

The fault selector is used only by the optional challenge generator. Recovery uses
observed differences, RTL counterexamples and the operator's known-good checkpoint.
No input is modified. A replayed logical proof cannot authorize physical release.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import sys

if __package__ in (None, ''):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from sf_signoff import localize, stage_formal
from sf_signoff.formal import require, sha
from sf_signoff.stage_netlist import _asset, _from_map, _read, _render

FAULTS = ('swap-outputs', 'missing-via', 'wrong-gate')
ROUTE_FIELDS = [('labels', 'text'), ('wires', 'net'), ('pin_access', 'net')]


def _canonical(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False, sort_keys=True,
                      separators=(',', ':')).encode('utf8')


def _history(root, n=3):
    previous, steps = None, []
    for i in range(n+1):
        raw = _read(root, f'r{i}/manifest.json', 1 << 20)
        m = json.loads(raw)
        require(m['schema'] == 'siliconforge.revision.v1' and m['revision'] == i
                and m['stage'] == ('init', 'synth', 'place', 'route')[i]
                and m['parent'] == previous and m['data']['release_allowed'] is False,
                'Expected a sealed implementation checkpoint')
        steps.append((m, raw))
        previous = sha(raw)
    require(all(m['data']['project_sha256'] == steps[0][0]['data']['project_sha256']
                for m, _ in steps), 'Different project in implementation history')
    return steps


def _checksum(state):
    return sha(_canonical([state[k] for k in ('schema', 'phase', 'project_sha256', 'synth', 'build')]))


def _state(root, history, revision):
    manifest = history[revision][0]
    state = json.loads(_asset(root, revision, manifest, 'state.json'))
    require(state['schema'] == 'siliconforge.fabric-stage.v1'
            and state['phase'] == manifest['stage']
            and state['project_sha256'] == manifest['data']['project_sha256']
            and _checksum(state) == state['state_sha256'], 'Invalid state payload')
    return state


def _inputs(root, history):
    m = history[0][0]
    content = _asset(root, 0, m, 'inputs/project.json')
    require(sha(content) == m['data']['project_sha256'], 'Input project changed')
    project = json.loads(content)
    approved = {'inputs/project.json'}
    for field in ('map', 'tech', 'library', 'rtl'):
        path = 'inputs/' + project[field]
        require(m['files'][path] == project['sha256'][project[field]], 'Input pin changed')
        approved.add(path)
    if project.get('timing'):
        approved.update(('timing-library.json', 'constraints.sdc'))
        require(m['files']['timing-library.json'] == project['timing']['library_sha256'],
                'Cell model changed')
        library = json.loads(_asset(root, 0, m, 'timing-library.json'))
        cells = (library['corners'][0] if 'corners' in library else library)['cells']
    else:
        cells = _from_map(json.loads(_asset(root, 0, m, 'inputs/' + project['map'])))
    require(set(m['files']) == approved, 'Unexpected private input in design checkpoint')
    return cells


def _copy_blob(root, name, dest, expected):
    parts = name.split('/')
    require(len(name) < 480 and all(re.fullmatch(r'[\w+-][\w.+-]{0,95}', p, re.ASCII)
            and not p.endswith('.') for p in parts), 'Unsafe checkpoint path')
    src = root.joinpath(*parts)
    require(src.resolve(strict=True) == src and src.is_file() and src.stat().st_size <= 512 << 20,
            'Invalid checkpoint file')
    target = dest.joinpath(*parts)
    target.parent.mkdir(parents=True, exist_ok=True)
    digest = hashlib.sha256()
    with src.open('rb') as source, target.open('xb') as out:
        while block := source.read(1 << 20):
            digest.update(block)
            out.write(block)
    require(digest.hexdigest() == expected, 'Reference bytes changed during copy')


def _snapshot(reference, history, dest, revision, changed, *, fault=False, full=False):
    """The diagnosis subset excludes indexes. Full recovery restores the original branch chain."""
    end = 3 if full else revision
    dest.mkdir()
    for n in range(end + 1):
        manifest, raw = history[n]
        rd, wd = reference/f'r{n}', dest/f'r{n}'
        wd.mkdir()
        if n:
            require(set(manifest['files']) == {'index.json', 'state.json'},
                    'Unexpected implementation payload')
        for key, pin in manifest['files'].items():
            if n == revision and key == 'state.json':
                if fault:
                    manifest = dict(manifest, actor='fault-diagnostic', files={key: sha(changed)})
                    raw = _canonical(manifest)
                else:
                    require(sha(changed) == pin, 'Repaired checkpoint does not match reference')
                with (wd/key).open('xb') as f:
                    f.write(changed)
            elif full or n == 0:
                _copy_blob(rd, key, wd, pin)
        with (wd/'manifest.json').open('xb') as f:
            f.write(raw)


def _swap(build, left, right):
    names = {left: right, right: left}
    counts = {}
    for section, field in ROUTE_FIELDS:
        changed = 0
        for row in build[section]:
            if row[field] in names:
                row[field] = names[row[field]]
                changed += 1
        counts[section] = changed
    require(counts['labels'] == 2 and counts['pin_access'] >= 2 and counts['wires'] > 0,
            'Expected exactly two reciprocal port connections')
    return counts


def _set_gate(synth, gate, master, cells):
    gate.update(master=master, kind=cells[master]['kind'])
    raw = _render(synth, synth['instances'], cells)
    synth.update(mapped_verilog=raw.decode(), mapped_sha256=sha(raw))


def _challenge(state, fault, cells):
    """Inject a challenge. Never pass fault location or old values to the repair policy."""
    synth, build = state['synth'], state['build']
    outputs = synth['outputs']
    if fault == 'swap-outputs':
        require(len(outputs) > 1, 'Need two independent output ports')
        prefix = re.sub(r'\d+$', '', outputs[0])
        other = next((n for n in outputs[1:] if re.sub(r'\d+$', '', n) != prefix), outputs[1])
        _swap(build, outputs[0], other)
    elif fault == 'missing-via':
        via = next((w for w in build['wires']
                    if w['net'] == outputs[0] and w['kind'] == 'via'), None)
        require(via, 'No output via')
        build['wires'].remove(via)
    elif fault == 'wrong-gate':
        for gate in synth['instances']:
            model = cells[gate['master']]
            if gate['pins'][model['output']] not in outputs:
                continue
            if model['kind'] not in ('AND2', 'XOR2', 'NAND2'):
                continue
            for name, candidate in sorted(cells.items()):
                if (candidate['kind'] in ('AND2', 'XOR2', 'NAND2')
                    and candidate['kind'] != model['kind'] and
                    set(candidate['inputs']) == set(model['inputs']) and
                    candidate['output'] == model['output']):
                    _set_gate(synth, gate, name, cells)
                    return
        raise ValueError('Need a compatible output gate of another logic family')
    else:
        raise ValueError('Unsupported challenge')


def _serialized(state):
    state['state_sha256'] = _checksum(state)
    return _canonical(state)


def _generate(reference, history, target, case, cells, rev):
    state = _state(reference, history, rev)
    _challenge(state, case, cells)
    _snapshot(reference, history, target, rev, _serialized(state), fault=True)


def _via_index(reference, history, row):
    via = dict(kind='via', net=row['net'], rect=row['bbox_dbu'], layer=row['layer'])
    wires = _state(reference, history, 3)['build']['wires']
    indices = [i for i, w in enumerate(wires) if w == via]
    require(len(indices) == 1, 'No unique reference cut')
    return indices[0], via


def _patch(state, revision, diagnosis, cells, reference_synthesis=None, cut=None):
    """Apply one bounded structural edit. Do not read generator labels or edit RTL."""
    findings = diagnosis['findings']
    require(diagnosis['status'] == 'LOCALIZED' and findings, 'Unresolved source or geometry')
    s = state['synth']
    if revision == 1:
        require(diagnosis['proof_status'] == 'DIFFERENT', 'No Boolean counterexample')
        gold = reference_synthesis['instances']
        require(len(gold) == len(s['instances']), 'Incompatible gate counts')
        diffs = [(a, b) for a, b in zip(s['instances'], gold) if a != b]
        require(len(diffs) == 1, 'Need one different gate')
        bad, expected = diffs[0]
        require(any(i['instance'] == bad['name'] and i['confidence'] == 'master_delta'
                    for i in findings) and bad['master'] != expected['master'] and
                dict(bad, master=expected['master'], kind=expected['kind']) == expected,
                'Counterexample does not identify exactly the changed function')
        before = bad['kind']
        _set_gate(s, bad, expected['master'], cells)
        return dict(action='restore-gate', instance=bad['name'], previous=before,
                    replacement=bad['kind'], edited_instances=1)
    build = state['build']
    if cut:
        require(diagnosis['proof_status'] == 'INCONCLUSIVE' and
                len(findings) == 1 and findings[0]['confidence'] == 'missing_cut',
                'Need one uniquely determined missing cut')
        index, via = cut
        require(via not in build['wires'], 'Cut already present')
        build['wires'].insert(index, via)
        return dict(action='insert-via', inserted=via, added_cuts=1)
    require(diagnosis['proof_status'] == 'DIFFERENT', 'No route counterexample')
    deltas = {i['net']: i['expected_net'] for i in findings if i['confidence'] == 'connection_delta'}
    require(len(deltas) == 2 and set(deltas) == set(deltas.values())
            and all(n in s['outputs'] and n != v for n, v in deltas.items()),
            'Expected a reciprocal exchange of output drivers')
    counts = _swap(build, *deltas)
    return dict(action='restore-output-pair', changed_nets=sorted(deltas), edited=counts)


def _recover(faulty, faulty_history, reference, history, dest, revision, diagnosis, cells, full):
    cut = None
    if revision == 3 and diagnosis['proof_status'] == 'INCONCLUSIVE':
        rows = diagnosis['findings']
        require(len(rows) == 1 and rows[0]['confidence'] == 'missing_cut',
                'No unique cut to restore')
        cut = _via_index(reference, history, rows[0])
    original = _state(reference, history, 1)['synth'] if revision == 1 else None
    state = _state(faulty, faulty_history, revision)
    patch = _patch(state, revision, diagnosis, cells, original, cut)
    restored = _serialized(state)
    require(sha(restored) == history[revision][0]['files']['state.json'],
            'Additional differences remain after the bounded edit')
    _snapshot(reference, history, dest, revision, restored, full=full)
    return patch


def run(db, out, fault=None, reference=None, restore_db=False):
    db, out = Path(db).resolve(strict=True), Path(out).resolve()
    require((fault is None) != (reference is None), 'Choose one challenge or a reference')
    clean = Path(reference).resolve(strict=True) if reference is not None else db
    require(not any(out.is_relative_to(p) for p in (db, clean)), 'Use an independent directory')
    history = _history(clean)
    cells = _inputs(clean, history)
    out.mkdir(parents=True)
    if fault:
        rev = 1 if fault == 'wrong-gate' else 3
        faulty = out/'faulty'
        _generate(clean, history, faulty, fault, cells, rev)
    else:
        faulty = db
        rev = 1 if _read(db, 'r1/manifest.json', 1 << 20) != history[1][1] else 3
    broken = _history(faulty, rev)
    require(all(broken[i][1] == history[i][1] for i in range(rev)),
            'Reference and candidate must have identical predecessor checkpoints')
    require(broken[rev][0]['files']['state.json'] != history[rev][0]['files']['state.json'],
            'No implementation difference')
    stage = 'syn' if rev == 1 else 'route'
    before = stage_formal.run(faulty, stage, out/'before', layout_reference=clean)
    diagnosis = localize.report(before, (out/'before/manifest.json').read_bytes())
    (out/'localization').mkdir()
    localize.save(out/'localization/manifest.json', diagnosis)
    binding = dict(stage_head=sha(history[3][1] if fault else broken[rev][1]),
                   reference_head=sha(history[rev][1]), fault_head=sha(broken[rev][1]),
                   rtl_sha256=before['binding'].get('rtl_sha256'),
                   project_sha256=history[0][0]['data']['project_sha256'])
    report = dict(schema='siliconforge.logic-repair.v1', stage='repair', top=before['top'],
                  status='INCONCLUSIVE', fault_stage=stage, injection=fault, binding=binding,
                  before_status=before['status'], after_status='NOT_RUN', findings=diagnosis['findings'],
                  localization=diagnosis['status'], full_checkpoint=False,
                  release_allowed=False, physical_verification='NOT_RUN',
                  limitations=['Bounded edits against a known-good reference only',
                               'Faulty snapshot is for diagnostics only and omits indexes',
                               'A fresh stream and physical verification are required'])
    try:
        require(before['binding']['stage_head'] == binding['fault_head'], 'Unbound fault')
        report['patch'] = _recover(faulty, broken, clean, history, out/'repaired',
                                   rev, diagnosis, cells, restore_db)
        after = stage_formal.run(out/'repaired', stage, out/'after')
        report.update(after_status=after['status'], proved=after['proved'],
                      comparisons=after['comparisons'])
        require(after['status'] == 'EQUIVALENT' and after['proved'] == after['comparisons'] > 0
                and after['binding']['stage_head'] == binding['reference_head']
                and after['binding']['rtl_sha256'] == binding['rtl_sha256'],
                'Repaired proof did not close')
        require(_history(clean) == history and _history(faulty, rev) == broken,
                'Reference or fault snapshot changed during verification')
        report.update(status='REPAIRED', full_checkpoint=restore_db,
                      repaired_stage_head=after['binding']['stage_head'],
                      state_sha256=history[rev][0]['files']['state.json'])
    except (ValueError, OSError, KeyError, TypeError, IndexError) as error:
        report.update(reason=str(error)[:300])
    report['files'] = {path: sha((out/path).read_bytes()) for path in
                       ('before/manifest.json', 'localization/manifest.json', 'after/manifest.json')
                       if (out/path).is_file()}
    localize.save(out/'manifest.json', report)
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('db', type=Path)
    parser.add_argument('out', type=Path)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument('--fault', choices=FAULTS)
    group.add_argument('--reference', type=Path)
    parser.add_argument('--restore-db', action='store_true', help='Copy validated r0..r3 and indexes')
    try:
        print(json.dumps(run(**vars(parser.parse_args())), allow_nan=False))
    except (OSError, ValueError, TypeError, KeyError, IndexError, RecursionError) as error:
        sys.exit('Repair incomplete: ' + str(error)[:300])
