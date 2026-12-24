//! Reconstruct signal components from rectangles, independent of the router's graph.
use super::*;

#[derive(Clone, Copy)]
struct Piece {
    net: usize,
    plane: usize,
    rect: Bbox,
}
struct Forest(Vec<usize>);
impl Forest {
    fn root(&mut self, mut n: usize) -> usize {
        while self.0[n] != n {
            self.0[n] = self.0[self.0[n]];
            n = self.0[n];
        }
        n
    }
    fn connect(&mut self, i: usize, j: usize) {
        let a = self.root(i);
        let b = self.root(j);
        if a != b {
            self.0[a.max(b)] = a.min(b)
        }
    }
}

fn dimensions([x, y, u, v]: Bbox, die: Bbox) -> Result<(i64, i64)> {
    if x < die[0] || y < die[1] || x >= u || y >= v || u > die[2] || v > die[3] {
        return Err("Zero-area, inverted or out-of-die signal geometry.".into());
    }
    Ok((u - x, v - y))
}
fn gap(a: Bbox, b: Bbox) -> [i64; 2] {
    [
        a[0].max(b[0]) - a[2].min(b[2]),
        a[1].max(b[1]) - a[3].min(b[3]),
    ]
}
fn encloses(outer: Bbox, inner: Bbox, e: i64) -> bool {
    outer[0] <= inner[0] - e
        && outer[1] <= inner[1] - e
        && outer[2] >= inner[2] + e
        && outer[3] >= inner[3] + e
}

pub(super) fn check(d: &Design, rules: &Rules) -> Result<usize> {
    let mut pieces = Vec::new();
    let mut first = Vec::new();
    let mut vias = 0;
    for (net, n) in d.nets.iter().enumerate() {
        if n.terminals.len() < 2 || n.shapes.is_empty() {
            return Err(format!("No complete routing for {}.", n.name));
        }
        first.push(pieces.len());
        for pin in &n.terminals {
            if pin.layer != rules.metals[0] {
                return Err("Expected pin on the first metal.".into());
            }
            dimensions(pin.rect, d.die)?;
            if pin.instance.is_none() && pin.rect.iter().any(|x| x % rules.manufacturing_grid != 0)
            {
                return Err(format!("Off-grid top-level port on {}.", n.name));
            }
            pieces.push(Piece {
                net,
                plane: 0,
                rect: pin.rect,
            });
        }
        for s in &n.shapes {
            let (w, h) = dimensions(s.rect, d.die)?;
            if s.rect.iter().any(|x| x % rules.manufacturing_grid != 0) {
                return Err(format!("Off-grid routing geometry on {}.", n.name));
            }
            let plane = if let Some(layer) = rules.metals.iter().position(|l| l == &s.layer) {
                if w.min(h) < rules.wire_width {
                    return Err(format!("Undersized wire on {}.", n.name));
                }
                2 * layer
            } else if let Some(via) = rules.cuts.iter().position(|l| l == &s.layer) {
                if w != rules.cut_size || h != rules.cut_size {
                    return Err("Incorrect via size.".into());
                }
                vias += 1;
                2 * via + 1
            } else {
                return Err(format!("Unmapped routing layer on {}.", n.name));
            };
            pieces.push(Piece {
                net,
                plane,
                rect: s.rect,
            });
        }
    }
    let mut links = Forest((0..pieces.len()).collect());
    let mut surrounds = vec![0u8; pieces.len()];
    let mut order: Vec<_> = (0..pieces.len()).collect();
    order.sort_unstable_by_key(|&i| pieces[i].rect[0]);
    let mut active = vec![Vec::<usize>::new(); rules.metals.len() * 2 - 1];
    let space = rules.spacing;
    let mut budget = 50_000_000usize;
    for i in order {
        let a = pieces[i];
        let from = a.plane.saturating_sub(1);
        let end = (a.plane + 2).min(active.len());
        for plane in &mut active[from..end] {
            budget = budget
                .checked_sub(plane.len())
                .ok_or("Too much overlapping geometry for the signal checker.")?;
            plane.retain(|&j| pieces[j].rect[2] + space >= a.rect[0]);
            for &j in plane.iter() {
                let b = pieces[j];
                let [dx, dy] = gap(a.rect, b.rect);
                if a.plane == b.plane {
                    if a.plane % 2 == 1 && dx < space && dy < space {
                        return Err("Cut spacing violation.".into());
                    }
                    if a.net != b.net {
                        if dx < space && dy < space {
                            return Err(format!(
                                "Short or spacing violation between {} and {}.",
                                d.nets[a.net].name, d.nets[b.net].name
                            ));
                        }
                    } else if a.plane.is_multiple_of(2) && dx < 0 && dy < 0 {
                        links.connect(i, j);
                    }
                } else if dx <= 0 && dy <= 0 {
                    if a.net != b.net {
                        return Err("Via touches a foreign net.".into());
                    }
                    let (cut, metal) = if a.plane % 2 == 1 { (i, j) } else { (j, i) };
                    if encloses(pieces[metal].rect, pieces[cut].rect, rules.enclosure) {
                        surrounds[cut] |= if pieces[metal].plane < pieces[cut].plane {
                            1
                        } else {
                            2
                        };
                        links.connect(i, j);
                    }
                }
            }
        }
        active[a.plane].push(i);
    }
    for (i, s) in pieces.iter().enumerate() {
        if s.plane % 2 == 1 && surrounds[i] != 3 {
            return Err(format!("Via missing enclosure on {}.", d.nets[s.net].name));
        }
        if links.root(i) != links.root(first[s.net]) {
            return Err(format!("Open or isolated shape on {}.", d.nets[s.net].name));
        }
    }
    Ok(vias)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (Design, Rules) {
        let rules = Rules {
            schema: String::new(),
            dbu_per_micron: 1000,
            metals: vec!["A".into(), "B".into()],
            cuts: vec!["V".into()],
            wire_width: 4,
            spacing: 4,
            cut_size: 2,
            enclosure: 1,
            grid_step: 4,
            manufacturing_grid: 1,
        };
        let pins = |x| Pin {
            instance: None,
            pin: format!("pin{x}"),
            layer: "A".into(),
            rect: [x, 5, x + 4, 9],
        };
        let n = Net {
            name: "ok".into(),
            terminals: vec![pins(1), pins(21)],
            shapes: vec![
                Shape {
                    layer: "B".into(),
                    rect: [1, 5, 25, 9],
                },
                Shape {
                    layer: "V".into(),
                    rect: [2, 6, 4, 8],
                },
                Shape {
                    layer: "V".into(),
                    rect: [22, 6, 24, 8],
                },
            ],
        };
        (
            Design {
                schema: String::new(),
                top: "test".into(),
                dbu_per_micron: 1000,
                die: [0, 0, 100, 100],
                routed: true,
                instances: vec![],
                nets: vec![n],
            },
            rules,
        )
    }
    #[test]
    fn checks_grid_for_new_geometry() {
        let (mut d, mut r) = fixture();
        r.manufacturing_grid = 2;
        assert!(check(&d, &r).unwrap_err().contains("Off-grid top-level"));
        for pin in &mut d.nets[0].terminals {
            pin.instance = Some("device".into());
        }
        assert!(check(&d, &r).unwrap_err().contains("Off-grid routing"));
    }
    #[test]
    fn rejects_floating_vias_short_and_open() {
        let (mut d, r) = fixture();
        assert_eq!(check(&d, &r), Ok(2));
        d.nets[0].shapes[2].rect = [21, 5, 23, 7];
        assert!(check(&d, &r).is_err());
        d.nets[0].shapes.pop();
        assert!(check(&d, &r).is_err());
        let (d2, _) = fixture();
        d.nets.push(d2.nets.into_iter().next().unwrap());
        assert!(check(&d, &r).unwrap_err().contains("Short"));
    }
}
