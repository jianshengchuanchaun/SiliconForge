"""Extract mapped timing arcs of simple combinational cells and positive edge DFFs.
Restricted NLDM subset. Reads the library as data, does not evaluate Liberty/Tcl.
The output uses ps, fF, micrometres and normalized input/output axis ordering.
"""
import argparse
import gzip
import hashlib
import json
from pathlib import Path
import re


def need(test, message):
    if not test:
        raise ValueError(message)


def groups(text, keyword):
    expr = re.compile(r'(?m)^[ \t]*'+re.escape(keyword)+r'\s*\(([^(){}]*)\)\s*\{')
    for match in expr.finditer(text):
        level = 1
        for symbol in re.finditer(r'"(?:[^"\\]|\\.)*"|[{}]', text[match.end():]):
            if symbol.group() == '{':
                level += 1
            if symbol.group() == '}':
                level -= 1
            if not level:
                yield match[1].strip().strip('"'), text[match.end():match.end()+symbol.start()]
                break
        else:
            raise ValueError("Unclosed timing group")


def attr(text, key, default=None):
    x = re.search(r'(?m)^\s*'+key+r'\s*:\s*([^;]+);', text)
    if x:
        return x[1].strip().strip('"')
    if default is not None:
        return default
    raise ValueError("Missing "+key)


def numbers(text, key):
    x = re.search(r'\b'+key+r'\s*\(([^()]*)\)\s*;', text)
    need(x, "No explicit "+key)
    return [float(v) for v in re.sub(r'["\\\s]', '', x[1]).split(',')]


def table(arc, key, templates):
    (item,) = groups(arc, key)
    name, content = item
    axes = templates[name]
    expected = ('constrained_pin_transition','related_pin_transition') if 'constraint' in key else (
        'input_net_transition','total_output_net_capacitance')
    need(axes == expected, 'Unsupported LUT axes')
    x, y, z = [numbers(content, k) for k in ('index_1','index_2','values')]
    need(len(z)==len(x)*len(y), 'Incomplete timing table')
    return dict(x=x, y=y, values=z)


def parse_cell(name, content, mapping, templates):
    kind, pins = mapping
    reg = kind == 'DFF'
    clock = pins['CLK'] if reg else None
    data = pins['D'] if reg else None
    output = pins['Q'] if reg else pins['Y']
    parts = dict(groups(content, 'pin'))
    need(set(parts) == set(pins.values()), 'Cell pin mismatch')
    inputs = {k:float(attr(part, 'capacitance')) for k,part in parts.items() if k!=output}
    need(all(attr(parts[p], 'direction')=='input' for p in inputs)
         and attr(parts[output], 'direction')=='output', 'Pin direction mismatch')
    max_slew = {k:float(attr(p, 'max_transition')) for k,p in parts.items()}
    cell = dict(kind=kind,output=output,inputs=inputs,max_ff=float(attr(parts[output], 'max_capacitance')),
                max_ps=max_slew,arcs=[])
    if reg:
        (_, ff), = groups(content, 'ff')
        need(attr(ff,'clocked_on')==clock and attr(ff,'next_state')==data,
             "Only positive-edge DFFs without async controls")
        cell.update(clock=clock,data=data)
        for _, timing in groups(parts[data], 'timing'):
            typ = attr(timing,'timing_type')
            need(typ in ('setup_rising','hold_rising') and attr(timing,'related_pin')==clock,
                 'Unsupported D constraint')
            kind=typ.split('_')[0]
            need(kind not in cell and not attr(timing,'when',''), 'Ambiguous D constraint')
            cell[kind]=[table(timing,edge+'_constraint',templates) for edge in ['rise','fall']]
        need('setup' in cell and 'hold' in cell, 'Missing D constraint')
    for _, timing in groups(parts[output], 'timing'):
        typ = attr(timing,'timing_type')
        need(typ == ('rising_edge' if reg else 'combinational'), 'Unsupported timing type')
        a=dict(related=attr(timing,'related_pin'), sense=attr(timing,'timing_sense'), when=attr(timing,'when',''))
        for edge in ['rise','fall']:
            if re.search(r'\bcell_'+edge+r'\s*\(',timing):
                a[edge]=dict(delay=table(timing,'cell_'+edge,templates),
                             transition=table(timing,edge+'_transition',templates))
        cell['arcs'].append(a)
    return cell


def extract(path, mapping, wire):
    raw=path.read_bytes()
    text=(gzip.decompress(raw) if raw.startswith(b'\x1f\x8b') else raw).decode('latin1')
    header=text[:re.search(r'(?m)^\s*cell\s*\(',text).start()]
    need(attr(header,'delay_model')=='table_lookup' and attr(header,'time_unit')=='1ps'
         and re.search(r'capacitive_load_unit\s*\(\s*1\s*,\s*ff\s*\)',header,re.I),
         'Expected 1 ps, 1 fF NLDM library')
    templates={k:(attr(v,'variable_1','-'),attr(v,'variable_2','-')) for k,v in groups(header,'lu_table_template')}
    wanted={v['master']:(k,v['pins']) for k,v in mapping['cells'].items()}
    cells={}
    positions=list(re.finditer(r'(?m)^[ \t]*cell\s*\(([^(){}]+)\)\s*\{',text))
    for i,m in enumerate(positions):
        name=m[1].strip().strip('"')
        if name not in wanted:
            continue
        need(name not in cells,'Duplicate cell')
        stop=positions[i+1].start() if i+1<len(positions) else len(text)
        (_, content),=groups(text[m.start():stop],'cell')
        cells[name]=parse_cell(name,content,wanted[name],templates)
    need(cells.keys()==wanted.keys() and wire>=0,'Missing mapped cell or wire coefficient')
    corner=re.search(r'\blibrary\s*\(([^(){}]+)\)',header)[1].strip().strip('"')
    return dict(schema="siliconforge.nldm.v1", corner=corner, nominal_v=float(attr(header,'nom_voltage')),
        nominal_c=float(attr(header,'nom_temperature')), source_sha256=hashlib.sha256(raw).hexdigest(),
        synthetic=False,wire_ff_per_um=wire,cells=cells)


if __name__ == '__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ['liberty','mapping','output']:
        parser.add_argument(name,type=Path)
    parser.add_argument('--wire-ff-per-um',required=True,type=float)
    args=parser.parse_args()
    report=extract(args.liberty,json.loads(args.mapping.read_bytes()),args.wire_ff_per_um)
    encoded=json.dumps(report,ensure_ascii=True,sort_keys=True,allow_nan=False,indent=1)
    with args.output.open('x',encoding='utf8') as f:
        f.write(encoded+'\n')
    print('Extracted',len(report['cells']),'cells and',sum(len(c['arcs']) for c in report['cells'].values()),'delay groups')
