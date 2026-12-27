"""Two-state, zero-delay simulation of combinational AIGs and single-clock DFFs."""

from collections import defaultdict, deque
import json
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

from .formal import ID, ports, require

MAX_RTL = 1 << 20
MAX_GATE = 32 << 20
MAX_BITS = 8192


def validate_source(data, limit=MAX_RTL, *, four=False):
    """Only feed isolated, self-contained synthesizable text to Yosys."""
    require(0 < len(data) <= limit and b'\x00' not in data, 'Invalid source size or NUL')
    source = data.decode('utf-8-sig')
    # Scan before stripping comments: escaped identifiers, strings, directives,
    # imports and external tasks must never change how a delimiter is parsed.
    tokens = re.compile(r'//[^\r\n]*|/\*.*?\*/|["$\\\x60]|/\*', re.S)
    def strip_comment(token):
        require(len(token[0]) > 1 and token[0] != '/*',
                'Directives, strings, escaped identifiers and system tasks are disabled')
        require(not re.search(r'\btranslate_(?:off|on)\b', token[0], re.I),
                'Conditional synthesis regions are unsupported')
        return ' ' + '\n' * token[0].count('\n')

    code = tokens.sub(strip_comment, source)
    require(code.isascii() and not re.search(
        r'\b(?:initial|final|force|release|specify|inout|import|export|bind|'
        r'assert|assume|cover|property|program|interface|fork|wait|forever|while)\b|'
        r"#\s*[^(\s]", code),
        'Expected synthesizable RTL without delays or initial blocks')
    if four:
        require(not re.search(r'\b(?:casex|casez|tri0|tri1|trireg|wand|wor|supply0|supply1)\b', code),
                'Unsupported case or drive strength')
    else:
        require(not re.search(r"'\s*(?:[sS]?[bBoOdDhH]\s*[0-9a-fA-F_]*)?[xzXZ?]", code),
                'Expected two-state literals')
    for width in re.findall(r"\b([0-9][0-9_]*)\s*'|\[\s*([0-9][0-9_]*)\s*:", code):
        require(int(width[0] or width[1]) <= 65536, 'Oversized bit width')
    return code.encode('ascii')


def elaborate(engine, source, top=None, parameters=None, *, four=False):
    """Use a fixed script and fixed filenames. No HDL or path interpolation."""
    require(top is None or (len(top) <= 256 and ID.fullmatch(top) and '$' not in top),
            'Invalid top module name')
    selection = '-auto-top' if top is None else '-top ' + top
    if parameters:
        require(top and isinstance(parameters, dict) and len(parameters) <= 256 and all(
            len(key) <= 256 and ID.fullmatch(key) and '$' not in key and
            type(value) is int and 0 <= value <= 65536 for key, value in parameters.items()),
            'Invalid or oversized parameter override')
        selection += ''.join(f' -chparam {key} {value}' for key, value in parameters.items())
    # Keep word arithmetic, unknown controls and muxes intact for four-state
    # evaluation. An AIG rewrite can change X/Z propagation.
    passes = ('proc -ifx -noopt; flatten; opt_clean' if four else
              'proc; flatten; opt_clean; memory; opt_clean; techmap; dffunmap; '
              'simplemap; aigmap; opt_clean')
    script = (f'read_verilog -sv -noautowire design.v; hierarchy -check {selection}; '
              f'{passes}; check -assert; write_json logic.json')
    with TemporaryDirectory(prefix='sf-sim-') as tmp:
        root = Path(tmp)
        (root / 'design.v').write_bytes(source)
        with (root / 'yosys.log').open('w+b') as log:
            result = subprocess.run([engine, '-q', '-p', script], cwd=root,
                                    stdin=subprocess.DEVNULL, stdout=log,
                                    stderr=subprocess.STDOUT, timeout=180)
            if result.returncode:
                log.seek(0)
                raise ValueError('Yosys elaboration failed. ' +
                                 log.read(1200).decode('utf-8', 'replace').strip())
        path = root / 'logic.json'
        require(path.stat().st_size <= 256 << 20, 'Elaborated design too large')
        modules = json.loads(path.read_bytes())['modules']
        if top is None:
            choices = [name for name, m in modules.items() if m.get('attributes', {}).get('top')]
            require(len(choices) == 1 and ID.fullmatch(choices[0]), 'Select one top module')
            top = choices[0]
        require(top in modules and len(modules) == 1, 'Unflattened or black-box logic')
        return top, modules[top]


def _bit(value):
    if value in ('0', '1'):
        return int(value)
    require(type(value) is int and 2 <= value <= 2_000_000,
            'Unknown, high-impedance or oversized net in simulation')
    return value


def _port_bits(module, reference, side, map_bit=_bit):
    signals = ports(module, side)
    result = {}
    for name, port in reference['ports'].items():
        if port['direction'] == side:
            size = len(port['bits'])
            require(0 < size <= 1024 and len(name) <= 256, 'Unsupported port size')
            names = [name] if size == 1 else [name + str(i) for i in range(size)]
            require(all(n in signals for n in names), f'Port mismatch on {name}')
            result[name] = tuple(map_bit(signals[n]) for n in names)
    require(len(signals) <= MAX_BITS and sum(map(len, result.values())) == len(signals),
            'Extra, ambiguous or excessive port bits')
    return result


class Circuit:
    """Compile a fixed schedule once. State updates read only the previous Qs."""

    def __init__(self, module, reference=None):
        reference = reference or module
        self.inputs = _port_bits(module, reference, 'input')
        self.outputs = _port_bits(module, reference, 'output')
        require(self.outputs, 'No observable outputs')
        require(not any('init' in n.get('attributes', {}) for n in module['netnames'].values()),
                'Explicit initialization is unsupported')
        pins = [bit for bits in self.inputs.values() for bit in bits]
        defined = {0, 1, *pins}
        require(len(defined) == len(pins) + 2, 'Invalid input aliases')
        gates, flops, clocks = {}, [], set()
        require(len(module['cells']) <= 400_000, 'Excessive gate count')
        for cell in module['cells'].values():
            op = cell['type']
            if op == '$scopeinfo':
                continue
            require(op in ('$_DFF_P_', '$_AND_', '$_NOT_'), 'Unsupported primitive ' + op)
            conn = cell['connections']
            require(all(len(bits) == 1 for bits in conn.values()), 'Expected scalar primitives')
            p = {name: _bit(bits[0]) for name, bits in conn.items()}
            target = p['Q'] if op == '$_DFF_P_' else p['Y']
            require(target not in defined and target not in gates, 'Multiple drivers')
            if op == '$_DFF_P_':
                defined.add(target)
                flops.append((target, p['D']))
                clocks.add(p['C'])
            else:
                gates[target] = (p['A'], p['B'] if op == '$_AND_' else None)
        self.clock, clock_nets = None, set()
        for clock in clocks:
            # A clock tree can include buffer pairs implemented by inverters.
            visited = set()
            while clock in gates:
                a, b = gates[clock]
                require(clock not in visited and b is None, 'Generated or gated clock')
                visited.add(clock)
                clock = a
            names = [n for n, bits in self.inputs.items() if bits == (clock,)]
            require(len(names) == 1 and not len(visited) % 2 and self.clock in (None, names[0]),
                    'Expected one common positive-edge clock')
            self.clock = names[0]
            clock_nets.update(visited)
            clock_nets.add(clock)
        require(not any(d in clock_nets for _, d in flops) and not any(
            y not in clock_nets and (a in clock_nets or b in clock_nets)
            for y, (a, b) in gates.items()), 'Clock used as data is unsupported')
        ready, fanout, pending = deque(), defaultdict(list), {}
        for y, (a, b) in gates.items():
            deps = {a, b} - {None}
            pending[y] = 0
            for net in deps:
                if net not in defined:
                    fanout[net].append(y)
                    pending[y] += 1
            if not pending[y]:
                ready.append(y)
        self.schedule = []
        while ready:
            y = ready.popleft()
            a, b = gates[y]
            self.schedule.append((y, a, b))
            defined.add(y)
            for sink in fanout[y]:
                pending[sink] -= 1
                if not pending[sink]:
                    ready.append(sink)
        require(len(gates) == len(self.schedule) and all(d in defined for _, d in flops)
                and all(n in defined for bits in self.outputs.values() for n in bits),
                'Combinational cycle or undriven signal')
        self.flops = flops
        self.nets = bytearray(max(defined) + 1)
        self.nets[1] = 1

    def _settle(self):
        v = self.nets
        for y, a, b in self.schedule:
            v[y] = 1 - v[a] if b is None else v[a] & v[b]

    def _sample(self):
        v = self.nets
        return {name: sum(v[bit] << i for i, bit in enumerate(bits))
                for name, bits in self.outputs.items()}

    def step(self, inputs):
        """Return stable outputs at clock low and after the rising edge."""
        v = self.nets
        for name, value in inputs.items():
            for i, bit in enumerate(self.inputs[name]):
                v[bit] = (value >> i) & 1
        if self.clock:
            v[self.inputs[self.clock][0]] = 0
        self._settle()
        before = self._sample()
        if not self.clock:
            return before, before
        next_q = [v[d] for _, d in self.flops]
        for (q, _), value in zip(self.flops, next_q):
            v[q] = value
        v[self.inputs[self.clock][0]] = 1
        self._settle()
        return before, self._sample()
