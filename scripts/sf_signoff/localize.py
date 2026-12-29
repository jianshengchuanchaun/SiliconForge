"""Cross-probe SAT mismatch endpoints and missing route cuts to the source and layout."""
import argparse
from collections import Counter, defaultdict, deque
import json
from pathlib import Path
import re
import sys

if __package__ in (None, ''):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from sf_signoff.formal import functions, ports as port_map, require, sha
from sf_signoff.stage_netlist import _asset, _read

LIMIT = 64


def _source(text, module, signal, bit):
    """Find the driven signal, preferring an assignment over its declaration."""
    text = re.sub(r'//[^\n]*|/\*.*?\*/', lambda m: re.sub(r'[^\n]', ' ', m[0]),
                  text, flags=re.S)
    area = re.search(r'\bmodule\s+' + re.escape(module) + r'\b.*?\bendmodule\b', text, re.S)
    if not area:
        return {}
    target = r'(?<![\w$])(' + re.escape(signal) + r')(?![\w$])'
    assignment = re.compile(target + r'\s*(?:\[\s*(\d+)\s*(?::\s*(\d+)\s*)?\]\s*)?(?:<=|=(?!=))')
    locations = []
    for hit in assignment.finditer(area[0]):
        if hit[2] and bit is not None:
            hi, lo = int(hit[2]), int(hit[3] or hit[2])
            if not min(hi, lo) <= bit <= max(hi, lo):
                continue
        i = area.start() + hit.start(1)
        locations.append((text.count('\n', 0, i) + 1, i - text.rfind('\n', 0, i)))
    kind = 'assignment'
    if not locations:
        hit = re.search(target, area[0])
        if hit is None:
            return {}
        i = area.start() + hit.start(1)
        locations.append((text.count('\n', 0, i) + 1, i - text.rfind('\n', 0, i)))
        kind = 'declaration'
    line, column = locations[-1]
    return dict(rtl_line=line, rtl_column=column, rtl_bit=bit, rtl_signal=signal,
                rtl_module=module, rtl_source_kind=kind,
                rtl_candidate_lines=sorted({row for row, _ in locations})[:16])


def _ports(text, synth, gold):
    if gold:
        return {name if len(port['bits']) == 1 else name + str(bit):
                (name, bit if len(port['bits']) != 1 else None)
                for name, port in gold['ports'].items() for bit in range(len(port['bits']))}
    # A geometry failure can stop before Yosys. Use only top-level declarations.
    top = re.search(r'\bmodule\s+' + re.escape(synth['top']) + r'\b.*?\bendmodule\b', text, re.S)
    if not top:
        return {}
    top = re.sub(r'//[^\n]*|/\*.*?\*/', ' ', top[0], flags=re.S)
    names = {}
    for name in synth['ports']:
        for i in range(len(name), 0, -1):
            if name[i:] and not name[i:].isdigit():
                break
            if re.search(r'(?<![\w$])' + re.escape(name[:i]) + r'(?![\w$])', top):
                names[name] = (name[:i], int(name[i:]) if name[i:] else None)
                break
    return names


def _states(synth):
    result = []
    hierarchy = synth.get('hierarchy', {}).get('instances', [])
    registers = synth.get('registers') or []
    if not registers and synth.get('register'):
        registers = [dict(name=synth['register'], q=synth['outputs'])]
    for reg in registers:
        signal = reg['name']
        module = path = synth['top']
        match = re.fullmatch(r'sfh(\d+)_(.+)', signal)
        if match and int(match[1]) < len(hierarchy):
            scope = hierarchy[int(match[1])]
            module, path, signal = scope['module'], scope['path'], match[2]
        for bit, q in enumerate(reg['q']):
            result.append((module, path, signal, bit if len(reg['q']) > 1 else None, q))
    return result


def missing_cuts(build, tech):
    """Recompute expected vias without relying on annotations in an exception."""
    actual = Counter((w['net'], tuple(w['layer']), tuple(w['rect']))
                     for w in build['wires'] if w['kind'] == 'via')
    channels = {w['net']: (w['rect'][1] + w['rect'][3]) // 2
                for w in build['wires'] if w['kind'] == 'trunk'}
    for p in build['pin_access']:
        x, y = p['at']
        col, net = p['column'], p['net']
        if net not in channels:
            continue
        points = [(1, col, y), (2, col, channels[net])]
        if p['layer'] == tech['metals'][0]:
            points.insert(0, (0, x, y))
        for level, cx, cy in points:
            half = tech['cuts'][level] // 2
            rect = (cx - half, cy - half, cx + half, cy + half)
            layer = tech['vias'][level]
            key = (net, tuple(layer), rect)
            if actual[key]:
                actual[key] -= 1
            else:
                yield p, dict(kind='via', layer=layer, net=net, rect=list(rect))


def _layout(db, binding):
    """Placement is optional for r1. It must share the actual input project."""
    if not db or not (db / 'r3/manifest.json').is_file():
        return None, None
    parent = None
    for i, stage in enumerate(('init', 'synth', 'place', 'route')):
        raw = _read(db, f'r{i}/manifest.json', 1 << 20)
        m = json.loads(raw)
        require(m['schema'] == 'siliconforge.revision.v1' and m['stage'] == stage and
                m['revision'] == i and m['parent'] == parent and
                m['data']['project_sha256'] == binding['project_sha256'],
                'Unrelated physical cross-reference')
        parent = sha(raw)
    state = json.loads(_asset(db, 3, m, 'state.json'))
    require(state['phase'] == 'route' and state['project_sha256'] == binding['project_sha256']
            and state['synth']['rtl_sha256'] == binding['rtl_sha256'], 'Unrelated placement')
    return state['build'], parent


def analyze(context, result, gold=None, layout=None):
    """Report endpoints proven to differ. A failing endpoint need not be the root cause."""
    binding = context['binding']
    synth, cells = context['synth'], context['cells']
    text = context['rtl'].decode('utf-8')
    build, layout_head = context.get('build'), binding['stage_head']
    if build is None:
        try:
            build, layout_head = _layout(layout, binding)
        except (ValueError, KeyError, TypeError, IndexError, OSError):
            # A stale downstream revision must not hide a valid RTL endpoint.
            build, layout_head = None, None
    placed = {i['name']: i for i in build['instances'] if i['role'] == 'active'} if build else {}
    route = result['stage'] == 'route'
    drivers = {}
    logical = {i['name']: i for i in synth['instances']}
    requested = result.get('mismatches', [])
    if route and build:
        for p in build['pin_access']:
            cell = cells[placed[p['instance']]['master']]
            if p['pin'] == cell['output']:
                drivers[p['net']] = (p['instance'], p['pin'])
    else:
        for i in logical.values():
            pin = cells[i['master']]['output']
            drivers[i['pins'][pin]] = (i['name'], pin)
    ports = _ports(text, synth, gold)
    state = _states(synth)
    findings = []

    def add(check, net, inst, pin, reason, source=None, via=None):
        if source is None and net in ports:
            name, bit = ports[net]
            source = _source(text, synth['top'], name, bit)
        info = dict(check=check, net=net, instance=inst, pin=pin, reason=reason,
                    rtl_file=context['rtl_file'], rtl_line=None, rtl_column=None,
                    bbox_dbu=None, dbu_per_micron=None, layout_head=layout_head,
                    confidence='mismatch_endpoint', rtl_path=synth['top'])
        info.update(source or {})
        if inst in placed:
            obj = placed[inst]
            info.update(bbox_dbu=[obj['x'], obj['y'], obj['x']+obj['width'], obj['y']+obj['height']],
                        dbu_per_micron=build['dbu_per_micron'],
                        layout_source='route' if route else 'corresponding_instance')
        if via:
            info.update(bbox_dbu=via['rect'], layer=via['layer'], confidence='missing_cut')
        elif route and inst in logical and logical[inst]['pins'].get(pin) != net:
            info.update(confidence='connection_delta', expected_net=logical[inst]['pins'].get(pin),
                        reason='Route pin differs from its synthesis connection')
        elif not route and inst in logical and inst in placed:
            if placed[inst]['master'] != logical[inst]['master']:
                info.update(confidence='master_delta', reason='Mapped cell differs from layout reference')
        findings.append(info)

    if result['status'] == 'INCONCLUSIVE' and route and build:
        fanout = defaultdict(set)
        by_reg = {q: (mod, path, signal, bit) for mod, path, signal, bit, q in state}
        for gate in synth['instances']:
            cell = cells[gate['master']]
            for pin in cell['inputs']:
                fanout[gate['pins'][pin]].add(gate['pins'][cell['output']])

        def affected(start):
            # Preserve the distinction between an exact via and a reachable
            # endpoint. Connectivity alone cannot prove logical sensitization.
            seen = {start}
            queue = deque([start])
            while queue and len(seen) <= 100000:
                net = queue.popleft()
                if net in by_reg:
                    mod, path, signal, bit = by_reg[net]
                    source = _source(text, mod, signal, bit)
                    return dict(source, rtl_path=path, impacted_net=net)
                if net in ports:
                    name, bit = ports[net]
                    return dict(_source(text, synth['top'], name, bit), impacted_net=net)
                for dest in sorted(fanout.get(net, ())):
                    if dest not in seen:
                        queue.append(dest)
                        seen.add(dest)
            return {}

        for p, via in missing_cuts(build, context['tech']):
            add('via', p['net'], p['instance'], p['pin'], 'Missing expected route cut',
                source=affected(p['net']), via=via)
            if len(findings) >= LIMIT:
                break
    for key in requested[:LIMIT]:
        if key.startswith('port_'):
            net = key[5:]
            name, pin = drivers.get(net, (None, None))
            add(key, net, name, pin, 'SAT witness differs at the output driver')
        elif key.startswith('next_') and key[5:].isdigit() and int(key[5:]) < len(state):
            module, path, signal, bit, net = state[int(key[5:])]
            name, pin = drivers.get(net, (None, None))
            source = _source(text, module, signal, bit)
            source['rtl_path'] = path
            add(key, net, name, pin, 'SAT witness differs at the next-state endpoint', source)
    return findings


def save(path, data):
    with path.open('x', encoding='utf8') as f:
        json.dump(data, f, sort_keys=True, indent=2, allow_nan=False)


def report(proof, raw):
    rows = proof.get('findings', [])
    covered = sum(bool(i.get('rtl_line') and i.get('bbox_dbu')) for i in rows)
    status = 'INCONCLUSIVE'
    if proof['status'] == 'EQUIVALENT':
        status = 'NO_MISMATCH'
    elif covered and covered == len(rows) and len(proof.get('mismatches', [])) <= covered:
        status = 'LOCALIZED'
    elif rows:
        status = 'PARTIAL'
    binding = dict(proof['binding'], proof_sha256=sha(raw))
    return dict(schema='siliconforge.localize.v1', stage='localize', status=status,
                top=proof['top'], proof_stage=proof['stage'], proof_status=proof['status'],
                binding=binding, findings=rows, located=covered, release_allowed=False)


class _Bits:
    """Evaluate an external witness using the same port and transition semantics."""
    BoolVal = staticmethod(bool)

    @staticmethod
    def And(a, b):
        return a and b

    @staticmethod
    def Or(a, b):
        return a or b

    @staticmethod
    def Not(a):
        return not a

    @staticmethod
    def Xor(a, b):
        return a != b

    @staticmethod
    def If(condition, a, b):
        return a if condition else b


def _verify_witness(original, fresh, db, rev):
    """Validate the supplied assignment independently of which SAT model replay found."""
    top = original['top']
    gold, gate = (json.loads(_read(fresh, f'{name}.json', 256 << 20))['modules'][top]
                  for name in ('gold', 'gate'))
    profile = json.loads(_read(fresh, 'state-map.json', 1 << 20))
    state = [v for name in profile['state_lsb_first'] for v in gold['netnames'][name]['bits']]
    manifest = json.loads(_read(db, f'r{rev}/manifest.json', 1 << 20))
    synth = json.loads(_asset(db, rev, manifest, 'state.json'))['synth']
    mapped = [gate['netnames'][q]['bits'][0] for *_, q in _states(synth)]
    variables = original['counterexample']
    expected = {f'i_{n}' for n in port_map(gold, 'input')} | {f's_{i}' for i in range(len(state))}
    require(isinstance(variables, dict) and set(variables) == expected and
            all(type(value) is int and value in (0, 1) for value in variables.values()),
            'Incomplete or invalid SAT witness')
    a, b = (functions(netlist, bits, port_map(netlist, 'input'),
                      profile['clock'], variables, _Bits)
            for netlist, bits in ((gold, state), (gate, mapped)))
    mismatches = sorted(key for key in a if a[key] != b[key])
    require(mismatches and mismatches == sorted(original['mismatches']),
            'Invalid SAT witness or mismatch list')


def run(db, proof_dir, out, layout_reference=None):
    from sf_signoff.stage_formal import run as prove
    db, proof_dir = Path(db).resolve(strict=True), Path(proof_dir).resolve(strict=True)
    out = Path(out).resolve()
    require(not any(out.is_relative_to(d) for d in (db, proof_dir)), 'Choose an independent directory')
    raw = _read(proof_dir, 'manifest.json', 2 << 20)
    original = json.loads(raw)
    stage = original['stage']
    rev = {'syn': 1, 'route': 3}[stage]
    require(original['schema'] == 'siliconforge.stage-formal.v1' and
            original['release_allowed'] is False and
            original['binding']['stage_head'] == sha(_read(db, f'r{rev}/manifest.json', 1 << 20)),
            'Proof belongs to a different checkpoint')
    profile = None
    if original.get('state_map') == 'explicit':
        profile = proof_dir / 'state-map.json'
        require(sha(_read(proof_dir, 'state-map.json', 1 << 20)) ==
                original['binding']['state_map_sha256'], 'State correspondence changed')
    # Derive all findings from an independent replay. Do not import untrusted coordinates.
    out.mkdir(parents=True)
    layout = Path(layout_reference).resolve(strict=True) if layout_reference else None
    replay = prove(db, stage, out/'replay', profile, layout_reference=layout)
    require(all(replay.get(k) == original.get(k) for k in
                ('status', 'stage', 'top', 'binding', 'comparisons', 'proved')) and
            replay['binding'].get('stage_head'), 'Proof does not match independent replay')
    if original['status'] == 'DIFFERENT':
        _verify_witness(original, out/'replay', db, rev)
    data = report(replay, raw)
    data['witness_replayed'] = original['status'] == 'DIFFERENT'
    data['binding']['replay_sha256'] = sha((out/'replay/manifest.json').read_bytes())
    save(out/'manifest.json', data)
    return data


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('db', 'proof_dir', 'out'):
        parser.add_argument(name, type=Path)
    parser.add_argument('--layout-reference', type=Path)
    try:
        print(json.dumps(run(**vars(parser.parse_args())), allow_nan=False))
    except (OSError, ValueError, TypeError, KeyError, IndexError, RecursionError) as error:
        sys.exit('Localization incomplete: ' + str(error)[:300])
