//! Read-only comparison of the routed objects in two checked, timed revisions.
//! IDs are scoped by revision. This is a multiset comparison, not polygon XOR.
use serde_json::{Value, json};
use sf_db::Result;
use std::{cmp::Ordering, collections::BTreeMap, path::Path};

mod load;
#[cfg(test)]
mod tests;

pub type Bounds = [i32; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Wire,
    Trunk,
    Via,
    Cell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Mark {
    pub kind: Kind,
    /// None for an instance footprint, which has no single drawing layer.
    pub layer: Option<[u16; 2]>,
    pub rect: Bounds,
}

#[derive(Debug)]
pub struct Change {
    /// sf-db instance or network identity; auxiliary occupancy uses site:x,y.
    pub id: String,
    pub removed: Vec<Mark>,
    pub added: Vec<Mark>,
    pub common: Vec<Mark>,
    pub placement: Option<String>,
    /// Both placements are active cells and their master names differ.
    pub active_swap: bool,
    /// Change of the long side of routed trunks, not total wire length.
    pub trunk_delta_dbu: i64,
}

#[derive(Debug)]
pub struct Design {
    pub head: String,
    pub checked_sha256: String,
    pub layout_sha256: String,
    pub die: Bounds,
    pub instances: usize,
    pub routes: usize,
    pub active_area_dbu2: u64,
}

impl Design {
    pub fn area_dbu2(&self) -> u64 {
        let [l, b, r, t] = self.die;
        u64::from(r.abs_diff(l)) * u64::from(t.abs_diff(b))
    }
}

#[derive(Debug)]
pub struct Diff {
    pub top: String,
    pub dbu_per_micron: u32,
    pub base: Design,
    pub candidate: Design,
    pub changes: Vec<Change>,
    pub changed_nets: usize,
    pub changed_active: usize,
    pub active_swaps: usize,
    /// Background reference for rendering the comparison, excluding fill cells.
    pub active_sites: Vec<Bounds>,
    pub candidate_active_sites: Vec<Bounds>,
    /// Counts of added and removed objects include vias and placement edits.
    pub added: usize,
    pub removed: usize,
}

impl Diff {
    /// Percent growth of the die outline; placement density is a separate metric.
    pub fn die_growth_pct(&self) -> f64 {
        (self.candidate.area_dbu2() as f64 / self.base.area_dbu2() as f64 - 1.) * 100.
    }
    pub fn active_growth_pct(&self) -> Option<f64> {
        (self.base.active_area_dbu2 > 0).then(|| {
            (self.candidate.active_area_dbu2 as f64 / self.base.active_area_dbu2 as f64 - 1.) * 100.
        })
    }
    pub fn summary(&self) -> Value {
        let detail = |s: &Design| {
            json!({
                "head":s.head, "checked_sha256":s.checked_sha256,
                "layout_sha256":s.layout_sha256, "die":s.die, "instances":s.instances,
                "route_objects":s.routes, "die_area_dbu2":s.area_dbu2(), "active_area_dbu2":s.active_area_dbu2
            })
        };
        let counts = |kind| {
            let count = |items: &[Mark]| items.iter().filter(|m| m.kind == kind).count();
            let added: usize = self.changes.iter().map(|d| count(&d.added)).sum();
            let removed: usize = self.changes.iter().map(|d| count(&d.removed)).sum();
            json!({"added":added,"removed":removed})
        };
        let examples: Vec<_> = self
            .changes
            .iter()
            .take(32)
            .map(|d| {
                json!({"id":d.id,"removed":d.removed.len(),"added":d.added.len(),
                    "trunk_delta_dbu":d.trunk_delta_dbu,"placement":d.placement,"active_swap":d.active_swap})
            })
            .collect();
        json!({
            "schema":"siliconforge.layout-diff.v1","top":self.top,"dbu_per_micron":self.dbu_per_micron,
            "base":detail(&self.base),"candidate":detail(&self.candidate),
            "active_master_changes":self.active_swaps,"active_growth_pct":self.active_growth_pct(),
            "die_growth_pct":self.die_growth_pct(),
            "changed_nets":self.changed_nets,"changed_active_instances":self.changed_active,
            "changed_auxiliary_sites":self.changes.len()-self.changed_nets-self.changed_active,
            "changed_placements":self.changes.len()-self.changed_nets,
            "added":self.added,"removed":self.removed,"via":counts(Kind::Via),"instance":counts(Kind::Cell),
            "trunk":counts(Kind::Trunk), "other_wire":counts(Kind::Wire), "examples":examples,
            "scope":"top-level route rectangles by network, active cells by name, physical-only cells by site; checked against filled GDS",
            "excluded":["cell interiors","density fill overlay","labels","polygon XOR","logical equivalence"],
            "signoff":false,"release_allowed":false
        })
    }
}

/// Compare actual r6/input.gds files with the corresponding stored placements
/// and routes. Pass each r6 manifest digest and its *checked* GDS digest.
/// Work scales with the entire design; run on a worker thread.
pub fn compare(
    base: &Path,
    base_head: &str,
    base_gds: &str,
    candidate: &Path,
    new_head: &str,
    new_gds: &str,
) -> Result<Diff> {
    let first = load::load(base, base_head, base_gds)?;
    let second = load::load(candidate, new_head, new_gds)?;
    let diff = calculate(first, second)?;
    crate::trace::binding::manifests(base, base_head)?;
    crate::trace::binding::manifests(candidate, new_head)?;
    Ok(diff)
}

#[derive(Debug, PartialEq, Eq)]
struct Placement {
    master: String,
    role: String,
    fs: bool,
    rect: Bounds,
}

impl Placement {
    fn mark(&self) -> Mark {
        Mark {
            kind: Kind::Cell,
            layer: None,
            rect: self.rect,
        }
    }
    fn description(&self) -> String {
        let [x, y, ..] = self.rect;
        let orient = if self.fs { "FS" } else { "N" };
        format!("{} {orient} ({x}, {y})", self.master)
    }
}

struct Snapshot {
    design: Design,
    top: String,
    rtl_sha256: String,
    dbu: u32,
    nets: BTreeMap<String, Vec<Mark>>,
    cells: BTreeMap<String, Placement>,
}

fn route_change(net: String, mut before: Vec<Mark>, mut after: Vec<Mark>) -> Option<Change> {
    before.sort_unstable();
    after.sort_unstable();
    if before == after {
        return None;
    }
    let mut change = Change {
        id: format!("net:{net}"),
        common: vec![],
        added: vec![],
        removed: vec![],
        placement: None,
        active_swap: false,
        trunk_delta_dbu: 0,
    };
    let (mut old, mut new) = (before.into_iter().peekable(), after.into_iter().peekable());
    while let (Some(x), Some(y)) = (old.peek(), new.peek()) {
        match x.cmp(y) {
            Ordering::Less => change.removed.extend(old.next()),
            Ordering::Greater => change.added.extend(new.next()),
            Ordering::Equal => {
                change.common.extend(old.next());
                new.next();
            }
        }
    }
    change.removed.extend(old);
    change.added.extend(new);
    // Each bound fits i32 and at most 750_000 rectangles are allowed per input.
    let length = |v: &[Mark]| -> i64 {
        v.iter()
            .filter(|m| m.kind == Kind::Trunk)
            .map(|m| {
                let [l, b, r, t] = m.rect;
                i64::from(r.abs_diff(l).max(t.abs_diff(b)))
            })
            .sum()
    };
    change.trunk_delta_dbu = length(&change.added) - length(&change.removed);
    Some(change)
}

// Auxiliary cells are renumbered as rows are legalized. Comparing a filler
// by generated name can report hundreds of thousands of spurious moves.
fn placement_id(name: &str, p: &Placement) -> String {
    if p.role == "active" {
        format!("inst:{name}")
    } else {
        format!("site:{},{}", p.rect[0], p.rect[1])
    }
}

fn instance_change(id: String, old: Option<Placement>, new: Option<Placement>) -> Change {
    let label = |p: &Option<Placement>| {
        p.as_ref()
            .map_or_else(|| "—".to_owned(), Placement::description)
    };
    Change {
        id,
        active_swap: matches!((&old,&new),(Some(o),Some(n)) if o.role=="active" && n.role=="active" && o.master!=n.master),
        removed: old.as_ref().map(Placement::mark).into_iter().collect(),
        added: new.as_ref().map(Placement::mark).into_iter().collect(),
        common: vec![],
        placement: Some(format!("{} → {}", label(&old), label(&new))),
        trunk_delta_dbu: 0,
    }
}

fn calculate(a: Snapshot, mut b: Snapshot) -> Result<Diff> {
    if a.top != b.top || a.dbu != b.dbu || a.rtl_sha256 != b.rtl_sha256 {
        return Err(
            "Different top, RTL source or DBU. Select a revision of the same design.".into(),
        );
    }
    let mut changes = Vec::new();
    for (net, marks) in a.nets {
        let second = b.nets.remove(&net).unwrap_or_default();
        changes.extend(route_change(net, marks, second));
    }
    for (net, marks) in b.nets {
        changes.extend(route_change(net, vec![], marks));
    }
    let changed_nets = changes.len();
    let mut active_sites = Vec::new();
    let candidate_active_sites = b
        .cells
        .values()
        .filter(|c| c.role == "active")
        .map(|c| c.rect)
        .collect();
    for (name, cell) in a.cells {
        if cell.role == "active" {
            active_sites.push(cell.rect);
        }
        let new = b.cells.remove(&name);
        if new.as_ref() != Some(&cell) {
            changes.push(instance_change(name, Some(cell), new));
        }
    }
    for (name, cell) in b.cells {
        changes.push(instance_change(name, None, Some(cell)));
    }
    changes.sort_unstable_by(|x, y| {
        y.active_swap
            .cmp(&x.active_swap)
            .then_with(|| y.trunk_delta_dbu.abs().cmp(&x.trunk_delta_dbu.abs()))
            .then_with(|| (y.added.len() + y.removed.len()).cmp(&(x.added.len() + x.removed.len())))
            .then_with(|| x.id.cmp(&y.id))
    });
    Ok(Diff {
        top: a.top,
        dbu_per_micron: a.dbu,
        base: a.design,
        candidate: b.design,
        changed_nets,
        changed_active: changes.iter().filter(|x| x.id.starts_with("inst:")).count(),
        active_swaps: changes.iter().filter(|d| d.active_swap).count(),
        active_sites,
        candidate_active_sites,
        added: changes.iter().map(|x| x.added.len()).sum(),
        removed: changes.iter().map(|x| x.removed.len()).sum(),
        changes,
    })
}
