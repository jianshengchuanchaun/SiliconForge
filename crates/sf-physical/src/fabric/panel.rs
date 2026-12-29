//! Vertical escape lanes can be shared between disjoint row panels.
//! Each C1 branch reserves every panel up to the net's shared trunk panel.
//! C2 tracks stay inside that panel, leaving end clearance at each seam.
use super::*;

pub(super) struct Reservation<'a> {
    panel: Vec<usize>,
    start: Vec<usize>,
    sink_weights: BTreeMap<String, u8>,
    mask: BTreeMap<&'a str, usize>,
    pub(super) rows: usize,
    pub(super) rank: Vec<usize>,
    stretch_weight: u8,
    clock_weight: u8,
    weighted: BTreeMap<usize, (&'a str, u8)>,
}

impl<'a> Reservation<'a> {
    pub(super) fn new(t: &Tech, c: &'a Circuit, order: &[usize]) -> Self {
        let rows = t.panel_rows.unwrap_or(t.rows);
        let count = count(t);
        let mut panel = vec![0; order.len()];
        let mut span = BTreeMap::new();
        let mut rank = vec![0; order.len()];
        let regs = c.instances.iter().filter(|g| g.kind == "DFF").count();
        let mut reg_idx = 0;
        let mut used = vec![0; count];
        let mut weighted = BTreeMap::new();
        for (pos, &i) in order.iter().enumerate() {
            let gate = &c.instances[i];
            if (!t.net_weights.is_empty() || !t.sink_weights.is_empty())
                && let Some(net) = t
                    .drive_outputs
                    .pin_for(&gate.kind)
                    .and_then(|pin| gate.pins.get(pin))
                && (t.net_weights.contains_key(net) || t.sink_weights.contains_key(net))
            {
                weighted.insert(
                    i,
                    (net.as_str(), t.net_weights.get(net).copied().unwrap_or(0)),
                );
            }
            let p = if t.register_panels {
                let id = (reg_idx * count / regs).min(count - 1);
                reg_idx += usize::from(c.instances[i].kind == "DFF");
                rank[i] = used[id];
                used[id] += 1;
                id
            } else {
                pos * count / order.len()
            };
            panel[i] = p;
            for name in c.instances[i].pins.values() {
                span.entry(name.as_str()).or_insert_with(Vec::new).push(p);
            }
        }
        if t.register_panels {
            for i in 0..rank.len() {
                rank[i] = rank[i] * order.len() / used[panel[i]];
            }
        }
        let mask = span
            .into_iter()
            .map(|(name, samples)| (name, trunk_band(t, &samples)))
            .collect();
        let start = (0..count).map(|i| base(t, i)).collect();
        Self {
            panel,
            mask,
            rows,
            rank,
            stretch_weight: t.stretch_weight,
            clock_weight: t.clock_weight,
            weighted,
            sink_weights: t.sink_weights.clone(),
            start,
        }
    }
    /// Spring relaxation on the net hypergraph. A gate is attracted to
    /// the centroid of its nets. Re-project onto dense per-panel ranks at
    /// every sweep to avoid congestion from collapsed X coordinates.
    /// Rank units are integer ordinals, not physical DBUs. Only the order
    /// changes, so escape masks and bank assignments stay exact.
    pub(super) fn relax(&self, c: &Circuit, rank: &mut [usize], sweeps: usize) {
        let mut banks = vec![vec![]; self.start.len()];
        let mut incident = BTreeMap::<_, Vec<usize>>::new();
        for (i, g) in c.instances.iter().enumerate() {
            banks[self.panel[i]].push(i);
            for net in g.pins.values() {
                incident.entry(net).or_default().push(i);
            }
        }
        let n = rank.len();
        for step in 0..sweeps {
            let mut cost = rank.iter().map(|&v| (v as u64, 1_u64)).collect::<Vec<_>>();
            for (net, gates) in incident.iter().filter(|(_, g)| g.len() > 1) {
                let center =
                    gates.iter().map(|&i| rank[i] as u64).sum::<u64>() / gates.len() as u64;
                // Clock leaf trunks can dominate transition even with
                // stronger drivers. Pull the sinks toward the leaf centroid
                // without changing fanout, depth, or register connectivity.
                let weight = if self.clock_weight > 0
                    && net.starts_with("sf_cts_")
                    && gates.iter().any(|&i| c.instances[i].kind == "DFF")
                {
                    u64::from(self.clock_weight)
                } else if self.stretch_weight == 0 {
                    if gates.len() > 16 { 1 } else { 2 }
                } else if net.starts_with("sf_buf_")
                    || net.starts_with("sf_src_")
                    || net.starts_with("sf_cts_")
                {
                    1
                } else {
                    // Keep Q close to its logic. Once initial ordering has
                    // settled, pull long data nets spanning a quarter or more
                    // of a row harder; short connections retain local freedom.
                    let normal = if net.starts_with("sf_q") { 5 } else { 2 };
                    let min = gates.iter().map(|&i| rank[i]).min().unwrap();
                    let max = gates.iter().map(|&i| rank[i]).max().unwrap();
                    if step * 2 >= sweeps && (max - min) * 4 >= n {
                        normal + u64::from(self.stretch_weight)
                    } else {
                        normal
                    }
                };
                for &i in gates {
                    // Shift only the launching cell on the final sweep, so
                    // the sinks keep the result of the earlier relaxation.
                    let weight = if step + 1 == sweeps {
                        match self
                            .weighted
                            .get(&i)
                            .filter(|(output, _)| *output == net.as_str())
                        {
                            Some((_, 0)) => weight,
                            Some((_, w)) => u64::from(*w),
                            None => self
                                .sink_weights
                                .get(net.as_str())
                                .map_or(weight, |w| u64::from(*w)),
                        }
                    } else {
                        weight
                    };
                    cost[i].0 += center * weight;
                    cost[i].1 += weight;
                }
            }
            for bank in &mut banks {
                bank.sort_by_key(|&i| (cost[i].0 * 128 / cost[i].1, rank[i], i));
                for (j, &i) in bank.iter().enumerate() {
                    rank[i] = j * n / bank.len();
                }
            }
        }
    }
    pub(super) fn row(&self, index: usize) -> usize {
        self.start[self.panel[index]]
    }
    pub(super) fn mask(&self, name: &str, index: usize) -> u128 {
        let x = self.panel[index];
        let y = self.mask[name];
        (u128::MAX << x.min(y)) & (u128::MAX >> (127 - x.max(y)))
    }
}

pub(super) fn count(t: &Tech) -> usize {
    if t.panel_heights.is_empty() {
        t.rows / t.panel_rows.unwrap_or(t.rows)
    } else {
        t.panel_heights.len()
    }
}
fn base(t: &Tech, i: usize) -> usize {
    if t.panel_heights.is_empty() {
        i * t.panel_rows.unwrap_or(t.rows)
    } else {
        t.panel_heights[..i].iter().sum()
    }
}
pub(super) fn band(t: &Tech, y: i64) -> usize {
    if t.panel_heights.is_empty() {
        (y / (t.height * t.panel_rows.unwrap() as i64)) as usize
    } else {
        let mut n = 0;
        t.panel_heights
            .iter()
            .position(|h| {
                n += h;
                y < (n as i64 * t.height)
            })
            .unwrap_or(t.panel_heights.len() - 1)
    }
}
pub(super) fn valid(t: &Tech) -> bool {
    let Some(n) = t.panel_rows else {
        return t.panel_heights.is_empty();
    };
    n >= 4
        && n <= t.rows
        && (if t.panel_heights.is_empty() {
            t.rows.is_multiple_of(n)
        } else {
            t.panel_heights.len() <= 128
                && t.panel_heights.iter().all(|&h| (n..=1024).contains(&h))
                && t.panel_heights.iter().sum::<usize>() == t.rows
        })
        && count(t) <= 128
        && t.global_route
        && t.local_ports
        && !t.refine_placement
        && t.height * n as i64 >= 8 * t.track
        && t.track % t.grid == 0
        && t.height % t.grid == 0
}

// Pairs generated by the mapper are placed at the median ordinal of their
// downstream cells. Internal nodes use the medians of their child groups.
pub(super) fn cluster_buffers(c: &Circuit, order: &mut [usize]) {
    let mut sinks = BTreeMap::<_, Vec<usize>>::new();
    let mut pairs = BTreeMap::<_, (usize, usize)>::new();
    let mut halves = BTreeMap::new();
    for (i, g) in c.instances.iter().enumerate() {
        for (p, net) in &g.pins {
            if p != "Z" {
                sinks.entry(net).or_default().push(i);
            }
        }
        if (g.name.starts_with("u_cts_") || g.name.starts_with("u_buf_"))
            && g.pins.contains_key("A")
            && g.pins.contains_key("Z")
            && g.name.trim_end_matches('_').ends_with("_n")
        {
            halves.insert(&g.pins["Z"], i);
        }
    }
    for (i, g) in c.instances.iter().enumerate() {
        if let (Some(input), Some(output)) = (g.pins.get("A"), g.pins.get("Z"))
            && let Some(&first) = halves.get(input)
            && g.name.trim_end_matches('_').ends_with("_p")
        {
            pairs.insert(output, (first, i));
        }
    }
    let mut ord = vec![0; order.len()];
    for (rank, &i) in order.iter().enumerate() {
        ord[i] = rank;
    }
    // Bounded propagation, even for malformed cyclic metadata.
    for _ in 0..12 {
        let mut changed = false;
        for (out, &(a, b)) in &pairs {
            let Some(fanout) = sinks.get(out) else {
                continue;
            };
            let mut indices: Vec<_> = fanout.iter().map(|&i| ord[i]).collect();
            indices.sort_unstable();
            let mid = indices[indices.len() / 2];
            changed |= ord[a] != mid || ord[b] != mid;
            ord[a] = mid;
            ord[b] = mid;
        }
        if !changed {
            break;
        }
    }
    // A source pair is upstream of a distribution tree. Locate it at
    // the original driver rather than at the median load.
    if c.instances.iter().any(|g| g.name.starts_with("u_src_")) {
        let mut drivers = BTreeMap::new();
        for (i, g) in c.instances.iter().enumerate() {
            for pin in ["Z", "Q"] {
                if let Some(out) = g.pins.get(pin) {
                    drivers.insert(out, i);
                }
            }
        }
        for _ in 0..2 {
            for (i, g) in c.instances.iter().enumerate() {
                if g.name.starts_with("u_src_")
                    && let Some(input) = g.pins.get("A")
                    && let Some(&driver) = drivers.get(input)
                {
                    ord[i] = ord[driver];
                }
            }
        }
    }
    order.sort_by_key(|&i| (ord[i], i));
}

/// Seed the partition at the mapped registers, then absorb the nearest data
/// logic through small nets. High fanout controls are placed by their loads.
pub(super) fn register_order(c: &Circuit, reverse: bool, anchor_controls: bool) -> Vec<usize> {
    let mut incident = BTreeMap::<_, Vec<_>>::new();
    let mut owner = vec![None; c.instances.len()];
    let mut work = std::collections::VecDeque::new();
    for (i, g) in c.instances.iter().enumerate() {
        if g.kind == "DFF" {
            owner[i] = Some(i);
            work.push_back(i);
        }
        for net in g.pins.values() {
            if !net.starts_with("sf_buf_") && !net.starts_with("sf_cts_") {
                incident.entry(net).or_default().push(i);
            }
        }
    }
    if reverse {
        work.make_contiguous().reverse();
    }
    while let Some(i) = work.pop_front() {
        for net in c.instances[i].pins.values() {
            if let Some(cells) = incident.get(net)
                && cells.len() <= 8
            {
                for &j in cells {
                    if owner[j].is_none() {
                        owner[j] = owner[i];
                        work.push_back(j);
                    }
                }
            }
        }
    }
    if anchor_controls {
        anchor_to_sinks(c, &mut owner);
    }
    let mut order: Vec<_> = (0..c.instances.len()).collect();
    order.sort_by_key(|&i| (owner[i], i));
    order
}

/// Assign previously unowned control logic to the median bank of its
/// sinks. Resolve a level at a time to avoid bias from instance order;
/// bounded depth also leaves disconnected cycles harmless.
fn anchor_to_sinks(c: &Circuit, owner: &mut [Option<usize>]) {
    let mut fanout = BTreeMap::<_, Vec<usize>>::new();
    for (i, g) in c.instances.iter().enumerate() {
        for (pin, net) in &g.pins {
            if !matches!(pin.as_str(), "Z" | "Q" | "CLK") {
                fanout.entry(net).or_default().push(i);
            }
        }
    }
    for _ in 0..32 {
        let mut resolved = vec![];
        for (i, g) in c.instances.iter().enumerate() {
            if owner[i].is_some() {
                continue;
            }
            if let Some(sinks) = g.pins.get("Z").and_then(|n| fanout.get(n)) {
                let mut owners: Vec<_> = sinks.iter().filter_map(|&j| owner[j]).collect();
                if !owners.is_empty() {
                    owners.sort_unstable();
                    resolved.push((i, owners[owners.len() / 2]));
                }
            }
        }
        if resolved.is_empty() {
            break;
        }
        for (i, r) in resolved {
            owner[i] = Some(r);
        }
    }
}

/// Reservation, pressure and track allocation use the same trunk panel.
/// Ordered samples include one vote per pin. The median reduces redundant
/// branches to a cluster of remote loads, keeping the midpoint for two pins.
pub(super) fn trunk_band(t: &Tech, samples: &[usize]) -> usize {
    let n = samples.len();
    debug_assert!(samples.is_sorted() && n > 0);
    if t.region_sweeps == 0 {
        (samples[0] + samples[n - 1]) / 2
    } else {
        (samples[(n - 1) / 2] + samples[n / 2]) / 2
    }
}

/// Mobility-constrained relaxation through small signal nets.
pub(super) fn relax_regions(t: &Tech, c: &Circuit, order: &mut [usize]) {
    let sweeps = t.region_sweeps;
    if sweeps == 0 {
        return;
    }
    let mut ord = vec![0u64; order.len()];
    let mut nets = BTreeMap::<_, Vec<usize>>::new();
    for (i, &id) in order.iter().enumerate() {
        ord[id] = i as u64;
        for (pin, name) in &c.instances[id].pins {
            if pin != "CLK" && !name.starts_with("sf_cts_") {
                nets.entry(name).or_default().push(id);
            }
        }
    }
    let selected = t.region_nets.iter().collect::<BTreeSet<_>>();
    let drag = 10;
    let boost = 4;
    for _ in 0..sweeps {
        let mut cost = ord
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let k = if c.instances[i].kind == "DFF" {
                    drag * 2
                } else {
                    drag
                };
                (v * k, k)
            })
            .collect::<Vec<_>>();
        for (name, ids) in nets.iter().filter(|(_, n)| n.len() >= 2 && n.len() <= 32) {
            let avg = ids.iter().map(|&i| ord[i]).sum::<u64>() / ids.len() as u64;
            let w = if name.starts_with("sf_src_") || name.starts_with("sf_q") {
                boost
            } else if ids.len() <= 4 {
                2
            } else {
                1
            };
            for &i in ids {
                let w = if t.weighted_regions && (selected.is_empty() || selected.contains(*name)) {
                    let gate = &c.instances[i];
                    let drive = t
                        .drive_outputs
                        .pin_for(&gate.kind)
                        .and_then(|p| gate.pins.get(p))
                        == Some(*name);
                    let targets = if drive {
                        &t.net_weights
                    } else {
                        &t.sink_weights
                    };
                    targets.get(*name).map_or(w, |v| w.max(u64::from(*v)))
                } else {
                    w
                };
                cost[i].0 += w * avg;
                cost[i].1 += w;
            }
        }
        order.sort_by_key(|&i| (cost[i].0 * 64 / cost[i].1, ord[i], i));
        for (i, &id) in order.iter().enumerate() {
            ord[id] = i as u64;
        }
    }
}

pub(super) fn pressure(t: &Tech, c: &Circuit, pins: &[PinAccess]) -> Vec<usize> {
    let mut nets = BTreeMap::<_, Vec<_>>::new();
    for pin in pins {
        nets.entry(&pin.net).or_default().push(pin);
    }
    let mut events = vec![BTreeMap::new(); count(t)];
    let gap = t.track.max(t.separation).max(t.extension * 4);
    for (name, pins) in nets {
        let mut samples: Vec<_> = pins.iter().map(|p| band(t, p.at[1] - t.y(0))).collect();
        samples.sort_unstable();
        let panel = trunk_band(t, &samples);
        let left = pins.iter().map(|p| p.column).min().unwrap()
            - if c.ports.contains(name) {
                3 * t.extension
            } else {
                t.extension
            };
        let right = pins.iter().map(|p| p.column).max().unwrap() + t.extension;
        let (left, right) = t.padded(name, left, right);
        *events[panel].entry(left).or_insert(0_i64) += 1;
        *events[panel].entry(right + gap).or_insert(0_i64) -= 1;
    }
    events
        .into_iter()
        .map(|hist| {
            let mut peak = 0;
            let mut cur = 0;
            for v in hist.values() {
                cur += v;
                peak = peak.max(cur);
            }
            peak as usize
        })
        .collect()
}

pub(super) fn limits(t: &Tech, a: usize) -> (i64, i64) {
    let lo = base(t, a) as i64 * t.height;
    let hi = base(t, a + 1) as i64 * t.height;
    let guard = ((2 * t.extension + t.separation + 1) / 2).max(t.track);
    let first = ((lo + guard + t.track - 1) / t.track).max(1 + t.bodies.len() as i64);
    let last = (hi - guard) / t.track;
    (first, last)
}

#[derive(Default)]
pub(super) struct Tracks(BTreeMap<i64, BTreeMap<i64, i64>>);

impl Tracks {
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }
    pub(super) fn assign(
        &mut self,
        t: &Tech,
        pins: &[&PinAccess],
        left: i64,
        right: i64,
        gap: i64,
    ) -> Result<i64> {
        let mut pos: Vec<_> = pins.iter().map(|p| p.at[1] - t.y(0)).collect();
        pos.sort_unstable();
        let samples: Vec<_> = pos.iter().map(|&y| band(t, y)).collect();
        let a = trunk_band(t, &samples);
        let (first, last) = limits(t, a);
        if last < first {
            return Err("Panel has no route capacity".into());
        }
        let center = (pos[pos.len() / 2] / t.track).clamp(first, last);
        for delta in 0..=(last - center).max(center - first) {
            for idx in [center + delta, center - delta] {
                if !(first..=last).contains(&idx) {
                    continue;
                }
                let y = t.y(0) + idx * t.track;
                let track = self.0.entry(y).or_default();
                if track
                    .range(..right + gap)
                    .next_back()
                    .is_none_or(|(_, &end)| end + gap <= left)
                {
                    track.insert(left, right);
                    return Ok(y);
                }
            }
        }
        Err(format!(
            "Panel tracks exhausted in {a} on {}; increase rows per panel",
            pins[0].net
        ))
    }
}
