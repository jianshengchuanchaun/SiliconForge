//! Grounded graph Laplacian in mA, ohm and mV. The return path is
//! solved in the same positive-drop convention as the supply path.
use super::Result;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Branch {
    pub(crate) a: usize,
    pub(crate) b: usize,
    pub(crate) resistance: f64,
}
pub(crate) struct Solved {
    pub(crate) drop_mv: Vec<f64>,
    pub(crate) source_ma: Vec<f64>,
    pub(crate) iterations: usize,
    pub(crate) relative_residual: f64,
    pub(crate) dissipation_uw: f64,
    pub(crate) balance_ma: f64,
}
fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
pub(crate) fn solve(load: &[f64], pads: &[usize], edges: &[Branch]) -> Result<Solved> {
    let n = load.len();
    if n == 0
        || pads.is_empty()
        || edges.is_empty()
        || load.iter().any(|&x| !x.is_finite() || x < 0.)
        || !dot(load, load).is_finite()
    {
        return Err("Invalid DC current or missing boundary condition".into());
    }
    let mut boundary = vec![false; n];
    for &k in pads {
        if k >= n || boundary[k] {
            return Err("Invalid or duplicate supply point".into());
        }
        boundary[k] = true;
    }
    // Topology is checked independently of currents, including unloaded islands.
    let mut adj = vec![vec![]; n];
    let mut diag = vec![0.; n];
    let mut conduct = Vec::with_capacity(edges.len());
    for &Branch {
        a,
        b,
        resistance: r,
    } in edges
    {
        if a >= n || b >= n || a == b || !r.is_finite() || r <= 0. {
            return Err("Invalid DC branch".into());
        }
        adj[a].push(b);
        adj[b].push(a);
        let g = 1. / r;
        diag[a] += g;
        diag[b] += g;
        if !boundary[a] && !boundary[b] {
            conduct.push((a, b, g))
        }
    }
    let mut linked = boundary.clone();
    let mut queue = VecDeque::from(pads.to_vec());
    while let Some(node) = queue.pop_front() {
        for &k in &adj[node] {
            if !linked[k] {
                linked[k] = true;
                queue.push_back(k)
            }
        }
    }
    if linked.contains(&false) || diag.iter().any(|x| !x.is_finite() || *x <= 0.) {
        return Err("Floating or isolated PDN node".into());
    }
    drop(adj);
    let multiply = |x: &[f64], y: &mut [f64]| {
        for (i, slot) in y.iter_mut().enumerate() {
            *slot = diag[i] * x[i];
        }
        for &(a, b, g) in &conduct {
            y[a] -= g * x[b];
            y[b] -= g * x[a];
        }
    };
    let mut x = vec![0.; n];
    let mut residual = load.to_vec();
    for &pad in pads {
        residual[pad] = 0.;
    }
    let norm = dot(&residual, &residual).sqrt();
    let mut search = vec![0.; n];
    let mut work = vec![0.; n];
    let mut last = 1.;
    let mut iterations = 0;
    let budget = 20_000.min(1_000_000_000 / (conduct.len() + n));
    while dot(&residual, &residual).sqrt() > norm * 1e-10 {
        if iterations >= budget {
            return Err("DC solver iteration limit exceeded".into());
        }
        for i in 0..n {
            work[i] = residual[i] / diag[i]
        }
        let rz = dot(&residual, &work);
        let beta = rz / last;
        for i in 0..n {
            search[i] = work[i] + beta * search[i]
        }
        multiply(&search, &mut work);
        let scale = rz / dot(&search, &work);
        if !scale.is_finite() || scale <= 0. {
            return Err("Unstable DC solve".into());
        }
        for i in 0..n {
            x[i] += scale * search[i];
            residual[i] -= scale * work[i];
        }
        last = rz;
        iterations += 1;
    }
    let mut kcl = load.to_vec();
    let mut heat = 0.;
    for &Branch {
        a,
        b,
        resistance: r,
    } in edges
    {
        let ma = (x[a] - x[b]) / r;
        kcl[a] -= ma;
        kcl[b] += ma;
        heat += ma * ma * r;
    }
    let source_ma = pads
        .iter()
        .map(|&i| std::mem::take(&mut kcl[i]))
        .collect::<Vec<f64>>();
    let total = load.iter().sum::<f64>();
    let balance = source_ma.iter().sum::<f64>() - total;
    let error = dot(&kcl, &kcl).sqrt() / norm.max(f64::MIN_POSITIVE);
    if !error.is_finite()
        || error > 1e-7
        || !heat.is_finite()
        || !balance.is_finite()
        || balance.abs() > total * 1e-7
        || x.iter().any(|v| !v.is_finite() || *v < -1e-8)
        || (heat - dot(load, &x)).abs() > 1e-7 * heat.max(1e-20)
    {
        return Err("DC convergence, KCL or energy check failed".into());
    }
    Ok(Solved {
        drop_mv: x,
        source_ma,
        iterations,
        relative_residual: error,
        dissipation_uw: heat,
        balance_ma: balance,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line(a: usize, b: usize, resistance: f64) -> Branch {
        Branch { a, b, resistance }
    }
    #[test]
    fn distributed_load_and_grounded_taps() {
        let r = solve(&[0., 1., 2.], &[0], &[line(0, 1, 2.), line(1, 2, 3.)]).unwrap();
        assert!((r.drop_mv[1] - 6.).abs() < 1e-10);
        assert!((r.drop_mv[2] - 12.).abs() < 1e-10);
        assert!((r.dissipation_uw - 30.).abs() < 1e-10);
        assert!((r.source_ma[0] - 3.).abs() < 1e-10);
    }
    #[test]
    fn two_supplies_and_mesh_split_current() {
        let r = solve(&[0., 2., 0.], &[0, 2], &[line(0, 1, 3.), line(1, 2, 1.)]).unwrap();
        assert!((r.drop_mv[1] - 1.5).abs() < 1e-12);
        assert!((r.source_ma[0] - 0.5).abs() < 1e-12);
        assert!((r.source_ma[1] - 1.5).abs() < 1e-12);
        let q = solve(
            &[0., 0., 0., 2.],
            &[0],
            &[
                line(0, 1, 1.),
                line(0, 2, 1.),
                line(2, 3, 1.),
                line(1, 3, 1.),
                line(1, 2, 3.),
            ],
        )
        .unwrap();
        assert!((q.drop_mv[3] - 2.).abs() < 1e-12);
    }
    #[test]
    fn refuses_even_unloaded_islands_bad_r_and_duplicate_pads() {
        assert!(solve(&[0., 0., 0.], &[0], &[line(0, 1, 1.)]).is_err());
        assert!(solve(&[0., 1.], &[0], &[line(0, 1, 0.)]).is_err());
        assert!(solve(&[0., 1.], &[0, 0], &[line(0, 1, 1.)]).is_err());
        assert!(solve(&[0., 1.], &[0], &[line(0, 1, f64::NAN)]).is_err());
        assert!(solve(&[0., -1.], &[0], &[line(0, 1, 1.)]).is_err());
    }
}
