"""Streaming scalar RC summaries for flat SPEF, DSPF and SPICE.

The reported resistance is a sum of extracted elements, not an equivalent
port resistance. Coupling capacitance is counted once and split equally
between its two nets. No parasitic value is inferred from a *D_NET total.
The caller is responsible for binding the file to the extraction job.
"""
from collections import Counter
from math import isfinite
from pathlib import Path
import re

_LIMIT = 1 << 20
_NUMBER = re.compile(r"(\+?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)([a-zA-Z]*)\Z", re.ASCII)
_SCALE = {"": 1., "t": 1e12, "g": 1e9, "meg": 1e6, "k": 1e3, "m": 1e-3,
          "u": 1e-6, "n": 1e-9, "p": 1e-12, "f": 1e-15, "a": 1e-18}
_UNITS = {"C": {"F": 1e15, "MF": 1e12, "UF": 1e9, "NF": 1e6, "PF": 1e3,
                "FF": 1., "AF": 1e-3},
          "R": {"OHM": 1., "KOHM": 1e3, "MOHM": 1e-3, "MEGOHM": 1e6}}


def _check(valid, message):
    if not valid:
        raise ValueError(message)


def _value(token, kind, units=None):
    match = _NUMBER.fullmatch(token)
    _check(match and len(token) <= 96, "expected a nonnegative scalar RC value")
    number, suffix = match.groups()
    value = float(number)
    if units is not None:
        _check(not suffix, "SPEF numeric value has an unexpected suffix")
        scale = units
    else:
        suffix = suffix.lower()
        endings = ("ohms", "ohm") if kind == "R" else ("farads", "farad", "f") if len(suffix) > 1 else ()
        for ending in endings:
            if suffix.endswith(ending):
                suffix = suffix[:-len(ending)]
        _check(suffix in _SCALE, "unsupported SPICE quantity or unit")
        scale = _SCALE[suffix] * (1e15 if kind == "C" else 1.)
    result = value*scale
    _check(isfinite(result) and (result > 0 or not re.search("[1-9]", number.split("e")[0].split("E")[0])),
           "non-finite or out-of-range RC value")
    return result


def _lines(path, spice=False):
    """Keep one bounded logical record in memory, including + continuation."""
    with path.open("rb") as stream:
        prior, line = "", 0
        i = 0
        for raw in iter(lambda: stream.readline(_LIMIT + 1), b""):
            i += 1
            _check(len(raw) <= _LIMIT and b"\0" not in raw, f"invalid record at line {i}")
            text = raw.decode("utf-8-sig" if i == 1 else "utf-8").strip()
            if not text:
                continue
            if spice and text.startswith("+"):
                _check(prior and len(prior)+len(text) <= _LIMIT and text[1:].strip(),
                       f"invalid continuation at line {i}")
                prior += " " + text[1:].strip()
                continue
            if prior:
                yield line, prior
            prior, line = text, i
        if prior:
            yield line, prior


def _bucket():
    return dict(resistors=0, capacitors=0, capacitance_ff=0., resistance_ohm=0.,
                coupling_capacitors=0, coupling_ff=0.)


class _Stats:
    def __init__(self, fmt):
        self.nets = {}
        self.result = dict(format=fmt, **_bucket())

    def net(self, name, line):
        _check(name, f"empty net name at line {line}")
        if name not in self.nets:
            self.nets[name] = dict(name=name, first_line=line, last_line=line, **_bucket())
        row = self.nets[name]
        if "declared_ff" not in row:
            row["first_line"] = min(line, row["first_line"])
        row["last_line"] = max(line, row["last_line"])
        return row

    def add(self, name, line, kind, value, peer=None, count=1):
        row = self.net(name, line)
        crossing = peer is not None and peer != name
        rows = (row, self.net(peer, line)) if crossing else (row,)
        total = value*count
        for entry in (*rows, self.result):
            if kind == "R":
                entry["resistors"] += count
                entry["resistance_ohm"] += total
                if value < 0:
                    entry["negative_resistors"] = entry.get("negative_resistors", 0) + count
                    entry["negative_resistance_ohm"] = entry.get("negative_resistance_ohm", 0.) + total
                    entry.setdefault("first_negative_line", line)
            else:
                amount = total/2 if crossing and entry is not self.result else total
                entry["capacitors"] += count
                entry["capacitance_ff"] += amount
                if crossing:
                    entry["coupling_ff"] += amount
                    entry["coupling_capacitors"] += count

    def done(self):
        out = self.result
        _check(self.nets and out["resistors"] + out["capacitors"] > 0, "empty parasitic netlist")
        _check(all(isfinite(out[k]) for k in ("capacitance_ff", "resistance_ohm", "coupling_ff")),
               "overflow in total parasitics")
        return dict(**out, nets=len(self.nets), by_net=self.nets)


def _define(t, node, name, i):
    _check(t.setdefault(node, name) == name, f"conflicting node ownership at line {i}")


def _spef(path, audit_signed=False, audit_mirrors=False):
    stats = _Stats("SPEF")
    names, owners, units, cross = {}, {}, {}, {}
    sep, section, net = ":", None, None
    header = False
    ids = set()
    seen = set()
    raw_caps = 0
    degree, parallels, terminals, negative = Counter(), Counter(), set(), []

    def resolve(token):
        if not token.startswith("*"):
            return token
        key, delim, tail = token.partition(sep)
        _check(key in names, f"undefined SPEF name map key at line {i}")
        return names[key] + delim + tail

    for i, raw in _lines(path):
        text = raw.split("//", 1)[0].strip()
        if not text:
            continue
        fields = text.split()
        tag, args = fields[0], fields[1:]
        if not header:
            _check(tag == "*SPEF" and args, f"missing SPEF header at line {i}")
            header = True
        elif tag == "*D_NET":
            _check(net is None and len(args) == 2 and len(units) == 2,
                   f"missing unit, malformed net or missing *END at line {i}")
            net = resolve(args[0])
            _check(net not in stats.nets, f"duplicate SPEF net at line {i}")
            row = stats.net(net, i)
            row.update(raw_name=args[0], declared_ff=_value(args[1], "C", units["C"]))
            _define(owners, net, net, i)
            section, seen = None, set()
            degree.clear()
            parallels.clear()
            terminals.clear()
            negative.clear()
        elif net is None:
            _check(not stats.nets, f"unexpected data after *END at line {i}")
            if tag in ("*C_UNIT", "*R_UNIT"):
                kind = tag[1]
                _check(kind not in units and len(args) == 2 and args[1].upper() in _UNITS[kind],
                       f"invalid or repeated SPEF unit at line {i}")
                units[kind] = _value(args[0], kind, _UNITS[kind][args[1].upper()])
                _check(units[kind] > 0, "SPEF unit must be positive")
            elif tag == "*DELIMITER":
                _check(len(args) == 1 and len(args[0]) == 1, "invalid SPEF delimiter")
                sep = args[0]
            elif tag in ("*NAME_MAP", "*PORTS", "*POWER_NETS", "*GROUND_NETS", "*PHYSICAL_PORTS"):
                section = tag
            elif section == "*NAME_MAP" and re.fullmatch(r"\*\d+", tag):
                _check(len(args) == 1 and tag not in names, f"invalid name map at line {i}")
                names[tag] = args[0]
            elif tag in ("*DESIGN", "*DATE", "*VENDOR", "*PROGRAM", "*VERSION",
                         "*DESIGN_FLOW", "*DIVIDER", "*BUS_DELIMITER", "*T_UNIT", "*L_UNIT"):
                _check(args, f"truncated SPEF header at line {i}")
            elif tag.startswith("*") and not tag[1:].isdigit():
                raise ValueError(f"unsupported SPEF section at line {i}")
            else:
                _check(section in ("*PORTS", "*PHYSICAL_PORTS", "*POWER_NETS", "*GROUND_NETS"),
                       f"unexpected SPEF header contents at line {i}")
        elif tag == "*END":
            _check(not args, f"unexpected *END argument at line {i}")
            row["last_line"] = i
            if negative:
                for j, a, b, r in negative:
                    d = sorted((degree[a], degree[b]))
                    for key, label in (("negative_endpoint_degrees", f"{d[0]}/{d[1]}"),
                                       ("negative_parallel_branches", str(parallels[a, b])),
                                       ("negative_terminal_count", str(int(a in terminals)+int(b in terminals)))):
                        row.setdefault(key, Counter())[label] += 1
                    sample = row.setdefault("negative_samples", [])
                    if len(sample) < 16:
                        sample.append(dict(line=j, nodes=[a, b], ohms=r))
            net, section = None, None
        elif tag in ("*CAP", "*RES", "*CONN"):
            _check(not args and tag not in seen, f"invalid SPEF subsection at line {i}")
            section, ids = tag, set()
            seen.add(tag)
        elif section == "*CONN":
            _check(tag in ("*P", "*I", "*N") and len(args) >= 2, f"invalid connection at line {i}")
            _define(owners, resolve(args[0]), net, i)
            if audit_signed and tag in ("*P", "*I"):
                terminals.add(resolve(args[0]))
        else:
            _check(section in ("*CAP", "*RES") and tag.isdecimal() and int(tag) > 0
                   and int(tag) not in ids, f"unexpected or duplicate element at line {i}")
            ids.add(int(tag))
            kind = section[1]
            _check(len(args) == 3 or (kind == "C" and len(args) == 2), f"bad element at line {i}")
            token = args[-1]
            if kind == "R" and token.startswith("-"):
                _check(audit_signed is True and not token.startswith("-+"),
                       f"Negative SPEF resistor at line {i}, requires a signed inventory")
                value = -_value(token[1:], kind, units[kind])
                _check(value < 0, f"Invalid signed resistor at line {i}")
            else:
                value = _value(token, kind, units[kind])
            if kind == "C":
                raw_caps += 1
            elif audit_signed:
                a, b = sorted((resolve(args[0]), resolve(args[1])))
                degree[a] += 1
                degree[b] += 1
                parallels[a, b] += 1
                if value < 0:
                    negative.append((i, a, b, value))
            if kind == 'C' and len(args) == 3:
                a, b = sorted([resolve(args[0]), resolve(args[1])])
                _check(a != b, f"self-coupling at line {i}")
                entries = cross.setdefault((a, b), {})
                counts = entries.setdefault(net, Counter())
                counts[value] += 1
            else:
                for token in args[:-1]:
                    _define(owners, resolve(token), net, i)
                stats.add(net, i, kind, value)
    _check(net is None, "truncated SPEF net, missing *END")

    def owner(node):
        if node in owners:
            return owners[node]
        parent, _, idx = node.rpartition(sep)
        _check(idx.isdecimal() and parent in stats.nets, "unresolved SPEF coupling endpoint")
        return parent

    # Mirrored coupling appears once per participating net in some writers.
    # Preserve parallel physical elements on the same pair of endpoints.
    conflicts = 0
    for (a, b), entries in cross.items():
        x, y = owner(a), owner(b)
        counts = next(iter(entries.values()))
        _check(set(entries) <= {x, y}, "inconsistent mirrored SPEF coupling ownership")
        if any(data != counts for data in entries.values()):
            _check(audit_mirrors is True, "inconsistent mirrored SPEF coupling")
            conflicts += 1
            for n in {x, y}:
                item = stats.nets[n]
                item["mirrored_conflicts"] = item.get("mirrored_conflicts", 0) + 1
            continue
        for value, count in counts.items():
            stats.add(x, stats.nets[x]["first_line"], "C", value, y, count)
    result = stats.done()
    if conflicts:
        # No unambiguous unique capacitance or element count exists. Do not
        # publish the sum of just the matching pairs, even for unaffected nets.
        result.update(mirrored_conflicts=conflicts, raw_capacitor_records=raw_caps)
        for entry in (result, *stats.nets.values()):
            entry.update(capacitors=None, capacitance_ff=None, coupling_capacitors=None, coupling_ff=None)
    return result


_ALIAS = re.compile(r'^(?:\*\|?|\.)?\s*NODENAME\s*(?:=\s*)?\(?\s*(\S+?)\s+(?:=\s*)?("[^"]+"|[^\s)]+)\s*\)?$', re.I)
_LABEL = re.compile(r'(?:^|\s)\$?NODENAME\s*(?:=\s*|\s+)("[^"]+"|[^\s)]+)', re.I)
_TERMINAL = re.compile(r'\(\s*([^\s()]+)[^()]*\)')
_META = re.compile(r"(?:\s+[\w.]+\s*=\s*[^\s]+)*\Z", re.ASCII)


def _spice_rows(path, dspf, audit_signed=False):
    """Yield declarations and devices. Do not execute models or includes."""
    inside = closed = end = instances = False
    active, elements = None, set()
    have_net = False
    for i, text in _lines(path, True):
        if text.startswith('*') and not text.startswith('*|'):
            if dspf and re.match(r'^\*+\s*INSTANCE(?:\s+SECTION)?\b', text, re.I):
                instances = True
            else:
                match = _ALIAS.fullmatch(text)
                if match:
                    yield i, "alias", match[1], match[2].strip('"')
            continue
        if text.startswith(('$', ';')):
            continue
        op, *args = text.split()
        tag = op.upper()
        if tag in (".END", "*|END"):
            _check(not inside and not args and not end, f"invalid end at line {i}")
            end = True
            continue
        _check(not end, f"data after end at line {i}")
        if tag == ".SUBCKT":
            _check(args and not inside and not closed and not elements and not have_net,
                   f"expected a single flat subcircuit at line {i}")
            inside = args[0]
        elif tag == ".ENDS":
            _check(inside and (not args or (len(args) == 1 and args[0].lower() == inside.lower())),
                   f"unmatched .ENDS at line {i}")
            inside = False
            closed = True
        elif tag in ("*|NODENAME", "NODENAME", ".NODENAME"):
            match = _ALIAS.fullmatch(text)
            if match:
                yield i, "alias", match[1], match[2].strip('"')
            else:
                _check(len(args) == 1 and active, f"bad NODENAME at line {i}")
                yield i, "alias", active, args[0].strip('()"')
        elif tag in ("*|GROUND_NET", "*|GROUND", ".GLOBAL"):
            _check(args, f"missing ground name at line {i}")
            if tag != ".GLOBAL":
                for node in args:
                    yield i, "ground", node, None
        elif tag == "*|NET":
            _check(dspf and not instances and not closed and len(args) >= 2, f"invalid net at line {i}")
            active, elements, have_net = args[0], set(), True
            yield i, "net", active, _value(args[1], "C")
            match = _LABEL.search(text)
            if match:
                yield i, "alias", active, match[1].strip('"')
        elif tag in ("*|S", "*|I", "*|P"):
            _check(dspf and active and not closed, f"terminal outside net at line {i}")
            terminals = _TERMINAL.findall(text)
            _check(terminals and len(terminals) == text.count("(") == text.count(")"),
                   f"broken terminal at line {i}")
            for node in terminals:
                yield i, "node", node, active
        elif tag == "*|INSTANCE":
            instances = True
        elif tag.startswith("*|"):
            _check(dspf and tag in {"*|DSPF", "*|DESIGN", "*|DATE", "*|VENDOR", "*|PROGRAM",
                                    "*|VERSION", "*|DIVIDER", "*|DELIMITER", "*|BUS_DELIMITER",
                                    "*|BUSBIT", "*|FINGER_DELIMITER", "*|PROCESS", "*|TEMPERATURE", "*|LAYER_MAP",
                                    "*|NET_SECTION", "*|INSTANCE_SECTION", "*|GROUND_NET_NAME"},
                   f"unsupported DSPF declaration at line {i}")
            if tag == "*|INSTANCE_SECTION":
                instances = True
        elif tag == ".TITLE":
            _check(not elements and not inside and not have_net, f"misplaced title at line {i}")
        elif dspf and instances:
            _check(not tag.startswith(".") and not closed, f"unexpected DSPF instance at line {i}")
        elif tag[0] in "RC":
            _check(not closed and (active or not dspf) and len(tag) > 1 and tag not in elements,
                   f"misplaced or duplicate RC element at line {i}")
            elements.add(tag)
            raw = re.split(r'\s+[$;]|\s+//', text, maxsplit=1)[0].split()
            _check(len(raw) >= 4 and raw[1] != raw[2], f"invalid RC endpoints at line {i}")
            value = raw[3]
            if value.upper().startswith(tag[0] + '='):
                value = value[2:]
            _check(_META.fullmatch(''.join(' ' + v for v in raw[4:])),
                   f"unexpected element parameters at line {i}")
            if dspf and audit_signed and tag[0]=='R' and value.startswith('-') and not value.startswith('-+'):
                quantity=-_value(value[1:], 'R')
                _check(quantity < 0, f"Invalid signed resistor at line {i}")
            else:
                quantity=_value(value, tag[0])
            yield i, tag[0], (raw[1], raw[2], active), quantity
        else:
            raise ValueError(f"unsupported SPICE statement at line {i}")
    _check((end or closed) and not inside, "truncated netlist: missing .END or .ENDS")
    _check(not dspf or have_net, "missing DSPF *|NET declarations")


def _spice(path, dspf, audit_signed=False):
    # First pass associates nodes, including forward coupling references.
    # Only the node index and output summaries persist between passes.
    stats = _Stats("DSPF" if dspf else "SPICE")
    owners, aliases, nets = {}, {}, {}
    ground = {"0", "gnd", "gnd!"}
    original = {}

    def representative(node):
        root = node
        while owners[root] != root:
            root = owners[root]
        while node != root:
            parent = owners[node]
            owners[node] = root
            node = parent
        return root

    def resolve(node):
        if node in owners:
            return owners[node] if dspf else representative(node)
        match = re.match(r"(.+)[:#]\d+$", node)
        if match and match[1] in nets:
            return match[1]
        raise ValueError("DSPF coupling references an undeclared node")

    def nodes(pair):
        pins = [key for key in pair[:2] if key.lower() not in ground]
        return pins if dspf else [key.lower() for key in pins]

    for line, kind, key, value in _spice_rows(path, dspf, audit_signed):
        if kind == "ground":
            ground.add(key.lower())
        elif kind == "alias":
            _define(aliases, key if dspf else key.lower(), value, line)
        elif kind == "net":
            _check(key not in nets, f"duplicate DSPF net at line {line}")
            nets[key] = (line, value)
            _define(owners, key, key, line)
        elif kind == "node":
            _define(owners, key, value, line)
        else:
            pins = nodes(key)
            _check(pins and len(set(pins)) == len(pins), f"invalid device at line {line}")
            if dspf:
                if kind == "R" or len(pins) == 1:
                    for node in pins:
                        _define(owners, node, key[2], line)
            else:
                for pin in key[:2]:
                    original.setdefault(pin.lower(), pin)
                for pin in pins:
                    owners.setdefault(pin, pin)
                if kind == "R" and len(pins) == 2:
                    owners[representative(pins[1])] = representative(pins[0])
    if dspf:
        for key, (line, total) in nets.items():
            label = aliases.get(key, key)
            _check(label not in stats.nets, "duplicate DSPF original name")
            stats.net(label, line).update(raw_name=key, declared_ff=total)
    else:
        canonical = {}
        for node in owners:
            root = representative(node)
            label = aliases.get(node, original[node])
            if node in aliases:
                canonical[root] = label
            elif root not in canonical:
                canonical[root] = label
        _check(len(canonical) == len(set(canonical.values())), "ambiguous SPICE component names")

    for line, kind, key, value in _spice_rows(path, dspf, audit_signed):
        if kind not in ("R", "C"):
            continue
        roots = [resolve(n) for n in nodes(key)]
        if dspf:
            _check(key[2] in roots, f"element outside its owning DSPF net at line {line}")
            names = [aliases.get(root, root) for root in roots]
        else:
            names = [canonical[root] for root in roots]
        peer = names[1] if len(names) == 2 and kind == 'C' else None
        stats.add(names[0], line, kind, value, peer)
    return stats.done()


def parse_netlist(path: Path, format: str, *, audit_signed=False, audit_mirrors=False) -> dict:
    """Read one complete extracted deck. Return fF, ohms and per-net detail.

    SPICE identifies a net by each connected component of non-ground nodes
    joined by resistors. DSPF uses explicit net boundaries and terminal names.
    SPEF accepts distributed nets and scalar values only. Optional DSPF/SPEF audit
    mode inventories negative resistor records for review, preserving signs.
    SPEF mirror audits suppress capacitance totals on conflicting records.
    All other negative values, non-finite quantities and truncation fail closed.
    """
    _check(format in ("DSPF", "SPEF", "SPICE"), "supported formats: DSPF, SPEF, SPICE")
    path = Path(path)
    _check(path.is_file(), "expected a regular parasitic netlist")
    before = path.stat()
    _check(type(audit_mirrors) is bool and (not audit_mirrors or format == "SPEF"), "invalid mirror audit")
    result = (_spef(path, audit_signed, audit_mirrors) if format == "SPEF"
              else _spice(path, format == "DSPF", audit_signed))
    after = path.stat()
    _check((before.st_size, before.st_mtime_ns, before.st_ino) ==
           (after.st_size, after.st_mtime_ns, after.st_ino), "netlist changed during read")
    return result
