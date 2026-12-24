use super::{Active, Plan, Result, Site, valid_name};
use std::collections::{BTreeMap, BTreeSet};

// Bound generated output and search effort independently of the JSON size.
const MAX_INSTANCES: usize = 100_000;
const MAX_FILL_SITES: usize = 1_000_000;
const MAX_PARTITIONS: usize = 2_000_000;

fn site(p: &Plan, name: String, master: &str, role: &'static str, x: i64) -> Result<Site> {
    let width = p.master_width(master)?;
    let start = p.origin[0];
    let end = start + p.width;
    if x < start || x >= end || width > end - x || (x - start) % p.site_width != 0 {
        return Err(format!(
            "Instance {name} is out of the row or between sites."
        ));
    }
    Ok(Site {
        name,
        master: master.to_owned(),
        role,
        x,
        width,
        y: p.origin[1],
        height: p.height,
        orient: p.orient.clone(),
    })
}

/// Fixed active cells also split the list of movable cells into ordered slices.
fn anchors(p: &Plan) -> Result<Vec<(Site, Option<usize>)>> {
    if p.cells.len() > MAX_INSTANCES {
        return Err("Too many active instances.".into());
    }
    let mut fixed = Vec::new();
    let mut left = p.origin[0];
    let mut right = left + p.width;
    if let Some(caps) = &p.endcaps {
        let first = site(p, "SF_END_L".into(), &caps.left, "endcap_left", left)?;
        left += first.width;
        let w = p.master_width(&caps.right)?;
        if w > right - left {
            return Err("Endcaps exceed the row width.".into());
        }
        right -= w;
        let last = site(p, "SF_END_R".into(), &caps.right, "endcap_right", right)?;
        fixed.extend([(first, None), (last, None)]);
    }
    if let Some(tap) = &p.tap {
        let w = p.master_width(&tap.master)?;
        if w > right - left
            || tap.pitch < w
            || tap.pitch % p.site_width != 0
            || tap.offset < left - p.origin[0]
            || tap.offset > right - p.origin[0] - w
            || tap.offset % p.site_width != 0
        {
            return Err(
                "Tap offset or pitch is off-site, overlapping or outside the usable row.".into(),
            );
        }
        let first = p.origin[0] + tap.offset;
        let count = 1 + (right - first - w) / tap.pitch;
        if count > MAX_INSTANCES as i64 {
            return Err("Too many periodic taps.".into());
        }
        for i in 0..count {
            // The count bound keeps the complete tap inside [left, right).
            let x = first + i * tap.pitch;
            fixed.push((site(p, format!("SF_TAP_{i}"), &tap.master, "tap", x)?, None));
        }
    }
    for (i, cell) in p.cells.iter().enumerate() {
        if !valid_name(&cell.name) || p.master_width(&cell.master)? > p.width {
            return Err(format!(
                "Invalid active name or oversize master at index {i}."
            ));
        }
        if let Some(x) = cell.x {
            fixed.push((
                site(p, cell.name.clone(), &cell.master, "active", x)?,
                Some(i),
            ));
        }
    }
    fixed.sort_unstable_by_key(|(cell, _)| cell.x);
    Ok(fixed)
}

/// Minimum-count exact unbounded tiling, with a wider first cell for ties.
/// A missing filler list deliberately leaves whitespace in baseline designs.
struct Fill<'a> {
    choice: Vec<Option<&'a str>>,
    unit: i64,
}

impl<'a> Fill<'a> {
    fn new(p: &'a Plan) -> Result<Self> {
        let unit = p.site_width;
        let Some(names) = &p.fillers else {
            return Ok(Self {
                choice: vec![],
                unit,
            });
        };
        if names.is_empty() || names.iter().collect::<BTreeSet<_>>().len() != names.len() {
            return Err(
                "Supply distinct filler masters, or omit fillers to keep whitespace.".into(),
            );
        }
        let sites = (p.width / unit) as usize;
        let mut widths = BTreeMap::new();
        for name in names {
            let width = p.master_width(name)?;
            if width <= p.width {
                widths
                    .entry((width / unit) as usize)
                    .or_insert(name.as_str());
            }
        }
        if sites > MAX_FILL_SITES || widths.len() > 64_000_000 / sites {
            return Err("Row exceeds exact filler search limits.".into());
        }
        let mut choice = vec![None; sites + 1];
        let mut cost = vec![usize::MAX; sites + 1];
        cost[0] = 0;
        for n in 1..=sites {
            for (&w, &name) in widths.range(..=n).rev() {
                let candidate = cost[n - w].saturating_add(1);
                if candidate < cost[n] {
                    cost[n] = candidate;
                    choice[n] = Some(name);
                }
            }
        }
        Ok(Self { choice, unit })
    }

    fn possible(&self, width: i64) -> bool {
        width == 0 || self.choice.is_empty() || self.choice[(width / self.unit) as usize].is_some()
    }

    /// First try ordinary left packing. A legal filler combination may require
    /// deferring an active cell to the far side of a tap. Only then search
    /// alternative partitions, keeping the original cell order throughout.
    fn split(&self, windows: &[[i64; 2]], widths: &[i64]) -> Result<Vec<usize>> {
        let mut ends = Vec::new();
        let mut next = 0;
        let mut first_gap = None;
        for &[a, b] in windows {
            let mut room = b - a;
            while next < widths.len() && widths[next] <= room {
                room -= widths[next];
                next += 1;
            }
            if !self.possible(room) {
                first_gap.get_or_insert([b - room, b]);
            }
            ends.push(next);
        }
        if next < widths.len() {
            return Err(
                "Active cells do not fit between fixed instances in the given order.".into(),
            );
        }
        let Some(gap) = first_gap else {
            return Ok(ends);
        };
        let impossible = || {
            format!("No exact filler tiling for the ordered row. First unfilled gap {gap:?} DBU.")
        };
        let mut states = vec![0usize];
        let mut history = Vec::new();
        let mut budget = MAX_PARTITIONS;
        for &[a, b] in windows {
            let mut prior = BTreeMap::new();
            for &start in states.iter().rev() {
                let mut room = b - a;
                let mut end = start;
                loop {
                    budget = budget
                        .checked_sub(1)
                        .ok_or("Row partition search limit exceeded.")?;
                    if self.possible(room) {
                        prior.entry(end).or_insert(start);
                    }
                    if end == widths.len() || widths[end] > room {
                        break;
                    }
                    room -= widths[end];
                    end += 1;
                }
            }
            if prior.is_empty() {
                return Err(impossible());
            }
            states = prior.keys().copied().collect();
            history.push(prior);
        }
        for (end, prior) in ends.iter_mut().zip(history).rev() {
            *end = next;
            next = *prior.get(&next).ok_or_else(impossible)?;
        }
        Ok(ends)
    }
}

struct Builder<'a> {
    plan: &'a Plan,
    fill: Fill<'a>,
    sites: Vec<Site>,
    gaps: Vec<[i64; 2]>,
    filler_id: usize,
}

impl Builder<'_> {
    fn add(&mut self, cell: Site) -> Result<()> {
        if self.sites.len() >= MAX_INSTANCES {
            return Err("Generated row exceeds 100000 instances.".into());
        }
        self.sites.push(cell);
        Ok(())
    }

    fn pack(&mut self, windows: &[[i64; 2]], cells: &[Active]) -> Result<()> {
        let widths: Vec<_> = cells
            .iter()
            .map(|cell| self.plan.masters[&cell.master])
            .collect();
        let ends = self.fill.split(windows, &widths)?;
        let mut first = 0;
        for (&[mut x, b], last) in windows.iter().zip(ends) {
            for i in &cells[first..last] {
                let placed = site(self.plan, i.name.clone(), &i.master, "active", x)?;
                x += placed.width;
                self.add(placed)?;
            }
            first = last;
            if x < b && self.fill.choice.is_empty() {
                self.gaps.push([x, b]);
                continue;
            }
            while x < b {
                let n = ((b - x) / self.fill.unit) as usize;
                let master = self.fill.choice[n].ok_or("Cannot tile remaining gap.")?;
                let name = format!("SF_FILL_{}", self.filler_id);
                self.filler_id += 1;
                let placed = site(self.plan, name, master, "filler", x)?;
                x += placed.width;
                self.add(placed)?;
            }
        }
        Ok(())
    }
}

pub(super) fn place(p: &Plan) -> Result<(Vec<Site>, Vec<[i64; 2]>)> {
    let fixed = anchors(p)?;
    let mut row = Builder {
        plan: p,
        fill: Fill::new(p)?,
        sites: vec![],
        gaps: vec![],
        filler_id: 0,
    };
    let mut start = 0;
    let mut cursor = p.origin[0];
    let mut windows = Vec::new();
    for (cell, index) in fixed {
        if cell.x < cursor {
            return Err(format!("Fixed placement overlaps at {}.", cell.name));
        }
        if cell.x > cursor {
            windows.push([cursor, cell.x]);
        }
        if let Some(i) = index {
            if i < start {
                return Err("Fixed placements contradict the active cell order.".into());
            }
            row.pack(&windows, &p.cells[start..i])?;
            windows.clear();
            start = i + 1;
        }
        cursor = cell.x + cell.width;
        row.add(cell)?;
    }
    let end = p.origin[0] + p.width;
    if cursor < end {
        windows.push([cursor, end]);
    }
    row.pack(&windows, &p.cells[start..])?;
    row.sites.sort_unstable_by_key(|cell| cell.x);
    let mut names = BTreeSet::new();
    for i in &row.sites {
        if !names.insert(&i.name) {
            return Err(format!(
                "Duplicate or generated instance name collision at {}.",
                i.name
            ));
        }
    }
    Ok((row.sites, row.gaps))
}
