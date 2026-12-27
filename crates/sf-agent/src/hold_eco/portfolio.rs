//! Panel-aware physical experiments. These estimates are proposals only.
use super::*;

type Deltas = BTreeMap<String, i64>;
struct Band {
    spans: BTreeMap<String, (i64, i64)>,
    capacity: i64,
    gap: i64,
    x0: i64,
    x1: i64,
}
impl Band {
    fn pressure(&self, deltas: &Deltas) -> (i64, i64) {
        let mut events = BTreeMap::new();
        for (name, &(l, r)) in &self.spans {
            let v = deltas.get(name).copied().unwrap_or_default();
            let left = (-v).max(0).max(r + v.abs() - self.x1).min(l - self.x0);
            *events.entry(l - left).or_insert(0_i64) += 1;
            *events.entry(r + v.abs() - left + self.gap).or_default() -= 1;
        }
        let (mut peak, mut energy, mut active) = (0, 0, 0);
        for d in events.values() {
            active += d;
            peak = peak.max(active);
            energy += active * active;
        }
        (peak, energy)
    }
    // Switch the side of a trunk if it lowers the maximum cut, then the
    // sum of squared simultaneous demands. Add pairs of rows for legal mirroring.
    fn balance(&self, deltas: &mut Deltas, tracks: i64) -> i64 {
        let mut cost = self.pressure(deltas);
        for _ in 0..25 {
            if cost.0 <= self.capacity {
                break;
            }
            let mut win = None;
            for name in self
                .spans
                .keys()
                .filter(|n| deltas.contains_key(*n))
                .cloned()
                .collect::<Vec<_>>()
            {
                let old = deltas[&name];
                deltas.insert(name.clone(), -old);
                let candidate = self.pressure(deltas);
                deltas.insert(name.clone(), old);
                if candidate < cost {
                    cost = candidate;
                    win = Some((name, -old));
                }
            }
            let Some((n, v)) = win else { break };
            deltas.insert(n, v);
        }
        let needed = (cost.0 - self.capacity).max(0);
        2 * ((needed + tracks * 2 - 1) / (tracks * 2))
    }
}
fn pos(x: &Value) -> Result<i64> {
    x.as_i64()
        .filter(|v| (1..=100_000_000).contains(v))
        .ok_or("Invalid panel dimension".into())
}
fn bands(t: &Value, b: &Value) -> Result<(Vec<Band>, i64)> {
    let h = pos(&t["height"])?;
    let track = pos(&t["track"])?;
    let ext = pos(&t["extension"])?;
    let sep = pos(&t["separation"])?;
    let heights = t["panel_heights"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 128)
        .ok_or("Need explicit panel heights")?;
    if h % track != 0 {
        return Err("Expected aligned routing tracks".into());
    }
    let x = t["origin"][0]
        .as_i64()
        .filter(|x| i32::try_from(*x).is_ok())
        .ok_or("Missing origin")?;
    let y = t["origin"][1]
        .as_i64()
        .filter(|x| i32::try_from(*x).is_ok())
        .ok_or("Missing origin")?;
    let gap = track.max(sep).max(4 * ext);
    let guard = ((2 * ext + sep + 1) / 2).max(track);
    let mut rows = 0;
    let mut edges = Vec::new();
    let mut parts = Vec::new();
    for (i, q) in heights.iter().enumerate() {
        let n = pos(q)?;
        rows += n;
        if rows > 1_000_000 {
            return Err("Invalid panel row count".into());
        }
        edges.push(y + rows * h);
        let margin = (guard + track - 1) / track;
        let mut capacity = n * (h / track) - 2 * margin + 1;
        // Keep a spare track on the outer bands at the supply perimeter.
        if i == 0 || i + 1 == heights.len() {
            capacity -= 1;
        }
        parts.push(Band {
            spans: BTreeMap::new(),
            capacity,
            gap,
            x0: x,
            x1: x + pos(&t["site"])? * pos(&t["row_sites"])?,
        });
    }
    if rows != pos(&t["rows"])? {
        return Err("Inconsistent panel heights".into());
    }
    for w in b["wires"].as_array().ok_or("Missing routed wires")? {
        if w["kind"] != "trunk" {
            continue;
        }
        let name = w["net"].as_str().ok_or("Missing trunk net")?;
        let [l, a, r, z]: [i32; 4] =
            serde_json::from_value(w["rect"].clone()).map_err(|_| "Bad trunk")?;
        let mid = i64::from(a.midpoint(z));
        let i = edges.partition_point(|hi| *hi <= mid);
        let panel = parts.get_mut(i).ok_or("Trunk outside bands")?;
        if mid < y
            || r <= l
            || panel
                .spans
                .insert(name.to_owned(), (l.into(), r.into()))
                .is_some()
        {
            return Err("Invalid routed trunk".into());
        }
    }
    Ok((parts, h / track))
}

fn smaller<'a>(t: &'a Value, gate: &Value) -> Option<&'a str> {
    let family = t["drive_cells"][gate["kind"].as_str()?].as_object()?;
    let drive = family.get(gate["master"].as_str()?)?.as_u64()?;
    family
        .iter()
        .filter(|(_, v)| v.as_u64().is_some_and(|n| n > 0 && n < drive))
        .max_by_key(|(_, v)| v.as_u64())
        .map(|(k, _)| k.as_str())
}

pub(super) fn propose(
    db: &Database,
    out: Option<&Path>,
    p: &Value,
    t: &Value,
    b: &Value,
    timing: &Value,
    goal: f64,
) -> Result<Value> {
    let (parts, tracks) = bands(t, b)?;
    let synth = db.json(4, "artifacts/synth.json")?;
    let mut drivers = BTreeMap::new();
    let mut fan = BTreeMap::new();
    for g in synth["instances"].as_array().ok_or("Missing gate graph")? {
        for (pin, net) in g["pins"].as_object().ok_or("Missing pins")? {
            let n = net.as_str().ok_or("Missing pin name")?;
            if pin == "Z" || pin == "Q" {
                drivers.insert(n, g);
            } else {
                *fan.entry(n).or_insert(0) += 1;
            }
        }
    }
    let dbu = pos(&t["dbu_per_micron"])? as f64;
    let grid = pos(&t["grid"])?;
    let length = |um: f64| -> Result<i64> {
        let units = (um * dbu / grid as f64).ceil() * grid as f64;
        if !(1.0..=500_000_000.).contains(&units) {
            return Err("Invalid ECO load length".into());
        }
        Ok(units as i64)
    };
    let slacks = collect(timing, goal + 1.)?;
    let mut order: Vec<_> = slacks.iter().collect();
    order.sort_by(|a, b| a.1.total_cmp(b.1).then(a.0.cmp(b.0)));
    let mut candidates = Vec::new();
    if let Some(out) = out {
        fs::create_dir(out).map_err(|e| e.to_string())?;
    }
    for (id, method, guard, slope) in [
        ("a", "tapered_trunks", 11., 5.4),
        ("b", "distributed_load", 11., 6.),
        ("c", "gate_sizing", 10., 6.),
    ] {
        let target = goal + guard;
        let mut e = wires(t, b, &slacks, target, slope)?;
        let mut recipe = json!({"preserve_tree":true});
        let mut resizes = Vec::new();
        let mut upstream = 0;
        for &(n, &slack) in &order {
            let gap = target - slack;
            if gap <= 0. {
                continue;
            }
            let sign = e[n].signum();
            let Some(&gate) = drivers.get(n.as_str()) else {
                continue;
            };
            match method {
                "tapered_trunks" => {
                    e.insert(n.clone(), sign * length(gap * (slope + 0.011 * gap))?);
                }
                "distributed_load" if gap > 30. && e.len() < 512 => {
                    let Some(prev) = gate["pins"]["A"].as_str() else {
                        continue;
                    };
                    if fan.get(prev) == Some(&1)
                        && drivers.get(prev).is_some_and(|g| g["kind"] == "XOR2")
                        && !e.contains_key(prev)
                        && parts.iter().any(|part| part.spans.contains_key(prev))
                    {
                        e.insert(prev.to_owned(), length(0.5 * gap * slope)?);
                        e.insert(n.clone(), sign * length(gap * 0.65 * slope)?);
                        upstream += 1;
                    }
                }
                "gate_sizing" if resizes.len() < 6 && gate["kind"] == "AND2" => {
                    let Some(instance) = gate["name"].as_str() else {
                        continue;
                    };
                    if let Some(cell) = smaller(t, gate)
                        && p["electrical_eco"]["resize"][instance] == gate["master"]
                    {
                        if resizes.is_empty() {
                            recipe["electrical_eco"] = p["electrical_eco"].clone();
                        }
                        recipe["electrical_eco"]["resize"][instance] = json!(cell);
                        resizes.push(json!({"instance":instance,"from":gate["master"],"to":cell}));
                        let steps = (e[n].abs() as f64 * 0.57 / grid as f64).ceil() as i64;
                        e.insert(n.clone(), sign * steps * grid);
                    }
                }
                _ => (),
            }
        }
        if (method == "gate_sizing" && resizes.is_empty())
            || (method == "distributed_load" && upstream == 0)
        {
            return Err(
                "Portfolio requires eligible drivers and single-fanout predecessor nets".into(),
            );
        }
        let mut tech = t.clone();
        let mut extra = 0;
        for (i, part) in parts.iter().enumerate() {
            let plus = part.balance(&mut e, tracks);
            tech["panel_heights"][i] = json!(pos(&t["panel_heights"][i])? + plus);
            extra += plus;
        }
        let rows = pos(&t["rows"])?;
        if 100 * extra > rows {
            return Err("Preflight exceeds 1% core-area budget".into());
        }
        tech["rows"] = json!(rows + extra);
        let mut row = json!({"id":id,"strategy":method,"guard_ps":guard,"trial_um_per_ps":slope,
            "net_count":e.len(),"added_wire_dbu":e.values().map(|n|n.abs()).sum::<i64>(),
            "extra_rows":extra,"upstream_nets":upstream,"resize":resizes,"release_allowed":false,"status":"PREVIEW"});
        if let Some(out) = out {
            tech["hold_wire_dbu"] = json!(e);
            let path = closure::materialize(db, &out.join(id), p, &tech, &recipe)?;
            row["sha256"] = json!(digest(&read(&path, 1 << 20)?));
            row["project"] = json!(format!("{id}/project.json"));
            row["status"] = json!("PLANNED");
        }
        candidates.push(row);
    }
    let report = json!({"schema":"siliconforge.hold-plan.v1","policy":"mcmm-eco-v1","head":db.current().head,
      "target_ps":goal,"setup_min_ns":1.8,"max_area_pct":1.0,"baseline_hold_ps":timing["hold"]["wns_ns"].as_f64().ok_or("Missing Hold")?*1000.,
      "baseline_binding":timing["binding"],"corner":timing["hold"]["corner"],"startpoint":timing["hold"]["startpoint"],"endpoint":timing["hold"]["endpoint"],
      "model":"post_fill_estimate","release_allowed":false,"dbu_per_micron":dbu as u64,"candidates":candidates,"status":if out.is_some(){"PLANNED"}else{"PREVIEW"}});
    if let Some(out) = out {
        write_json(&out.join("manifest.json"), &report)?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reverse_trunk_before_adding_rows() {
        let b = Band {
            spans: BTreeMap::from([("a".into(), (400, 500)), ("b".into(), (600, 850))]),
            capacity: 1,
            gap: 20,
            x0: 0,
            x1: 1000,
        };
        let mut d = Deltas::from([("a".into(), 200)]);
        assert_eq!(b.balance(&mut d, 4), 0);
        assert_eq!(d["a"], -200);
        let mut d = Deltas::from([("a".into(), 600)]);
        assert_eq!(b.balance(&mut d, 4), 2);
    }
    #[test]
    fn smaller_drive_requires_same_family() {
        let t = json!({"drive_cells":{"AND2":{"low":2,"high":4},"INV":{"x":1}}});
        assert_eq!(
            smaller(&t, &json!({"kind":"AND2","master":"high"})),
            Some("low")
        );
        assert!(smaller(&t, &json!({"kind":"INV","master":"high"})).is_none());
    }
}
