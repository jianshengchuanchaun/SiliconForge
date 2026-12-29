//! Pin-aware legalization and horizontal channel allocation. Vertical
//! columns are reserved through the die or across a signal's row panels.
use super::*;

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    algorithm: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    congestion: Option<congestion::Metrics>,
    hpwl_dbu: i64,
    baseline_hpwl_dbu: Option<i64>,
    row_active_width_dbu: Vec<i64>,
    top_tracks: usize,
    bottom_tracks: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    panel_tracks: Option<usize>,
    peak_demand: usize,
    peak_x_dbu: i64,
    demand_bins: [usize; 16],
    channel_limit: Option<usize>,
    channel_margin: i64,
    pre_refine_hpwl_dbu: Option<i64>,
    capacity: usize,
    overflow: usize,
    gap_dbu: i64,
    pub(super) channels: BTreeMap<String, i64>,
}

fn hpwl(pins: &[PinAccess]) -> i64 {
    let mut bounds = BTreeMap::new();
    for p in pins {
        let [x, y] = p.at;
        let b = bounds.entry(&p.net).or_insert([x, y, x, y]);
        b[0] = b[0].min(x);
        b[1] = b[1].min(y);
        b[2] = b[2].max(x);
        b[3] = b[3].max(y);
    }
    bounds.values().map(|b| b[2] - b[0] + b[3] - b[1]).sum()
}

// Grow a cluster from the frontier. Weight a shared local signal more
// highly than shared high-fanout controls; no pin direction is inferred.
fn connected(c: &Circuit, reverse: bool, panel: bool) -> Vec<usize> {
    let mut incident = BTreeMap::<_, Vec<_>>::new();
    for (i, g) in c.instances.iter().enumerate() {
        for n in g.pins.values() {
            incident.entry(n).or_default().push(i);
        }
    }
    let count = c.instances.len();
    let mut active = vec![true; count];
    let mut score = vec![0usize; count];
    let priority = |i: usize| if reverse { i } else { count - i };
    let mut queue: std::collections::BinaryHeap<_> =
        (0..count).map(|i| (0, 0, priority(i), i)).collect();
    let mut result = Vec::with_capacity(count);
    for step in 1..=count {
        let i = loop {
            let (_, _, _, j) = queue
                .pop()
                .expect("Every unplaced cell has a frontier entry");
            if active[j] {
                break j;
            }
        };
        active[i] = false;
        result.push(i);
        for n in c.instances[i].pins.values() {
            let adj = &incident[n];
            if panel && (n.starts_with("sf_cts_") || n.starts_with("sf_buf_")) {
                continue;
            }
            if adj.len() <= 16 {
                for &j in adj {
                    score[j] += 256 / adj.len();
                    if active[j] {
                        queue.push((score[j], step, priority(j), j));
                    }
                }
            }
        }
    }
    result
}

pub(super) fn optimize(t: &Tech, c: &Circuit) -> Result<Layout> {
    let natural: Vec<_> = (0..c.instances.len()).collect();
    let mut best = None;
    let mut baseline = None;
    let mut error = String::new();
    let large = t.register_panels || t.panel_rows.is_some() && c.instances.len() > 5000;
    let choices = if large {
        vec![
            (
                panel::register_order(c, false, t.register_span_pct > 0),
                "registers",
                true,
            ),
            (
                panel::register_order(c, true, t.register_span_pct > 0),
                "reverse_registers",
                true,
            ),
        ]
    } else {
        vec![
            (natural.clone(), "input", false),
            (natural, "balanced", true),
            (
                connected(c, false, t.panel_rows.is_some()),
                "frontier",
                true,
            ),
            (
                connected(c, true, t.panel_rows.is_some()),
                "reverse_frontier",
                true,
            ),
        ]
    };
    for (mut order, method, balance) in choices {
        if t.panel_rows.is_some() {
            if !balance || method == "balanced" {
                continue;
            }
            panel::cluster_buffers(c, &mut order);
            panel::relax_regions(t, c, &mut order);
        }
        let mut l = Layout::default();
        if let Err(e) = l.legalize(t, c, &order, balance) {
            error = e;
            continue;
        }
        if t.panel_rows.is_some()
            && let Err(e) = Plan::allocate(t, c, &l, method, None, None, false)
        {
            error = if large {
                format!("{error}; {e} {:?}", panel::pressure(t, c, &l.pin_access))
            } else {
                e
            };
            continue;
        }
        let cost = hpwl(&l.pin_access);
        if !balance {
            baseline = Some(cost);
        }
        if best.as_ref().is_none_or(|(h, _, _)| cost < *h) {
            best = Some((cost, l, method));
        }
    }
    let (_, mut l, method) = best.ok_or(error)?;
    canonicalize(c, &mut l);
    let before = t.refine_placement.then(|| hpwl(&l.pin_access));
    if t.refine_placement {
        refine(t, c, &mut l);
    }
    if congestion::enabled(t) {
        let swaps = congestion::refine(t, c, &mut l);
        // The guide allocator is definitive. A failed attempt leaves
        // the previously routable arrangement intact.
        if !swaps.is_empty() && Plan::allocate(t, c, &l, method, baseline, before, false).is_err() {
            congestion::rollback(t, c, &mut l, swaps);
        }
    }
    l.global_route = Some(Plan::allocate(t, c, &l, method, baseline, before, true)?);
    Ok(l)
}

// Swap equal masters only. The reserved sites, power lanes, orientation and
// escape columns are unchanged. Each move must strictly reduce total HPWL.
fn refine(t: &Tech, c: &Circuit, l: &mut Layout) {
    let mut net_ids = BTreeMap::new();
    let mut uses = Vec::<Vec<(usize, usize)>>::new();
    let mut incident = vec![Vec::new(); c.instances.len()];
    let mut coords = Vec::new();
    let mut cursor = 0;
    for (i, g) in c.instances.iter().enumerate() {
        let mut pts = Vec::new();
        for (j, n) in g.pins.values().enumerate() {
            let id = *net_ids.entry(n).or_insert_with(|| {
                uses.push(Vec::new());
                uses.len() - 1
            });
            uses[id].push((i, j));
            incident[i].push(id);
            pts.push(l.pin_access[cursor].at);
            cursor += 1;
        }
        coords.push(pts);
    }
    let mut slots: Vec<_> = (0..c.instances.len()).collect();
    let span = |id: usize, loc: &[usize]| {
        let mut b = [i64::MAX, i64::MAX, i64::MIN, i64::MIN];
        for &(i, j) in &uses[id] {
            let [x, y] = coords[loc[i]][j];
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
        b[2] - b[0] + b[3] - b[1]
    };
    let mut lengths: Vec<_> = (0..uses.len()).map(|i| span(i, &slots)).collect();
    let mut work = 0;
    let mut nets = Vec::new();
    'sweep: for _ in 0..3 {
        let mut improved = false;
        for i in 0..slots.len() {
            for j in i + 1..slots.len() {
                if c.instances[i].master != c.instances[j].master {
                    continue;
                }
                nets.clear();
                nets.extend_from_slice(&incident[i]);
                nets.extend_from_slice(&incident[j]);
                nets.sort_unstable();
                nets.dedup();
                work += nets.iter().map(|&n| uses[n].len()).sum::<usize>();
                if work > 4_000_000 {
                    break 'sweep;
                }
                slots.swap(i, j);
                let delta = nets
                    .iter()
                    .map(|&n| span(n, &slots) - lengths[n])
                    .sum::<i64>();
                if delta < 0 {
                    improved = true;
                    for &n in &nets {
                        lengths[n] = span(n, &slots);
                    }
                } else {
                    slots.swap(i, j);
                }
            }
        }
        if !improved {
            break;
        }
    }
    l.pin_access.clear();
    let mut placed = std::mem::take(&mut l.instances)
        .into_iter()
        .map(Some)
        .collect::<Vec<_>>();
    for (i, &slot) in slots.iter().enumerate() {
        let mut cell = placed[slot].take().unwrap();
        let g = &c.instances[i];
        cell.name = g.name.clone();
        for (pin, net) in &g.pins {
            l.pin_access
                .push(PinAccess::new(t, g, pin, net, cell.x, cell.row));
        }
        l.instances.push(cell);
    }
    l.instances.extend(placed.into_iter().flatten());
}

type Track = BTreeMap<i64, i64>;

fn first_free(bank: &[Track], left: i64, right: i64, gap: i64) -> usize {
    bank.iter()
        .position(|track| {
            track
                .range(..right + gap)
                .next_back()
                .is_none_or(|(_, &end)| end + gap <= left)
        })
        .unwrap_or(bank.len())
}

impl Plan {
    fn allocate(
        t: &Tech,
        c: &Circuit,
        l: &Layout,
        method: &str,
        baseline: Option<i64>,
        before: Option<i64>,
        final_routes: bool,
    ) -> Result<Self> {
        let mut nets = BTreeMap::<_, Vec<_>>::new();
        for a in &l.pin_access {
            nets.entry(&a.net).or_default().push(a);
        }
        if nets.len() > 32_768 || nets.is_empty() {
            return Err("Invalid global routing demand".into());
        }
        let mut rows = vec![0; t.rows];
        for i in &l.instances {
            if i.role == "active" {
                rows[i.row] += i.width;
            }
        }
        let mut ordered: Vec<_> = nets.into_iter().collect();
        // Keep legalization, placement selection and refinement independent
        // of late hold edits. Only allocate ECO metal on the final pins.
        let pad = final_routes && !t.hold_wire_dbu.is_empty();
        if pad || t.register_panels || c.instances.len() > 5000 && t.panel_rows.is_some() {
            let ports: BTreeSet<_> = c.ports.iter().collect();
            ordered.sort_by_cached_key(|(name, pins)| {
                let start = pins.iter().map(|p| p.column).min().unwrap()
                    - if ports.contains(*name) {
                        3 * t.extension
                    } else {
                        t.extension
                    };
                if pad && t.hold_wire_dbu.contains_key(*name) {
                    let end = pins.iter().map(|p| p.column).max().unwrap() + t.extension;
                    t.padded(name, start, end).0
                } else {
                    start
                }
            });
        } else {
            ordered.sort_by_key(|(_, pins)| std::cmp::Reverse(pins.len()));
        }
        let mut tracks = panel::Tracks::default();
        let mut channels = BTreeMap::new();
        let mut upper = Vec::<Track>::new();
        let mut lower = Vec::<Track>::new();
        let mut events = BTreeMap::new();
        let gap = t.track.max(t.separation).max(t.extension * 4);
        for (net, pins) in ordered {
            let port = c.ports.contains(net);
            let left = pins.iter().map(|p| p.column).min().unwrap();
            let right = pins.iter().map(|p| p.column).max().unwrap();
            let e = t.extension;
            let left = if !port {
                left - e
            } else if t.local_ports {
                left - 3 * e
            } else {
                t.origin[0] + t.site
            };
            let right = (right + e).max(left + 2 * e);
            let (l, r) = if pad {
                t.padded(net, left, right)
            } else {
                (left, right)
            };
            if pad
                && t.hold_wire_dbu.contains_key(net)
                && (l < t.origin[0] || r > t.right() || l > left || r < right)
            {
                return Err(format!("Hold extension does not fit core for {net}"));
            }
            let (left, right) = (l, r);
            *events.entry(left).or_insert(0_i64) += 1;
            *events.entry(right + gap).or_insert(0_i64) -= 1;
            if t.panel_rows.is_some() {
                let y = tracks.assign(t, &pins, left, right, gap)?;
                channels.insert(net.clone(), y);
                continue;
            }
            let up = first_free(&upper, left, right, gap);
            let down = first_free(&lower, left, right, gap);
            let y1 = t.y(t.rows) + (up as i64 + 1) * t.track;
            let y2 = t.y(0) - (down as i64 + 1) * t.track;
            let cost = |y: i64| pins.iter().map(|a| (a.at[1] - y).abs()).sum::<i64>();
            let (bank, k, y) = if (cost(y1), up) <= (cost(y2), down) {
                (&mut upper, up, y1)
            } else {
                (&mut lower, down, y2)
            };
            if k == bank.len() {
                bank.push(Track::new());
            }
            bank[k].insert(left, right);
            channels.insert(net.clone(), y);
        }
        let mut peak = 0_i64;
        let mut demand = 0;
        let mut peak_x_dbu = 0;
        let mut demand_bins = [0; 16];
        let mut prev = 0;
        for (x, delta) in events {
            let bin = (((x - t.origin[0]) * 16 / (t.right() - t.origin[0])).clamp(0, 15)) as usize;
            for v in &mut demand_bins[prev..=bin] {
                *v = (*v).max(demand as usize);
            }
            prev = bin;
            demand += delta;
            if demand > peak {
                peak_x_dbu = x;
                peak = demand;
            }
        }
        let capacity = upper.len() + lower.len() + tracks.len();
        if let Some(limit) = t.channel_limit
            && capacity > limit
        {
            return Err(format!(
                "Global channel overflow: allocated {capacity}, peak demand {peak}, limit {limit}"
            ));
        }
        Ok(Self {
            algorithm: method.into(),
            congestion: congestion::enabled(t).then(|| congestion::metrics(t, c, l)),
            hpwl_dbu: hpwl(&l.pin_access),
            baseline_hpwl_dbu: baseline,
            row_active_width_dbu: rows,
            top_tracks: upper.len(),
            bottom_tracks: lower.len(),
            panel_tracks: t.panel_rows.map(|_| tracks.len()),
            peak_demand: peak as usize,
            peak_x_dbu,
            demand_bins,
            channel_limit: t.channel_limit,
            channel_margin: t.channel_margin,
            pre_refine_hpwl_dbu: before,
            capacity,
            overflow: (peak as usize).saturating_sub(capacity),
            gap_dbu: gap,
            channels,
        })
    }
    pub(super) fn bounds(&self, t: &Tech) -> (i64, i64) {
        let reserve = t.channel_margin.max(if t.boundary.is_some() {
            2 * t.height
        } else {
            0
        });
        (
            t.y(0) - (self.bottom_tracks as i64 * t.track).max(reserve),
            t.y(t.rows) + (self.top_tracks as i64 * t.track).max(reserve),
        )
    }
    pub(super) fn die(&self, t: &Tech) -> Bbox {
        let (lo, hi) = self.bounds(t);
        let gap = 3 * t.ring_gap;
        [t.origin[0] - gap, lo - gap, t.right() + gap, hi + gap]
    }
    pub(super) fn check(&self, t: &Tech, c: &Circuit, l: &Layout) -> Result<()> {
        if Self::allocate(
            t,
            c,
            l,
            &self.algorithm,
            self.baseline_hpwl_dbu,
            self.pre_refine_hpwl_dbu,
            true,
        )? != *self
        {
            return Err("Invalid global route or congestion data".into());
        }
        Ok(())
    }
}

pub(super) fn canonicalize(c: &Circuit, l: &mut Layout) {
    // Preserve the logical order of instances and pin bindings for checkpoints.
    let ordinal: BTreeMap<_, _> = c
        .instances
        .iter()
        .enumerate()
        .map(|(i, g)| (&g.name, i))
        .collect();
    l.instances.sort_by_key(|i| {
        if i.role == "active" {
            ordinal[&i.name]
        } else {
            usize::MAX
        }
    });
    l.pin_access.sort_by_key(|a| ordinal[&a.instance]);
}
