//! Exact next-state comparison using reduced ordered binary decision diagrams.
//! Variable 0 = reset, then Q from low to high. IDs 0/1 are constant leaves.
use super::{BTreeMap, Kind, Result};

type Node = (usize, usize, usize);
struct Bdd {
    nodes: Vec<Node>,
    unique: BTreeMap<Node, usize>,
    cache: BTreeMap<(Kind, usize, usize), usize>,
}

impl Bdd {
    fn branch(&mut self, var: usize, low: usize, high: usize) -> usize {
        if low == high {
            return low;
        }
        let key = (var, low, high);
        *self.unique.entry(key).or_insert_with(|| {
            self.nodes.push(key);
            self.nodes.len() - 1
        })
    }

    fn apply(&mut self, k: Kind, l: usize, r: usize) -> Result<usize> {
        if self.nodes.len().max(self.cache.len()) > 100_000 {
            return Err("Symbolic evaluation limit".into());
        }
        if l < 2 && r < 2 {
            return Ok(match k {
                Kind::Inv => 1 - l,
                Kind::And2 => l & r,
                Kind::Xor2 => l ^ r,
                Kind::Nand2 => 1 - (l & r),
                Kind::Dff => return Err("Unexpected register in logic cone".into()),
            });
        }
        if let Some(&id) = self.cache.get(&(k, l, r)) {
            return Ok(id);
        }
        let (u, a, b) = self.nodes[l];
        let (v, c, d) = self.nodes[r];
        let low = self.apply(k, if u <= v { a } else { l }, if v <= u { c } else { r })?;
        let high = self.apply(k, if u <= v { b } else { l }, if v <= u { d } else { r })?;
        let id = self.branch(u.min(v), low, high);
        self.cache.insert((k, l, r), id);
        Ok(id)
    }
}

pub(super) fn prove(
    n: usize,
    rst: usize,
    flops: &[(usize, usize, Option<usize>, usize)],
    gates: &[(Kind, usize, usize, usize)],
) -> Result<()> {
    let mut dd = Bdd {
        nodes: vec![(usize::MAX, 0, 0), (usize::MAX, 1, 1)],
        unique: BTreeMap::new(),
        cache: BTreeMap::new(),
    };
    let mut nets = vec![0; n];
    nets[rst] = dd.branch(0, 0, 1);
    for &(bit, q, qn, _) in flops {
        nets[q] = dd.branch(bit + 1, 0, 1);
        if let Some(y) = qn {
            nets[y] = dd.branch(bit + 1, 1, 0)
        }
    }
    for &(k, a, b, y) in gates {
        nets[y] = dd.apply(k, nets[a], nets[b])?;
    }
    // Bit i toggles iff all less significant bits are high. Any lower
    // zero selects Q_i. Reset forces zero independently of all bits.
    for &(bit, q, _, d) in flops {
        let mut root = dd.branch(bit + 1, 1, 0);
        for lower in (1..=bit).rev() {
            root = dd.branch(lower, nets[q], root)
        }
        if nets[d] != dd.branch(0, root, 0) {
            return Err(format!("Symbolic transition mismatch at bit {bit}."));
        }
    }
    Ok(())
}
