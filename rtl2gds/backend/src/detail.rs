//! Local improvement after legalization. All wirelengths use cell centers.
//! Use half-DBU precision even for libraries with an odd site pitch.
use crate::db::*;

fn net_cost(d: &Design, fp: &Floorplan, loc: &[Location], k: usize) -> i64 {
    let (mut xmin, mut ymin, mut xmax, mut ymax) = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
    let mut include = |x: Coord, y: Coord| {
        xmin = xmin.min(x);
        ymin = ymin.min(y);
        xmax = xmax.max(x);
        ymax = ymax.max(y);
    };
    if let Some((x, y)) = fp.ports[k] {
        include(2 * x, 2 * y);
    }
    for &(i, _) in &d.nets[k].pins {
        let (x, y) = loc[i].lower_left(d, fp);
        include(
            2 * x + d.cells[i].width_sites * d.lib.pitch,
            2 * y + d.lib.height,
        );
    }
    xmax - xmin + ymax - ymin
}

pub(crate) fn hpwl2(d: &Design, fp: &Floorplan, loc: &[Location]) -> i64 {
    (0..d.nets.len()).map(|k| net_cost(d, fp, loc, k)).sum()
}

/// Reverse adjacent pairs, preserving their joint span and the intervening gap.
/// Evaluate only nets incident on the pair and accept strict improvements.
pub(crate) fn improve(d: &Design, fp: &Floorplan, loc: &mut [Location]) -> usize {
    let mut incident = vec![Vec::new(); loc.len()];
    for (k, net) in d.nets.iter().enumerate() {
        for &(i, _) in &net.pins {
            incident[i].push(k);
        }
    }
    let mut order: Vec<_> = (0..loc.len()).collect();
    order.sort_unstable_by_key(|&i| (loc[i].row, loc[i].site));
    let mut swaps = 0;
    for _ in 0..4 {
        let prev = swaps;
        for j in 1..order.len() {
            let (a, b) = (order[j - 1], order[j]);
            let (old_a, old_b) = (loc[a], loc[b]);
            if old_a.row != old_b.row {
                continue;
            }
            let mut touched = incident[a].clone();
            touched.extend_from_slice(&incident[b]);
            touched.sort_unstable();
            touched.dedup();
            let score =
                |p: &[Location]| touched.iter().map(|&k| net_cost(d, fp, p, k)).sum::<i64>();
            let before = score(loc);
            loc[b].site = old_a.site;
            loc[a].site = old_b.site + d.cells[b].width_sites - d.cells[a].width_sites;
            if score(loc) < before {
                order.swap(j - 1, j);
                swaps += 1;
            } else {
                loc[a] = old_a;
                loc[b] = old_b;
            }
        }
        if swaps == prev {
            break;
        }
    }
    swaps
}
