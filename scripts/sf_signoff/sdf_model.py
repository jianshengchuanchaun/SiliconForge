"""Routed database to a single-corner cell and interconnect timing model."""
from bisect import bisect_right
from collections import Counter, defaultdict, deque
import json
import math
import re
from pathlib import Path

from .formal import require, sha
from .stage_netlist import load_stage, _asset, _read


def lut(table, x, y, stats):
    """Clamped bilinear NLDM lookup, input slew in ps and load in fF."""
    def axis(values, point):
        i = max(0, min(len(values) - 2, bisect_right(values, point) - 1))
        factor = (point - values[i]) / (values[i+1] - values[i])
        if not 0 <= factor <= 1:
            stats['clamped_axes'] += 1
        return i, min(1., max(0., factor))

    i, a = axis(table['x'], x)
    j, b = axis(table['y'], y)
    n, values = len(table['y']), table['values']

    def v(k):
        return values[k*n+j]*(1-b) + values[k*n+j+1]*b
    result = v(i)*(1-a) + v(i+1)*a
    require(math.isfinite(result), 'Non-finite lookup')
    return result


def _unsigned(raw):
    value = float(raw)
    require(0 <= value < 1e10, 'Out-of-range RC, load or timing')
    return value


def elmore(source, loads, caps, edges):
    """Root the RC tree at its physical driver. Add each sink capacitance once."""
    near = defaultdict(list)
    for a, b, r in edges:
        require(a in caps and b in caps and a != b and r >= 0, 'Unknown RC endpoint')
        near[a].append((b, r))
        near[b].append((a, r))
    require(source in caps and loads.keys() <= caps.keys() and len(edges) == len(caps)-1,
            'Expected a tree with all terminal nodes')
    order, visited = [(source, None, 0)], {source}
    for node, parent, _ in order:
        for dest, resistance in near[node]:
            if dest != parent:
                require(dest not in visited, 'RC cycle')
                visited.add(dest)
                order.append((dest, node, resistance))
    require(len(visited) == len(caps), 'Disconnected RC tree')
    capacitance = {node: cap + loads.get(node, 0) for node, cap in caps.items()}
    for node, parent, _ in reversed(order[1:]):
        capacitance[parent] += capacitance[node]
    result = {source: 0.}
    for node, parent, r in order[1:]:
        result[node] = result[parent] + r * capacitance[node] * 1e-3
    return capacitance[source], {node: result[node] for node in loads}


def _spef(model, data):
    text = data.decode('ascii')
    header, *nets = text.split('*D_NET ')
    for line in ['*PROGRAM "sf-sta"', '*DESIGN_FLOW "PIN_CAP NONE"', '*C_UNIT 1 FF',
                 '*R_UNIT 1 OHM', f'*DESIGN "{model.top}"']:
        require(line in header.splitlines(), 'Incorrect SPEF source, design or units')
    for block in nets:
        title, details = block.split('\n*CONN\n')
        name, total = title.split()
        require(name in model.sources and name not in model.loads, 'Unknown or duplicate SPEF net')
        source, sinks = model.sources[name], model.sinks[name]
        expected = {pin: ('O' if '/' not in pin else 'I') for pin in sinks}
        expected[source] = 'I' if '/' not in source else 'O'
        links, more = details.split('*CAP\n')
        for row in links.splitlines():
            kind, pin, direction = row.split()
            require(kind == ('*P' if ':' not in pin else '*I')
                    and expected.pop(pin.replace(':', '/'), None) == direction,
                    'SPEF does not match routed terminals')
        require(not expected, 'Incomplete SPEF connections')
        nodes, resistors = more.split('*RES\n')
        caps, edges = {}, []
        for row in nodes.splitlines():
            _, pin, cap = row.split()
            node = pin.replace(':', '/')
            require(node not in caps, 'Repeated SPEF capacitance node')
            caps[node] = _unsigned(cap)
        require(abs(sum(caps.values()) - _unsigned(total)) <= 1e-8 * len(caps),
                'Wrong SPEF capacitance total')
        rows, end = resistors.split('*END')
        require(not end.strip(), 'Unexpected trailing SPEF data')
        for row in rows.splitlines():
            _, a, b, r = row.split()
            edges.append((a.replace(':', '/'), b.replace(':', '/'), _unsigned(r)))
        model.loads[name], delays = elmore(source, sinks, caps, edges)
        for sink, ps in delays.items():
            model.wires[source, sink] = (round(ps * 1000),) * 2
    require(model.loads.keys() == model.sources.keys(), 'Missing SPEF net')


def _lumped(model, state, corner):
    require(corner['synthetic'] is True, 'Physical-library timing requires a routed SPEF')
    build = state['build']
    lengths = Counter()
    for wire in build['wires']:
        if wire['kind'] != 'via' and wire['net'] in model.sources:
            x, y, u, v = wire['rect']
            lengths[wire['net']] += max(u-x, v-y)
    for name, source in model.sources.items():
        require(lengths[name] > 0, 'Missing synthetic route')
        wire = lengths[name] * corner['wire_ff_per_um'] / build['dbu_per_micron']
        model.loads[name] = wire + sum(model.sinks[name].values())
        for sink in model.sinks[name]:
            model.wires[source, sink] = (0, 0)


class Model:
    def __init__(self, stage, corner, sdc):
        self.top, self.binding = stage['top'], stage['binding'].copy()
        self.corner, self.cells = corner['corner'], corner['cells']
        self.masters, self.pins, self.flops = {}, {}, set()
        self.sinks, self.sources = defaultdict(dict), {}
        self.wires, self.arcs, self.loads, self.order = {}, {}, {}, []
        self.stats = Counter()
        self.checks = {}
        synth = stage['synth']
        self.inputs, self.outputs = synth['inputs'], synth['outputs']
        self.clock = synth.get('clock')
        for name in self.inputs:
            self.sources[name] = name
        # Read only the canonical scalar records emitted by load_stage(route).
        for line in stage['mapped'].decode('ascii').splitlines()[1:-1]:
            if line.startswith('  wire '):
                continue
            m = re.fullmatch(r'  (\S+) (\S+) \((.+)\);', line)
            require(m, 'Invalid canonical instance record')
            master, name, payload = m.groups()
            pins = dict(re.findall(r'\.(\w+)\((\w+)\)', payload, re.ASCII))
            cell = self.cells[master]
            output = cell['output']
            require(set(pins) == set(cell['inputs']) | {output} and name not in self.masters
                    and pins[output] not in self.sources, 'Unsupported pin set or duplicate driver')
            self.masters[name], self.pins[name] = master, pins
            self.sources[pins[output]] = name + '/' + output
            if cell['kind'] == 'DFF':
                self.flops.add(name)
            for pin, cap in cell['inputs'].items():
                self.sinks[pins[pin]][name + '/' + pin] = _unsigned(cap)
        require(len(self.masters) == stage['evidence']['active_instances']
                and len(self.masters) <= 100000, 'Invalid or oversized routed netlist')
        require(bool(self.flops) == bool(self.clock), 'Bad single clock')
        constraints = defaultdict(list)
        for line in sdc.splitlines():
            parts = line.partition('#')[0].strip().split()
            if parts and parts[0] in ('set_load', 'set_input_transition', 'set_clock_transition'):
                constraints[parts[0]].append(_unsigned(parts[1]) * 1000)
        require(set(constraints) == {'set_input_transition', 'set_clock_transition', 'set_load'},
                'Expected explicit input transitions, clock transition and load')
        for values in constraints.values():
            require(len(set(values)) == 1, 'Only uniform port loads and transitions supported')
        self.transition = constraints['set_input_transition'][0]
        self.clock_transition = constraints['set_clock_transition'][0]
        load = constraints['set_load'][0]
        for out in self.outputs:
            self.sinks[out][out] = load
        require(self.sinks.keys() <= self.sources.keys(), 'No driver')

    def cell(self, name):
        return self.cells[self.masters[name]]

    def characterize(self):
        timing, required, children = {}, {}, defaultdict(list)
        # DFF data is not a path to Q. Clock-to-Q arcs include the clock tree.
        for net in self.inputs:
            timing[net] = self.clock_transition if net == self.clock else self.transition
        for name in self.masters:
            pins, cell = self.pins[name], self.cell(name)
            inputs = set(cell['inputs']) - {cell.get('data')}
            require(inputs == {a['related'] for a in cell['arcs']}, 'Missing cell arcs')
            deps = {pins[p] for p in inputs} - timing.keys()
            required[name] = len(deps)
            for dep in deps:
                children[dep].append(name)
        ready = deque(n for n in self.masters if not required[n])
        while ready:
            name = ready.popleft()
            cell = self.cell(name)
            pins, out = self.pins[name], cell['output']
            output = pins[out]
            slews, arcs = [], defaultdict(lambda: [None, None])
            for arc in cell['arcs']:
                pin = arc['related']
                tau = self.wires[self.sources[pins[pin]], name + '/' + pin][0] / 1000
                transition = math.hypot(timing[pins[pin]], tau * math.log(2) * 2)
                for edge, side in enumerate(('rise', 'fall')):
                    if arc.get(side):
                        delay = lut(arc[side]['delay'], transition, self.loads[output], self.stats)
                        slew = lut(arc[side]['transition'], transition, self.loads[output], self.stats)
                        require(slew >= 0, 'Bad output slew')
                        slews.append(slew)
                        slots = arcs[pin]
                        slots[edge] = max(delay, slots[edge]) if slots[edge] is not None else delay
            require(arcs.keys() == set(cell['inputs']) - {cell.get('data')}, 'Missing arc delay')
            for pin, values in arcs.items():
                require(None not in values and min(values) >= 0, 'Require nonnegative paired delays')
                self.arcs[name, pin, out] = tuple(round(d*1000) for d in values)
            timing[output] = max(slews)
            self.order.append(name)
            for dest in children[output]:
                required[dest] -= 1
                if not required[dest]:
                    ready.append(dest)
        require(len(self.order) == len(self.masters), 'Combinational routing cycle')
        for name in self.flops:
            pins, cell = self.pins[name], self.cell(name)
            slews = []
            for pin in [cell['data'], cell['clock']]:
                wire = self.wires[self.sources[pins[pin]], name + '/' + pin][0] / 1000
                slews.append(math.hypot(timing[pins[pin]], wire * math.log(2) * 2))
            result = []
            for edge in (0, 1):
                pair = [lut(cell[key][edge], *slews, self.stats) for key in ['setup', 'hold']]
                self.stats['negative_constraint_floors'] += sum(v < 0 for v in pair)
                result.append(tuple(max(0, round(v*1000)) for v in pair))
            self.checks[name] = tuple(result)


def load(db, corner=None):
    root = Path(db).resolve(strict=True)
    stage = load_stage(root, 'route')
    b = stage['binding']
    parent = b['stage_head']
    for rev, phase in [(4, 'stream'), (5, 'sta')]:
        raw = _read(root, f'r{rev}/manifest.json', 2 << 20)
        m = json.loads(raw)
        require(m['schema'] == 'siliconforge.revision.v1' and m['stage'] == phase
                and m['revision'] == rev and m['parent'] == parent
                and m['data']['project_sha256'] == b['project_sha256']
                and m['data']['release_allowed'] is False, 'Broken STA history')
        if rev == 4:
            stream, layout = sha(raw), m['files']['artifacts/layout.gds']
        parent = sha(raw)
    timing_raw = _asset(root, 5, m, 'timing.json')
    timing = json.loads(timing_raw)
    binding = timing['binding']
    sdc = _read(root, 'r0/constraints.sdc', 1 << 20)
    lib = _read(root, 'r0/timing-library.json', 32 << 20)
    require(timing['schema'] == 'siliconforge.sta.v1' and timing['top'] == stage['top']
            and timing['release_allowed'] is False and binding['stream_head'] == stream
            and binding['layout_sha256'] == layout and binding['stage'] == 'pre_fill_routing'
            and binding['sdc_sha256'] == sha(sdc)
            and sha(lib) == b['library_sha256']
            and all(binding[k] == b[k] for k in ('project_sha256','library_sha256','mapped_sha256')),
            'Stale STA, corner library or constraints')
    library = json.loads(lib)
    corners = library.get('corners', [library])
    corner = corner or corners[0]['corner']
    matches = [c for c in corners if c['corner'] == corner]
    require(len(matches) == 1, 'Missing or ambiguous timing corner')
    cell_lib = matches[0]
    model = Model(stage, cell_lib, sdc.decode('utf8'))
    model.binding.update(timing_head=parent, layout_sha256=layout,
                         timing_sha256=sha(timing_raw), sdc_sha256=sha(sdc))
    model.period = round(_unsigned(timing['period_ns']) * 1_000_000)
    require(model.period >= 4, 'Clock period too short')
    if 'routing.spef' in m['files']:
        spef = _asset(root, 5, m, 'routing.spef')
        require(timing['parasitics']['spef_sha256'] == sha(spef), 'Mismatched RC network')
        model.binding['spef_sha256'] = sha(spef)
        _spef(model, spef)
    else:
        model.binding['spef_sha256'] = None
        raw = _read(root, 'r3/state.json', 512 << 20)
        require(sha(raw) == b['state_sha256'], 'Changed routed state')
        _lumped(model, json.loads(raw), cell_lib)
    model.characterize()
    return model, stage
