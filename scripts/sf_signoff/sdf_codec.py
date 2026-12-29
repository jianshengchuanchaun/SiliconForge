"""Complete, explicitly bound SDF 3.0 ABSOLUTE subset. Internal time is fs."""
from collections import defaultdict
import re
from .formal import require, sha

_TOK = re.compile(r'\s+|//[^\r\n]*|\(|\)|"[^"\\\r\n]{0,320}"|[a-zA-Z0-9_$.:\-/]{1,512}')
_NUM = re.compile(r'(\d{1,10})(?:\.(\d{1,3}))?')


def _ident(model):
    # Changing annotation values is permitted, mixing checkpoints is not.
    return 'sf-' + sha((model.binding['stage_head'] + model.binding['timing_head']
                        + model.corner).encode())


def _delay(pair):
    return ' '.join(f'({d // 1000}.{d % 1000:03d})' for d in pair)


def encode(model):
    lines = ['(DELAYFILE', '  (SDFVERSION "3.0")', f'  (DESIGN "{model.top}")',
             f'  (VERSION "{_ident(model)}")', '  (DIVIDER /)', '  (TIMESCALE 1ps)',
             f'  (CELL (CELLTYPE "{model.top}") (INSTANCE)', '    (DELAY (ABSOLUTE']
    for (source, sink), delay in sorted(model.wires.items()):
        lines.append(f'      (INTERCONNECT {source} {sink} {_delay(delay)})')
    lines.append('    )))')
    grouped = defaultdict(list)
    for (name, pin, out), delay in sorted(model.arcs.items()):
        pin = f'(posedge {pin})' if name in model.flops else pin
        grouped[name].append(f'      (IOPATH {pin} {out} {_delay(delay)})')
    for name, master in sorted(model.masters.items()):
        lines.extend([f'  (CELL (CELLTYPE "{master}") (INSTANCE {name})',
                      '    (DELAY (ABSOLUTE', *grouped[name], '    ))'])
        if name in model.flops:
            cell = model.cell(name)
            lines.append('    (TIMINGCHECK')
            for edge, pair in zip(('posedge', 'negedge'), model.checks[name]):
                lines.append(f"      (SETUPHOLD ({edge} {cell['data']}) "
                             f"(posedge {cell['clock']}) {_delay(pair)})")
            lines.append('    )')
        lines.append('  )')
    lines.append(')')
    return ('\n'.join(lines) + '\n').encode('ascii')


def _sections(text):
    """Stream each direct child under DELAYFILE. No eval or arbitrary nesting."""
    cursor = count = 0
    stack, done = [], False
    for token in _TOK.finditer(text):
        require(token.start() == cursor, 'Unsupported SDF token')
        cursor = token.end()
        value = token[0]
        if value.isspace() or value.startswith('//'):
            continue
        count += 1
        require(not done and count <= 5_000_000, 'Excessive or trailing SDF data')
        if value == '(':
            require(len(stack) < 12, 'Excessive SDF depth')
            stack.append([])
        elif value == ')':
            require(stack and stack[-1], 'Empty or misplaced SDF list')
            current = stack.pop()
            if len(stack) == 1:
                require(stack[0] == ['DELAYFILE'], 'Expected DELAYFILE')
                yield current
            elif stack:
                stack[-1].append(current)
            else:
                require(current == ['DELAYFILE'], 'Bad SDF root')
                done = True
        else:
            require(stack and len(value) <= 512, 'Malformed SDF')
            stack[-1].append(value)
    require(done and not stack and cursor == len(text), 'Truncated SDF')


def _value(field):
    require(isinstance(field, list) and len(field) == 1 and isinstance(field[0], str),
            'Expected one SDF delay per transition')
    values = []
    for raw in field[0].split(':'):
        m = _NUM.fullmatch(raw)
        require(m, 'Expected a nonnegative delay in ps with fs precision')
        values.append(int(m[1]) * 1000 + int((m[2] or '').ljust(3, '0')))
    require(len(values) in (1, 3) and sorted(values) == values, 'Invalid delay triplet')
    return values[len(values) // 2]


def decode(model, data):
    """Reject anything not explicitly supported, including conditional arcs."""
    require(0 < len(data) <= 64 << 20, 'SDF size out of range')
    header = {'SDFVERSION': '"3.0"', 'DESIGN': f'"{model.top}"',
              'VERSION': f'"{_ident(model)}"', 'DIVIDER': '/', 'TIMESCALE': '1ps'}
    seen, arcs, wires, checks = set(), {}, {}, {}
    for row in _sections(data.decode('ascii')):
        tag = row[0]
        require(isinstance(tag, str), 'Malformed section')
        if tag != 'CELL':
            require(tag in header and row[1:] == [header.pop(tag)],
                    'Wrong or duplicate SDF header, design, units or checkpoint')
            continue
        require(not header and len(row) in (4, 5), 'Missing SDF header or unsupported CELL')
        _, master, target, delay, *check = row
        require(isinstance(target, list) and target[0] == 'INSTANCE' and len(target) in (1, 2),
                'Expected a single explicit INSTANCE')
        name = target[1] if len(target) == 2 else None
        require(name is None or (isinstance(name, str) and name in model.masters),
                'Unknown SDF instance')
        expected = model.masters[name] if name is not None else model.top
        require(name not in seen and master == ['CELLTYPE', f'"{expected}"'],
                'Duplicate instance or wrong CELLTYPE')
        seen.add(name)
        if name in model.flops:
            require(len(check) == 1 and isinstance(check[0], list) and len(check[0]) == 3
                    and check[0][0] == 'TIMINGCHECK', 'Missing setup or hold annotation')
            cell, delays = model.cell(name), {}
            for record in check[0][1:]:
                require(isinstance(record, list) and len(record) == 5 and record[0] == 'SETUPHOLD'
                        and record[2] == ['posedge', cell['clock']], 'Unsupported timing check')
                for edge in ['posedge', 'negedge']:
                    if record[1] == [edge, cell['data']]:
                        require(edge not in delays, 'Duplicate setup/hold check')
                        delays[edge] = _value(record[3]), _value(record[4])
            require(len(delays) == 2, 'Missing setup/hold direction')
            checks[name] = delays['posedge'], delays['negedge']
        else:
            require(not check, 'Unexpected timing checks')
        require(isinstance(delay, list) and len(delay) == 2 and delay[0] == 'DELAY'
                and isinstance(delay[1], list) and delay[1][0] == 'ABSOLUTE'
                and len(delay[1]) > 1, 'Expected nonempty ABSOLUTE delay annotation')
        for entry in delay[1][1:]:
            require(isinstance(entry, list) and len(entry) == 5, 'Expected rise and fall')
            kind, a, b, rise, fall = entry
            if name in model.flops:
                require(isinstance(a, list) and len(a) == 2 and a[0] == 'posedge',
                        'Expected rising clock edge')
                a = a[1]
            require(isinstance(a, str) and isinstance(b, str), 'Expected scalar SDF terminals')
            if name is None:
                key = a, b
                require(kind == 'INTERCONNECT' and key in model.wires and key not in wires,
                        'Unknown or duplicate wire')
                wires[key] = _value(rise), _value(fall)
            else:
                key = name, a, b
                require(kind == 'IOPATH' and key in model.arcs and key not in arcs,
                        'Unknown or duplicate cell arc')
                arcs[key] = _value(rise), _value(fall)
    require(not header and len(seen) == len(model.masters) + 1 and arcs.keys() == model.arcs.keys()
            and wires.keys() == model.wires.keys(), 'Incomplete SDF coverage')
    require(any(max(v) > 0 for v in arcs.values()), 'All cell delays are zero')
    return arcs, wires, checks
