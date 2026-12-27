"""Scalar positive-edge, two-state delayed gate simulation with inertial events."""
from collections import defaultdict
from heapq import heappop, heappush
from .formal import require


def _logic(kind, bits):
    if kind == 'INV':
        return 1 - bits[0]
    if kind == 'AND2':
        return bits[0] & bits[1]
    if kind == 'NAND2':
        return 1 - (bits[0] & bits[1])
    if kind == 'XOR2':
        return bits[0] ^ bits[1]
    raise ValueError('Unsupported cell function')


def _scalar(name, width):
    return (name,) if width == 1 else tuple(name + str(i) for i in range(width))


class Wave:
    """Emit DUT transitions at their actual event times, independent of sampling."""
    def __init__(self, stream, rtl):
        self.file, self.tags, self.word = stream, {}, {}
        self.bytes = 0
        self.last, self.preview = -1, []
        self.ports = {}
        stream.write('$version SiliconForge routed gate replay $end\n$timescale 1fs $end\n')
        for side, ports in [('output', rtl.outputs), ('rtl', rtl.outputs), ('input', rtl.inputs)]:
            stream.write(f'$scope module {side}_signals $end\n')
            self.ports[side] = {}
            for name, bits in ports.items():
                index, width = 'v' + str(len(self.word)), len(bits)
                item = dict(name=name, direction=side, width=width, values=[])
                if len(self.preview) < 24:
                    self.preview.append(item)
                self.ports[side][name] = index
                self.word[index] = 0
                self.tags[index] = width
                stream.write(f'$var wire {width} {index} {name}'
                             + (f' [{width-1}:0]' if width > 1 else '') + ' $end\n')
            stream.write('$upscope $end\n')
        stream.write('$enddefinitions $end\n')
        self.outputs = {n: (self.ports['output'][k], i) for k, bits in rtl.outputs.items()
                        for i, n in enumerate(_scalar(k, len(bits)))}

    def write(self, time, index, value, force=False):
        if not force and value == self.word[index]:
            return
        require(time >= self.last, 'Non-monotonic waveform event')
        if time != self.last:
            self.bytes += self.file.write(f'#{time}\n')
            self.last = time
        width = self.tags[index]
        self.word[index] = value
        self.bytes += self.file.write(f'{value}{index}\n' if width == 1
                                      else f'b{value:0{width}b} {index}\n')
        require(self.bytes <= 64 << 20, 'Oversized VCD. Reduce the cycle count')

    def record(self, time, side, values, force=False):
        for name, value in values.items():
            self.write(time, self.ports[side][name], value, force)

    def output(self, time, pin, value):
        index, bit = self.outputs[pin]
        self.write(time, index, (self.word[index] & ~(1 << bit)) | (value << bit))

    def sample(self):
        for item in self.preview:
            if len(item['values']) < 32:
                index = self.ports[item['direction']][item['name']]
                item['values'].append(format(self.word[index], '0%dx' % ((item['width']+3)//4)))
        return {name: self.word[index] for name, index in self.ports['output'].items()}


class Events:
    def __init__(self, model, arcs, wires, checks, wave):
        self.queue, self.event_count, self.cancelled = [], 0, 0
        self.wave, self.checks = wave, checks
        self.clock_errors, self.period = set(), model.period
        self.last_time = 0
        self.violations, self.first_violation = 0, None
        self.last_clock, self.last_data = {}, {}
        self.edges = defaultdict(int)
        self.output_count = 0
        self.net = {}
        self.cell, self.receiver, self.links = {}, {}, defaultdict(list)
        self.generation, self.target = defaultdict(int), {}
        # Begin from a settled zero-register, zero-input state with no fictitious
        # transitions on clock inverters. Pin events start at the first vector.
        for n in model.inputs:
            self.net[n] = 0
        for name in model.order:
            cell, pins = model.cell(name), model.pins[name]
            outpin = cell['output']
            output = name + '/' + outpin
            ff = name in model.flops
            selected = (cell['clock'], cell['data']) if ff else tuple(cell['inputs'])
            inputs = tuple(name + '/' + p for p in selected)
            self.cell[name] = cell['kind'], output, inputs
            for p, endpoint in zip(selected, inputs):
                self.receiver[endpoint] = (name, None if ff and p == cell['data']
                                           else arcs[name, p, outpin])
            self.net[output] = 0 if ff else _logic(
                cell['kind'], [self.net[model.sources[pins[p]]] for p in selected])
        for (src, dest), delays in wires.items():
            self.links[src].append((dest, delays))
            # Port input nodes and gate output nodes are already initialized.
            require(dest not in self.net, 'Overlapping signal drivers')
            self.net[dest] = self.net[src]
        self.target.update(self.net)
        for idx in self.wave.word:
            self.wave.write(0, idx, 0, True)
        for port in model.outputs:
            self.wave.output(0, port, self.net[port])

    def schedule(self, t, pin, value, delay):
        if self.target[pin] == value:
            return
        self.target[pin] = value
        self.generation[pin] += 1
        # A new opposite transition cancels an outstanding inertial event.
        if self.net[pin] != value:
            self.event_count += 1
            require(self.event_count < 40_000_000 and len(self.queue) < 2_000_000,
                    'Excessive events. Reduce the vector count')
            heappush(self.queue, (t + delay[1-value], pin, self.generation[pin], value))

    def drive(self, t, pin, value):
        self.schedule(t, pin, value, (0, 0))

    def check(self, t, name, what, observed, required):
        if observed < required:
            self.violations += 1
            if self.first_violation is None:
                self.first_violation = dict(time_fs=t, instance=name, check=what,
                                            observed_fs=observed, required_fs=required)

    def advance(self, stop):
        queue = self.queue
        while queue and queue[0][0] <= stop:
            t = self.last_time = queue[0][0]
            # Apply all simultaneous pin events before evaluating any cell.
            changed, propagated = {}, []
            while queue and queue[0][0] == t:
                _, pin, generation, value = heappop(queue)
                if generation != self.generation[pin]:
                    self.cancelled += 1
                    continue
                self.net[pin] = value
                if pin in self.links:
                    propagated.append((pin, value))
                elif pin in self.receiver:
                    name, arc = self.receiver[pin]
                    if name in self.checks:
                        if arc is None:
                            self.last_data[name] = t, value
                            if name in self.last_clock:
                                self.check(t, name, 'hold', t-self.last_clock[name],
                                           self.checks[name][1-value][1])
                            continue
                        if not value:
                            continue
                    if name in changed:
                        old = changed[name]
                        arc = max(arc[0], old[0]), max(arc[1], old[1])
                    changed[name] = arc
                elif pin in self.wave.outputs:
                    self.output_count += 1
                    self.wave.output(t, pin, value)
                # A dangling gate output has no electrical fanout.
            # Defer fanout scheduling until all pre-existing events at t have
            # fired. Otherwise lexicographic ordering of pin names would decide
            # whether a pulse exactly as wide as the delay is filtered.
            for pin, value in propagated:
                for sink, delay in self.links[pin]:
                    self.schedule(t, sink, value, delay)
            for name, delay in changed.items():
                kind, output, inputs = self.cell[name]
                if kind == 'DFF':
                    if self.edges[name] != t // self.period:
                        self.clock_errors.add(name)
                    self.edges[name] += 1
                    self.last_clock[name] = t
                    if name in self.last_data:
                        at, data = self.last_data[name]
                        self.check(t, name, 'setup', t-at, self.checks[name][1-data][0])
                    value = self.net[inputs[1]]
                else:
                    value = _logic(kind, [self.net[p] for p in inputs])
                self.schedule(t, output, value, delay)


def simulate(model, delays, rtl, vectors, stream):
    require(model.clock == rtl.clock, 'Clock mismatch')
    groups = {name: _scalar(name, len(bits)) for name, bits in rtl.inputs.items()}
    require({p for pins in groups.values() for p in pins} == set(model.inputs),
            'Input interface mismatch')
    require({p for n, bits in rtl.outputs.items() for p in _scalar(n, len(bits))}
            == set(model.outputs), 'Output interface mismatch')
    require(len(vectors) * (len(model.masters) + len(rtl.schedule)) <= 80_000_000,
            'Too many evaluations. Reduce cycles')
    wave = Wave(stream, rtl)
    kernel = Events(model, *delays, wave)
    comparisons = mismatches = 0
    first = None
    for i, (inputs, expected) in enumerate(vectors):
        start = i * model.period
        rise = start + model.period // 2
        sample = start + model.period - 1
        wave.record(start, 'input', inputs)
        for name, word in inputs.items():
            for b, pin in enumerate(groups[name]):
                kernel.drive(start, pin, (word >> b) & 1)
        if rtl.clock:
            wave.record(start, 'input', {rtl.clock: 0})
            kernel.drive(start, rtl.clock, 0)
            kernel.advance(rise - 1)
            wave.record(rise, 'input', {rtl.clock: 1})
            kernel.drive(rise, rtl.clock, 1)
        reference = rtl.step(inputs)[1]
        wave.record(rise if rtl.clock else start, 'rtl', reference)
        kernel.advance(sample)
        actual = wave.sample()
        for source, wanted in [('rtl', reference), ('vector', expected)]:
            for signal, value in wanted.items():
                comparisons += 1
                if actual[signal] != value:
                    mismatches += 1
                    if first is None:
                        diff = value ^ actual[signal]
                        bit = (diff & -diff).bit_length() - 1
                        port = _scalar(signal, len(rtl.outputs[signal]))[bit]
                        source_pin = model.sources[port]
                        first = dict(cycle=i+1, sample_fs=sample, signal=signal, source=source,
                                     expected=hex(value), actual=hex(actual[signal]), bit=bit,
                                     scalar_port=port, driver_pin=source_pin,
                                     output_wire_fs=delays[1][source_pin, port])
    # Preserve comparisons at the specified sample instant but also drain
    # late internal activity so a trailing hold violation cannot be hidden.
    pending, observed = len(kernel.queue), kernel.output_count
    while kernel.queue:
        kernel.advance(kernel.queue[0][0])
    end = max(len(vectors) * model.period, kernel.last_time + 1)
    stream.write(f'#{end}\n')
    clock_errors = sum(kernel.edges[n] != len(vectors) or n in kernel.clock_errors
                       for n in model.flops)
    late = kernel.output_count - observed
    failed = bool(mismatches or clock_errors or kernel.violations or late)
    return dict(status='FAIL' if failed else 'PASS', comparisons=comparisons, cycles=len(vectors),
                mismatches=mismatches, first_mismatch=first, preview=wave.preview,
                timing_violations=kernel.violations, first_violation=kernel.first_violation,
                clock_sink_errors=clock_errors, clock_edges=sum(kernel.edges.values()),
                output_events=kernel.output_count, events=kernel.event_count,
                cancelled=kernel.cancelled, pending_at_last_sample=pending,
                pending_at_end=len(kernel.queue), trailing_output_events=late)
