"""Run the public MiniSoC as a clocked Boolean circuit exported by Yosys."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
SOC = ROOT / "examples/minisoc/minisoc.v"
CORE = ROOT / "examples/rv32pipe/rv32pipe.v"
sys.path.insert(0, str(ROOT / "scripts/rv32i"))
from reference import encode


def check(condition, message):
    if not condition:
        raise ValueError(message)


def program():
    """Tiny ROM assembler with local branch labels. Offsets use byte addresses."""
    code = [
        ('ADDI', 1, 0, 0, 256), ('ADDI', 2, 0, 0, 512),
        ('ADDI', 3, 0, 0, -1), ('SW', 0, 1, 3, 0),
        ('ADDI', 4, 0, 0, 83), ('SB', 0, 1, 4, 1),
        ('ADDI', 5, 0, 0, 70), ('SH', 0, 1, 5, 2),
        ('LW', 6, 1, 0, 0), ('LUI', 7, 0, 0, 0x465),
        ('ADDI', 7, 7, 0, 0x3ff), ('BNE', 0, 6, 7, 'fail'),
        ('LBU', 8, 1, 0, 1), ('SB', 0, 2, 8, 4),
        'wait_s', ('LW', 9, 2, 0, 8), ('BNE', 0, 9, 0, 'wait_s'),
        ('LH', 10, 1, 0, 2), ('SB', 0, 2, 10, 4),
        'wait_f', ('LW', 9, 2, 0, 8), ('BNE', 0, 9, 0, 'wait_f'),
        ('LBU', 11, 2, 0, 12), ('XORI', 11, 11, 0, 0x3c),
        ('SB', 0, 2, 11, 0), ('LBU', 12, 2, 0, 0),
        ('BNE', 0, 12, 11, 'fail'), ('EBREAK',),
        'fail', ('ADDI', 11, 0, 0, 0xee), ('SB', 0, 2, 11, 0), ('ECALL',)
    ]
    words, labels = [], {}
    for item in code:
        if isinstance(item, str):
            labels[item] = len(words) * 4
        else:
            words.append(item)
    for i, op in enumerate(words):
        if len(op) == 5 and isinstance(op[-1], str):
            op = (*op[:-1], labels[op[-1]] - 4*i)
        yield encode(*op), " ".join(map(str, op))


def rom_listing():
    return "\n".join(f"            32'h{i*4:08x}: instr = 32'h{word:08x}; // {comment}"
                     for i, (word, comment) in enumerate(program()))



def export(yosys, folder, top, divisor):
    """Export only this example's active-high single-clock circuit."""
    cmd = (f"read_verilog -sv rv32pipe.v minisoc.v; chparam -set CLKS_PER_BIT {divisor} {top}; "
           f"hierarchy -check -top {top}; proc; flatten; opt; memory; opt; techmap; opt; "
           "dffunmap; simplemap; aigmap; opt_clean; check -assert; "
           "select -assert-none t:$_DFF_N_; setundef -zero; write_aiger -ascii -symbols net.aag")
    run = subprocess.run([yosys, "-Q", "-T", "-p", cmd], cwd=folder, timeout=180,
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    check(run.returncode == 0, run.stdout[-1500:].decode(errors="replace"))
    return Circuit((folder / "net.aag").read_text(encoding="utf-8"))


class Circuit:
    """Single-edge Boolean simulator for the ASCII AIGER subset emitted above."""
    def __init__(self, text):
        lines = iter(text.splitlines())
        header = next(lines).split()
        check(header[0] == 'aag' and len(header) == 6, 'unexpected AIGER output')
        maximum, ni, nl, no, na = map(int, header[1:])
        check(maximum == ni + nl + na and nl > 0 and na > 0, 'unexpected graph structure')
        inputs = [int(next(lines)) for _ in range(ni)]
        self.state = [list(map(int, next(lines).split())) for _ in range(nl)]
        outputs = [int(next(lines)) for _ in range(no)]
        self.gates = [tuple(map(int, next(lines).split())) for _ in range(na)]
        order = inputs + [r[0] for r in self.state] + [g[0] for g in self.gates]
        check(order == list(range(2, 2*maximum+1, 2)), 'noncanonical graph order')
        check(all(max(a, b) < y for y, a, b in self.gates), 'cycle or unknown logic')
        self.pins, self.probes = {}, {}
        for line in lines:
            if line == 'c':
                break
            token, name = line.split(' ', 1)
            if token.startswith('i'):
                self.pins[name] = inputs[int(token[1:])]
            elif token.startswith('o'):
                self.probes[name] = outputs[int(token[1:])]
        check(len(self.pins) == ni and len(self.probes) == no, 'missing port name')
        self.size = 2 * (maximum + 1)

    def evaluate(self, gpio, init, cycles):
        check(0 <= gpio <= 255 and init in (0, 1), 'invalid stimulus')
        values = bytearray(self.size)
        values[1] = 1

        def drive(i, bit):
            values[i] = bit
            values[i+1] = bit ^ 1

        def vector(name, width):
            return sum(values[self.probes[f'{name}[{i}]']] << i for i in range(width))

        for name, index in self.pins.items():
            if name.startswith('gpio_in['):
                x = (gpio >> int(name[8:-1])) & 1
            else:
                # For the separate fault test, tie every SRAM read bit low.
                check(name in ('clk', 'rst') or name.startswith('ram_rdata['), 'unexpected input')
                x = 0
            drive(index, x)
        for i, _, *initial in self.state:
            drive(i, init if initial == [i] else initial[0] if initial else 0)
        for t in range(cycles+1):
            drive(self.pins['rst'], int(t == 0))
            for y, a, b in self.gates:
                value = values[a] & values[b]
                values[y] = value
                values[y+1] = value ^ 1
            if t:
                yield (vector("pc", 32), values[self.probes['trap']], vector("cause", 4),
                       vector("gpio_out", 8), values[self.probes["uart_busy"]],
                       values[self.probes["uart_tx"]])
            pending = [values[r[1]] for r in self.state]
            for row, bit in zip(self.state, pending):
                drive(row[0], bit)


def decode_frame(samples, divisor):
    check(len(samples) == 10 * divisor, 'UART frame duration')
    bits = samples[::divisor]
    check(bits[0] == 0 and bits[-1] == 1, 'UART framing error')
    check(samples == [b for b in bits for _ in range(divisor)], 'UART bit duration')
    return sum(b << i for i, b in enumerate(bits[1:9]))


def verify(circuit, gpio, init, divisor, broken=False):
    frame, sent = [], []
    for cycle, (pc, trap, cause, out, busy, tx) in enumerate(
            circuit.evaluate(gpio, init, 100 + 20*divisor), start=1):
        if busy:
            frame.append(tx)
        else:
            check(tx == 1, 'UART idle line low')
            if frame:
                sent.append(decode_frame(frame, divisor))
                frame = []
        if trap:
            expected = (0x70, 11, 0xee, []) if broken else (0x64, 3, gpio ^ 0x3c, [83, 70])
            check(not frame and (pc, cause, out, sent) == expected,
                  f'unexpected terminal state at cycle {cycle}')
            return dict(cycles=cycle, pc=pc, trap_cause=cause,
                        gpio_in=gpio, gpio_out=out, uart=bytes(sent).decode("ascii"),
                        sram_stuck_zero=broken, initial_unknown_bits=init)
    raise ValueError('ROM failed to terminate')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--yosys", help="Yosys or YoWASP Yosys executable")
    args = parser.parse_args()
    program_path = (shutil.which(args.yosys) if args.yosys else
                    shutil.which("yosys") or shutil.which("yowasp-yosys"))
    check(program_path, "Provide Yosys with --yosys PATH")
    soc, rtl = SOC.read_bytes(), CORE.read_bytes()
    check(rom_listing() in soc.decode("ascii").replace("\r\n", "\n"), "ROM listing changed")
    divisor = 4
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        (folder / SOC.name).write_bytes(soc)
        (folder / CORE.name).write_bytes(rtl)
        device = export(str(Path(program_path).absolute()), folder, "mini_soc", divisor)
        broken = export(str(Path(program_path).absolute()), folder, "mini_system", divisor)
        tests = [verify(device, 0x99, 0, divisor), verify(device, 0x56, 1, divisor),
                 verify(broken, 0x99, 1, divisor, True)]
    print(json.dumps(dict(status="PASS", scope="synthetic_two_state_cycle_test",
                          release_allowed=False, clks_per_bit=divisor,
                          soc_sha256=hashlib.sha256(soc).hexdigest(),
                          rtl_sha256=hashlib.sha256(rtl).hexdigest(), tests=tests,
                          flops=len(device.state), and_gates=len(device.gates)), indent=2))


if __name__ == "__main__":
    main()
