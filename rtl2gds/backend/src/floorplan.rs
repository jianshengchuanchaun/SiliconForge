//! Rectangular core with alternating rows and signal pins on the die edges.
use crate::{db::*, Result};

const MAX_ROWS: Coord = 100_000;

fn ceil_div(n: Coord, d: Coord) -> Coord {
    (n - 1) / d + 1
}

pub(crate) fn build(d: &Design, options: Options) -> Result<Floorplan> {
    let lib = &d.lib;
    let used: Coord = d.cells.iter().map(|c| c.width_sites).sum();
    let widest = d
        .cells
        .iter()
        .map(|c| c.width_sites)
        .max()
        .ok_or("empty design")?;
    let (cols, rows) = match options.grid {
        Some((x, y)) => {
            let cols = Coord::try_from(x).map_err(|_| "invalid column count")?;
            let rows = Coord::try_from(y).map_err(|_| "invalid row count")?;
            if cols < widest {
                return Err(format!("widest cell needs {widest} sites, row has {cols}"));
            }
            if rows == 0 || cols > i32::MAX as Coord || rows > MAX_ROWS {
                return Err("invalid grid dimensions".into());
            }
            if used > cols * rows {
                return Err(format!(
                    "insufficient capacity: need {used} sites, have {}",
                    cols * rows
                ));
            }
            (cols, rows)
        }
        None => {
            if !(1..=100).contains(&options.utilization) {
                return Err("utilization must be 1..100".into());
            }
            let target = ceil_div(
                used.checked_mul(100).ok_or("area overflow")?,
                options.utilization.into(),
            );
            // Round only the row count first. Rounding the width and then
            // rounding the height up can waste most of a row on small blocks.
            let ideal_rows = ((target as f64 * lib.pitch as f64 / lib.height as f64)
                .sqrt()
                .round() as Coord)
                .max(1);
            let cols = ceil_div(target, ideal_rows).max(widest);
            // Allow a fragmented final row. The legalizer can always reuse this packing.
            let packed = best_fit(d, cols);
            (cols, ceil_div(target, cols).max(packed.len() as Coord))
        }
    };
    if rows > MAX_ROWS {
        return Err("floorplan exceeds 100000 rows".into());
    }
    let core_w = cols.checked_mul(lib.pitch).ok_or("width overflow")?;
    let core_h = rows * lib.height;
    if core_w > i32::MAX as Coord || core_h > i32::MAX as Coord {
        return Err("core exceeds DEF coordinate range".into());
    }
    let inputs = d
        .nets
        .iter()
        .filter(|n| n.port == Some(Direction::Input))
        .count() as Coord;
    let outputs = d
        .nets
        .iter()
        .filter(|n| n.port == Some(Direction::Output))
        .count() as Coord;
    let pin_span = (inputs.max(outputs) + 1) * 2 * lib.pin_width;
    let mx = ceil_div(lib.pin_width, lib.pitch).max(2) * lib.pitch;
    let my = ceil_div(((pin_span - core_h + 1) / 2).max(lib.height), lib.height) * lib.height;
    let die = (core_w + 2 * mx, core_h + 2 * my);
    if die.0 > i32::MAX as Coord || die.1 > i32::MAX as Coord {
        return Err("die exceeds DEF coordinate range".into());
    }
    let (mut left, mut right) = (0, 0);
    let ports = d
        .nets
        .iter()
        .map(|n| match n.port {
            None => None,
            Some(Direction::Input) => {
                left += 1;
                Some((lib.pin_width / 2, die.1 * left / (inputs + 1)))
            }
            Some(Direction::Output) => {
                right += 1;
                Some((
                    die.0 - lib.pin_width + lib.pin_width / 2,
                    die.1 * right / (outputs + 1),
                ))
            }
        })
        .collect();
    Ok(Floorplan {
        cols,
        rows,
        origin: (mx, my),
        die,
        ports,
    })
}

pub(crate) fn widest_first(d: &Design) -> Vec<usize> {
    let mut order: Vec<_> = (0..d.cells.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(d.cells[i].width_sites));
    order
}

/// Best fit decreasing. Stable tie breaking makes placement reproducible.
pub(crate) fn best_fit(d: &Design, cols: Coord) -> Vec<Vec<usize>> {
    use std::collections::BTreeSet;
    let mut space = BTreeSet::new();
    let mut rows: Vec<Vec<usize>> = vec![];
    for i in widest_first(d) {
        let w = d.cells[i].width_sites;
        let (remaining, r) = match space.range((w, 0)..).next().copied() {
            Some(pair) => {
                space.remove(&pair);
                pair
            }
            None => {
                rows.push(vec![]);
                (cols, rows.len() - 1)
            }
        };
        rows[r].push(i);
        if remaining > w {
            space.insert((remaining - w, r));
        }
    }
    rows
}
