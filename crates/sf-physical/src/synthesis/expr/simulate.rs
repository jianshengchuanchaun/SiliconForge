//! Evaluate independent unsigned word operations against all mapped pin values.
use super::*;

impl Expr {
    fn eval(&self, bits: &[u64], signals: &[u32]) -> u32 {
        let v = match &self.op {
            Op::Input(i) => {
                let (n, k) = (i / 64, i % 64);
                let mut word = bits[n] >> k;
                if k > 32 {
                    word |= bits[n + 1] << (64 - k);
                }
                word as u32
            }
            Op::Signal(slot, bit) => signals[*slot] >> bit,
            Op::Constant(n) => *n,
            Op::Concat(parts) => parts.iter().fold(0u64, |v, p| {
                (v << p.width) | u64::from(p.eval(bits, signals))
            }) as u32,
            Op::Not(a) => !a.eval(bits, signals),
            Op::Select(s, y, n) => {
                if s.eval(bits, signals) != 0 {
                    y.eval(bits, signals)
                } else {
                    n.eval(bits, signals)
                }
            }
            Op::Binary(op, l, r) => {
                let a = l.eval(bits, signals);
                let b = r.eval(bits, signals);
                match op {
                    '+' => a.wrapping_add(b),
                    '-' => a.wrapping_sub(b),
                    '&' => a & b,
                    '|' => a | b,
                    '^' => a ^ b,
                    '=' => u32::from(a == b),
                    _ => unreachable!(),
                }
            }
        };
        v & (u32::MAX >> (32 - self.width))
    }
}

pub(super) const SEED: u64 = 0x5f14_caa7_9d36_1bad;

/// Stimuli pack scalar inputs followed by the present state. Skip the
/// clock pin because it represents an edge, never a data input.
fn vectors(count: usize, clock: Option<usize>) -> Vec<u128> {
    let bits = count - usize::from(clock.is_some());
    let mut cases = if bits <= 18 {
        (0..1u128 << bits).collect()
    } else {
        let mask = u128::MAX >> (128 - bits);
        let mut cases = vec![0, mask, mask / 3, mask / 3 * 2];
        for i in 0..bits {
            let bit = 1 << i;
            cases.extend([bit, bit - 1, mask ^ bit, mask ^ (bit - 1)]);
        }
        let mut seed = SEED;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            u128::from(seed)
        };
        for _ in 0..16384 {
            cases.push(((next() << 64) | next()) & mask);
        }
        cases.sort_unstable();
        cases.dedup();
        cases
    };
    if let Some(i) = clock {
        let low = (1u128 << i) - 1;
        for v in &mut cases {
            *v = (*v & low) | ((*v & !low) << 1);
        }
    }
    cases
}

pub(super) fn compare(
    program: &Program,
    inputs: &[String],
    outputs: &[String],
    instances: &[Instance],
    map: &Map,
) -> Result<u32> {
    let mut ids: BTreeMap<_, _> = inputs.iter().enumerate().map(|(i, n)| (n, i)).collect();
    let mut gates = vec![];
    let mut clock = None;
    let mut reset = None;
    let mut combinational = instances;
    if let Some(seq) = &program.seq {
        let count = instances
            .len()
            .checked_sub(seq.q.len())
            .ok_or("Missing state registers")?;
        let (comb, registers) = instances.split_at(count);
        seq.check(registers, map)?;
        combinational = comb;
        clock = Some(ids[&seq.clock]);
        reset = Some((ids[&seq.reset], outputs.len() - seq.q.len()));
    }
    for inst in combinational {
        if inst.kind == Kind::Dff {
            return Err("Unexpected state in combinational cone".into());
        }
        let cell = &map.cells[&inst.kind];
        let pin = |key: &str| inst.pins.get(&cell.pins[key]).ok_or("Missing cell pin");
        let a = *ids.get(pin("A")?).ok_or("Unresolved A")?;
        let b = if inst.kind == Kind::Inv {
            a
        } else {
            *ids.get(pin("B")?).ok_or("Unresolved B")?
        };
        let y = ids.len();
        if inst.master != cell.master || ids.insert(pin("Y")?, y).is_some() {
            return Err("Duplicate driver or mismatched master".into());
        }
        gates.push((inst.kind, a, b, y))
    }
    let ids_out = outputs
        .iter()
        .map(|n| ids.get(n).copied().ok_or("Undriven output"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let small = inputs.len() <= 128;
    let cases = if small {
        vectors(inputs.len(), clock)
    } else {
        vec![]
    };
    let count = if small { cases.len() } else { 1024 };
    let stride = inputs.len().div_ceil(64) + 1;
    let mut stimulus = vec![0u64; 64 * stride];
    let mut seed = SEED;
    let mut signals = vec![0u32; program.assignments.len()];
    // Batch 64 input patterns into one u64 per physical wire.
    let mut words = vec![0u64; ids.len()];
    for base in (0..count).step_by(64) {
        let lanes = (count - base).min(64);
        for (lane, bits) in stimulus.chunks_exact_mut(stride).take(lanes).enumerate() {
            if small {
                bits[0] = cases[base + lane] as u64;
                bits[1] = (cases[base + lane] >> 64) as u64;
            } else {
                for value in bits.iter_mut() {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    *value = match base + lane {
                        0 => 0,
                        1 => u64::MAX,
                        2 => u64::MAX / 3,
                        3 => u64::MAX / 3 * 2,
                        _ => seed,
                    };
                }
                if let Some(clk) = clock {
                    bits[clk / 64] &= !(1u64 << (clk % 64));
                }
            }
        }
        for (i, w) in words.iter_mut().take(inputs.len()).enumerate() {
            *w = stimulus
                .chunks_exact(stride)
                .take(lanes)
                .rev()
                .fold(0u64, |v, bits| (v << 1) | ((bits[i / 64] >> (i % 64)) & 1));
        }
        for &(k, a, b, y) in &gates {
            words[y] = match k {
                Kind::Inv => !words[a],
                Kind::And2 => words[a] & words[b],
                Kind::Xor2 => words[a] ^ words[b],
                Kind::Nand2 => !(words[a] & words[b]),
                Kind::Dff => return Err("Unexpected register".into()),
            }
        }
        for (lane, bits) in stimulus.chunks_exact(stride).take(lanes).enumerate() {
            for &slot in &program.order {
                signals[slot] = program.assignments[slot].eval(bits, &signals);
            }
            let clear = reset
                .and_then(|(i, visible)| ((bits[i / 64] >> (i % 64)) & 1 != 0).then_some(visible))
                .unwrap_or(usize::MAX);
            let mut start = 0;
            for &slot in &program.outputs {
                let width = program.assignments[slot].width;
                let expected = if start >= clear { 0 } else { signals[slot] };
                let actual = ids_out[start..start + width]
                    .iter()
                    .rev()
                    .fold(0u32, |v, &id| (v << 1) | ((words[id] >> lane) as u32 & 1));
                if expected != actual {
                    return Err(format!(
                        "Mapped output differs at stimulus {} bit group {start}",
                        base + lane
                    ));
                }
                start += width;
            }
        }
    }
    Ok(count as u32)
}
