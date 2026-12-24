//! Explicit promotion of existing supply labels. No shape, net or tie is invented.
use super::*;
use sf_core::Point;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Supply {
    instance: String,
    pin: String,
}

fn inside(p: Point, ring: &[Point]) -> bool {
    if ring.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut a = ring[ring.len() - 1];
    for &b in ring {
        if a.x == b.x {
            if p.x == a.x && (a.y.min(b.y)..=a.y.max(b.y)).contains(&p.y) {
                return false;
            }
            if (a.y > p.y) != (b.y > p.y) && a.x > p.x {
                inside = !inside;
            }
        } else if a.y == b.y {
            if p.y == a.y && (a.x.min(b.x)..=a.x.max(b.x)).contains(&p.x) {
                return false;
            }
        } else {
            return false;
        }
        a = b;
    }
    inside
}

pub(super) fn promote(
    d: &Design,
    lib: &sf_gds::Document,
    map: &Map,
    rules: &Rules,
) -> Result<Vec<StreamLabel>> {
    if map.supply_ports.is_empty() {
        return Ok(Vec::new());
    }
    if map.purpose != "physical" || map.supply_ports.len() > 128 {
        return Err(
            "Supply promotion requires a physical map and at most 128 declared labels.".into(),
        );
    }
    let mut reserved = BTreeSet::new();
    for n in &d.nets {
        reserved.insert(n.name.as_str());
        for pin in &n.terminals {
            reserved.insert(pin.pin.as_str());
        }
    }
    let layer = map.layers[&rules.metals[0]];
    let mut positions = BTreeSet::new();
    let mut labels = Vec::new();
    for supply in &map.supply_ports {
        if !valid_name(&supply.pin) || !reserved.insert(&supply.pin) {
            return Err("Supply name conflicts with a signal or duplicate label.".into());
        }
        let i = d
            .instances
            .iter()
            .find(|i| i.name == supply.instance)
            .ok_or("Unknown supply instance.")?;
        let cell = lib
            .layout()
            .cells
            .get(&CellId(i.master.clone()))
            .ok_or("Missing supply master.")?;
        let mut matches = cell
            .texts
            .iter()
            .filter(|t| t.string == supply.pin && [t.layer, t.text_type] == map.pin_text);
        let p = matches
            .next()
            .ok_or("Supply label absent from physical master.")?
            .origin;
        if matches.next().is_some() {
            return Err("Ambiguous master supply label.".into());
        }
        let on_metal = cell.shapes.iter().any(|s| {
            [s.layer, s.datatype] == layer
                && s.rect.min.x < p.x
                && p.x < s.rect.max.x
                && s.rect.min.y < p.y
                && p.y < s.rect.max.y
        }) || cell
            .polygons
            .iter()
            .any(|s| [s.layer, s.datatype] == layer && inside(p, &s.vertices));
        if !on_metal {
            return Err("Supply label must lie strictly inside first-metal geometry.".into());
        }
        let x = i.x + p.x;
        let y = if i.orient == "FS" {
            i.y + i.height - p.y
        } else {
            i.y + p.y
        };
        if !positions.insert((x, y))
            || x % rules.manufacturing_grid != 0
            || y % rules.manufacturing_grid != 0
            || d.nets.iter().any(|n| {
                n.shapes
                    .iter()
                    .filter(|s| s.layer == rules.metals[0])
                    .map(|s| s.rect)
                    .chain(n.terminals.iter().map(|p| p.rect))
                    .any(|[a, b, c, e]| (a..=c).contains(&x) && (b..=e).contains(&y))
            })
        {
            return Err("Supply label collides with routing or misses manufacturing grid.".into());
        }
        labels.push(StreamLabel {
            layer: map.pin_text[0],
            texttype: map.pin_text[1],
            x,
            y,
            text: supply.pin.clone(),
        });
    }
    Ok(labels)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contacts_require_strict_manhattan_interior() {
        let p = |x, y| Point { x, y };
        let l = [p(-3, -2), p(6, -2), p(6, 0), p(0, 0), p(0, 5), p(-3, 5)];
        assert!(inside(p(-2, 0), &l));
        assert!(inside(p(4, -1), &l));
        for q in [p(0, 0), p(1, 1), p(6, -1), p(-3, 0), p(0, 7)] {
            assert!(!inside(q, &l));
        }
        assert!(!inside(p(2, 1), &[p(0, 0), p(8, 0), p(0, 8)]));
    }
}
