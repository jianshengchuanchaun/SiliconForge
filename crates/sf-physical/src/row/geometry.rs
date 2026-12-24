use super::{Bbox, CellId, Label, Plan, Port, Result, Row, Wire, valid_name};
use std::collections::BTreeSet;

fn inside([x, y]: [i64; 2], [l, b, r, t]: Bbox) -> bool {
    (l..=r).contains(&x) && (b..=t).contains(&y)
}

fn valid_rect([l, b, r, t]: Bbox, die: Bbox) -> bool {
    l < r && b < t && inside([l, b], die) && inside([r, t], die)
}

fn add_port(die: Bbox, boxes: &mut Vec<Wire>, labels: &mut Vec<Label>, port: &Port) -> Result<()> {
    if !valid_rect(port.rect, die) {
        return Err(format!(
            "Port {} has invalid or out-of-die geometry.",
            port.name
        ));
    }
    let [l, b, r, t] = port.rect;
    let at = port.at.unwrap_or([l + (r - l) / 2, b + (t - b) / 2]);
    if !inside(at, port.rect) {
        return Err(format!(
            "Port label {} is outside its rectangle.",
            port.name
        ));
    }
    boxes.push(Wire {
        layer: port.layer,
        rect: port.rect,
    });
    labels.push(Label {
        layer: port.text_layer,
        at,
        text: port.name.clone(),
    });
    Ok(())
}

/// Copy the rail to the next conductor and stitch it with a centered cut array.
/// Coordinates have already passed the signed GDS range check.
fn strap(s: &super::Strap, rect: Bbox, wires: &mut Vec<Wire>) -> Result<()> {
    let [l, b, r, t] = rect;
    let width = r - l;
    let height = t - b;
    if s.grid <= 0
        || s.cut <= 0
        || s.cut > width.min(height)
        || s.enclosure < 0
        || s.enclosure > width.min(height)
        || s.offset < 0
        || s.offset >= width
        || s.pitch <= s.cut
        || s.pitch > i32::MAX as i64
        || s.cut % 2 != 0
        || (height - s.cut) % 2 != 0
        || s.offset < s.cut / 2 + s.enclosure
        || (height - s.cut) / 2 < s.enclosure
        || s.layer == s.via
    {
        return Err("Invalid power strap cut, pitch or enclosure.".into());
    }
    let x = l + s.offset - s.cut / 2;
    let y = b + (height - s.cut) / 2;
    let span = r - s.enclosure - s.cut - x;
    if span < 0
        || [l, b, r, t, x, y, s.pitch, s.cut]
            .into_iter()
            .any(|n| n % s.grid != 0)
    {
        return Err("Power strap has no legal via position or is off grid.".into());
    }
    let n = 1 + span / s.pitch;
    if wires.len() as i64 + n + 1 > 120_000 {
        return Err("Power strap geometry limit reached.".into());
    }
    wires.push(Wire {
        layer: s.layer,
        rect,
    });
    for i in 0..n {
        let a = x + i * s.pitch;
        wires.push(Wire {
            layer: s.via,
            rect: [a, y, a + s.cut, y + s.cut],
        });
    }
    Ok(())
}

pub(super) fn draw(p: &mut Plan) -> Result<()> {
    for (i, wire) in p.boxes.iter().enumerate() {
        if !valid_rect(wire.rect, p.die) {
            return Err(format!("Top rectangle {i} is invalid or outside the die."));
        }
    }
    for (i, label) in p.labels.iter().enumerate() {
        if !inside(label.at, p.die)
            || label.text.trim().is_empty()
            || label.text.len() > 65530
            || label.text.chars().any(char::is_control)
        {
            return Err(format!("Invalid top label at index {i}."));
        }
    }
    let mut names = BTreeSet::new();
    let mut generated = Vec::new();
    let mut bands = Vec::new();
    let [x, y] = p.origin;
    for rail in &p.rails {
        let [low, high] = rail.y;
        if !valid_name(&rail.net)
            || !names.insert(&rail.net)
            || low >= high
            || high <= 0
            || low >= p.height
        {
            return Err(format!(
                "Invalid supply band or duplicate port {}.",
                rail.net
            ));
        }
        let transform = |v| {
            if p.orient == "FS" {
                (y + p.height).checked_sub(v)
            } else {
                y.checked_add(v)
            }
            .ok_or("Power rail Y coordinate overflow.")
        };
        let (bottom, top) = if p.orient == "FS" {
            (transform(high)?, transform(low)?)
        } else {
            (transform(low)?, transform(high)?)
        };
        bands.push((rail.layer, bottom, top));
        if let Some(s) = &rail.strap {
            let rect = [x, bottom, x + p.width, top];
            if !rail.check_masters
                || s.layer == rail.layer
                || s.via == rail.layer
                || !valid_rect(rect, p.die)
            {
                return Err(
                    "A strap requires checked master rails, distinct layers and in-die geometry."
                        .into(),
                );
            }
            bands.push((s.layer, bottom, top));
            bands.push((s.via, bottom, top));
            strap(s, rect, &mut p.boxes)?;
        }
        generated.push(Port {
            name: rail.net.clone(),
            layer: rail.layer,
            text_layer: rail.text_layer,
            rect: [x, bottom, x + p.width, top],
            at: None,
        });
    }
    bands.sort_unstable();
    if bands
        .windows(2)
        .any(|w| w[0].0 == w[1].0 && w[0].2 >= w[1].1)
    {
        return Err("Different supply rails touch or overlap on the same layer.".into());
    }
    for port in &p.ports {
        if !valid_name(&port.name) || !names.insert(&port.name) {
            return Err(format!("Invalid or duplicate top port {}.", port.name));
        }
    }
    for port in generated.iter().chain(&p.ports) {
        add_port(p.die, &mut p.boxes, &mut p.labels, port)?;
    }
    Ok(())
}

/// A Manhattan polygon may include branches extending outside the rail.
/// Reject any boundary crossing the open band (including notches). With no
/// such crossing, the whole band has the same parity as (0.5, low + 0.5).
/// All vertices are integral, so this test needs no floating-point midpoint.
pub(super) fn covers_band(ring: &[sf_core::Point], width: i64, low: i64, high: i64) -> bool {
    let Some(mut a) = ring.last().copied() else {
        return false;
    };
    let mut inside = false;
    for &b in ring {
        if a.x == b.x {
            let (bottom, top) = (a.y.min(b.y), a.y.max(b.y));
            if 0 < a.x && a.x < width && bottom < high && top > low {
                return false;
            }
            if a.x > 0 && bottom <= low && low < top {
                inside = !inside;
            }
        } else if a.y != b.y
            || (low < a.y && a.y < high && a.x.min(b.x) < width && a.x.max(b.x) > 0)
        {
            return false;
        }
        a = b;
    }
    inside
}

/// Optional evidence for an explicitly declared rail. Require the named text
/// and full-width metal in each distinct local master, including taps.
/// This check uses the unreflected master frame for both N and FS placements.
pub(super) fn check_rails(row: &Row, library: &sf_gds::Document) -> Result<()> {
    let used: BTreeSet<_> = row.instances.iter().map(|i| &i.master).collect();
    for master in used {
        let cell = library
            .layout()
            .cells
            .get(&CellId(master.clone()))
            .ok_or_else(|| format!("Missing GDS master {master}."))?;
        let width = row.plan.masters[master];
        for rail in row.plan.rails.iter().filter(|r| r.check_masters) {
            let [low, high] = rail.y;
            let metal = cell.shapes.iter().any(|s| {
                [s.layer, s.datatype] == rail.layer
                    && s.rect.min.x <= 0
                    && s.rect.max.x >= width
                    && s.rect.min.y <= low
                    && s.rect.max.y >= high
            }) || cell.polygons.iter().any(|poly| {
                [poly.layer, poly.datatype] == rail.layer
                    && covers_band(&poly.vertices, width, low, high)
            });
            let pin = cell.texts.iter().any(|t| {
                [t.layer, t.text_type] == rail.text_layer
                    && t.string == rail.net
                    && inside([t.origin.x, t.origin.y], [0, low, width, high])
            });
            if !metal || !pin {
                return Err(format!(
                    "Supply {} in {master} failed validation (full-width metal: {metal}, matching label: {pin}).",
                    rail.net,
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod power_tests {
    use super::*;
    #[test]
    fn stitch_requires_real_enclosure_and_grid() {
        let mut s = super::super::Strap {
            layer: [20, 1],
            via: [10, 1],
            cut: 10,
            pitch: 50,
            offset: 25,
            enclosure: 5,
            grid: 5,
        };
        let mut wires = vec![];
        strap(&s, [0, 0, 200, 20], &mut wires).unwrap();
        assert_eq!(wires.len(), 5);
        assert_eq!(wires[4].rect, [170, 5, 180, 15]);
        s.enclosure = 6;
        assert!(strap(&s, [0, 0, 200, 20], &mut wires).is_err());
        s.enclosure = 5;
        s.offset = 24;
        assert!(strap(&s, [0, 0, 200, 20], &mut wires).is_err());
        s.cut = i64::MAX;
        assert!(strap(&s, [0, 0, 200, 20], &mut wires).is_err());
    }
}
