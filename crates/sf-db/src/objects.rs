//! Design-local, deterministic object links for the mapped and physical stages.
//! The object namespace is scoped to one top. Pin and instance IDs come from
//! the netlist. Routed shapes use their integer layer/rectangle identity, so
//! reordering a stream cannot silently reassign a wire ID to other geometry.
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod logic;
mod physical;
#[cfg(test)]
mod tests;

const SCHEMA: &str = "siliconforge.objects.v1";
const MAX_LINKS: usize = 128;
pub(crate) const OBJECT_BUDGET: usize = 1_500_000;
type Result<T> = std::result::Result<T, String>;

#[derive(Default)]
struct Graph {
    nodes: BTreeMap<String, Value>,
    links: BTreeMap<String, BTreeSet<String>>,
    counts: BTreeMap<&'static str, usize>,
}

impl Graph {
    fn add(&mut self, kind: &'static str, name: &str, mut data: Value) -> Result<String> {
        let id = format!("{kind}:{name}");
        if name.is_empty() || id.len() > 512 || !name.bytes().all(|c| c.is_ascii_graphic()) {
            return Err(format!("Invalid {kind} identifier"));
        }
        if self.nodes.len() >= OBJECT_BUDGET || self.nodes.contains_key(&id) {
            return Err(format!("Duplicate object or object limit reached at {id}"));
        }
        data["kind"] = json!(kind);
        data["name"] = json!(name);
        self.nodes.insert(id.clone(), data);
        *self.counts.entry(kind).or_default() += 1;
        Ok(id)
    }

    fn node(&mut self, id: &str) -> Result<&mut Value> {
        self.nodes
            .get_mut(id)
            .ok_or_else(|| format!("Unknown design object {id}"))
    }

    fn link(&mut self, a: &str, b: &str) -> Result<()> {
        if !self.nodes.contains_key(a) || !self.nodes.contains_key(b) || a == b {
            return Err(format!("Invalid design link {a} to {b}"));
        }
        self.links
            .entry(a.to_owned())
            .or_default()
            .insert(b.to_owned());
        self.links
            .entry(b.to_owned())
            .or_default()
            .insert(a.to_owned());
        Ok(())
    }

    fn finish(mut self, mut meta: Value) -> Value {
        for kind in [
            "cell", "port", "inst", "net", "pin", "row", "layer", "wire", "via", "shape",
        ] {
            self.counts.entry(kind).or_default();
        }
        for (id, node) in &mut self.nodes {
            let links = self.links.remove(id).unwrap_or_default();
            node["links"] = Value::Array(links.into_iter().map(Value::String).collect());
        }
        meta["schema"] = json!(SCHEMA);
        meta["counts"] = json!(self.counts);
        meta["total_objects"] = json!(self.nodes.len());
        meta["objects"] = Value::Object(self.nodes.into_iter().collect());
        meta
    }
}

fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// Import one consistent pair of stage outputs. The index records compiler
/// geometry before external process fill. It cannot imply physical signoff.
pub fn index(synth: &Value, build: Option<&Value>) -> Result<Value> {
    let mut graph = Graph::default();
    let logical: logic::Mapped = serde::Deserialize::deserialize(synth)
        .map_err(|e| format!("Malformed synthesis output: {e}"))?;
    logical.insert(&mut graph)?;
    let mut meta = json!({
        "top":logical.top, "stage":"synth", "dbu_per_micron":null,
        "rtl_sha256":synth["rtl_sha256"],"mapped_sha256":synth["mapped_sha256"],
        "signal_count":graph.counts["net"],"active_count":graph.counts["inst"],
        "release_allowed":false
    });
    if let Some(h) = synth.get("hierarchy") {
        rtl_instances(&mut graph, h, logical.top, &mut meta)?;
    }
    if let Some(tree) = synth.get("cts") {
        let groups = tree["groups"].as_array().ok_or("Missing CTS banks")?;
        let mut loaded = std::collections::BTreeSet::new();
        let branches = tree
            .get("branches")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let buffers = tree
            .get("signal_groups")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let mut drivers = BTreeSet::new();
        for (i, group) in groups.iter().chain(branches).chain(buffers).enumerate() {
            let kind = if i < groups.len() {
                "clock"
            } else if i < groups.len() + branches.len() {
                "branch"
            } else {
                "buffer"
            };
            let branch = graph.add(kind, &i.to_string(), group.clone())?;
            for field in ["input", "intermediate", "output"] {
                let n = group[field].as_str().ok_or("Missing clock branch net")?;
                graph.link(&branch, &format!("net:{n}"))?;
            }
            for field in ["drivers", "sinks"] {
                for gate in group[field]
                    .as_array()
                    .ok_or("Missing clock branch gates")?
                {
                    let gate = gate.as_str().ok_or("Invalid CTS gate")?;
                    graph.link(&branch, &format!("inst:{gate}"))?;
                    if field == "drivers" && !drivers.insert(gate) {
                        return Err("Repeated buffer driver".into());
                    }
                    if kind == "clock" && field == "sinks" && !loaded.insert(gate) {
                        return Err("Duplicate CTS sink".into());
                    }
                }
            }
        }
        if loaded.len() != tree["sinks"].as_u64().ok_or("Missing clock sinks")? as usize {
            return Err("Clock sink count mismatch".into());
        }
        meta["cts"] = json!({"banks":groups.len(),"branches":branches.len(),"signal_groups":buffers.len(),"sinks":tree["sinks"],"buffers":tree["buffers"],"depth":tree["depth"],"fanout_limit":tree["fanout_limit"]});
    }
    if let Some(build) = build {
        physical::insert(&mut graph, &logical, build, &mut meta)?;
        if let Some(plan) = build.get("global_route") {
            for (net, channel) in plan["channels"]
                .as_object()
                .ok_or("Missing routing channels")?
            {
                graph.node(&format!("net:{net}"))?["channel_dbu"] = channel.clone();
            }
            let mut summary = plan.clone();
            summary
                .as_object_mut()
                .ok_or("Invalid routing plan")?
                .remove("channels");
            meta["global_route"] = summary;
        }
    }
    Ok(graph.finish(meta))
}

/// Preserve the RTL instance tree separately from flattened standard cells.
/// Connections are HDL words and are never treated as electrical pin IDs.
fn rtl_instances(g: &mut Graph, h: &Value, top: &str, meta: &mut Value) -> Result<()> {
    let nodes = h["instances"].as_array().ok_or("Expected hierarchy")?;
    if h["top"] != top || !(1..=65536).contains(&nodes.len()) {
        return Err("Invalid hierarchy scope".into());
    }
    let mut definitions = BTreeSet::new();
    let mut depth = 0;
    for (i, n) in nodes.iter().enumerate() {
        let path = n["path"].as_str().ok_or("Missing hierarchical path")?;
        let module = n["module"].as_str().ok_or("Missing module name")?;
        let connections = n["connections"]
            .as_object()
            .ok_or("Missing port bindings")?;
        if module.is_empty()
            || connections
                .values()
                .any(|v| v.as_str().is_none_or(str::is_empty))
        {
            return Err("Invalid HDL port or module".into());
        }
        let parent = if i == 0 {
            if path != top || module != top || !connections.is_empty() {
                return Err("Invalid hierarchy root".into());
            }
            format!("cell:{top}")
        } else {
            let (up, local) = path.rsplit_once('.').ok_or("Missing instance parent")?;
            if local.is_empty() {
                return Err("Missing instance".into());
            }
            format!("rtl:{up}")
        };
        let id = g.add(
            "rtl",
            path,
            json!({"module":module,"connections":connections,"role":"elaborated_instance"}),
        )?;
        g.link(&id, &parent)?;
        definitions.insert(module);
        depth = depth.max(path.split('.').count());
    }
    if h["definitions"] != definitions.len() {
        return Err("Inconsistent module definitions".into());
    }
    meta["hierarchy"] =
        json!({"definitions":definitions.len(),"instances":nodes.len(),"depth":depth});
    Ok(())
}

/// Bounded overview without the adjacency map.
pub fn summary(index: &Value) -> Value {
    let mut out = json!({});
    for key in [
        "schema",
        "top",
        "stage",
        "dbu_per_micron",
        "counts",
        "total_objects",
        "signal_count",
        "active_count",
        "hierarchy",
        "cts",
        "global_route",
        "rtl_sha256",
        "mapped_sha256",
        "layout_sha256",
        "die",
        "release_allowed",
    ] {
        if let Some(value) = index.get(key) {
            out[key] = value.clone();
        }
    }
    out
}

/// Read a single object and a stable prefix of its neighboring IDs. No
/// recursive traversal or filenames are accepted from the caller.
pub fn query(index: &Value, id: &str) -> Result<Value> {
    if index["schema"] != SCHEMA || id.len() > 512 || !id.contains(':') {
        return Err("Expected an object index and a qualified ID".into());
    }
    let objects = &index["objects"];
    let node = objects.get(id).ok_or("Unknown design object")?;
    let links = node["links"].as_array().ok_or("Missing object links")?;
    let (kind, name) = id.split_once(':').ok_or("Invalid object ID")?;
    if node["kind"] != kind
        || node["name"] != name
        || links
            .iter()
            .take(MAX_LINKS)
            .any(|v| v.as_str().and_then(|s| objects.get(s)).is_none())
    {
        return Err("Inconsistent object data".into());
    }
    let mut out = json!({
        "schema":"siliconforge.object.v1", "top":index["top"], "stage":index["stage"],
        "dbu_per_micron":index["dbu_per_micron"], "id":id,
        "links":&links[..links.len().min(MAX_LINKS)], "link_count":links.len(),
        "truncated":links.len()>MAX_LINKS,
    });
    for (k, v) in node.as_object().ok_or("Bad object")? {
        if k != "links" {
            out[k] = v.clone();
        }
    }
    Ok(out)
}
