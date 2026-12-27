"""Import an authorized extraction against r6 or its explicitly selected r4 stream.

Receipt integrity is checked locally. The operator remains responsible for the
trusted extraction installation, process configuration and receipt provenance.
"""
from pathlib import Path
import argparse
import hashlib
import json
import re
import sys

if __package__:
    from . import reports
    from .parasitics import parse_netlist
else:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import reports
    from parasitics import parse_netlist


def check(condition, message):
    if not condition:
        raise ValueError(message)


def is_within(path, root):
    """Path.is_relative_to for pre-3.9 hosts. Pass resolved paths."""
    try:
        path.relative_to(root)
    except ValueError:
        return False
    return True


def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as f:
        for chunk in iter(lambda: f.read(4 << 20), b''):
            h.update(chunk)
    return h.hexdigest()


def obj(path, limit=4<<20):
    check(path.is_file() and not path.is_symlink() and path.stat().st_size <= limit, 'Invalid metadata')
    data = json.loads(path.read_bytes())
    check(isinstance(data,dict),'Expected metadata object')
    return data


def safe(root, name, pin):
    check(isinstance(name,str) and re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_.-]{0,157}', name), 'Bad file name')
    p = root/name
    check(p.is_file() and not p.is_symlink() and p.resolve().parent == root and
          0 < p.stat().st_size <= 32 << 30 and digest(p)==pin, 'Invalid or changed '+name)
    return p


def verified(db):
    root=db.resolve(strict=True)
    head=None
    for i in range(7):
        path=root/f'r{i}'/'manifest.json'
        r=obj(path,16<<20)
        check(is_within(path.resolve(),root) and r['schema']=='siliconforge.revision.v1'
              and type(r['revision']) is int and r['revision']==i and r.get('parent')==head, 'Broken history')
        head=digest(path)
    v=r['data']['verification']
    folder=root/'r6'
    report=obj(safe(folder,'result.json',r['files']['result.json']),16<<20)
    keys={'input.gds':r['data']['checked_sha256'],'source.cdl':v['source_sha256']}
    for name,pin in keys.items():
        check(pin==r['files'][name]==report['input_sha256'][name], 'Mismatched r6 inputs')
        safe(folder,name,pin)
    check(r['stage']=='verify' and r['data']['release_allowed'] is False and report['outcome']=='CHECKED'
          and report['release_allowed'] is False and v['lvs']=='PASS'
          and type(v['lvs_count']) is int and v['lvs_count']==0
          and report['checked']['lvs']['status']=='PASS'
          and type(report['checked']['lvs']['count']) is int and report['checked']['lvs']['count']==0
          and type(v['stack_confirmed']) is bool
          and report['kit'].get('stack_confirmed',v['stack_confirmed']) is v['stack_confirmed']
          and report['run_id']==v['run_id'] and report['kit']['stack']==v['stack']
          and report['checked']['layout_sha256']==keys['input.gds'], 'An LVS-matched verified design is required')
    return dict(top=report['cell'],verify_head=head,run_id=v['run_id'],stack=v['stack'],
                stack_confirmed=v['stack_confirmed'],checked_sha256=keys['input.gds'],source_sha256=keys['source.cdl'])


_IDENTIFIER = re.compile(rb'[a-zA-Z0-9_$][a-zA-Z0-9_.$-]{0,255}')


def _fields(raw):
    check(re.fullmatch(rb'[\t\x20-\x7e]*(?:\r?\n)?', raw), 'Invalid mapping or declaration line')
    return raw.split()


def _empty_declaration(header, stream):
    """Accept only a standalone CDL declaration, optionally annotated with pin directions."""
    parts = _fields(header)
    check(len(parts) >= 2 and parts[0].upper() == b'.SUBCKT'
          and all(_IDENTIFIER.fullmatch(x) for x in parts[1:]), 'Invalid empty CDL declaration')
    cell, ports = parts[1].lower(), [x.lower() for x in parts[2:]]
    check(len(set(ports)) == len(ports), 'Repeated declaration pin')
    line = _fields(stream.readline())
    if line and line[0].upper() == b'*.PININFO':
        check(len(line) == len(ports)+1 and all(
            item.lower() in (port+b':i', port+b':o', port+b':b')
            for item, port in zip(line[1:], ports)), 'Invalid declaration pin annotation')
        line = _fields(stream.readline())
    check([x.lower() for x in line] in ([b'.ends'], [b'.ends', cell]),
          'Extraction reference may only add an empty subcircuit')
    return cell


def _source_cells(original, alternate):
    """Compare exact original lines. Allow one new outer declaration in the alternate."""
    names = set()
    extra = None
    depth = 0
    ended = False

    def declaration(raw):
        check(extra is None and depth == 0 and not ended, 'Unexpected extraction reference difference')
        return _empty_declaration(raw, alternate)

    with original.open('rb') as src:
        for line in src:
            if alternate is not None:
                incoming = alternate.readline()
                if incoming != line:
                    extra = declaration(incoming)
                    check(alternate.readline() == line, 'Original CDL changed')
            words = line.split(None, 2)
            if not words:
                continue
            op = words[0].upper()
            if op == b'.SUBCKT' and len(words) >= 2:
                names.add(words[1].lower())
                depth += 1
            elif op == b'.ENDS':
                depth -= 1
            elif op == b'.END':
                ended = True
    if alternate is not None:
        tail = alternate.readline()
        if tail:
            extra = declaration(tail)
        check(extra is not None and extra not in names and not alternate.read(1),
              'Missing, shadowed or repeated extraction declaration')
    return names


def extraction_inputs(root, data, original, *, plan=False):
    """Return extraction metadata and the pinned inputs staged alongside the deck."""
    level = data.get('extraction_level', 'flat')
    check(level in ('flat', 'gate'), 'Unsupported extraction level')
    meta = dict(extraction_level=level)
    inputs = {}
    names = None
    if 'extraction_reference_sha256' in data:
        pin = data['extraction_reference_sha256']
        meta['extraction_reference_sha256'] = pin
        if pin != data['binding']['source_sha256']:
            reason = data.get('reference_change')
            check(isinstance(reason, str) and reason.strip() and reason.isprintable() and len(reason) <= 512,
                  'Describe the extraction reference change')
            reference = safe(root, 'library.cdl', pin)
            with reference.open('rb') as stream:
                names = _source_cells(original, stream)
            inputs['library.cdl'] = (reference, pin)
            meta['reference_change'] = reason
    check('reference_change' not in data or 'library.cdl' in inputs, 'Unbound extraction reference change')
    if level == 'flat':
        check(not any(k in data for k in ('hcell_file', 'hcell_sha256', 'hcell_count')),
              'Flat extraction cannot declare a gate map')
        return meta, inputs

    if names is None:
        names = _source_cells(original, None)
    file = data.get('hcell_file')
    check(plan or file == 'cells.txt', 'Gate receipt requires cells.txt')
    mapping = safe(root, file, data.get('hcell_sha256'))
    check(mapping.stat().st_size <= 16 << 20, 'Oversized gate map')
    top = data['binding']['top'].encode('ascii').lower()
    layouts, sources = set(), set()
    with mapping.open('rb') as rows:
        for row in rows:
            parts = _fields(row)
            check(len(parts) == 2 and all(_IDENTIFIER.fullmatch(x) for x in parts),
                  'Expected two cell identifiers per row')
            layout, source = (x.lower() for x in parts)
            check(top not in (layout, source) and source in names, 'Unknown source cell or mapped top')
            check(layout not in layouts and source not in sources, 'Ambiguous gate mapping')
            layouts.add(layout)
            sources.add(source)
    count = len(layouts)
    check(count and ((plan and 'hcell_count' not in data) or
          (type(data.get('hcell_count')) is int and data['hcell_count'] == count)),
          'Inconsistent gate count')
    inputs['cells.txt'] = (mapping, data['hcell_sha256'])
    meta.update(hcell_file='cells.txt', hcell_sha256=data['hcell_sha256'], hcell_count=count)
    return meta, inputs


def xact_commands(level, cpus, *, spef_top=None):
    lvs = ['-lvs', '-hier', '-turbo', str(cpus)]
    xact = ['-xact']
    if level == 'gate':
        lvs.extend(['-hcell', 'cells.txt'])
        xact.extend(['-xcell', 'cells.txt'])
    # xACT SPEF SOURCENAMES opens svdb/<layout primary>.sp. Writing a
    # different filename can return exit code zero with xACT errors.
    spice = 'svdb/design.sp'
    if spef_top is not None:
        check(type(spef_top) is str and re.fullmatch(r'[A-Za-z0-9_$][A-Za-z0-9_.$-]{0,127}', spef_top),
              'Unsupported SPEF primary name')
        spice = 'svdb/' + spef_top + '.sp'
    return lvs + ['-spice', spice], xact + ['-rcc', '-corner', 'all']


def xact_summary(journal, require_errors=False):
    # In SPEF mode a missing layout reference can still return exit code 0.
    with journal.open('rb') as stream:
        stream.seek(max(0,journal.stat().st_size-(1<<20)))
        tail=stream.read()
    errors=re.findall(rb'\bxACT Errors\s*=\s*(\d+)\b',tail,re.I)
    warnings=re.findall(rb'\bxACT Warnings\s*=\s*(\d+)\b',tail,re.I)
    check(not require_errors or errors, 'Missing xACT SPEF error count')
    check(not any(int(n) for n in errors),'Extractor reports errors')
    return sum(int(n) for n in warnings) if warnings else None


def _check_xact_commands(steps, level, spef_top=None):
    args = [s.get('args', []) for s in steps]
    check(all(isinstance(a, list) and all(isinstance(x, str) for x in a) for a in args),
          'Invalid extraction arguments')
    if level == 'gate':
        check(len(args[0]) >= 4 and re.fullmatch(r'[1-9][0-9]?', args[0][3]) and int(args[0][3]) <= 64
              and (tuple(args) == xact_commands(level, args[0][3])
                   or tuple(args) == xact_commands(level, args[0][3], spef_top=spef_top)),
              'Gate commands do not match the cell map')
    else:
        check(not any(x.lower().startswith(('-hcell', '-xcell')) for a in args for x in a),
              'Gate arguments in a flat extraction')


def stage_evidence(source, record, netlist):
    """Check the original LVS verdict and bind each declared step to its own log."""
    xact = ' '.join(record['engine'].casefold().split()) == 'calibre xact'
    check(xact or record.get('extraction_level', 'flat') == 'flat', 'Gate extraction requires Calibre xACT')
    if not xact and 'steps' not in record:
        return {}
    steps = record.get('steps')
    check(isinstance(steps, list) and len(steps) >= 2 and
          all(isinstance(step, dict) and isinstance(step.get('stage'), str) for step in steps),
          'Missing or invalid extraction steps')
    names = [step['stage'] for step in steps]
    check(names[0] == 'lvs' and len({s.casefold() for s in names}) == len(names)
          and (not xact or names == ['lvs', 'xact']), 'Invalid extraction stage sequence')
    if xact:
        _check_xact_commands(steps, record.get('extraction_level', 'flat'),
                             record['binding']['top'] if record['format'] == 'SPEF' else None)
    check(record['log'] == names[-1] + '.log' and record['log_sha256'] == steps[-1].get('log_sha256'),
          'Final log disagrees with extraction step')
    check(record.get('status', 'EXTRACTED') in ('EXTRACTED', 'SUCCESS', 'PASS'),
          'Conflicting extraction status')
    pins = {}
    previous = 0
    for step in steps:
        name = step['stage'] + '.log'
        check(type(step.get('exit_code')) is int and step['exit_code'] == 0,
              'Unsuccessful extraction step')
        expected = 'CORRECT' if step['stage'] == 'lvs' else 'EXTRACTED'
        check(step.get('status', expected) in (expected, 'PASS', 'SUCCESS')
              and step.get('lvs', 'CORRECT') == 'CORRECT' and step.get('release_allowed', False) is False,
              'Conflicting extraction step status')
        check(step.get('log', name) == name, 'Inconsistent extraction log name')
        if 'started' in step or 'finished' in step:
            start, end = step.get('started'), step.get('finished')
            check(type(start) is int and type(end) is int and previous <= start <= end,
                  'Invalid extraction step times')
            previous = end
        path = safe(source, name, step.get('log_sha256'))
        check(not path.samefile(netlist), 'Separate step log required')
        pins[name] = step['log_sha256']

    check(record.get('lvs_report', 'lvs.report') == 'lvs.report', 'Inconsistent LVS report name')
    report = safe(source, 'lvs.report', record.get('lvs_report_sha256'))
    check(not report.samefile(netlist) and report.stat().st_size <= 256 << 20, 'Invalid LVS report')
    raw = report.read_bytes()
    check(hashlib.sha256(raw).hexdigest() == record['lvs_report_sha256'], 'LVS report changed')
    result = reports.parse_lvs(raw.decode('latin1'))
    check(result['status'] == 'PASS' and result['count'] == 0 and
          result['evidence']['layout_primary'] == result['evidence']['source_primary'] == record['binding']['top'],
          'Extraction LVS did not match the verified design')
    pins['lvs.report'] = record['lvs_report_sha256']
    return pins


_ROUTED_SCOPE = 'external_routed_signal_rc_inventory'


def _routed_inputs(root, binding, layout, excluded, lvs_pin):
    """Verify the stream revision, its original top and the r6 fill transition."""
    r0, r4, r6 = (obj(root/f'r{n}'/'manifest.json', 16<<20) for n in (0, 4, 6))
    data = r4['data']
    project = r0['data']['project_sha256']
    check(r4['stage'] == 'stream' and data['release_allowed'] is False
          and project == data['project_sha256'] == r6['data']['project_sha256']
          and data['summary']['top'] == r6['data']['summary']['top'] == binding['top']
          and layout != binding['checked_sha256'] and layout == r4['files']['artifacts/layout.gds']
          == data['layout_sha256'] == data['summary']['layout_sha256']
          == r6['data']['layout_sha256'] == r6['data']['summary']['layout_sha256'],
          'Routed layout is not the original stream for r6')
    check('artifacts/result.json' in r4['files'], 'Missing stream result pin')
    for rel, pin in r4['files'].items():
        parent, _, name = rel.rpartition('/')
        check(parent in ('', 'artifacts') and not rel.startswith('/'),
              'Invalid stream artifact')
        safe(root/'r4'/parent, name, pin)
    streamed = obj(root/'r4/artifacts/result.json', 16<<20)
    tech_pin = r0['files']['inputs/tech.json']
    check(streamed['layout_sha256'] == layout and streamed['top'] == binding['top']
          and streamed['release_allowed'] is False and streamed['project_sha256'] == project
          and streamed['input_sha256']['tech.json'] == tech_pin,
          'Stream report disagrees with routed layout')
    fill = obj(safe(root/'r6', 'fill-report.json', r6['files']['fill-report.json']), 16<<20)
    check(fill['release_allowed'] is False and fill['before'] == layout
          and fill['after'] == binding['checked_sha256'], 'Incorrect r4 to r6 fill transition')
    check(lvs_pin and lvs_pin != r6['files'].get('checked/lvs.report'),
          'Routed extraction requires its own LVS report')

    tech = obj(safe(root/'r0/inputs', 'tech.json', tech_pin), 16<<20)
    rails, bodies = tech['supply'], tech['bodies']
    check(isinstance(rails, list) and len(rails) == 2 and isinstance(bodies, dict) and len(bodies) == 2
          and all(isinstance(x, str) and x for x in rails)
          and isinstance(excluded, list) and len(excluded) == 4
          and all(isinstance(x, str) and _IDENTIFIER.fullmatch(x.encode('ascii')) for x in excluded)
          and len(set(excluded)) == 4 and set(excluded) == set(rails).union(bodies)
          and not set(excluded).intersection(streamed['ports']),
          'Exclude exactly the four declared power and body nets')
    with (root/'r6/source.cdl').open('rb') as cdl:
        primary = binding['top'].encode('ascii').lower()
        headers = [w[2:] for w in map(bytes.split, cdl) if len(w) >= 2
                   and w[0].lower() == b'.subckt' and w[1].lower() == primary]
    check(len(headers) == 1 and all(headers[0].count(x.encode('ascii')) == 1 for x in excluded),
          'Excluded networks must be unique source top-level pins')


def extraction_scope(db, binding, record, routed):
    """Opt in explicitly to a pre-fill, signal-only inventory. Never promote it to r6."""
    check(type(routed) is bool, 'Invalid routed mode')
    stage = 'r4' if routed else 'r6'
    check(record.get('extraction_stage', 'r6') == stage and record.get('revision', stage) == stage,
          'Extraction stage and --routed selection disagree')
    checked = binding['checked_sha256']
    layout = record.get('extracted_layout_sha256', checked)
    excluded = record.get('excluded_nets', [])
    if routed:
        check(record.get('extraction_level') == 'gate'
              and ' '.join(record['engine'].casefold().split()) == 'calibre xact'
              and record.get('scope', _ROUTED_SCOPE) in (_ROUTED_SCOPE, 'pre_fill_signal_interconnect_gate_level')
              and record.get('downstream_filled_sha256', checked) == checked,
              'Expected pre-fill Calibre xACT gate extraction')
        _routed_inputs(db.resolve(strict=True), binding, layout, excluded, record.get('lvs_report_sha256'))
    else:
        check(layout == checked and excluded == [] and record.get('scope', 'external_rc_inventory')
              == 'external_rc_inventory', 'Expected full r6 layout without exclusions')
    if 'inputs' in record:
        inputs = record['inputs']
        check(isinstance(inputs, dict) and inputs.get('input.gds') == layout
              and inputs.get('source.cdl') == binding['source_sha256'], 'Wrong extraction job inputs')
    return dict(extraction_stage=stage, extracted_layout_sha256=layout, excluded_nets=excluded,
                scope=_ROUTED_SCOPE if routed else 'external_rc_inventory')


def run(db,receipt,out,*,routed=False):
    binding=verified(db)
    source=receipt.resolve(strict=True).parent
    check(not is_within(out.resolve(),db.resolve()), 'Use a directory outside the database')
    pin=digest(receipt)
    record=obj(receipt)
    check(record['schema']=='siliconforge.pex-run.v1' and record['release_allowed'] is False
          and record['binding']==binding and record['binding'].get('stack_confirmed') is binding.get('stack_confirmed')
          and type(record['exit_code']) is int and record['exit_code']==0
          and record['lvs']=='CORRECT', 'Incompatible or incomplete extraction receipt')
    check(record['format'] in ('SPEF','DSPF','SPICE') and
          all(isinstance(record[k],str) and re.fullmatch(r'[A-Za-z0-9 ._+-]{1,100}',record[k])
              for k in ('engine','corner')),'Invalid extraction type')
    check(all(isinstance(record[k],str) and re.fullmatch(r'[a-f0-9]{64}',record[k])
              for k in ('deck_sha256','technology_sha256')),'Missing deck or technology digest')
    scope=extraction_scope(db,binding,record,routed)
    journal=safe(source,record['log'],record['log_sha256'])
    netlist=safe(source,record['netlist'],record['netlist_sha256'])
    check(not journal.samefile(netlist),'Separate extractor log required')
    pins=stage_evidence(source,record,netlist)
    meta,inputs=extraction_inputs(source,record,db/'r6'/'source.cdl')
    for name,(path,expected) in inputs.items():
        check(not path.samefile(netlist), 'Separate extraction input required')
        pins[name]=expected
    pins[record['log']]=record['log_sha256']
    audit=record.get('audit_signed_resistors',False)
    mirrors=record.get('audit_mirrored_coupling',False)
    check(type(audit) is bool and (not audit or (record['engine']=='Calibre xACT' and record['format'] in ('DSPF','SPEF'))),
          'Signed inventory requires an explicit xACT DSPF or SPEF review')
    check(type(mirrors) is bool and (not mirrors or (record['engine']=='Calibre xACT' and record['format']=='SPEF')),
          'Mirror audit requires an explicit xACT SPEF review')
    if ' '.join(record['engine'].casefold().split())=='calibre xact':
        warnings=xact_summary(journal,require_errors=record['format']=='SPEF')
        if warnings is not None:
            meta['extractor_warnings']=warnings
    values=(parse_netlist(netlist,record['format'],audit_signed=audit,audit_mirrors=mirrors) if audit or mirrors
            else parse_netlist(netlist,record['format']))
    per_net=values.pop('by_net')
    conflicts=bool(values.get('mirrored_conflicts'))
    check(values['nets']>0 and values['resistors']>0 and values['resistance_ohm']>0
          and ((mirrors and conflicts and values['raw_capacitor_records']>0)
               or (values['capacitors']>0 and values['capacitance_ff']>0)), 'Missing RC data')
    check(verified(db)==binding and digest(receipt)==pin, 'Extraction inputs changed during import')
    if routed:
        check(extraction_scope(db,binding,record,routed)==scope, 'Routed extraction inputs changed')
    safe(source,record['netlist'],record['netlist_sha256'])
    for name,expected in pins.items():
        safe(source,name,expected)
    out.mkdir(parents=True)
    detail=out/'net-rc.json'
    detail.write_text(json.dumps(per_net,sort_keys=True,allow_nan=False),encoding='utf8')
    product=dict(values,**meta,schema='siliconforge.pex.v1',binding=binding,engine=record['engine'],
                 corner=record['corner'],status=('REVIEW' if conflicts or values.get('negative_resistors') else 'EXTRACTED'),format=record['format'],receipt_sha256=pin,
                 netlist_sha256=record['netlist_sha256'],log_sha256=record['log_sha256'],
                 technology_sha256=record['technology_sha256'],deck_sha256=record['deck_sha256'],
                 files={detail.name:digest(detail)},human_approval='PENDING',release_allowed=False,
                 **scope,sta_backannotated=False,
                 device_layout_effects=record.get('device_layout_effects','UNCONFIRMED'))
    if 'lvs.report' in pins:
        product['lvs_report_sha256']=pins['lvs.report']
    (out/'manifest.json').write_text(json.dumps(product,indent=2,allow_nan=False),encoding='utf8')
    return product


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__,allow_abbrev=False)
    p.add_argument('--routed',action='store_true',help='Import pre-fill r4 signal RC only')
    for name in ('db','receipt','out'):
        p.add_argument(name,type=Path)
    args=p.parse_args()
    try:
        print(json.dumps(run(args.db,args.receipt,args.out,routed=args.routed),allow_nan=False))
    except (KeyError,TypeError,ValueError,OSError,OverflowError) as e:
        print('Extraction import incomplete: '+str(e)[:230], file=sys.stderr)
        sys.exit(2)
