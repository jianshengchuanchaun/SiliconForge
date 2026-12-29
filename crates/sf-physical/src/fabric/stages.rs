//! Counter module boundaries. Keep the synchronous API and resumable jobs on
//! the same operators. Each operator consumes the last stored revision.
//! The database owns revision trust and publication. The stage checksum binds
//! payload bytes to the expected predecessor, not to the identity of its author.
use super::*;

const SCHEMA: &str = "siliconforge.fabric-stage.v1";

struct Inputs {
    project: Project,
    pin: String,
    t: Tech,
    rtl: Vec<u8>,
    map: Vec<u8>,
    lib: Vec<u8>,
}

impl Inputs {
    fn open(project: &Path, out: &Path, expected: Option<&str>) -> Result<Self> {
        if out.try_exists().map_err(|e| e.to_string())? {
            return Err("Expected a new destination".into());
        }
        Self::load_project(project, expected)
    }
    fn load_project(project: &Path, expected: Option<&str>) -> Result<Self> {
        let input = load(project, 1)?;
        if expected.is_some_and(|s| s != digest(&input)) {
            return Err("Counter project changed after binding".into());
        }
        let p: Project = json_input(&input)?;
        if !matches!(
            p.schema.as_str(),
            "siliconforge.counter-project.v1" | "siliconforge.rtl-project.v1"
        ) || p.sha256.len() != 4
        {
            return Err("Expected a pinned counter project and new destination".into());
        }
        let root = project.canonicalize().map_err(|e| e.to_string())?;
        let root = root.parent().ok_or("Missing project directory")?;
        let read = |name: &str, max: u64| -> Result<Vec<u8>> {
            let bytes = load(&child(root, name)?, max)?;
            if p.sha256.get(name) != Some(&digest(&bytes)) {
                return Err(format!("Unpinned or changed input {name}"));
            }
            Ok(bytes)
        };
        let rtl = read(&p.rtl, 1)?;
        let map = read(&p.map, 1)?;
        let lib = read(&p.library, 512)?;
        let tech = read(&p.tech, 2)?;
        let t: Tech = json_input(&tech)?;
        if t.library_sha256 != digest(&lib) {
            return Err("Master stream changed".into());
        }

        Ok(Self {
            project: p,
            pin: digest(&input),
            t,
            rtl,
            map,
            lib,
        })
    }
}

struct Design<'a> {
    input: &'a Inputs,
    synth: Value,
    c: Circuit,
    layout: Layout,
    die: Bbox,
    signals: usize,
}

impl<'a> Design<'a> {
    fn from_synth(input: &'a Inputs, s: Value) -> Result<Self> {
        let verilog = s["mapped_verilog"]
            .as_str()
            .ok_or("Missing mapped circuit")?;
        if s["schema"] != "siliconforge.synthesis.v1"
            || s["stage"] != "mapped"
            || s["release_allowed"] != false
            || s["verification"]["status"] != "PASS"
            || s["mapped_sha256"] != digest(verilog.as_bytes())
            || s["rtl_sha256"] != input.project.sha256[&input.project.rtl]
            || s["map_sha256"] != input.project.sha256[&input.project.map]
        {
            return Err("RTL, map or transition proof mismatch".into());
        }
        let c: Circuit = serde_json::from_value(s.clone()).map_err(|e| e.to_string())?;
        let t = &input.t;
        t.validate(&c)?;
        let signals = c
            .instances
            .iter()
            .flat_map(|g| g.pins.values())
            .collect::<BTreeSet<_>>()
            .len();
        if !(1..=32_768).contains(&signals) {
            return Err("Invalid signal count".into());
        }
        // The router allocates one horizontal track per signal, top first.
        let low = t.y(0) - (signals / 2) as i64 * t.track;
        let high = t.y(t.rows) + signals.div_ceil(2) as i64 * t.track;
        let gap = 3 * t.ring_gap;
        let die = [t.origin[0] - gap, low - gap, t.right() + gap, high + gap];
        Ok(Self {
            input,
            synth: s,
            c,
            layout: Layout::default(),
            die,
            signals,
        })
    }

    fn synthesize(input: &'a Inputs) -> Result<Self> {
        let mut mapped = crate::synthesis::compile(&input.rtl, &input.map)?;
        if (input.project.source_repeaters || !input.project.repeat_nets.is_empty())
            && input.project.repeater_master.is_none()
        {
            return Err("Source repeaters require an explicit repeater master".into());
        }
        if input.project.repeater_master.is_some() && input.project.signal_fanout.is_none() {
            return Err("Repeater master requires signal_fanout".into());
        }
        if let Some(limit) = input.project.cts_fanout {
            if let Some(fanout) = input.project.signal_fanout {
                crate::synthesis::cts::insert_buffered(
                    &mut mapped,
                    &input.map,
                    limit,
                    &input.project.hold_pairs,
                    fanout,
                    input.project.repeater_master.as_deref(),
                    (input.project.source_repeaters, &input.project.repeat_nets),
                )?;
            } else {
                crate::synthesis::cts::insert(
                    &mut mapped,
                    &input.map,
                    limit,
                    &input.project.hold_pairs,
                )?;
            }
        } else if !input.project.hold_pairs.is_empty() || input.project.signal_fanout.is_some() {
            return Err("Hold and signal buffers require a defined clock tree".into());
        }
        if let Some(plan) = &input.project.electrical_eco {
            crate::synthesis::electrical::apply(
                &mut mapped,
                &input.map,
                &input.t.drive_cells,
                &input.t.drive_outputs,
                plan,
            )?;
        }
        Self::from_synth(input, mapped)
    }

    fn resume(input: &'a Inputs, previous: &Value, expected: &str) -> Result<Self> {
        if previous["schema"] != SCHEMA
            || previous["phase"] != expected
            || previous["project_sha256"] != input.pin
            || previous["state_sha256"] != checksum(previous)?
        {
            return Err("Wrong predecessor, changed project or invalid checkpoint".into());
        }
        let mut design = Self::from_synth(input, previous["synth"].clone())?;
        let build = &previous["build"];
        if expected == "synth" {
            if !build.is_null() {
                return Err("Unexpected synthesized geometry".into());
            }
        } else {
            design.layout = serde_json::from_value(build.clone()).map_err(|e| e.to_string())?;
            design.validate_checkpoint(expected)?;
            let t = &input.t;
            if t.global_route {
                let plan = design
                    .layout
                    .global_route
                    .as_ref()
                    .ok_or("Missing global plan")?;
                plan.check(t, &design.c, &design.layout)?;
                design.die = plan.die(t);
            } else if design.layout.global_route.is_some() {
                return Err("Unexpected global plan".into());
            }
            if &design.checkpoint_build(expected, &design.report(None)) != build {
                return Err("Build metadata differs from the pinned circuit or technology".into());
            }
        }
        Ok(design)
    }

    fn validate_checkpoint(&self, phase: &str) -> Result<()> {
        let t = &self.input.t;
        let l = &self.layout;
        if !(1..=850_000).contains(&l.instances.len())
            || (phase == "place" && (!l.wires.is_empty() || !l.labels.is_empty()))
            || (phase == "route" && (l.wires.is_empty() || l.labels.is_empty()))
        {
            return Err("Incomplete or out-of-order physical checkpoint".into());
        }
        let mut mapped = self.c.instances.iter();
        let mut access = l.pin_access.iter();
        let mut names = BTreeSet::new();
        let mut counts = BTreeMap::new();
        let mut expected_taps = BTreeSet::new();
        for x in t.tap_columns()? {
            expected_taps.extend((0..t.rows).map(|row| (row, x)));
        }
        for i in &l.instances {
            if !names.insert(&i.name)
                || t.masters.get(&i.master).is_none_or(|m| m.width != i.width)
                || i.height != t.height
                || i.row > t.rows
                || i.x < t.origin[0]
                || i.x > t.right() - i.width
                || (i.x - t.origin[0]) % t.site != 0
            {
                return Err("Invalid checkpoint placement".into());
            }
            *counts.entry(i.role.clone()).or_insert(0usize) += 1;
            if i.role == "tap"
                && (i.master != t.tap
                    || !expected_taps.remove(&(i.row, i.x))
                    || i.y != t.y(i.row)
                    || i.orient != if i.row % 2 == 0 { "N" } else { "FS" })
            {
                return Err("Body contact missing from its reserved site".into());
            }
            if i.role == "active" {
                let g = mapped.next().ok_or("Extra mapped instance")?;
                if g.master != i.master
                    || g.name != i.name
                    || i.row >= t.rows
                    || i.y != t.y(i.row)
                    || i.orient != if i.row % 2 == 0 { "N" } else { "FS" }
                {
                    return Err("Logical and physical instances differ".into());
                }
                for (pin, net) in &g.pins {
                    if access.next() != Some(&PinAccess::new(t, g, pin, net, i.x, i.row)) {
                        return Err("Access point does not belong to the placed logical pin".into());
                    }
                }
            }
        }
        if !expected_taps.is_empty()
            || mapped.next().is_some()
            || access.next().is_some()
            || counts != l.count
        {
            return Err("Incomplete placement or pin bindings".into());
        }
        Ok(())
    }

    fn place(&mut self) -> Result<()> {
        self.layout.place(&self.input.t, &self.c)?;
        if let Some(p) = &self.layout.global_route {
            self.die = p.die(&self.input.t);
        }
        Ok(())
    }

    fn route(&mut self) -> Result<()> {
        let t = &self.input.t;
        let layout = &mut self.layout;
        let (low, high) = layout.route(t, &self.c)?;
        layout.power(t, low, high)?;
        layout.finish_route(t, self.die)?;
        let gap = 3 * t.ring_gap;
        let die = [t.origin[0] - gap, low - gap, t.right() + gap, high + gap];
        if die != self.die {
            return Err("Routing capacity differs from placement".into());
        }
        if let Some(layer) = t.outline {
            layout.draw("", "outline", layer, die)
        }
        if !t.density.is_empty() {
            let mut d = json!({"density":t.density});
            crate::density::expand(&mut d)?;
            #[derive(Deserialize)]
            struct Tile {
                layer: Layer,
                rect: Bbox,
            }
            let tiles: Vec<Tile> =
                serde_json::from_value(d["boxes"].take()).map_err(|e| e.to_string())?;
            for b in tiles {
                if t.metals.contains(&b.layer) || t.vias.contains(&b.layer) {
                    return Err("Use a distinct fill datatype".into());
                }
                layout.draw("", "dummy", b.layer, b.rect);
            }
        }

        Ok(())
    }

    fn report(&self, hash: Option<&str>) -> Value {
        let (t, c, layout, die, s) = (&self.input.t, &self.c, &self.layout, self.die, &self.synth);
        let mut geometry = BTreeMap::<&str, usize>::new();
        for w in &layout.wires {
            *geometry.entry(&w.kind).or_default() += 1;
        }
        let mut result = json!({
            "schema":"siliconforge.fabric-result.v1",
            "top":c.top, "dbu_per_micron":t.dbu_per_micron,
            "rows":t.rows, "die":die, "origin":t.origin,
            "row_sites":t.row_sites, "site":t.site, "height":t.height,
            "layout_sha256":hash, "project_sha256":self.input.pin,
            "input_sha256":self.input.project.sha256,
            "mapped_sha256":s["mapped_sha256"], "functional":s["verification"],
            "counts":layout.count, "geometry":geometry,
            "ports":c.ports, "signals":self.signals,
            "verification":{"drc":"NOT_RUN","lvs":"NOT_RUN","erc":"NOT_RUN"},
            "release_allowed":false
        });
        if let Some(tree) = s.get("cts") {
            result["cts"] = tree.clone();
        }
        if let Some(p) = &layout.global_route {
            result["global_route"] = json!(p);
        }
        result
    }

    fn details(&self, report: &Value) -> Value {
        let layout = &self.layout;
        let mut detail = report.clone();
        detail["instances"] = json!(layout.instances);
        detail["wires"] = json!(layout.wires);
        detail["labels"] = json!(layout.labels);

        detail
    }

    fn checkpoint_build(&self, phase: &str, report: &Value) -> Value {
        let mut detail = self.details(report);
        detail["stage"] = json!(phase);
        detail["pin_access"] = json!(self.layout.pin_access);
        detail
    }

    fn stream(&self, out: &Path) -> Result<Value> {
        let (t, c, layout, die, s) = (&self.input.t, &self.c, &self.layout, self.die, &self.synth);
        layout.check_hold_wires(t)?;
        let spec = Assembly {
            top: c.top.clone(),
            dbu_per_micron: t.dbu_per_micron,
            die,
            instances: layout
                .instances
                .iter()
                .map(|i| Placed {
                    name: i.name.clone(),
                    master: i.master.clone(),
                    x: i.x,
                    y: i.y,
                    width: i.width,
                    height: i.height,
                    orient: i.orient.clone(),
                })
                .collect(),
            boxes: layout
                .wires
                .iter()
                .map(|w| StreamBox {
                    layer: w.layer[0],
                    datatype: w.layer[1],
                    rect: w.rect,
                })
                .collect(),
            labels: layout
                .labels
                .iter()
                .map(|l| StreamLabel {
                    layer: l.layer[0],
                    texttype: l.layer[1],
                    x: l.at[0],
                    y: l.at[1],
                    text: l.text.clone(),
                })
                .collect(),
        };
        let doc = sf_gds::decode(&self.input.lib).map_err(|e| e.to_string())?;
        let data = sf_gds::assemble(doc, spec)?.encode();

        let report = self.report(Some(&digest(&data)));
        let detail = self.details(&report);
        fs::create_dir(out).map_err(|e| e.to_string())?;
        save(&out.join("synth.json"), s.to_string().as_bytes())?;
        save(
            &out.join("mapped.v"),
            s["mapped_verilog"]
                .as_str()
                .ok_or("Missing netlist")?
                .as_bytes(),
        )?;
        save(&out.join("build.json"), detail.to_string().as_bytes())?;
        save(&out.join("layout.gds"), &data)?;
        save(&out.join("result.json"), report.to_string().as_bytes())?;

        Ok(report)
    }
}

fn checksum(state: &Value) -> Result<String> {
    let bytes = serde_json::to_vec(&(
        &state["schema"],
        &state["phase"],
        &state["project_sha256"],
        &state["synth"],
        &state["build"],
    ))
    .map_err(|e| e.to_string())?;
    Ok(digest(&bytes))
}

/// Measure peak demand on a trial legalization, before allocating C2
/// tracks. Preserve the number of panels; convert demand into an even
/// height with four tracks for panel seams. The complete route remains
/// mandatory because the revised panel heights can change placement.
pub fn estimate_panel_heights(project: &Path, minimum: usize) -> Result<Vec<usize>> {
    let input = Inputs::load_project(project, None)?;
    let design = Design::synthesize(&input)?;
    let t = &input.t;
    if t.panel_rows.is_none() || !(4..=1024).contains(&minimum) || !minimum.is_multiple_of(2) {
        return Err("Expected a panel design and even minimum row count".into());
    }
    let c = &design.c;
    let mut order = panel::register_order(c, false, t.register_span_pct > 0);
    panel::cluster_buffers(c, &mut order);
    panel::relax_regions(t, c, &mut order);
    let mut layout = Layout::default();
    layout.legalize(t, c, &order, true)?;
    if congestion::enabled(t) {
        global::canonicalize(c, &mut layout);
        congestion::refine(t, c, &mut layout);
    }
    let mut heights = vec![];
    for demand in panel::pressure(t, c, &layout.pin_access) {
        let pairs = ((demand as u64 + 4) * t.track as u64).div_ceil(2 * t.height as u64);
        if pairs > 512 {
            return Err("Excessive panel demand".into());
        }
        heights.push(minimum.max(2 * pairs as usize));
    }
    if heights.iter().sum::<usize>() > 1024 {
        return Err("Panel estimate exceeds row limit".into());
    }
    Ok(heights)
}

/// Advance exactly one module. `out` is a new, caller-owned revision folder.
/// The caller persists the returned JSON. Only stream emits the five original
/// compile artifacts, so no partial GDS can be mistaken for the final layout.
pub fn stage(project: &Path, phase: &str, previous: Option<&Value>, out: &Path) -> Result<Value> {
    let input = Inputs::open(project, out, None)?;
    let mut design = match (phase, previous) {
        ("synth", None) => Design::synthesize(&input)?,
        ("place", Some(state)) => Design::resume(&input, state, "synth")?,
        ("route", Some(state)) => Design::resume(&input, state, "place")?,
        ("stream", Some(state)) => Design::resume(&input, state, "route")?,
        _ => return Err("Expected synth, place, route, stream in order".into()),
    };
    let report = match phase {
        "place" => {
            design.place()?;
            design.report(None)
        }
        "route" => {
            design.route()?;
            design.report(None)
        }
        "stream" => design.stream(out)?,
        _ => Value::Null,
    };
    let build = if phase == "synth" {
        Value::Null
    } else {
        design.checkpoint_build(phase, &report)
    };
    let mut state = json!({
        "schema":SCHEMA, "phase":phase, "project_sha256":input.pin,
        "synth":design.synth, "build":build
    });
    state["state_sha256"] = json!(checksum(&state)?);
    if phase != "stream" {
        fs::create_dir(out).map_err(|e| e.to_string())?;
    }
    Ok(state)
}

/// Compile a synchronous counter into a real hierarchical library. The row
/// plan is technology-bound. No implicit checker or model is launched here.
pub fn compile(project: &Path, out: &Path) -> Result<Value> {
    compile_pinned(project, out, None)
}

pub fn compile_pinned(project: &Path, out: &Path, expected: Option<&str>) -> Result<Value> {
    let input = Inputs::open(project, out, expected)?;
    if input.project._timing.is_some() {
        return Err(
            "Use db build to preserve timing constraints and analyze this RTL project".into(),
        );
    }
    let mut design = Design::synthesize(&input)?;
    design.place()?;
    design.route()?;
    design.stream(out)
}
