//! Local placement refinement on legal, interchangeable physical slots.
//! Pin by pin, the slot owner must reserve the same band as its replacement.
//! This keeps the vertical column masks valid even on a panel boundary.
use super::*;

pub(super) fn enabled(t: &Tech) -> bool {
    t.congestion_effort != 0 || !t.hold_min_span_dbu.is_empty()
}

pub(super) fn read_targets<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, i64>, D::Error> {
    use serde::de::{Error, MapAccess, Visitor};
    struct Targets;
    impl<'de> Visitor<'de> for Targets {
        type Value = BTreeMap<String, i64>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("distinct data nets and DBU targets")
        }
        fn visit_map<A: MapAccess<'de>>(
            self,
            mut src: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut values = BTreeMap::new();
            while let Some((key, v)) = src.next_entry()? {
                if values.insert(key, v).is_some() {
                    return Err(A::Error::custom("Duplicate hold net"));
                }
            }
            Ok(values)
        }
    }
    d.deserialize_map(Targets)
}

fn movable(g: &Gate) -> bool {
    matches!(g.kind.as_str(), "AND2" | "NAND2" | "XOR2" | "INV") && !g.name.starts_with("u_cts_")
}

pub(super) fn validate(t: &Tech, c: &Circuit) -> Result<()> {
    if t.hold_min_span_dbu.is_empty() && t.hold_wire_dbu.is_empty() {
        return Ok(());
    }
    let mut seen = BTreeSet::new();
    for gate in &c.instances {
        if let Some(net) = t
            .drive_outputs
            .pin_for(&gate.kind)
            .and_then(|pin| gate.pins.get(pin))
            && (t.hold_min_span_dbu.contains_key(net) || t.hold_wire_dbu.contains_key(net))
            && (!movable(gate) || c.ports.contains(net) || !seen.insert(net))
        {
            return Err(
                "Hold span requires an internal data net with one combinational driver".into(),
            );
        }
    }
    if t.hold_min_span_dbu
        .keys()
        .chain(t.hold_wire_dbu.keys())
        .any(|net| !seen.contains(net))
    {
        return Err("Hold net needs a declared combinational driver".into());
    }
    Ok(())
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Metrics {
    pub(super) track_capacity: Vec<usize>,
    pub(super) peak_demand: Vec<usize>,
    pub(super) pressure_cost: u64,
    pub(super) target_shortfall_dbu: BTreeMap<String, i64>,
}

// Number of legal track centres with the same keepouts as the allocator.
fn capacities(t: &Tech) -> Vec<usize> {
    (0..panel::count(t))
        .map(|a| {
            let (first, last) = panel::limits(t, a);
            (last + 1 - first).max(0) as usize
        })
        .collect()
}

pub(super) fn metrics(t: &Tech, c: &Circuit, l: &Layout) -> Metrics {
    let capacity = capacities(t);
    let peak = panel::pressure(t, c, &l.pin_access);
    let mut spans = BTreeMap::new();
    for p in &l.pin_access {
        if t.hold_min_span_dbu.contains_key(&p.net) {
            let (lo, hi) = spans.entry(&p.net).or_insert((p.column, p.column));
            *lo = (*lo).min(p.column);
            *hi = (*hi).max(p.column);
        }
    }
    let shortfall = t
        .hold_min_span_dbu
        .iter()
        .map(|(name, &floor)| {
            let (lo, hi) = spans[name];
            (name.clone(), (floor - (hi - lo)).max(0))
        })
        .collect();
    let pressure_cost = peak
        .iter()
        .zip(&capacity)
        .map(|(&n, &m)| (n as u64 * 1_000 / m.max(1) as u64).pow(2))
        .sum();
    Metrics {
        track_capacity: capacity,
        peak_demand: peak,
        pressure_cost,
        target_shortfall_dbu: shortfall,
    }
}

// The order in the layout follows the logical order at this point. Only
// exchange slot geometry, never masters, pin names, nets or ordinals.
fn exchange(t: &Tech, c: &Circuit, l: &mut Layout, offsets: &[usize], i: usize, j: usize) {
    l.instances.swap(i, j);
    for k in [i, j] {
        let cell = &mut l.instances[k];
        let gate = &c.instances[k];
        cell.name = gate.name.clone();
        for (n, (pin, net)) in gate.pins.iter().enumerate() {
            l.pin_access[offsets[k] + n] = PinAccess::new(t, gate, pin, net, cell.x, cell.row);
        }
    }
}

fn offsets(c: &Circuit) -> Vec<usize> {
    let mut x = 0;
    c.instances
        .iter()
        .map(|g| {
            let i = x;
            x += g.pins.len();
            i
        })
        .collect()
}
pub(super) fn rollback(t: &Tech, c: &Circuit, l: &mut Layout, swaps: Vec<(usize, usize)>) {
    let offsets = offsets(c);
    for (i, j) in swaps.into_iter().rev() {
        exchange(t, c, l, &offsets, i, j);
    }
}

#[derive(Clone, Copy)]
struct Span {
    lo: i64,
    hi: i64,
}
impl Span {
    fn width(&self) -> i64 {
        self.hi - self.lo
    }
    fn shortfall(&self, floor: i64) -> i64 {
        (floor - self.width()).max(0)
    }
}

fn extent(sites: &[(usize, usize)], slot: &[usize], l: &Layout, offsets: &[usize]) -> Span {
    let mut b = Span {
        lo: i64::MAX,
        hi: i64::MIN,
    };
    for &(gate, pin) in sites {
        let x = l.pin_access[offsets[slot[gate]] + pin].column;
        b.lo = b.lo.min(x);
        b.hi = b.hi.max(x);
    }
    b
}

// Each bin counts trunks crossing a vertical cut including the routing gap.
// Peak track demand is then remeasured exactly on the completed placement.
const BINS: usize = 64;
fn cut(t: &Tech, x: i64) -> usize {
    (((x - t.origin[0]) * BINS as i64) / (t.right() - t.origin[0])).clamp(0, BINS as i64 - 1)
        as usize
}
fn range(t: &Tech, ext: Span) -> std::ops::RangeInclusive<usize> {
    let gap = t.track.max(t.separation).max(t.extension * 4);
    cut(t, ext.lo - t.extension)..=cut(t, ext.hi + t.extension + gap - 1)
}

pub(super) fn refine(t: &Tech, c: &Circuit, l: &mut Layout) -> Vec<(usize, usize)> {
    let offsets = offsets(c);
    let n = c.instances.len();
    let mut ids = BTreeMap::new();
    let mut uses = Vec::<Vec<(usize, usize)>>::new();
    let mut incident = vec![Vec::new(); n];
    let mut targets = BTreeMap::new();
    let mut floor = Vec::new();
    for (i, g) in c.instances.iter().enumerate() {
        for (j, (pin, name)) in g.pins.iter().enumerate() {
            let id = *ids.entry(name.as_str()).or_insert_with(|| {
                floor.push(t.hold_min_span_dbu.get(name).copied().unwrap_or_default());
                uses.push(Vec::new());
                uses.len() - 1
            });
            uses[id].push((i, j));
            incident[i].push(id);
            if floor[id] > 0 && t.drive_outputs.pin_for(&g.kind) == Some(pin.as_str()) {
                targets.insert(i, id);
            }
        }
    }
    let bands: Vec<_> = l.instances[..n]
        .iter()
        .map(|cell| panel::band(t, cell.y - t.y(0)))
        .collect();
    let trunk: Vec<_> = uses
        .iter()
        .map(|pins| {
            let mut pos: Vec<_> = pins.iter().map(|&(i, _)| bands[i]).collect();
            pos.sort_unstable();
            panel::trunk_band(t, &pos)
        })
        .collect();
    let mut groups = BTreeMap::new();
    let mut class = vec![None; n];
    let mut pool = Vec::<Vec<usize>>::new();
    for (i, g) in c.instances.iter().enumerate() {
        if !movable(g) || incident[i].iter().any(|&net| uses[net].len() > 32) {
            continue;
        }
        let key = (
            &g.master,
            bands[i],
            incident[i].iter().map(|&k| trunk[k]).collect::<Vec<_>>(),
        );
        let id = *groups.entry(key).or_insert_with(|| {
            pool.push(Vec::new());
            pool.len() - 1
        });
        class[i] = Some(id);
        pool[id].push(i);
    }
    for cells in &mut pool {
        cells.sort_by_key(|&i| l.instances[i].x);
    }
    let mut slots: Vec<_> = (0..n).collect();
    let mut spans: Vec<_> = uses
        .iter()
        .map(|u| extent(u, &slots, l, &offsets))
        .collect();
    let mut hist = vec![[0i64; BINS]; panel::count(t)];
    for (id, &ext) in spans.iter().enumerate() {
        for cut in range(t, ext) {
            hist[trunk[id]][cut] += 1;
        }
    }
    let caps = capacities(t);
    let mut swaps = Vec::new();
    let mut locked = BTreeSet::new();
    let mut order: Vec<_> = targets.keys().copied().collect();
    if t.congestion_effort > 0 {
        let mut hot: Vec<_> = (0..n).filter(|i| class[*i].is_some()).collect();
        hot.sort_by_cached_key(|&i| {
            std::cmp::Reverse(
                incident[i]
                    .iter()
                    .map(|&net| {
                        let a = trunk[net];
                        let demand = range(t, spans[net]).map(|x| hist[a][x]).max().unwrap_or(0);
                        demand * 1000 / caps[a].max(1) as i64
                    })
                    .max()
                    .unwrap_or(0),
            )
        });
        order.extend(hot);
    }
    let mut work = 0usize;
    let mut nets = Vec::new();
    let mut delta = BTreeMap::new();
    for i in order {
        if locked.contains(&i) {
            continue;
        }
        let Some(id) = class[i] else { continue };
        let hold = targets
            .get(&i)
            .is_some_and(|&net| spans[net].shortfall(floor[net]) > 0);
        if !hold && (t.congestion_effort == 0 || targets.contains_key(&i)) {
            continue;
        }
        let mut pick = None;
        let group = &pool[id];
        let pos = group.partition_point(|&j| l.instances[j].x < l.instances[i].x);
        let count = if hold {
            group.len()
        } else {
            4 * usize::from(t.congestion_effort)
        };
        for &j in &group[pos.saturating_sub(count)..group.len().min(pos + count + 1)] {
            if j == i || locked.contains(&j) || !hold && targets.contains_key(&j) {
                continue;
            }
            nets.clear();
            nets.extend_from_slice(&incident[i]);
            nets.extend_from_slice(&incident[j]);
            nets.sort_unstable();
            nets.dedup();
            work += nets.iter().map(|&k| uses[k].len()).sum::<usize>();
            if work > 2_000_000 {
                break;
            }
            slots.swap(i, j);
            let mut length = 0;
            let mut gain = 0;
            let mut valid = true;
            delta.clear();
            for &k in &nets {
                let next = extent(&uses[k], &slots, l, &offsets);
                let old = spans[k];
                let improvement = old.shortfall(floor[k]) - next.shortfall(floor[k]);
                let extra = next.width() - old.width();
                // A short-path fix must not trade two local paths for a pair
                // of arbitrarily long wires just to hit both span targets.
                let excessive_hold = hold
                    && extra > 0
                    && (extra > 2 * floor[targets[&i]] || next.width() > 4 * floor[targets[&i]]);
                if improvement < 0 || excessive_hold || (!hold && extra > t.site * 24) {
                    valid = false;
                    break;
                }
                gain += improvement;
                length += extra;
                for x in range(t, old) {
                    *delta.entry((trunk[k], x)).or_insert(0i64) -= 1;
                }
                for x in range(t, next) {
                    *delta.entry((trunk[k], x)).or_insert(0i64) += 1;
                }
            }
            slots.swap(i, j);
            if !valid || (hold && gain == 0) {
                continue;
            }
            let pressure = delta
                .iter()
                .map(|(&(a, x), &d)| {
                    let cap = caps[a].max(1) as i64;
                    d * (2 * hist[a][x] + d) * 1_000_000 / (cap * cap)
                })
                .sum::<i64>();
            if !hold && (pressure >= 0 || length > 0) {
                continue;
            }
            let key = if hold {
                (-gain, length, pressure, j)
            } else {
                (0, pressure, length, j)
            };
            if pick.is_none_or(|best| key < best) {
                pick = Some(key);
            }
        }
        if let Some((_, _, _, j)) = pick {
            nets.clear();
            nets.extend_from_slice(&incident[i]);
            nets.extend_from_slice(&incident[j]);
            nets.sort_unstable();
            nets.dedup();
            slots.swap(i, j);
            for &k in &nets {
                for x in range(t, spans[k]) {
                    hist[trunk[k]][x] -= 1;
                }
                spans[k] = extent(&uses[k], &slots, l, &offsets);
                for x in range(t, spans[k]) {
                    hist[trunk[k]][x] += 1;
                }
            }
            swaps.push((i, j));
            locked.insert(i);
            locked.insert(j);
        }
        if work > 2_000_000 || swaps.len() >= targets.len() + 32 * usize::from(t.congestion_effort)
        {
            break;
        }
    }
    for &(i, j) in &swaps {
        exchange(t, c, l, &offsets, i, j);
    }
    swaps
}
