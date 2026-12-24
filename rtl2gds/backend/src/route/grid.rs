//! Multi-source A* on a rectangular grid enriched with terminal access points.
//! The graph is rebuilt for each net from all pins and committed foreign wires.
use super::*;
use std::{cmp::Reverse, collections::BinaryHeap};

const MAX_VERTICES: usize = 500_000;
const MAX_TERMINALS: usize = 2_048;
const MAX_ATTEMPTS: usize = 8;
const MAX_SHAPES: usize = 50_000;

fn axis(span: Coord, tech: &Rules, centers: impl Iterator<Item = Coord>) -> Result<Vec<Coord>> {
    let h = tech.wire_width / 2;
    if span < 2 * h || (span / tech.grid_step) as usize > MAX_VERTICES {
        return Err("die or grid pitch outside supported routing range".into());
    }
    // Every consecutive coordinate gap is at most the wire width. Adjacent
    // swept squares thus cover the entire Manhattan edge without a gap.
    let mut coords: Vec<_> = (h..=span - h).step_by(tech.grid_step as usize).collect();
    coords.push((span - h) / tech.manufacturing_grid * tech.manufacturing_grid);
    for pos in centers {
        if pos < h || pos > span - h {
            return Err("terminal center too close to die boundary".into());
        }
        coords.push(pos);
    }
    coords.sort_unstable();
    coords.dedup();
    Ok(coords)
}

struct Grid {
    x: Vec<Coord>,
    y: Vec<Coord>,
    area: usize,
    vertices: usize,
    // Metal and cut obstacles alternate. Search states are on metals only.
    blocked: Vec<bool>,
}

impl Grid {
    fn new(nets: &[Signal<'_>], die: Point, rules: &Rules) -> Result<Self> {
        let points = || {
            nets.iter()
                .flat_map(|n| n.terminals.iter().map(|t| rules.access(t.rect)))
        };
        if points().count() > MAX_TERMINALS {
            return Err("signal terminal budget exceeded".into());
        }
        let x = axis(die.0, rules, points().map(|p| p.0))?;
        let y = axis(die.1, rules, points().map(|p| p.1))?;
        let area = x.len().checked_mul(y.len()).ok_or("grid overflow")?;
        let vertices = area
            .checked_mul(rules.metals.len())
            .ok_or("grid overflow")?;
        if vertices > MAX_VERTICES {
            return Err("routing grid exceeds 500000 vertices".into());
        }
        Ok(Grid {
            x,
            y,
            area,
            vertices,
            blocked: vec![false; 2 * vertices - area],
        })
    }

    fn point(&self, id: usize) -> Point {
        let k = id % self.area;
        (self.x[k % self.x.len()], self.y[k / self.x.len()])
    }
    fn id(&self, (x, y): Point) -> usize {
        self.x.binary_search(&x).unwrap() + self.x.len() * self.y.binary_search(&y).unwrap()
    }
    fn block(&mut self, shape: Shape, rules: &Rules) {
        let [x1, y1, x2, y2] = shape.rect;
        let d = rules.spacing + rules.width(shape.plane) / 2;
        let left = self.x.partition_point(|x| *x <= x1 - d);
        let right = self.x.partition_point(|x| *x < x2 + d);
        let low = self.y.partition_point(|y| *y <= y1 - d);
        let high = self.y.partition_point(|y| *y < y2 + d);
        for row in low..high {
            let offset = shape.plane * self.area + row * self.x.len();
            self.blocked[offset + left..offset + right].fill(true);
        }
    }
    fn blocked(&self, id: usize) -> bool {
        self.blocked[id + id / self.area * self.area]
    }

    fn path(&self, tree: &BTreeSet<usize>, dest: usize, rules: &Rules) -> Option<Vec<usize>> {
        if self.blocked(dest) {
            return None;
        }
        let mut parent = vec![usize::MAX; self.vertices];
        let mut score = vec![i64::MAX; self.vertices];
        let mut queue = BinaryHeap::new();
        let goal = self.point(dest);
        let via_cost = rules.wire_width * 3;
        let estimate = |i| {
            let p = self.point(i);
            (p.0 - goal.0).abs() + (p.1 - goal.1).abs() + (i / self.area) as i64 * via_cost
        };
        for &start in tree {
            score[start] = 0;
            queue.push(Reverse((estimate(start), 0, start)));
        }
        while let Some(Reverse((_, cost, id))) = queue.pop() {
            if cost != score[id] {
                continue;
            }
            if id == dest {
                let mut path = vec![id];
                let mut u = id;
                while parent[u] != usize::MAX {
                    u = parent[u];
                    path.push(u);
                }
                return Some(path);
            }
            let z = id / self.area;
            let k = id % self.area;
            let nx = self.x.len();
            let (x, y) = (k % nx, k / nx);
            let mut relax = |to: usize, delta: Coord| {
                let candidate = cost + delta;
                if candidate < score[to] && !self.blocked(to) {
                    score[to] = candidate;
                    parent[to] = id;
                    queue.push(Reverse((candidate + estimate(to), candidate, to)));
                }
            };
            // Alternating preferred directions. Wrong-way jogs are legal but
            // cost more. Ignore preference in the admissible lower bound.
            let east = 1 + (z % 2) as Coord;
            let north = 3 - east;
            if x > 0 {
                relax(id - 1, east * (self.x[x] - self.x[x - 1]));
            }
            if x + 1 < nx {
                relax(id + 1, east * (self.x[x + 1] - self.x[x]));
            }
            if y > 0 {
                relax(id - nx, north * (self.y[y] - self.y[y - 1]));
            }
            if y + 1 < self.y.len() {
                relax(id + nx, north * (self.y[y + 1] - self.y[y]));
            }
            if z > 0 && !self.blocked[(2 * z - 1) * self.area + k] {
                relax(id - self.area, via_cost);
            }
            if id + self.area < self.vertices && !self.blocked[(2 * z + 1) * self.area + k] {
                relax(id + self.area, via_cost);
            }
        }
        None
    }

    fn emit(&mut self, path: &[usize], net: &mut Signal<'_>, rules: &Rules) {
        let via = rules.cut_size / 2;
        let h = rules.wire_width / 2;
        let mut i = 0;
        while i + 1 < path.len() {
            let a = path[i];
            let b = path[i + 1];
            let (x, y) = self.point(a);
            let plane = 2 * (a / self.area);
            if a / self.area != b / self.area {
                let cut = 1 + 2 * (a.min(b) / self.area);
                let shape = Shape {
                    plane: cut,
                    rect: [x - via, y - via, x + via, y + via],
                };
                net.shapes.insert(shape);
                // A second branch may connect to this via at either landing
                // pad via the existing tree. Do not create a nearby extra cut.
                self.block(shape, rules);
                for plane in [cut - 1, cut + 1] {
                    net.shapes.insert(Shape {
                        plane,
                        rect: [x - h, y - h, x + h, y + h],
                    });
                }
                i += 1;
            } else {
                // Collapse consecutive collinear runs, preserving all jogs.
                let mut end = i + 1;
                while end + 1 < path.len()
                    && path[end + 1] / self.area == a / self.area
                    && path[end].abs_diff(path[end + 1]) == a.abs_diff(b)
                {
                    end += 1;
                }
                let (u, v) = self.point(path[end]);
                net.length += (x - u).abs() + (y - v).abs();
                net.shapes.insert(Shape {
                    plane,
                    rect: [x.min(u) - h, y.min(v) - h, x.max(u) + h, y.max(v) + h],
                });
                i = end;
            }
        }
    }

    fn connect(&mut self, net: &mut Signal<'_>, rules: &Rules) -> bool {
        let mut pins: Vec<_> = net.terminals.iter().map(|p| rules.access(p.rect)).collect();
        let first = pins.remove(0);
        let mut tree = BTreeSet::from([self.id(first)]);
        if self.blocked(self.id(first)) {
            return false;
        }
        // Update nearest-terminal distances incrementally (Prim order).
        let mut distances = vec![i64::MAX; pins.len()];
        let mut last = first;
        while !pins.is_empty() {
            for (&(x, y), d) in pins.iter().zip(&mut distances) {
                *d = (*d).min((x - last.0).abs() + (y - last.1).abs());
            }
            let i = distances
                .iter()
                .enumerate()
                .min_by_key(|(_, d)| *d)
                .unwrap()
                .0;
            last = pins.swap_remove(i);
            distances.swap_remove(i);
            let Some(path) = self.path(&tree, self.id(last), rules) else {
                return false;
            };
            self.emit(&path, net, rules);
            tree.extend(path);
        }
        true
    }
}

pub(super) fn route(nets: &mut [Signal<'_>], die: Point, rules: &Rules) -> Result<usize> {
    let mut grid = Grid::new(nets, die, rules)?;
    let mut order: Vec<_> = (0..nets.len()).collect();
    // Reserve short local connections before long detours.
    order.sort_by_key(|&i| {
        let mut lo = (die.0, die.1);
        let mut hi = (0, 0);
        for term in &nets[i].terminals {
            let (x, y) = rules.access(term.rect);
            lo = (lo.0.min(x), lo.1.min(y));
            hi = (hi.0.max(x), hi.1.max(y));
        }
        hi.0 - lo.0 + hi.1 - lo.1
    });
    let mut seen = HashSet::new();
    let mut blocked = 0;
    for pass in 1..=MAX_ATTEMPTS {
        if !seen.insert(order.clone()) {
            break;
        }
        for n in &mut *nets {
            n.length = 0;
            n.shapes.clear();
        }
        let mut failed = None;
        let mut total = 0;
        for (index, &id) in order.iter().enumerate() {
            grid.blocked.fill(false);
            for (j, other) in nets.iter().enumerate() {
                if id != j {
                    for shape in other.geometry() {
                        grid.block(shape, rules);
                    }
                }
            }
            if !grid.connect(&mut nets[id], rules) {
                failed = Some(index);
                break;
            }
            total += nets[id].shapes.len();
            if total > MAX_SHAPES {
                return Err("routed shape budget exceeded".into());
            }
        }
        let Some(index) = failed else {
            return Ok(pass);
        };
        // Rip up the pass and try the blocked net before its competitors.
        blocked = order.remove(index);
        order.insert(0, blocked);
    }
    Err(format!(
        "no legal path found for net {} after {} routing order(s)",
        nets[blocked].name,
        seen.len()
    ))
}
