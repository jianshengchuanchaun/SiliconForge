"""Plan one bounded PDN-width ECO from an operator-pinned static IR result.

The candidate needs an independent build and verification. Neither the source
database nor its power evidence is edited. No external programs are launched.
"""
import argparse
import hashlib
import json
import math
import re
import sys
from pathlib import Path, PureWindowsPath


def check(ok, reason):
    if not ok:
        raise ValueError(reason)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def encode(obj):
    return (json.dumps(obj, sort_keys=True, indent=2, allow_nan=False) + '\n').encode()


def unique(pairs):
    d = dict(pairs)
    check(len(d) == len(pairs), 'Duplicate JSON key')
    return d


def decode(data):
    value = json.loads(data.decode('utf-8-sig'), object_pairs_hook=unique,
                       parse_constant=lambda _: check(False, 'Non-finite number'))
    check(isinstance(value, dict), 'Expected a JSON object')
    return value


def parts(name):
    check(isinstance(name, str), 'Invalid file name')
    names = name.split('/')
    for part in names:
        check(re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_.+-]{0,155}', part)
              and not part.endswith('.') and not PureWindowsPath(part).is_reserved(),
              'Unsafe input name')
    return names


def local(root, name, limit):
    path = root
    for part in parts(name):
        path /= part
        check(not path.is_symlink() and path.resolve(strict=True) == path, 'Indirect input path')
    check(path.is_file() and 0 < path.stat().st_size <= limit, 'Invalid input size')
    return path


def pinned(root, name, pin, limit=32 << 20):
    b = local(root, name, limit).read_bytes()
    check(sha(b) == pin, 'Input fingerprint mismatch: ' + name)
    return b


def history(db, binding):
    head = None
    for i, stage in enumerate(('init', 'synth', 'place', 'route', 'stream')):
        raw = local(db, f'r{i}/manifest.json', 16 << 20).read_bytes()
        rev = decode(raw)
        check(rev['schema'] == 'siliconforge.revision.v1' and rev['revision'] == i
              and rev['stage'] == stage and rev['parent'] == head
              and rev['data']['project_sha256'] == binding['project_sha256']
              and rev['data']['release_allowed'] is False, 'Broken design history')
        if i == 0:
            inputs = rev['files']
        head = sha(raw)
    check(head == binding['stream_head'] and binding['stage'] == 'stream'
          and rev['data']['layout_sha256'] == binding['layout_sha256'], 'Stale stream')
    for name in ('artifacts/layout.gds', 'artifacts/build.json'):
        h = hashlib.sha256()
        with local(db, 'r4/' + name, 512 << 20).open('rb') as f:
            for chunk in iter(lambda: f.read(2 << 20), b''):
                h.update(chunk)
        check(h.hexdigest() == rev['files'][name], 'Changed stream artifact')
    check(rev['files']['artifacts/layout.gds'] == binding['layout_sha256'], 'Stale layout')
    return inputs


def inputs_for(db, binding):
    inputs = history(db, binding)
    files = {}

    def copy(name, source, pin, limit):
        parts(name)
        check(inputs[source] == pin and all(
            not (name.lower() + '/').startswith(n.lower() + '/')
            and not (n.lower() + '/').startswith(name.lower() + '/') for n in files),
              'Conflicting input name or fingerprint')
        files[name] = pinned(db, 'r0/' + source, pin, limit)
        return files[name]

    project = decode(copy('project.json', 'inputs/project.json', binding['project_sha256'], 1 << 20))
    names = [project[k] for k in ('rtl', 'map', 'library', 'tech')]
    check(project['schema'] == 'siliconforge.rtl-project.v1'
          and len(set(names)) == 4 and set(names) == set(project['sha256']),
          'Expected a sealed RTL project')
    for name in names:
        copy(name, 'inputs/' + name, project['sha256'][name], 512 << 20)
    if project.get('timing') is not None:
        timing = project['timing']
        for k, source in [('library', 'timing-library.json'), ('sdc', 'constraints.sdc')]:
            name = timing[k]
            copy(name, source, timing[k + '_sha256'], 128 << 20)
    tech = decode(files[project['tech']])
    check(project['sha256'][project['tech']] == binding['tech_sha256']
          and tech['schema'] == 'siliconforge.fabric.v1', 'Unexpected fabric technology')
    return project, tech, files


def close(actual, expected):
    return math.isclose(actual, expected, rel_tol=1e-7, abs_tol=1e-10)


def operating_point(report, profile, tech):
    """Reconcile a V2 scenario without replacing its original profile or contact map."""
    op = profile['operating_point']
    meta = report['operating_point']
    check(report['source_model'] == 'series_contacts' and not profile.get('current_ua')
          and not profile.get('sources_dbu') and op['dc_limits_c'] == op['operating_c']
          and op['frequency_mhz'] > 0 and len(op['materials']) == 7
          and all(math.isfinite(op[k]) and op[k] == meta[k]
                  for k in ('frequency_mhz', 'reference_c', 'operating_c', 'dc_limits_c')),
          'Inconsistent operating point')
    materials = {tuple(m['layer']): m for m in op['materials']}
    check(len(materials) == 7, 'Duplicate material')
    for kind, result, field in (('metal', 'metal_per_square', 'sheet_ohm'), ('via', 'via_per_cut', 'ohm')):
        for item, computed, layer in zip(profile[kind], meta[result], tech[kind + 's'], strict=True):
            mat = materials[tuple(layer)]
            base, temp = op['reference_c'], op['operating_c']
            effective = item[field] * (1 + mat['alpha_per_c'] * (temp - base))
            check(item['layer'] == computed['layer'] == layer and math.isfinite(effective)
                  and mat['material'] == computed['material'] and mat['alpha_per_c'] == computed['alpha_per_c']
                  and mat['valid_min_c'] <= min(base, temp) <= max(base, temp) <= mat['valid_max_c']
                  and item['max_dc_ma'] > 0 and item[field] == computed['reference_ohm'] > 0
                  and effective > 0 and close(effective, computed['effective_ohm']), 'Material mismatch')
    loads = {}
    totals = [0., 0., 0.]
    for name, row in op['activity'].items():
        check(all(type(row[k]) in (int, float) and 0 <= row[k] <= 1e9
                  for k in ('leakage_ua', 'internal_ua', 'load_ff', 'rises_per_cycle')), 'Invalid activity')
        switched = row['load_ff'] * profile['nominal_v'] * op['frequency_mhz'] * row['rises_per_cycle'] * .001
        currents = (row['leakage_ua'], row['internal_ua'], switched)
        loads[name] = math.fsum(currents)
        for i, current in enumerate(currents):
            totals[i] += current
    check(meta['activity_instances'] == len(loads)
          and all(close(meta[k], totals[i] * .001) for i, k in
                  enumerate(('leakage_ma', 'internal_ma', 'switched_ma'))), 'Unmatched activity')
    locations, names = {}, set()
    minimum_r = 0.
    check(set(op['contacts']) == set(tech['supply']), 'Unmatched contact nets')
    for role, net in [('supply', profile['positive']), ('return', profile['return_net'])]:
        grid = report[role]
        pads = op['contacts'][net]
        conductance, external_uw, over = 0., 0., 0
        places = set()
        check(0 < len(pads) <= 4096, 'Invalid contact count')
        for pad, result in zip(pads, grid['sources'], strict=True):
            place = (tuple(pad['layer']), tuple(pad['xy_dbu']))
            rc, rp, current = pad['contact_ohm'], pad['package_ohm'], result['current_ma']
            check(all(pad[k] == result[k] for k in ('id', 'layer', 'xy_dbu', 'contact_ohm', 'package_ohm'))
                  and pad['layer'] in tech['metals'][2:4] and place not in places and pad['id'] not in names
                  and rc >= 0 and rp >= 0 and 1e-12 <= rc + rp <= 1e9
                  and close(rc * current, result['contact_drop_mv']) and close(rp * current, result['package_drop_mv'])
                  and close((rc + rp) * current ** 2, result['dissipation_uw'])
                  and result['limit_ma'] == pad['max_dc_ma'] > 0
                  and close(abs(current) / pad['max_dc_ma'], result['utilization']), 'Contact mismatch')
            names.add(pad['id'])
            places.add(place)
            conductance += 1 / (rc + rp)
            external_uw += result['dissipation_uw']
            over += int(result['utilization'] > 1)
        check(over == grid['contact_violations'] <= grid['em_violations']
              and close(external_uw, grid['contact_and_package_uw']), 'Inconsistent contact limits or losses')
        minimum_r += 1 / conductance
        locations[net] = [p['xy_dbu'] for p in pads]
    minimum_mv = math.fsum(loads.values()) * .001 * minimum_r
    check(close(minimum_mv, meta['ideal_die_min_drop_mv'])
          and minimum_mv <= report['max_drop_mv'] + 1e-7 * max(1., report['max_drop_mv']),
          'Invalid ideal-die voltage bound')
    return loads, locations, minimum_mv


def review(report, profile, points, tech):
    b = report['binding']
    check(report['schema'] == 'siliconforge.power.v1' and report['scope'] == 'static_dc_standard_cell_grid'
          and report['waivers_applied'] == 0 and report['human_approval'] == 'PENDING'
          and points['schema'] == 'siliconforge.power-points.v1' and points['binding'] == b
          and all(r['estimated'] is True and r['release_allowed'] is False for r in (points, report))
          and profile['layout_sha256'] == b['layout_sha256']
          and report['files']['profile.json'] == b['profile_sha256']
          and report['dbu_per_micron'] == tech['dbu_per_micron']
          and report['scenario'] == profile['scenario'], 'Incompatible power evidence')
    for k in (2, 3):
        layer = profile['metal'][k]
        check(layer['layer'] == tech['metals'][k] and layer['width_dbu'] == tech['ring'],
              'Unmatched PDN layer or width')
    v, limit = profile['nominal_v'], profile['max_drop_mv']
    check(v == report['nominal_v'] and limit == report['ir_limit_mv']
          and 0 < limit < 1000 * v and math.isfinite(v), 'Invalid voltage limits')
    if profile['schema'] == 'siliconforge.power-profile.v2':
        loads, locations, minimum_mv = operating_point(report, profile, tech)
    else:
        check(profile['schema'] == 'siliconforge.power-profile.v1'
              and 'operating_point' not in profile and 'source_model' not in report, 'Unknown power profile')
        loads, locations, minimum_mv = profile['current_ua'], profile['sources_dbu'], 0.
    total = math.fsum(loads.values()) / 1000
    check(math.isfinite(total) and total > 0 and close(total, report['total_current_ma'])
          and len(loads) == report['active_loads'] == len(points['cells']), 'Inconsistent loads')
    check(set(locations) == set(tech['supply']) == {profile['positive'], profile['return_net']}
          and len(locations) == 2, 'Inconsistent supplies')
    for key, net in [('supply', profile['positive']), ('return', profile['return_net'])]:
        grid = report[key]
        pads = grid['sources']
        check(grid['net'] == net and pads and [p['xy_dbu'] for p in pads] == locations[net]
              and close(math.fsum(p['current_ma'] for p in pads), total)
              and 0 <= grid['relative_kcl_residual'] <= 1e-6, 'Unmatched source or unbalanced current')
    seen, count, worst = set(), 0, 0.0
    for cell in points['cells']:
        name = cell['instance']
        drop = cell['total_drop_mv']
        violation = drop > limit
        # Rust and Python decimal parsers can differ at the last binary digit.
        check(name not in seen and loads[name] >= 0
              and math.isclose(cell['load_ua'], loads[name], rel_tol=4e-15)
              and math.isfinite(drop) and drop >= 0
              and close(drop, cell['supply_loss_mv'] + cell['ground_rise_mv'])
              and close(v - drop / 1000, cell['effective_v'])
              and cell['ir_violation'] is violation, 'Inconsistent instance result')
        seen.add(name)
        count += int(violation)
        worst = max(worst, drop)
    em = len(points['em_markers'])
    status = 'ESTIMATED_VIOLATIONS' if count or em else 'ESTIMATED_WITHIN_LIMITS'
    check(report['status'] == status and count == report['ir_violations']
          and close(worst, report['max_drop_mv']) and em == report['em_violations']
          and em == report['supply']['em_violations'] + report['return']['em_violations']
          and math.isfinite(report['max_em_utilization']) and report['max_em_utilization'] >= 0
          and (report['max_em_utilization'] > 1) == bool(em), 'Inconsistent IR/EM summary')
    if em:
        return 'Review EM markers including rails and vias before any width change.'
    if not count:
        return 'No static IR violations under this scenario.'
    if worst >= v * 1000:
        return 'Review nonpositive cell voltage and the constant-current assumption.'
    if minimum_mv >= limit:
        return 'Contact and package loss exhausts the IR budget even with ideal die metal. Review feeds first.'
    return None


def widths(tech, allowed):
    old, grid = tech['ring'], tech['grid']
    left, right = tech['stripe_offsets']
    check(all(type(x) is int and x > 0 for x in (old, grid, left, right, tech['ring_gap'])),
          'Invalid fabric geometry')
    return [x for x in allowed if old < x <= min(2 * old, 1_000_000)
            and x % (2 * grid) == 0 and x < min(tech['ring_gap'], abs(left - right))]


def run(db, policy, out, power=None):
    db = db.resolve(strict=True)
    power = (power or db.parent / 'power').resolve(strict=True)
    parent = out.parent.resolve(strict=True)
    check(not out.exists() and not out.is_symlink() and not parent.is_relative_to(power)
          and not any((p / 'r0/manifest.json').exists() for p in (parent, *parent.parents)),
          'Use a fresh destination outside databases and power evidence')
    check(policy.is_file() and not policy.is_symlink() and policy.stat().st_size <= 65536, 'Bad policy input')
    raw = policy.read_bytes()
    plan = decode(raw)
    allowed = plan['allowed_ring_dbu']
    check(set(plan) == {'schema', 'power_manifest_sha256', 'allowed_ring_dbu'}
          and plan['schema'] == 'siliconforge.power-eco-plan.v1'
          and isinstance(allowed, list) and len(allowed) <= 32
          and all(type(n) is int and n > 0 for n in allowed), 'Invalid PDN width policy')
    report = decode(pinned(power, 'manifest.json', plan['power_manifest_sha256'], 4 << 20))
    prof = pinned(power, 'profile.json', report['files']['profile.json'])
    points = decode(pinned(power, 'points.json', report['files']['points.json'], 256 << 20))
    project, tech, files = inputs_for(db, report['binding'])
    reason = review(report, decode(prof), points, tech)
    choices = widths(tech, allowed)
    result = dict(schema='siliconforge.power_eco.v1', status='RECOMMEND_ONLY', release_allowed=False,
                  human_approval='PENDING', estimated=True, binding=report['binding'],
                  policy_sha256=sha(raw), power_manifest_sha256=plan['power_manifest_sha256'],
                  baseline={k: report[k] for k in ('scenario', 'total_current_ma', 'ir_limit_mv',
                                                   'max_drop_mv', 'ir_violations', 'em_violations')},
                  old_ring_dbu=tech['ring'], project_sha256=report['binding']['project_sha256'],
                  candidate_project=None, candidate_sha256=None, candidate_verified=False, waivers_applied=0)
    if reason or not choices:
        result['reason'] = reason or 'No approved wider PDN width inside the one-step bounds.'
    else:
        # Use the widest approved step for margin. This is not a prediction of closure.
        tech['ring'] = max(choices)
        name = project['tech']
        files[name] = encode(tech)
        project['sha256'][name] = sha(files[name])
        files['project.json'] = encode(project)
        result.update(status='CANDIDATE', candidate_project='project/project.json', new_ring_dbu=tech['ring'],
                      candidate_sha256=sha(files['project.json']), candidate_tech_sha256=sha(files[name]),
                      reason='Estimated IR exceeded. Try the widest approved bounded ring and stripe width.',
                      candidate_checks='NOT_RUN',
                      requires=['rebuild', 'formal', 'fill', 'DRC', 'LVS', 'ERC', 'PEX', 'multi_corner_STA',
                                'IR_EM_same_sources_and_currents_with_validated_width_model'])
    out.mkdir(mode=0o700)
    if result['candidate_project']:
        (out / 'project').mkdir(mode=0o700)
        for name, data in files.items():
            path = out / 'project' / name
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open('xb') as f:
                f.write(data)
        with (out / 'baseline-profile.json').open('xb') as f:
            f.write(prof)
    with (out / 'manifest.json').open('xb') as f:
        f.write(encode(result))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ('db', 'policy', 'out', '--power'):
        parser.add_argument(arg, type=Path)
    try:
        sys.stdout.buffer.write(encode(run(**vars(parser.parse_args()))))
    except (OSError, ValueError, KeyError, IndexError, TypeError, OverflowError, RecursionError, AttributeError):
        sys.exit('Power ECO rejected. Check pinned inputs, width policy, stream data and output location.')


if __name__ == '__main__':
    main()
