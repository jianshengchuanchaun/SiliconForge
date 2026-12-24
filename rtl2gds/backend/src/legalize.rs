//! Capacity-constrained row assignment followed by integer site legalization.
use crate::{
    db::*,
    floorplan::{best_fit, widest_first},
    global::Target,
    Result,
};

fn assign(d: &Design, fp: &Floorplan, target: &[Target]) -> Result<Vec<Vec<usize>>> {
    let mut rows = vec![vec![]; fp.rows as usize];
    let mut free = vec![fp.cols; rows.len()];
    for i in widest_first(d) {
        let w = d.cells[i].width_sites;
        let y = target[i].1;
        let preferred = (y.floor() as usize).min(rows.len() - 1);
        // Search in increasing distance from the target row center.
        let above_first = y - preferred as f64 >= 0.5;
        let mut found = None;
        for delta in 0..rows.len() {
            let lo = preferred.checked_sub(delta);
            let hi = Some(preferred + delta);
            let candidates = if above_first { [hi, lo] } else { [lo, hi] };
            found = candidates
                .into_iter()
                .flatten()
                .find(|&r| r < rows.len() && free[r] >= w);
            if found.is_some() {
                break;
            }
        }
        if let Some(r) = found {
            free[r] -= w;
            rows[r].push(i);
        } else {
            let mut packed = best_fit(d, fp.cols);
            if packed.len() > rows.len() {
                return Err(format!("cannot pack cell widths into {} rows of {} sites using best fit, enlarge the grid",fp.rows,fp.cols));
            }
            let avg =
                |row: &[usize]| row.iter().map(|&id| target[id].1).sum::<f64>() / row.len() as f64;
            packed.sort_by(|a, b| avg(a).total_cmp(&avg(b)));
            packed.resize(rows.len(), vec![]);
            return Ok(packed);
        }
    }
    Ok(rows)
}

#[derive(Clone, Copy)]
struct Block {
    begin: usize,
    count: usize,
    sum: f64,
}

impl Block {
    fn mean(self) -> f64 {
        self.sum / self.count as f64
    }
}

// Subtract the total width of preceding cells. The legal x offsets are then
// nondecreasing. Pool adjacent violators, clip to row slack, and round to sites.
fn align_row(
    d: &Design,
    cols: Coord,
    row: &mut [usize],
    target: &[Target],
    r: usize,
    loc: &mut [Location],
) {
    row.sort_by(|&a, &b| target[a].0.total_cmp(&target[b].0));
    let mut blocks: Vec<Block> = Vec::new();
    let mut used = 0;
    for (j, &i) in row.iter().enumerate() {
        let w = d.cells[i].width_sites;
        let mut b = Block {
            begin: j,
            count: 1,
            sum: target[i].0 - 0.5 * w as f64 - used as f64,
        };
        while let Some(&prev) = blocks.last() {
            if prev.mean() <= b.mean() {
                break;
            }
            blocks.pop();
            b.begin = prev.begin;
            b.count += prev.count;
            b.sum += prev.sum;
        }
        blocks.push(b);
        used += w;
    }
    let mut prefix = 0;
    for b in blocks {
        let x = (b.mean().round() as Coord).clamp(0, cols - used);
        for &i in &row[b.begin..b.begin + b.count] {
            loc[i] = Location {
                site: prefix + x,
                row: r as Coord,
            };
            prefix += d.cells[i].width_sites;
        }
    }
}

pub(crate) fn place(d: &Design, fp: &Floorplan, target: &[Target]) -> Result<Vec<Location>> {
    let mut rows = assign(d, fp, target)?;
    let mut loc = vec![Location { row: 0, site: 0 }; d.cells.len()];
    for (r, row) in rows.iter_mut().enumerate() {
        align_row(d, fp.cols, row, target, r, &mut loc);
    }
    Ok(loc)
}

/// All coordinates are integer site and row indices by construction.
/// Recheck actual extents independently of the row assignment data.
pub fn check(d: &Design, fp: &Floorplan, loc: &[Location]) -> Result<()> {
    if loc.len() != d.cells.len() {
        return Err("placement count mismatch".into());
    }
    let mut order = Vec::with_capacity(loc.len());
    for (i, (cell, p)) in d.cells.iter().zip(loc).enumerate() {
        if p.row < 0 || p.row >= fp.rows || p.site < 0 || p.site > fp.cols - cell.width_sites {
            return Err(format!("{} outside core", cell.name));
        }
        order.push((p.row, p.site, i));
    }
    order.sort_unstable();
    for pair in order.windows(2) {
        let (r, x, i) = pair[0];
        let (next_r, next_x, j) = pair[1];
        if r == next_r && x + d.cells[i].width_sites > next_x {
            return Err(format!(
                "overlap between {} and {}",
                d.cells[i].name, d.cells[j].name
            ));
        }
    }
    Ok(())
}
