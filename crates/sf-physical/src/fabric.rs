//! Fixed-height row placement with reserved escape columns. The local
//! technology adapter supplies pin access and rail/via recipes in DBU.
use super::{Bbox, Layer, Result, digest, json_input, load, valid_name};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sf_gds::{Assembly, Placed, StreamBox, StreamLabel};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tech {
    schema: String,
    dbu_per_micron: i64,
    grid: i64,
    site: i64,
    height: i64,
    rows: usize,
    origin: [i64; 2],
    row_sites: i64,
    margins: [i64; 2],
    clearance_sites: i64,
    cap: [String; 2],
    boundary: Option<Boundary>,
    tap: String,
    /// When configured, reserve aligned well-tap and power columns at this pitch.
    tap_pitch_sites: Option<i64>,
    /// Use local C2 port stubs and minimize aggregate vertical signal span.
    /// Disabled by default for byte-for-byte replay of edge-port projects.
    #[serde(default)]
    local_ports: bool,
    /// Contact high-fanout port trunks near the centre to reduce worst-case RC.
    #[serde(default)]
    center_ports: bool,
    /// Optimize connected cells and reuse C2 tracks where intervals are disjoint.
    #[serde(default)]
    global_route: bool,
    /// Restrict escape columns to the rows a signal spans.
    panel_rows: Option<usize>,
    #[serde(default)]
    panel_heights: Vec<usize>,
    /// Allocate comparable register banks to each physical panel.
    #[serde(default)]
    register_panels: bool,
    /// Reorder gate visits within their reserved panel to reduce long spans.
    /// Default zero preserves existing placements and checkpoints.
    #[serde(default)]
    timing_sweeps: usize,
    /// Spread register banks across this percentage of the available sites.
    /// Zero disables both site targets and buffered control reassignment.
    #[serde(default)]
    register_span_pct: u8,
    /// Rebalance across panel boundaries and choose trunk regions by
    /// median pin position. Zero keeps historical layouts reproducible.
    #[serde(default)]
    region_sweeps: usize,
    /// Apply the bounded timing weights during regional relaxation as
    /// well as the last horizontal ranking pass.
    #[serde(default)]
    weighted_regions: bool,
    /// Restrict regional attraction to selected timing nets. Horizontal
    /// timing sweeps still use all weights.
    #[serde(default)]
    region_nets: Vec<String>,
    /// Extra horizontal attraction for long, unbuffered data paths.
    /// Zero leaves the original per-net weights unchanged.
    #[serde(default)]
    stretch_weight: u8,
    /// Optional leaf-clock attraction in panel rank relaxation. A zero
    /// setting preserves the original routing and timing estimates.
    #[serde(default)]
    clock_weight: u8,
    /// Final-sweep pull on a net's driver. The output pin is explicit in
    /// drive_outputs. This does not change the RC model or timing limits.
    #[serde(
        default,
        deserialize_with = "crate::synthesis::electrical::read_net_weights"
    )]
    net_weights: BTreeMap<String, u8>,
    /// Final-sweep attraction of selected data sinks to their net centroid.
    #[serde(
        default,
        deserialize_with = "crate::synthesis::electrical::read_net_weights"
    )]
    sink_weights: BTreeMap<String, u8>,
    /// Bounded rounds of track-demand refinement on legalized panel slots.
    #[serde(default)]
    congestion_effort: u8,
    /// Soft horizontal span targets for data nets on measured short paths.
    #[serde(default, deserialize_with = "congestion::read_targets")]
    hold_min_span_dbu: BTreeMap<String, i64>,
    /// Signed horizontal trunk extension in DBU for internal data nets.
    /// The allocator reserves every drawn interval, including the added stub.
    #[serde(default, deserialize_with = "congestion::read_targets")]
    hold_wire_dbu: BTreeMap<String, i64>,
    #[serde(default)]
    refine_placement: bool,
    /// Minimum height on each side of the rows in DBU, including tracks.
    #[serde(default)]
    channel_margin: i64,
    /// Maximum combined occupied horizontal tracks. None permits expansion.
    channel_limit: Option<usize>,
    fillers: Vec<String>,
    masters: BTreeMap<String, Master>,
    #[serde(default)]
    drive_cells: crate::synthesis::electrical::Families,
    #[serde(default)]
    drive_outputs: crate::synthesis::electrical::Outputs,
    supply: [String; 2],
    bodies: BTreeMap<String, i64>,
    metals: [Layer; 4],
    vias: [Layer; 3],
    texts: [Layer; 2],
    cuts: [i64; 3],
    wire: [i64; 3],
    landing: i64,
    extension: i64,
    /// Optional minimum drawn area of each vertical escape on metals[2].
    /// Zero preserves the original route and all historical checkpoints.
    #[serde(default)]
    escape_min_area_dbu2: u64,
    track: i64,
    separation: i64,
    ring: i64,
    ring_gap: i64,
    stripe_offsets: [i64; 2],
    outline: Option<Layer>,
    #[serde(default)]
    density: Vec<Value>,
    library_sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Boundary {
    master: String,
    inset_sites: i64,
    corners: Option<[String; 2]>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Master {
    width: i64,
    #[serde(default)]
    pins: BTreeMap<String, Access>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Access {
    pin: [i64; 2],
    column: i64,
    level: u8,
}
#[derive(Deserialize)]
struct Circuit {
    top: String,
    ports: Vec<String>,
    instances: Vec<Gate>,
}
#[derive(Deserialize)]
struct Gate {
    #[serde(default)]
    kind: String,
    name: String,
    master: String,
    pins: BTreeMap<String, String>,
}
#[derive(Deserialize, Serialize)]
struct Instance {
    name: String,
    master: String,
    role: String,
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    orient: String,
    row: usize,
}
#[derive(Default, Deserialize)]
struct Layout {
    instances: Vec<Instance>,
    wires: Vec<Wire>,
    labels: Vec<Label>,
    pin_access: Vec<PinAccess>,
    global_route: Option<global::Plan>,
    #[serde(rename = "counts")]
    count: BTreeMap<String, usize>,
}

/// Absolute DBU access on the placed, oriented master and its escape track.
#[derive(Serialize, Deserialize, PartialEq)]
struct PinAccess {
    instance: String,
    pin: String,
    net: String,
    layer: Layer,
    at: [i64; 2],
    column: i64,
}

impl PinAccess {
    fn new(t: &Tech, gate: &Gate, pin: &str, net: &str, x: i64, row: usize) -> Self {
        let a = &t.masters[&gate.master].pins[pin];
        Self {
            instance: gate.name.clone(),
            pin: pin.into(),
            net: net.into(),
            layer: t.metals[usize::from(a.level - 1)],
            at: [x + a.pin[0], t.mirror(row, a.pin[1])],
            column: x + a.column,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Wire {
    layer: Layer,
    rect: Bbox,
    net: String,
    kind: String,
}
#[derive(Serialize, Deserialize)]
struct Label {
    layer: Layer,
    at: [i64; 2],
    text: String,
}

fn bounded(n: i64) -> bool {
    (1..=1_000_000).contains(&n)
}
fn even(n: i64) -> bool {
    bounded(n) && n % 2 == 0
}
impl Tech {
    fn validate(&self, c: &Circuit) -> Result<()> {
        let t = self;
        if self.schema != "siliconforge.fabric.v1"
            || !(0..=10_000_000).contains(&t.channel_margin)
            || t.channel_margin % t.grid.max(1) != 0
            || t.channel_limit.is_some_and(|v| !(1..=32_768).contains(&v))
            || (!t.global_route
                && (t.refine_placement || t.channel_margin != 0 || t.channel_limit.is_some()))
            || !bounded(t.grid)
            || !bounded(t.dbu_per_micron)
            || !even(t.height)
            || !bounded(t.site)
            || !(2..=1024).contains(&t.rows)
            || c.instances.len() < t.rows
            || c.instances.len() > 32_768
            || !bounded(t.row_sites)
            || t.row_sites > 50_000
            || t.site * t.row_sites > 500_000_000
            || t.origin.iter().any(|&v| !(0..=500_000_000).contains(&v))
            || t.margins
                .iter()
                .chain(&t.stripe_offsets)
                .any(|&v| !bounded(v))
            || !bounded(t.clearance_sites)
            || ![t.landing, t.ring, t.wire[0], t.wire[1], t.wire[2]]
                .iter()
                .chain(&t.cuts)
                .copied()
                .all(even)
            || ![t.extension, t.track, t.ring_gap, t.separation]
                .iter()
                .copied()
                .all(bounded)
            || !panel::valid(t)
            || t.timing_sweeps > 16
            || t.register_span_pct > 100
            || t.region_sweeps > 16
            || (t.weighted_regions
                && (t.region_sweeps == 0
                    || (t.net_weights.is_empty() && t.sink_weights.is_empty())))
            || t.region_nets.len() > 4096
            || (!t.region_nets.is_empty()
                && (!t.weighted_regions
                    || t.region_nets.iter().collect::<BTreeSet<_>>().len() != t.region_nets.len()
                    || t.region_nets.iter().any(|n| {
                        !t.net_weights.contains_key(n) && !t.sink_weights.contains_key(n)
                    })))
            || t.stretch_weight > 8
            || t.clock_weight > 32
            || t.congestion_effort > 4
            || (congestion::enabled(t) && t.panel_rows.is_none())
            || t.hold_wire_dbu.len() > 512
            || (!t.hold_wire_dbu.is_empty() && (!t.global_route || t.panel_rows.is_none()))
            || t.hold_wire_dbu
                .values()
                .any(|v| v.unsigned_abs() > 500_000_000 || *v == 0 || v % t.grid != 0)
            || t.hold_min_span_dbu.len() > 128
            || t.hold_min_span_dbu
                .values()
                .any(|v| !(1..=500_000_000).contains(v))
            || t.net_weights.len() > 4096
            || t.sink_weights.len() > 4096
            || (!t.sink_weights.is_empty() && t.timing_sweeps == 0)
            || t.sink_weights.values().any(|n| !(1..=32).contains(n))
            || (!t.net_weights.is_empty() && t.timing_sweeps == 0)
            || t.net_weights.values().any(|n| !(1..=32).contains(n))
            || ((t.stretch_weight > 0 || t.clock_weight > 0) && t.timing_sweeps == 0)
            || (t.region_sweeps > 0 && t.panel_rows.is_none())
            || (t.register_span_pct > 0 && !t.register_panels)
            || (t.timing_sweeps > 0 && t.panel_rows.is_none())
            || t.ring_gap <= t.ring
            || t.separation <= t.wire[1]
            || t.escape_min_area_dbu2 > i32::MAX as u64 * t.wire[1] as u64
            || t.track <= t.wire[2]
            || t.stripe_offsets[0].abs_diff(t.stripe_offsets[1]) <= t.ring as u64
            || t.outline
                .is_some_and(|layer| t.metals.contains(&layer) || t.vias.contains(&layer))
            || t.masters
                .values()
                .any(|m| !bounded(m.width) || m.width % t.site != 0)
            || t.metals
                .iter()
                .chain(&t.vias)
                .copied()
                .collect::<BTreeSet<_>>()
                .len()
                != 7
        {
            return Err("Invalid or excessive row, layer, site or routing dimensions".into());
        }
        for name in t.cap.iter().chain(&t.fillers).chain([&t.tap]) {
            if !t.masters.contains_key(name) {
                return Err(format!("Unknown auxiliary master {name}"));
            }
        }
        if t.fillers.is_empty()
            || t.fillers.len() > 64
            || t.bodies.len() > 16
            || t.density.len() > 256
            || t.supply
                .iter()
                .chain(t.bodies.keys())
                .collect::<BTreeSet<_>>()
                .len()
                != 2 + t.bodies.len()
            || t.bodies
                .values()
                .any(|&v| v < 0 || v > t.masters[&t.tap].width)
        {
            return Err(
                "Expected distinct supplies, defined body access points and fillers".into(),
            );
        }
        if t.register_panels
            && (t.panel_rows.is_none()
                || c.instances.iter().filter(|g| g.kind == "DFF").count() < panel::count(t))
        {
            return Err("Register grouping needs a flip-flop in every panel".into());
        }
        congestion::validate(t, c)?;
        t.tap_columns()?;
        let mut weighted = BTreeSet::new();
        for g in &c.instances {
            if (!t.net_weights.is_empty() || !t.sink_weights.is_empty())
                && let Some(net) = t
                    .drive_outputs
                    .pin_for(&g.kind)
                    .and_then(|pin| g.pins.get(pin))
                && (t.net_weights.contains_key(net) || t.sink_weights.contains_key(net))
                && !weighted.insert(net)
            {
                return Err("Weighted net has multiple drivers".into());
            }
            let m = t
                .masters
                .get(&g.master)
                .ok_or_else(|| format!("Missing master {}", g.master))?;
            if g.pins
                .values()
                .any(|net| t.supply.contains(net) || t.bodies.contains_key(net))
            {
                return Err("Signal and supply names must be distinct".into());
            }
            if m.pins.keys().ne(g.pins.keys())
                || g.pins.is_empty()
                || g.pins.len() > 32
                || !valid_name(&g.name)
            {
                return Err(format!("Pin mismatch for {}", g.name));
            }
            for a in m.pins.values() {
                if !(1..=2).contains(&a.level)
                    || (a.level == 2 && a.pin[0] != a.column)
                    || !(0..=m.width).contains(&a.pin[0])
                    || !(0..=t.height).contains(&a.pin[1])
                    || (t.panel_rows.is_some() && (a.pin[1] == 0 || a.pin[1] == t.height))
                    || !(-1_000_000..=1_000_000).contains(&a.column)
                {
                    return Err("Pin outside master or unsupported access layer".into());
                }
            }
        }
        if t.net_weights
            .keys()
            .chain(t.sink_weights.keys())
            .any(|k| !weighted.contains(k))
        {
            return Err("Weighted net needs a declared on-chip driver".into());
        }
        Ok(())
    }
    // Bounds from validation keep all intermediate values below 3e9 DBU
    // in signed 64-bit arithmetic. An extension may neither move a tap nor
    // cross the core edge. Prefer the requested end and spill at the other.
    fn padded(&self, net: &str, left: i64, right: i64) -> (i64, i64) {
        let Some(&v) = self.hold_wire_dbu.get(net) else {
            return (left, right);
        };
        let len = v.abs();
        let dx = (if v < 0 { len } else { 0 })
            .max(right + len - self.right())
            .min(left - self.origin[0]);
        (left - dx, right + len - dx)
    }
    fn y(&self, row: usize) -> i64 {
        self.origin[1] + row as i64 * self.height
    }
    fn right(&self) -> i64 {
        self.origin[0] + self.row_sites * self.site
    }
    fn mirror(&self, row: usize, dy: i64) -> i64 {
        self.y(row) + if row % 2 == 1 { self.height - dy } else { dy }
    }
    fn tap_columns(&self) -> Result<Vec<i64>> {
        let first = self.origin[0] + self.masters[&self.cap[0]].width;
        let mut taps = vec![first];
        let Some(sites) = self.tap_pitch_sites else {
            return Ok(taps);
        };
        let pitch = self.site.checked_mul(sites).ok_or("Invalid tap pitch")?;
        let tap_width = self.masters[&self.tap].width;
        let space = tap_width + (self.margins[0] + self.margins[1]) * self.site;
        if !bounded(sites)
            || pitch <= space
            || self.bodies.len() as i64 * self.track >= self.rows as i64 * self.height
        {
            return Err("Tap pitch has no space for cells or the body tracks".into());
        }
        let edge = self.right() - self.masters[&self.cap[1]].width;
        let mut next = first + pitch;
        while next + space <= edge {
            taps.push(next);
            if taps.len() * self.rows > 65_536 {
                return Err("Too many tap columns".into());
            }
            next += pitch;
        }
        if edge > next {
            return Err(
                "Residual tap interval is too short for a power column. Adjust row_sites or pitch."
                    .into(),
            );
        }
        Ok(taps)
    }

    fn stripes(&self, k: usize, taps: &[i64]) -> Vec<i64> {
        let inset = self.stripe_offsets[k];
        let mut columns = vec![self.origin[0] + inset, self.right() - inset];
        columns.extend(
            taps.iter()
                .skip(1)
                .map(|x| x - taps[0] + self.origin[0] + inset),
        );
        columns
    }
}

impl Layout {
    fn draw(&mut self, net: &str, kind: &str, layer: Layer, rect: Bbox) {
        self.wires.push(Wire {
            layer,
            rect,
            net: net.into(),
            kind: kind.into(),
        });
    }
    fn cut(&mut self, t: &Tech, net: &str, k: usize, x: i64, y: i64) {
        let w = t.cuts[k] / 2;
        self.draw(net, "via", t.vias[k], [x - w, y - w, x + w, y + w])
    }
    fn label(&mut self, layer: Layer, text: &str, x: i64, y: i64) {
        self.labels.push(Label {
            layer,
            at: [x, y],
            text: text.into(),
        })
    }
    fn put(
        &mut self,
        t: &Tech,
        row: usize,
        x: i64,
        master: &str,
        role: &str,
        id: Option<&str>,
    ) -> Result<i64> {
        let n = self.instances.len();
        if n >= 850_000 {
            return Err("Placement limit exceeded".into());
        }
        let width = t.masters[master].width;
        *self.count.entry(role.into()).or_default() += 1;
        self.instances.push(Instance {
            name: id
                .map(str::to_owned)
                .unwrap_or_else(|| format!("SF_{role}_{n}")),
            master: master.into(),
            role: role.into(),
            x,
            y: t.y(row),
            width,
            height: t.height,
            orient: if row % 2 == 1 { "FS" } else { "N" }.into(),
            row,
        });
        Ok(x + width)
    }
    fn gap(&mut self, t: &Tech, row: usize, mut x: i64, end: i64) -> Result<()> {
        if x > end || (end - x) % t.site != 0 {
            return Err("Insufficient sites or overlapping cells".into());
        }
        let n = ((end - x) / t.site) as usize;
        let mut best = vec![(usize::MAX, 0); n + 1];
        best[0] = (0, 0);
        for k in 1..=n {
            for (i, f) in t.fillers.iter().enumerate() {
                let w = (t.masters[f].width / t.site) as usize;
                if w <= k && best[k - w].0.saturating_add(1) < best[k].0 {
                    best[k] = (best[k - w].0 + 1, i)
                }
            }
        }
        if best[n].0 == usize::MAX {
            return Err(format!("Unfillable gap of {n} sites in row {row}"));
        }
        while x < end {
            let f = &t.fillers[best[((end - x) / t.site) as usize].1];
            x = self.put(t, row, x, f, "filler", None)?;
        }
        Ok(())
    }
    /// Split a free interval around interior tap columns. All intervening
    /// sites, including reserved power lanes, are covered by library fillers.
    fn fill_interval(
        &mut self,
        t: &Tech,
        row: usize,
        mut start: i64,
        end: i64,
        taps: &[i64],
    ) -> Result<()> {
        let mut i = taps.partition_point(|&x| x < start);
        while i < taps.len() && taps[i] < end {
            self.gap(t, row, start, taps[i])?;
            start = self.put(t, row, taps[i], &t.tap, "tap", None)?;
            i += 1;
        }
        self.gap(t, row, start, end)
    }
    fn place(&mut self, t: &Tech, c: &Circuit) -> Result<()> {
        if t.global_route {
            *self = global::optimize(t, c)?;
            return Ok(());
        }
        self.legalize(t, c, &(0..c.instances.len()).collect::<Vec<_>>(), false)
    }

    fn legalize(&mut self, t: &Tech, c: &Circuit, order: &[usize], balance: bool) -> Result<()> {
        let l = t.origin[0];
        let r = t.right();
        let mut cursors = Vec::new();
        let reserve = panel::Reservation::new(t, c, order);
        let mut columns = BTreeMap::<i64, u128>::new();
        let edge = r - t.masters[&t.cap[1]].width;
        let end = edge - t.margins[1] * t.site;
        let taps = t.tap_columns()?;
        let tap_width = t.masters[&t.tap].width;
        for row in 0..t.rows {
            let x = self.put(t, row, l, &t.cap[0], "left", None)?;
            let x = self.put(t, row, x, &t.tap, "tap", None)?;
            let left = x + t.margins[0] * t.site;
            if left >= end {
                return Err("Core too small for margins".into());
            }
            self.gap(t, row, x, left)?;
            cursors.push(left);
        }
        let single = t.fillers.iter().any(|f| t.masters[f].width == t.site);
        let mut occupied = cursors.clone();
        let mut load = vec![0_i64; t.rows];
        let mut frontier = vec![0_i64; t.rows];
        let mut sequence = order.to_vec();
        let mut targets = Vec::new();
        if t.panel_rows.is_some() {
            // Grow panels together in X. A late-arriving cross-panel branch must
            // not be forced past an entire panel of earlier local routes.
            let panels = panel::count(t);
            let mut rank = vec![0; order.len()];
            for (j, &i) in order.iter().enumerate() {
                if t.register_panels {
                    rank[i] = reserve.rank[i];
                    continue;
                }
                let local = (j * panels) % order.len();
                rank[i] = if order.len() <= 5000 && (j * panels / order.len()) % 2 == 1 {
                    order.len() - local
                } else {
                    local
                };
            }
            if t.timing_sweeps > 0 {
                reserve.relax(c, &mut rank, t.timing_sweeps);
            }
            if t.register_span_pct > 0 {
                // Align ranks at common site boundaries across the banks.
                // Use these positions as lower bounds so that tap clearances,
                // pin escape and all other legalization constraints still win.
                let span = t.row_sites * i64::from(t.register_span_pct) / 100;
                targets = rank
                    .iter()
                    .map(|&v| l + (span * v as i64 / rank.len() as i64) * t.site)
                    .collect();
            }
            sequence.sort_by_key(|&i| rank[i]);
        }
        for (step, &index) in sequence.iter().enumerate() {
            let g = &c.instances[index];
            let m = &t.masters[&g.master];
            let mut best = None;
            let lo = reserve.row(index);
            let masks: Vec<_> = g.pins.values().map(|id| reserve.mask(id, index)).collect();
            let mut candidates: Vec<_> = (lo..lo + reserve.rows).collect();
            if t.panel_rows.is_some() {
                candidates.sort_by_key(|&r| (load[r], cursors[r]));
                candidates.truncate(4);
            }
            for row in candidates {
                let cursor = cursors[row];
                let mut x = cursor.max(frontier[lo]);
                if let Some(&lower) = targets.get(index) {
                    x = x.max(lower);
                }
                while x + m.width <= end {
                    // Keep the same flanking margins around each inserted
                    // tap as around the left and right edge power straps.
                    let col = taps.partition_point(|&tap| tap <= x) - 1;
                    // A clearance jump can skip directly into the next
                    // reserved interval, without visiting its left edge.
                    let minimum = taps[col] + tap_width + t.margins[0] * t.site;
                    if x < minimum {
                        x = minimum;
                        continue;
                    }
                    let ahead = taps.get(col + 1).copied().unwrap_or(edge);
                    if x + m.width > ahead - t.margins[1] * t.site {
                        x = ahead + tap_width + t.margins[0] * t.site;
                        continue;
                    }
                    let free = m.pins.values().zip(&masks).all(|(a, &mask)| {
                        let col = x + a.column;
                        columns
                            .range((col - t.separation + 1)..(col + t.separation))
                            .all(|(_, bits)| bits & mask == 0)
                    });
                    if free
                        && (single
                            || (x - occupied[row].max(taps[col] + tap_width) != t.site
                                && end - x - m.width != t.site
                                && ahead - x - m.width != t.site))
                    {
                        let score = if balance { x + load[row] } else { x };
                        if best.is_none_or(|(cost, _, _)| score < cost) {
                            best = Some((score, x, row))
                        }
                        break;
                    }
                    x += t.site;
                }
            }
            let (_, x, row) = best.ok_or_else(|| {
                format!(
                    "No clear column for {} at cell {step}/{} row {lo}. Increase row_sites.",
                    g.name,
                    c.instances.len()
                )
            })?;
            load[row] += m.width;
            if t.panel_rows.is_some() {
                let aperture = if order.len() > 5000 { 48 } else { 12 };
                frontier[lo] = frontier[lo].max(x - aperture * t.site);
            }
            self.fill_interval(t, row, occupied[row], x, &taps)?;
            let next = self.put(t, row, x, &g.master, "active", Some(&g.name))?;
            occupied[row] = next;
            let skip = (t.clearance_sites * t.site).min(end - next);
            // Repack the whole gap at once to avoid artificial single-site spacers.
            cursors[row] = next + skip;
            for (pin, net) in &g.pins {
                let access = PinAccess::new(t, g, pin, net, x, row);
                let col = access.column;
                let mask = reserve.mask(net, index);
                if columns
                    .range((col - t.separation + 1)..(col + t.separation))
                    .any(|(_, bits)| bits & mask != 0)
                {
                    return Err(format!("Escape conflict within {}", g.master));
                }
                *columns.entry(col).or_default() |= mask;
                self.pin_access.push(access);
            }
        }
        for (row, &x) in occupied.iter().enumerate() {
            self.fill_interval(t, row, x, edge, &taps)?;
            self.put(t, row, edge, &t.cap[1], "right", None)?;
        }
        if let Some(b) = &t.boundary {
            if !t.rows.is_multiple_of(2)
                || !(0..t.row_sites / 2).contains(&b.inset_sites)
                || t.masters.get(&b.master).is_none_or(|m| m.width != t.site)
            {
                return Err(
                    "Expected an even number of rows and a single-site boundary master".into(),
                );
            }
            for side in [0, t.rows] {
                let idx = self.instances.len();
                if let Some(names) = &b.corners {
                    for (id, name) in names.iter().enumerate() {
                        let w = b.inset_sites * t.site;
                        if t.masters.get(name).is_none_or(|v| v.width != w) {
                            return Err("Boundary corner width mismatch".into());
                        }
                        self.put(
                            t,
                            side,
                            if id == 0 { l } else { r - w },
                            name,
                            "corner",
                            None,
                        )?;
                    }
                }
                for j in b.inset_sites..t.row_sites - b.inset_sites {
                    self.put(t, side, l + j * t.site, &b.master, "boundary", None)?;
                }
                if side == 0 {
                    for cell in &mut self.instances[idx..] {
                        cell.y -= t.height;
                        cell.orient = "FS".into();
                    }
                }
            }
        }
        Ok(())
    }

    /// Re-derive each ECO span from the placed access columns and the
    /// independently checked routing guide before emitting a GDS.
    fn check_hold_wires(&self, t: &Tech) -> Result<()> {
        if t.hold_wire_dbu.is_empty() {
            return Ok(());
        }
        let plan = self
            .global_route
            .as_ref()
            .ok_or("Missing hold route guide")?;
        let mut spans = BTreeMap::new();
        for pin in &self.pin_access {
            if t.hold_wire_dbu.contains_key(&pin.net) {
                let (l, r) = spans
                    .entry(pin.net.as_str())
                    .or_insert((pin.column, pin.column));
                *l = (*l).min(pin.column);
                *r = (*r).max(pin.column);
            }
        }
        if spans.len() != t.hold_wire_dbu.len() {
            return Err("Unbound hold route".into());
        }
        let half = t.wire[2] / 2;
        for w in &self.wires {
            if w.kind != "trunk" || !t.hold_wire_dbu.contains_key(&w.net) {
                continue;
            }
            let (l, r) = spans.remove(w.net.as_str()).ok_or("Duplicate hold trunk")?;
            let (x, z) = t.padded(&w.net, l - t.extension, r + t.extension);
            let y = *plan.channels.get(&w.net).ok_or("Missing hold channel")?;
            if w.layer != t.metals[3] || w.rect != [x, y - half, z, y + half] {
                return Err("Hold trunk differs from the requested geometry".into());
            }
        }
        if !spans.is_empty() {
            return Err("Missing hold wire geometry".into());
        }
        Ok(())
    }

    fn route(&mut self, t: &Tech, c: &Circuit) -> Result<(i64, i64)> {
        let mut nets = BTreeMap::<String, Vec<(i64, i64)>>::new();
        let pins = std::mem::take(&mut self.pin_access);
        for pin in &pins {
            let net = pin.net.as_str();
            let [px, py] = pin.at;
            let col = pin.column;
            if pin.layer == t.metals[0] {
                self.cut(t, net, 0, px, py);
                let start = (px + col - t.landing).div_euclid(2);
                let half = t.wire[0] / 2;
                if (px - col).abs() + t.cuts[0].max(t.cuts[1]) > t.landing {
                    return Err("Access pad too short".into());
                }
                self.draw(
                    net,
                    "access",
                    t.metals[1],
                    [start, py - half, start + t.landing, py + half],
                );
            }
            self.cut(t, net, 1, col, py);
            nets.entry(net.to_owned()).or_default().push((col, py));
        }
        self.pin_access = pins;
        let taps = t.tap_columns()?;
        for (n, (body, &offset)) in t.bodies.iter().enumerate() {
            let h = t.wire[1] / 2;
            let track = t.y(0) + (n as i64 + 1) * t.track;
            for (i, &tap) in taps.iter().enumerate() {
                let x = tap + offset;
                self.draw(
                    body,
                    "body",
                    t.metals[2],
                    [x - h, t.y(0), x + h, t.y(t.rows)],
                );
                if i == 0 {
                    self.label(t.texts[0], body, x, t.y(0) + t.height / 2);
                }
                for row in 0..t.rows {
                    self.cut(t, body, 1, x, t.y(row) + t.height / 2);
                }
                if taps.len() > 1 {
                    self.cut(t, body, 2, x, track);
                }
            }
            if taps.len() > 1 {
                let b = t.wire[2] / 2;
                self.draw(
                    body,
                    "body",
                    t.metals[3],
                    [
                        taps[0] + offset - t.extension,
                        track - b,
                        taps[taps.len() - 1] + offset + t.extension,
                        track + b,
                    ],
                );
            }
        }

        if nets.len() > 32_768 || c.ports.iter().any(|p| !nets.contains_key(p)) {
            return Err("Unknown port or too many signal nets".into());
        }
        let mut low = t.y(0);
        let mut high = t.y(t.rows);
        let h = t.wire[1] / 2;
        let b = t.wire[2] / 2;
        let mut ordered: Vec<_> = nets.iter().collect();
        if t.local_ports {
            // Allocate the nearest tracks first to high fanout nets. Sorting
            // is stable, so ties preserve the original name order.
            ordered.sort_by_key(|(_, p)| std::cmp::Reverse(p.len()));
        }
        let mut top_left = nets.len().div_ceil(2);
        let mut bottom_left = nets.len() / 2;
        for (id, (net, points)) in ordered.into_iter().enumerate() {
            let port = c.ports.contains(net);
            if points.len() < 2 && !port {
                return Err(format!("Dangling signal {net}"));
            }
            let above = if t.local_ports {
                // Both lanes are outside the core, so a sum of distances
                // gives the exact added vertical span for this net.
                let span = |y: i64| points.iter().map(|(_, p)| (p - y).abs()).sum::<i64>();
                bottom_left == 0 || (top_left > 0 && span(high + t.track) <= span(low - t.track))
            } else {
                id % 2 == 0
            };
            let channel = if let Some(plan) = &self.global_route {
                *plan.channels.get(net).ok_or("Missing global guide")?
            } else if above {
                top_left -= 1;
                high += t.track;
                high
            } else {
                bottom_left -= 1;
                low -= t.track;
                low
            };
            let left = points.iter().map(|p| p.0).min().unwrap();
            let right = points.iter().map(|p| p.0).max().unwrap();
            let e = t.extension;
            let start = if !port {
                left - e
            } else if t.local_ports {
                left - 3 * e
            } else {
                t.origin[0] + t.site
            };
            let (start, end) = t.padded(net, start, (right + e).max(start + 2 * e));
            self.draw(
                net,
                "trunk",
                t.metals[3],
                [start, channel - b, end, channel + b],
            );
            if port {
                let access = if t.center_ports && t.local_ports && points.len() > 1 {
                    left + (right - left) / (2 * t.grid) * t.grid
                } else {
                    start + e
                };
                self.label(t.texts[1], net, access, channel)
            }
            for &(col, y) in points {
                self.draw(
                    net,
                    "escape",
                    t.metals[2],
                    [col - h, y.min(channel) - e, col + h, y.max(channel) + e],
                );
                self.cut(t, net, 2, col, channel);
            }
        }
        Ok(self
            .global_route
            .as_ref()
            .map_or((low, high), |p| p.bounds(t)))
    }
    fn power(&mut self, t: &Tech, low: i64, high: i64) -> Result<()> {
        let taps = t.tap_columns()?;
        let w = t.ring / 2;
        for (k, net) in t.supply.iter().enumerate() {
            let d = (2 - k as i64) * t.ring_gap;
            let left = t.origin[0] - d;
            let right = t.right() + d;
            let bottom = low - d;
            let top = high + d;
            for y in [bottom, top] {
                self.draw(
                    net,
                    "ring",
                    t.metals[3],
                    [left - w, y - w, right + w, y + w],
                );
                for x in [left, right] {
                    self.cut(t, net, 2, x, y)
                }
            }
            for x in [left, right] {
                self.draw(
                    net,
                    "ring",
                    t.metals[2],
                    [x - w, bottom - w, x + w, top + w],
                )
            }
            for x in t.stripes(k, &taps) {
                self.draw(
                    net,
                    "stripe",
                    t.metals[2],
                    [x - w, bottom - w, x + w, top + w],
                );
                for y in [bottom, top] {
                    self.cut(t, net, 2, x, y)
                }
                let mut rail_y: Vec<_> = (k..=t.rows).step_by(2).map(|i| t.y(i)).collect();
                if k == 1 && t.boundary.as_ref().is_some_and(|b| b.corners.is_some()) {
                    rail_y.extend([t.y(0) - t.height, t.y(t.rows) + t.height]);
                }
                for y in rail_y {
                    let h = t.wire[0] / 2;
                    let a = t.landing / 2;
                    self.draw(
                        net,
                        "rail_access",
                        t.metals[1],
                        [x - a, y - h, x + a, y + h],
                    );
                    self.cut(t, net, 0, x, y);
                    self.cut(t, net, 1, x, y);
                }
            }
            self.label(t.texts[1], net, left + t.ring_gap, top);
        }
        Ok(())
    }
    fn finish_route(&mut self, t: &Tech, die: Bbox) -> Result<()> {
        let minimum = t.escape_min_area_dbu2.div_ceil(t.wire[1] as u64);
        let mut groups: BTreeMap<Layer, Vec<(&Wire, bool)>> = BTreeMap::new();
        for w in &mut self.wires {
            let mut extended = false;
            if minimum > 0 && w.kind == "escape" && w.layer == t.metals[2] {
                let short = minimum.saturating_sub(w.rect[3].abs_diff(w.rect[1]));
                if short != 0 {
                    // Leave both vias and the trunk location unchanged. Round
                    // each end outward by the same integral number of grids.
                    let steps = short.div_ceil(2 * t.grid as u64);
                    let pad = steps as i64 * t.grid;
                    if w.rect[1] - pad < die[1] || w.rect[3] + pad > die[3] {
                        return Err(format!(
                            "Minimum area would extend {} outside the die",
                            w.net
                        ));
                    }
                    w.rect[1] -= pad;
                    w.rect[3] += pad;
                    extended = true;
                }
            }
            if w.rect.iter().any(|v| *v % t.grid != 0) {
                return Err(format!("Off-grid geometry {}", w.net));
            }
            groups.entry(w.layer).or_default().push((w, extended));
        }
        for group in groups.values_mut() {
            // Escape column separation is a centre pitch. Use the equivalent
            // edge gap at newly extended ends, including across panel seams.
            let gap = if group.iter().any(|(_, grew)| *grew) {
                t.separation - t.wire[1]
            } else {
                0
            };
            group.sort_by_key(|(w, _)| w.rect[0]);
            for (i, &(a, grew_a)) in group.iter().enumerate() {
                for &(b, grew_b) in &group[i + 1..] {
                    let dx = b.rect[0] - a.rect[2];
                    if dx > gap {
                        break;
                    }
                    if a.net == b.net {
                        continue;
                    }
                    let dy = (b.rect[1] - a.rect[3]).max(a.rect[1] - b.rect[3]);
                    if dx <= 0 && dy <= 0 {
                        return Err(format!(
                            "Collision between {} and {} on {:?}",
                            a.net, b.net, a.layer
                        ));
                    }
                    if (grew_a || grew_b) && dx < gap && dy < gap {
                        return Err(format!(
                            "Minimum-area escape spacing conflict between {} and {}",
                            a.net, b.net
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    schema: String,
    rtl: String,
    map: String,
    tech: String,
    library: String,
    sha256: BTreeMap<String, String>,
    #[serde(default, rename = "timing")]
    _timing: Option<Value>,
    #[serde(default)]
    cts_fanout: Option<usize>,
    #[serde(default)]
    signal_fanout: Option<usize>,
    #[serde(default)]
    repeater_master: Option<String>,
    #[serde(default)]
    source_repeaters: bool,
    #[serde(default)]
    repeat_nets: Vec<String>,
    #[serde(default)]
    electrical_eco: Option<crate::synthesis::electrical::Plan>,
    #[serde(default)]
    hold_pairs: BTreeMap<String, usize>,
}

fn save(path: &Path, data: &[u8]) -> Result<()> {
    File::create_new(path)
        .and_then(|mut f| f.write_all(data).and_then(|_| f.sync_all()))
        .map_err(|e| e.to_string())
}
fn child(root: &Path, name: &str) -> Result<PathBuf> {
    let full = root.join(name);
    let actual = full.canonicalize().map_err(|e| e.to_string())?;
    if full.is_symlink()
        || !actual.starts_with(root)
        || !actual.is_file()
        || Path::new(name).is_absolute()
    {
        return Err("Expected a relative, local input file".into());
    }
    Ok(actual)
}

mod congestion;
mod global;
mod panel;
mod stages;
pub use stages::{compile, compile_pinned, estimate_panel_heights, stage};
#[cfg(test)]
mod tests;
