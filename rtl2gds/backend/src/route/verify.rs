//! Independent rectangle-level checks on the emitted geometry. No graph paths,
//! terminal visitation flags or grid occupancy from the search are trusted.
use super::*;

struct Components(Vec<usize>);
impl Components {
    fn root(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }
    fn join(&mut self, i: usize, j: usize) {
        let a = self.root(i);
        let b = self.root(j);
        self.0[a] = b;
    }
}

fn covers([l, b, r, t]: Rect, [x, y, u, v]: Rect, margin: Coord) -> bool {
    l <= x - margin && b <= y - margin && r >= u + margin && t >= v + margin
}

fn gap(a: Rect, b: Rect) -> Coord {
    // Negative only for positive-area overlap on both axes.
    (a[0] - b[2])
        .max(b[0] - a[2])
        .max(a[1] - b[3])
        .max(b[1] - a[3])
}

pub(super) fn check(nets: &[Signal<'_>], die: Point, rules: &Rules) -> Result<()> {
    let mut all = Vec::new();
    for (i, n) in nets.iter().enumerate() {
        if n.terminals.len() < 2 || n.shapes.is_empty() {
            return Err(format!("unrouted signal {}", n.name));
        }
        // Original master pins are not generated geometry. IO squares are
        // fixed by placed.def, so reject misalignment instead of moving them.
        for rect in n.shapes.iter().map(|s| s.rect).chain(
            n.terminals
                .iter()
                .filter(|t| t.instance.is_none())
                .map(|t| t.rect),
        ) {
            if rect.into_iter().any(|v| v % rules.manufacturing_grid != 0) {
                return Err(format!(
                    "routing or fixed IO on {} is off manufacturing_grid",
                    n.name
                ));
            }
        }
        for shape in &n.shapes {
            let [x, y, u, v] = shape.rect;
            let size = rules.width(shape.plane);
            if (shape.plane % 2 == 1 && (u - x != size || v - y != size))
                || (u - x).min(v - y) != size
            {
                return Err(format!("invalid metal or cut dimensions on {}", n.name));
            }
        }
        for shape in n.geometry() {
            let [x, y, u, v] = shape.rect;
            if x >= u || y >= v || !covers([0, 0, die.0, die.1], shape.rect, 0) {
                return Err(format!("invalid rectangle or outside die on {}", n.name));
            }
            all.push((i, shape));
        }
    }
    let mut comp = Components((0..all.len()).collect());
    let mut order: Vec<_> = (0..all.len()).collect();
    order.sort_unstable_by_key(|&i| (all[i].1.plane, all[i].1.rect[0]));
    for (k, &i) in order.iter().enumerate() {
        let (owner, a) = all[i];
        let cut = a.plane % 2 == 1;
        for &j in &order[k + 1..] {
            let (other, b) = all[j];
            if b.plane != a.plane || b.rect[0] >= a.rect[2] + rules.spacing {
                break;
            }
            let distance = gap(a.rect, b.rect);
            if owner != other || cut {
                if distance < rules.spacing {
                    return Err(format!(
                        "short or spacing conflict on {} between {} and {}",
                        rules.layer(a.plane),
                        nets[owner].name,
                        nets[other].name
                    ));
                }
            } else if distance < 0 {
                comp.join(i, j);
            }
        }
    }

    // A cut's two complete landing pads are required even at a tree junction.
    // Constrain this scan to the cut's own net.
    let mut first = 0;
    for n in nets {
        let end = first + n.terminals.len() + n.shapes.len();
        for i in first..end {
            let via = all[i].1;
            if via.plane % 2 == 0 {
                continue;
            }
            for plane in [via.plane - 1, via.plane + 1] {
                let contact = (first + n.terminals.len()..end)
                    .find(|&j| {
                        let metal = all[j].1;
                        metal.plane == plane && covers(metal.rect, via.rect, rules.enclosure)
                    })
                    .ok_or_else(|| {
                        format!(
                            "missing via enclosure on {} ({})",
                            n.name,
                            rules.layer(plane)
                        )
                    })?;
                comp.join(i, contact);
            }
        }
        let root = comp.root(first);
        if (first + 1..end).any(|i| comp.root(i) != root) {
            return Err(format!("open or isolated routing shape on {}", n.name));
        }
        first = end;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIE: Point = (1000, 1000);

    fn check_sample(nets: &[Signal<'_>]) -> Result<()> {
        let tech = serde_json::from_str(include_str!("../../examples/route.json")).unwrap();
        check(nets, DIE, &tech)
    }

    fn line(name: &str, y: Coord) -> Signal<'_> {
        let terminals = [0, 920]
            .into_iter()
            .map(|x| Terminal {
                instance: None,
                pin: name,
                rect: [x, y, x + 80, y + 80],
            })
            .collect();
        Signal {
            name,
            terminals,
            shapes: BTreeSet::from([Shape {
                plane: 0,
                rect: [0, y, 1000, y + 80],
            }]),
            length: 920,
        }
    }

    #[test]
    fn minimum_clearance_is_inclusive_but_touching_and_overlap_fail() {
        check_sample(&[line("a", 0), line("b", 160)]).unwrap();
        for y in [159, 80, 50] {
            let err = check_sample(&[line("a", 0), line("b", y)]).unwrap_err();
            assert!(err.contains("short or spacing"), "{err}");
        }
    }

    #[test]
    fn missing_area_contact_is_open_even_if_edges_touch() {
        for right in [500, 920] {
            let mut n = line("open", 0);
            n.shapes = BTreeSet::from([Shape {
                plane: 0,
                rect: [0, 0, right, 80],
            }]);
            assert!(check_sample(&[n]).unwrap_err().contains("open or isolated"));
        }
        let mut n = line("orphan", 0);
        n.shapes.insert(Shape {
            plane: 2,
            rect: [0, 0, 1000, 80],
        });
        assert!(check_sample(&[n]).unwrap_err().contains("open or isolated"));
    }

    #[test]
    fn cuts_require_two_complete_pads_with_enclosure() {
        let mut n = line("via", 0);
        n.shapes.insert(Shape {
            plane: 1,
            rect: [20, 20, 60, 60],
        });
        n.shapes.insert(Shape {
            plane: 2,
            rect: [0, 0, 80, 80],
        });
        check_sample(std::slice::from_ref(&n)).unwrap();
        n.shapes.retain(|s| s.plane != 2);
        n.shapes.insert(Shape {
            plane: 2,
            rect: [1, 0, 81, 80],
        });
        let err = check_sample(&[n]).unwrap_err();
        assert!(err.contains("missing via enclosure"), "{err}");
    }

    #[test]
    fn reject_cut_spacing_narrow_metal_and_out_of_die() {
        let mut n = line("cuts", 0);
        n.shapes.insert(Shape {
            plane: 2,
            rect: [0, 0, 1000, 80],
        });
        for x in [20, 130] {
            n.shapes.insert(Shape {
                plane: 1,
                rect: [x, 20, x + 40, 60],
            });
        }
        assert!(check_sample(&[n]).unwrap_err().contains("short or spacing"));
        for (rect, msg) in [
            ([0, 0, 1000, 79], "dimensions"),
            ([-1, 0, 500, 80], "outside die"),
        ] {
            let mut n = line("metal", 0);
            n.shapes.insert(Shape { plane: 0, rect });
            assert!(check_sample(&[n]).unwrap_err().contains(msg));
        }
    }
}
