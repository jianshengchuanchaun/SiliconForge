"""Reconstruct active connectivity from a sealed SiliconForge route checkpoint.

The fabric uses one M4 trunk per signal, a vertical M3 escape per terminal,
and a via stack from the access point to the escape. Verify these paths before
assigning any logical net. The original mapped pin dictionary is never read.
"""
from collections import Counter, defaultdict
from .formal import require


def _no_signal_shorts(shapes, vertical):
    # Bucket by the narrow dimension. Sweep along the long dimension so
    # that even a die-spanning escape needs only a few bucket entries.
    bins = defaultdict(list)
    for rect, net in sorted(shapes, key=lambda item: item[0][int(vertical)]):
        x, y, right, top = rect
        if vertical:
            x, y, right, top = y, x, top, right
        require(0 < top - y <= 65536 and x < right, 'Malformed signal shape')
        for bucket in range(y // 256, top // 256 + 1):
            active = [item for item in bins[bucket] if item[0] >= x]
            for _, bottom, high, other in active:
                require(net == other or top < bottom or y > high, 'Signal-to-signal contact')
            active.append((right, y, top, net))
            bins[bucket] = active


def _contains(rect, x, y):
    return rect[0] <= x <= rect[2] and rect[1] <= y <= rect[3]


def reconstruct(build, tech, ports):
    require(build['stage'] == 'route' and build['ports'] == ports,
            'Not a routed implementation of this interface')
    cells = {}
    for cell in build['instances']:
        if cell['role'] == 'active':
            name = cell['name']
            require(name not in cells and cell['orient'] in ('N', 'FS'),
                    'Duplicate or unsupported active instance')
            cells[name] = cell
    require(cells and len(cells) == build['counts']['active'], 'Active cell count mismatch')
    metals, vias = tech['metals'], tech['vias']
    assigned = defaultdict(dict)
    points = defaultdict(list)
    for pin in build['pin_access']:
        name, key, net = pin['instance'], pin['pin'], pin['net']
        cell = cells[name]
        spec = tech['masters'][cell['master']]['pins'][key]
        dx, dy = spec['pin']
        if cell['orient'] == 'FS':
            dy = cell['height'] - dy
        require(key not in assigned[name] and pin['at'] == [cell['x'] + dx, cell['y'] + dy]
                and pin['column'] == cell['x'] + spec['column'] and spec['level'] in (1, 2)
                and pin['layer'] == metals[spec['level'] - 1], 'Pin access disagrees with master')
        points[net].append(pin)
        assigned[name][key] = net
    require(len(points) == build['signals'] and set(ports) <= points.keys()
            and cells.keys() == assigned.keys(), 'Incomplete routed terminals')

    trunks, labels = {}, {}
    shapes = defaultdict(list)
    actual = Counter()
    for wire in build['wires']:
        kind, net = wire['kind'], wire['net']
        if net not in points:
            require(kind not in ('trunk', 'escape', 'access'), 'Wire without terminals')
            continue
        rect, layer = tuple(wire['rect']), wire['layer']
        if kind == 'trunk':
            require(layer == metals[3] and net not in trunks, 'Missing or duplicate trunk')
            trunks[net] = rect
        else:
            actual[net, kind, tuple(layer), rect] += 1
        if kind != 'via':
            shapes[tuple(layer)].append((rect, net))
    require(trunks.keys() == points.keys(), 'Missing route trunk')
    for label in build['labels']:
        net = label['text']
        if net in points:
            require(net not in labels and label['layer'] == tech['texts'][1]
                    and _contains(trunks[net], *label['at']), 'Port off its signal trunk')
            labels[net] = label['at']
    require(labels.keys() == set(ports), 'Port labels disagree with interface')

    # Consume every shape once. A missing, moved, duplicate or detached via
    # invalidates the extraction even when the net annotations look right.
    def consume(kind, layer, rect):
        key = (net, kind, tuple(layer), rect)
        require(actual[key] > 0, 'Missing or disconnected route ' + kind)
        actual[key] -= 1

    def cut(level, x, y):
        w = tech['cuts'][level] // 2
        consume('via', vias[level], (x - w, y - w, x + w, y + w))

    for net, terminals in points.items():
        trunk = trunks[net]
        channel = (trunk[1] + trunk[3]) // 2
        for pin in terminals:
            px, py = pin['at']
            col = pin['column']
            if pin['layer'] == metals[0]:
                cut(0, px, py)
                width = tech['landing']
                start = (px + col - width) // 2
                h = tech['wire'][0] // 2
                rect = (start, py - h, start + width, py + h)
                require(_contains(rect, px, py) and _contains(rect, col, py), 'Access gap')
                consume('access', metals[1], rect)
            else:
                require(px == col, 'Detached upper pin')
            cut(1, col, py)
            h, e = tech['wire'][1] // 2, tech['extension']
            # finish_route may pad a short escape equally at both ends.
            grid = tech['grid']
            minimum = (tech.get('escape_min_area_dbu2', 0) + 2 * h - 1) // (2 * h)
            short = max(0, minimum - abs(py - channel) - 2 * e)
            e += ((short + 2 * grid - 1) // (2 * grid)) * grid
            consume('escape', metals[2],
                    (col - h, min(py, channel) - e, col + h, max(py, channel) + e))
            cut(2, col, channel)
            require(_contains(trunk, col, channel), 'Escape misses trunk')
    require(not any(actual.values()), 'Unexpected signal geometry')
    for layer, rects in shapes.items():
        _no_signal_shorts(rects, layer == tuple(metals[2]))

    instances = [dict(name=n, master=c['master'], pins=assigned[n]) for n,c in cells.items()]
    return instances, dict(active_instances=len(cells), signal_nets=len(points),
                           terminal_paths=len(build['pin_access']), ports=len(labels),
                           source='r3.build.instances+pin_access+wires+labels')
