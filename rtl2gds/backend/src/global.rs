//! Iterative net barycenters with area-weighted spreading.
//! Coordinates are fractional core positions until the final conversion to sites.
use crate::db::*;

pub(crate) type Target = (f64, f64);

fn ranks(d: &Design, values: &[Target], vertical: bool) -> Vec<f64> {
    let mut ids: Vec<_> = (0..values.len()).collect();
    let axis = |i: usize| if vertical { values[i].1 } else { values[i].0 };
    ids.sort_by(|&i, &j| axis(i).total_cmp(&axis(j)));
    let total = d.cells.iter().map(|c| c.width_sites).sum::<Coord>() as f64;
    let mut rank = vec![0.0; ids.len()];
    let mut offset = 0.0;
    for i in ids {
        let w = d.cells[i].width_sites as f64;
        rank[i] = (offset + 0.5 * w) / total;
        offset += w;
    }
    rank
}

pub(crate) fn place(d: &Design, fp: &Floorplan) -> Vec<Target> {
    let n = d.cells.len();
    let mut xy: Vec<_> = (0..n)
        .map(|i| {
            let u = (i as f64 + 0.5) / n as f64;
            (u, ((i as f64 + 0.5) * 0.618033988749895).fract())
        })
        .collect();
    let core_h = (fp.rows * d.lib.height) as f64;
    for _ in 0..32 {
        let mut attractions = vec![(0.0, 0.0, 0.0); n];
        for (net, port) in d.nets.iter().zip(&fp.ports) {
            let (mut x, mut y, mut count) = (0.0, 0.0, 0.0);
            if let Some((_, py)) = port {
                // Double the weight of fixed terminals to counter center collapse.
                x = if net.port == Some(Direction::Input) {
                    0.0
                } else {
                    2.0
                };
                y = 2.0 * ((py - fp.origin.1) as f64 / core_h).clamp(0.0, 1.0);
                count = 2.0;
            }
            for &(i, _) in &net.pins {
                x += xy[i].0;
                y += xy[i].1;
                count += 1.0;
            }
            for &(i, _) in &net.pins {
                attractions[i].0 += (x - xy[i].0) / (count - 1.0);
                attractions[i].1 += (y - xy[i].1) / (count - 1.0);
                attractions[i].2 += 1.0;
            }
        }
        for (p, (x, y, degree)) in xy.iter_mut().zip(attractions) {
            p.0 = p.0 * 0.4 + x / degree * 0.6;
            p.1 = p.1 * 0.4 + y / degree * 0.6;
        }
        let rx = ranks(d, &xy, false);
        let ry = ranks(d, &xy, true);
        for (i, p) in xy.iter_mut().enumerate() {
            p.0 = 0.65 * p.0 + 0.35 * rx[i];
            p.1 = 0.5 * p.1 + 0.5 * ry[i];
        }
    }
    for p in &mut xy {
        p.0 *= fp.cols as f64;
        p.1 *= fp.rows as f64;
    }
    xy
}
