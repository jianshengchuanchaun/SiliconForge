//! Borrow only the routed fabric fields. Decoding the full object index would
//! materialize all fill instances even for a two-pin timing query.
use super::*;
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Checkpoint<'a> {
    schema: &'a str,
    phase: &'a str,
    project_sha256: &'a str,
    #[serde(borrow)]
    build: Fabric<'a>,
}

#[derive(Deserialize)]
struct Fabric<'a> {
    schema: &'a str,
    stage: &'a str,
    top: &'a str,
    project_sha256: &'a str,
    layout_sha256: &'a str,
    mapped_sha256: &'a str,
    release_allowed: bool,
    dbu_per_micron: u32,
    die: [i64; 4],
    #[serde(borrow)]
    pin_access: Vec<Pin<'a>>,
    #[serde(borrow)]
    labels: Vec<Port<'a>>,
    #[serde(borrow)]
    wires: Vec<Wire<'a>>,
}

#[derive(Deserialize)]
struct Pin<'a> {
    instance: &'a str,
    pin: &'a str,
    net: &'a str,
    at: [i64; 2],
}

#[derive(Deserialize)]
struct Port<'a> {
    text: &'a str,
    at: [i64; 2],
}

#[derive(Deserialize)]
struct Wire<'a> {
    net: &'a str,
    kind: &'a str,
    layer: [u16; 2],
    rect: [i64; 4],
}

fn inside([x, y]: [i64; 2], [l, b, r, t]: [i64; 4]) -> bool {
    (l..=r).contains(&x) && (b..=t).contains(&y)
}

fn nodes(path: &[Value]) -> Result<Vec<TraceNode>> {
    path.iter()
        .map(|p| {
            let id = label(&p["id"])?;
            let net = label(&p["net"])?;
            let instance = if let Some(pin) = id.strip_prefix("pin:") {
                let (name, terminal) = pin.rsplit_once('/').ok_or("Invalid pin ID")?;
                if name.is_empty() || terminal.is_empty() {
                    return Err("Empty instance or pin".into());
                }
                Some(name.to_owned())
            } else if id.strip_prefix("port:") == Some(net) {
                None
            } else {
                return Err("Unrecognized STA object".into());
            };
            Ok(TraceNode {
                id: id.into(),
                net: net.into(),
                instance,
                anchor: None,
                boxes: Vec::new(),
                shape_ids: Vec::new(),
            })
        })
        .collect()
}

fn anchor(node: &mut TraceNode, net: &str, at: [i64; 2], die: [i64; 4]) -> Result<()> {
    if node.net != net || !inside(at, die) || node.anchor.replace(at).is_some() {
        return Err(format!(
            "Ambiguous, invalid or wrong-net terminal {}",
            node.id
        ));
    }
    Ok(())
}

fn map_nodes(result: &mut PathTrace, b: Fabric<'_>) -> Result<()> {
    let mut ids = BTreeMap::new();
    let mut nets = BTreeMap::<String, Vec<usize>>::new();
    let mut incoming = BTreeSet::new();
    for (i, node) in result.nodes.iter().enumerate() {
        if ids.insert(node.id.clone(), i).is_some() {
            return Err("Repeated STA node ID".into());
        }
        nets.entry(node.net.clone()).or_default().push(i);
    }
    for pin in b.pin_access {
        if nets.contains_key(pin.net) {
            incoming.insert((pin.instance, pin.net));
        }
        if let Some(&i) = ids.get(&format!("pin:{}/{}", pin.instance, pin.pin)) {
            anchor(&mut result.nodes[i], pin.net, pin.at, b.die)?;
        }
    }
    for port in b.labels {
        if let Some(&i) = ids.get(&format!("port:{}", port.text)) {
            anchor(&mut result.nodes[i], port.text, port.at, b.die)?;
        }
    }
    // The STA chain reports driver pins, then one final receiving terminal.
    // Check that each subsequent instance actually receives the preceding net.
    for pair in result.nodes.windows(2) {
        let previous = pair[0].net.as_str();
        let next = &pair[1];
        if next.anchor.is_some()
            && !match next.instance.as_deref() {
                Some(inst) => incoming.contains(&(inst, previous)),
                None => next.net == previous,
            }
        {
            return Err(format!("Disconnected timing hop to {}", next.id));
        }
    }
    let mut total = 0usize;
    let mut bounds = [i64::MAX, i64::MAX, i64::MIN, i64::MIN];
    for wire in b.wires {
        let Some(indices) = nets.get(wire.net) else {
            continue;
        };
        let [l, bottom, r, t] = wire.rect;
        if l >= r || bottom >= t || !inside([l, bottom], b.die) || !inside([r, t], b.die) {
            return Err("Routed rectangle outside die".into());
        }
        let kind = match wire.kind {
            "via" => "via",
            "access" | "trunk" | "escape" => "wire",
            _ => return Err("Non-signal geometry on timing net".into()),
        };
        let [layer, datatype] = wire.layer;
        let id = format!("{kind}:{layer}/{datatype}@{l},{bottom},{r},{t}");
        for &i in indices {
            total += 1;
            if total > 100_000 {
                return Err("Trace geometry exceeds display limit".into());
            }
            let node = &mut result.nodes[i];
            node.boxes.push(wire.rect);
            node.shape_ids.push(id.clone());
        }
        bounds = [
            bounds[0].min(l),
            bounds[1].min(bottom),
            bounds[2].max(r),
            bounds[3].max(t),
        ];
    }
    if total == 0 {
        return Err("No routed geometry for selected path".into());
    }
    for n in &result.nodes {
        if n.anchor.is_none() || n.boxes.is_empty() {
            result.missing.push(n.id.clone());
        }
        if let Some([x, y]) = n.anchor {
            bounds = [
                bounds[0].min(x),
                bounds[1].min(y),
                bounds[2].max(x),
                bounds[3].max(y),
            ];
        }
    }
    result.bounds = bounds;
    Ok(())
}

pub(super) fn locate(
    result: &mut PathTrace,
    bytes: &[u8],
    snapshot: &binding::Snapshot,
    path: &[Value],
) -> Result<()> {
    let state: Checkpoint<'_> =
        serde_json::from_slice(bytes).map_err(|_| "Invalid routing checkpoint")?;
    let b = state.build;
    let evidence = &snapshot.timing["binding"];
    if state.schema != "siliconforge.fabric-stage.v1"
        || state.phase != "stream"
        || evidence["project_sha256"] != state.project_sha256
        || b.project_sha256 != state.project_sha256
        || b.schema != "siliconforge.fabric-result.v1"
        || b.stage != "stream"
        || b.release_allowed
        || b.top != result.top
        || evidence["layout_sha256"] != b.layout_sha256
        || evidence["mapped_sha256"] != b.mapped_sha256
        || b.dbu_per_micron != result.dbu_per_micron
        || b.die != snapshot.die
        || b.die.iter().any(|v| i32::try_from(*v).is_err())
        || b.pin_access.len() > 750_000
        || b.wires.len() > 750_000
    {
        return Err("Routing checkpoint and STA have different identities".into());
    }
    result.nodes = nodes(path)?;
    map_nodes(result, b)
}
