//! The GDS does not need instance names or net properties. Reconcile multisets
//! of coordinates first, then use the sealed routed checkpoint for identity.
use super::*;
use serde::Deserialize;
use sf_core::{CellId, sha256::digest};
use sf_db::{read, safe_path};
use std::collections::BTreeSet;

#[derive(Deserialize)]
struct Assembly<'a> {
    schema: &'a str,
    top: &'a str,
    dbu_per_micron: u32,
    die: Bounds,
    project_sha256: &'a str,
    layout_sha256: &'a str,
    mapped_sha256: &'a str,
    release_allowed: bool,
    #[serde(borrow)]
    instances: Vec<Instance<'a>>,
    #[serde(borrow)]
    wires: Vec<Wire<'a>>,
}
#[derive(Deserialize)]
struct Instance<'a> {
    name: &'a str,
    master: &'a str,
    orient: &'a str,
    role: &'a str,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}
#[derive(Deserialize)]
struct Wire<'a> {
    net: &'a str,
    kind: &'a str,
    layer: [u16; 2],
    rect: Bounds,
}

fn hash(pin: &Value) -> Result<&str> {
    pin.as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| "Missing layout identity".into())
}
fn bounded([x, y, r, t]: Bounds, die: Bounds) -> bool {
    x < r && y < t && x >= die[0] && y >= die[1] && r <= die[2] && t <= die[3]
}
fn name(id: &str) -> bool {
    !id.is_empty() && id.len() <= 1024 && !id.chars().any(char::is_control)
}
fn footprint(i: &Instance<'_>, die: Bounds) -> Result<Bounds> {
    let rect = [
        i.x,
        i.y,
        i.x.checked_add(i.width).ok_or("Instance X overflow")?,
        i.y.checked_add(i.height).ok_or("Instance Y overflow")?,
    ];
    if !bounded(rect, die)
        || !name(i.master)
        || !name(i.name)
        || !name(i.role)
        || !matches!(i.orient, "N" | "FS")
    {
        return Err("Unsupported placement or orientation".into());
    }
    Ok(rect)
}

fn check_instances(top: &sf_core::Cell, a: &Assembly<'_>) -> Result<()> {
    let mut placements = Vec::with_capacity(a.instances.len());
    let mut masters = BTreeSet::new();
    for i in &a.instances {
        let b = footprint(i, a.die)?;
        masters.insert(i.master);
        let fs = i.orient == "FS";
        placements.push((i.master, b[0], if fs { b[3] } else { b[1] }, fs));
    }
    let mut drawn = Vec::with_capacity(a.instances.len());
    for s in &top.instances {
        // Calibre may add separate overlay masters. Their interiors are outside
        // the routed checkpoint's identity and are never counted as placements.
        if !masters.contains(s.target.0.as_str()) {
            continue;
        }
        let t = s.transform.unwrap_or_default();
        if s.array.is_some() || t.degrees() != 0. || t.scale() != 1. {
            return Err("Unexpected transform for a placed master".into());
        }
        drawn.push((
            s.target.0.as_str(),
            i32::try_from(s.origin.x).map_err(|_| "Invalid cell X")?,
            i32::try_from(s.origin.y).map_err(|_| "Invalid cell Y")?,
            t.reflected,
        ));
    }
    placements.sort_unstable();
    drawn.sort_unstable();
    if drawn != placements {
        return Err("Checked GDS placements differ from the routed checkpoint".into());
    }
    Ok(())
}

fn check_routes(top: &sf_core::Cell, a: &Assembly<'_>) -> Result<()> {
    let mut routes = Vec::with_capacity(a.wires.len());
    let mut layers = BTreeSet::new();
    for w in &a.wires {
        if !bounded(w.rect, a.die) || !(name(w.net) || (w.kind == "outline" && w.net.is_empty())) {
            return Err("Invalid route geometry or identity".into());
        }
        routes.push((w.layer, w.rect));
        layers.insert(w.layer);
    }
    let mut drawn = Vec::with_capacity(routes.len());
    for s in &top.shapes {
        let layer = [s.layer, s.datatype];
        if layers.contains(&layer) {
            let b = s.rect;
            let coord = |c| i32::try_from(c).map_err(|_| "GDS coordinate out of range");
            drawn.push((
                layer,
                [
                    coord(b.min.x)?,
                    coord(b.min.y)?,
                    coord(b.max.x)?,
                    coord(b.max.y)?,
                ],
            ));
        }
    }
    routes.sort_unstable();
    drawn.sort_unstable();
    if routes != drawn
        || top
            .polygons
            .iter()
            .any(|p| layers.contains(&[p.layer, p.datatype]))
        || top
            .paths
            .iter()
            .any(|p| layers.contains(&[p.layer, p.datatype]))
    {
        return Err("Checked GDS rectangles differ from the routed checkpoint".into());
    }
    Ok(())
}

fn inspect_gds(bytes: &[u8], a: &Assembly<'_>) -> Result<()> {
    let doc = sf_gds::decode(bytes).map_err(|_| "Cannot decode checked GDS")?;
    let top = CellId(a.top.to_owned());
    if !doc.summaries().get(&top).is_some_and(|s| s.top)
        || doc.summaries().values().filter(|s| s.top).count() != 1
        || (doc.dbu_m() * 1e6 * f64::from(a.dbu_per_micron) - 1.).abs() > 1e-9
    {
        return Err("GDS top or database units differ".into());
    }
    let cell = &doc.layout().cells[&top];
    check_instances(cell, a)?;
    check_routes(cell, a)
}

pub(super) fn load(db: &Path, head: &str, gds: &str) -> Result<Snapshot> {
    let chain = crate::trace::binding::manifests(db, head)?;
    let r4 = &chain[4];
    let summary = &r4["data"]["summary"];
    let r6 = chain
        .get(6)
        .ok_or("ECO comparison requires a checked revision")?;
    let layout = hash(&r4["files"]["artifacts/layout.gds"])?;
    let rtl = hash(&summary["rtl_sha256"])?;
    if hash(&r6["files"]["input.gds"])? != gds
        || r6["data"]["checked_sha256"] != gds
        || chain[4..].iter().any(|r| {
            r["data"]["layout_sha256"] != layout
                || r["data"]["summary"]["layout_sha256"] != layout
                || r["data"]["summary"]["rtl_sha256"] != rtl
                || r["data"]["summary"]["top"] != summary["top"]
        })
    {
        return Err("Layout or verification revision mismatch".into());
    }
    let input = |key: &str, pin: &str, limit: u64| -> Result<Vec<u8>> {
        let bytes = read(&safe_path(db, key)?, limit << 20)?;
        if digest(&bytes) != pin {
            return Err(format!("Changed artifact {key}"));
        }
        Ok(bytes)
    };
    if layout != gds {
        let raw = input(
            "r6/fill-report.json",
            hash(&r6["files"]["fill-report.json"])?,
            1,
        )?;
        let v: Value = serde_json::from_slice(&raw).map_err(|_| "Bad fill manifest")?;
        if v["before"] != layout || v["after"] != gds || v["release_allowed"] != false {
            return Err("Fill report does not bind these layouts".into());
        }
    }
    let bytes = input(
        "r4/artifacts/build.json",
        hash(&r4["files"]["artifacts/build.json"])?,
        512,
    )?;
    let a: Assembly = serde_json::from_slice(&bytes).map_err(|_| "Invalid routed assembly")?;
    if a.schema != "siliconforge.fabric-result.v1"
        || !name(a.top)
        || summary["top"] != a.top
        || a.release_allowed
        || a.layout_sha256 != layout
        || hash(&r4["data"]["project_sha256"])? != a.project_sha256
        || hash(&summary["mapped_sha256"])? != a.mapped_sha256
        || !(1..=1_000_000).contains(&a.dbu_per_micron)
        || summary["dbu_per_micron"] != a.dbu_per_micron
        || !bounded(a.die, a.die)
        || summary["die"] != json!(a.die)
        || a.instances.is_empty()
        || a.instances.len() > 1_500_000
        || a.wires.is_empty()
        || a.wires.len() > 750_000
    {
        return Err("Unbound or unsupported routed assembly".into());
    }
    inspect_gds(&input("r6/input.gds", gds, 512)?, &a)?;
    let mut cells = BTreeMap::new();
    let mut names = std::collections::HashSet::new();
    let mut active_area_dbu2 = 0u64;
    for i in a.instances {
        let rect = footprint(&i, a.die)?;
        if i.role == "active" {
            active_area_dbu2 = active_area_dbu2
                .checked_add((i.width as u64) * (i.height as u64))
                .ok_or("Active area overflow")?;
        }
        let cell = Placement {
            rect,
            master: i.master.into(),
            role: i.role.into(),
            fs: i.orient == "FS",
        };
        if !names.insert(i.name) || cells.insert(placement_id(i.name, &cell), cell).is_some() {
            return Err("Duplicate placement ID or site".into());
        }
    }
    drop(names);
    let routes = a.wires.len();
    let mut nets = BTreeMap::<String, Vec<Mark>>::new();
    for w in a.wires {
        if w.kind == "outline" {
            continue;
        }
        let kind = match w.kind {
            "via" => Kind::Via,
            "trunk" => Kind::Trunk,
            "ring" | "stripe" | "body" | "rail_access" | "access" | "escape" => Kind::Wire,
            _ => return Err("Unsupported wire kind".into()),
        };
        nets.entry(w.net.to_owned()).or_default().push(Mark {
            kind,
            rect: w.rect,
            layer: Some(w.layer),
        });
    }
    Ok(Snapshot {
        top: a.top.into(),
        dbu: a.dbu_per_micron,
        rtl_sha256: rtl.into(),
        design: Design {
            head: head.into(),
            checked_sha256: gds.into(),
            layout_sha256: layout.into(),
            die: a.die,
            instances: cells.len(),
            routes,
            active_area_dbu2,
        },
        cells,
        nets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sf_core::{Point, Rect, Shape, Transform};

    fn example() -> Assembly<'static> {
        Assembly {
            schema: "",
            top: "top",
            dbu_per_micron: 1000,
            die: [0, 0, 100, 100],
            project_sha256: "",
            layout_sha256: "",
            mapped_sha256: "",
            release_allowed: false,
            instances: vec![Instance {
                name: "i",
                master: "X",
                orient: "FS",
                role: "active",
                x: 2,
                y: 3,
                width: 4,
                height: 5,
            }],
            wires: vec![Wire {
                net: "n",
                kind: "via",
                layer: [2, 1],
                rect: [4, 5, 6, 7],
            }],
        }
    }
    #[test]
    fn exact_master_origin_orientation_and_checked_addition() {
        let mut a = example();
        let mut top = sf_core::Cell::default();
        let mut inst = sf_core::Instance::new(CellId("X".into()), Point { x: 2, y: 8 });
        inst.transform = Some(Transform {
            reflected: true,
            ..Default::default()
        });
        top.instances.push(inst);
        check_instances(&top, &a).unwrap();
        top.instances[0].origin.y = 3;
        assert!(check_instances(&top, &a).is_err());
        a.instances[0].x = i32::MAX;
        assert!(footprint(&a.instances[0], a.die).is_err());
    }
    #[test]
    fn missing_duplicate_or_wrong_purpose_fails() {
        let a = example();
        let mut top = sf_core::Cell::default();
        let cut = || Shape {
            layer: 2,
            datatype: 1,
            rect: Rect {
                min: Point { x: 4, y: 5 },
                max: Point { x: 6, y: 7 },
            },
        };
        assert!(check_routes(&top, &a).is_err());
        top.shapes.push(cut());
        check_routes(&top, &a).unwrap();
        top.shapes[0].datatype = 0;
        assert!(check_routes(&top, &a).is_err());
        top.shapes[0].datatype = 1;
        top.shapes.push(cut());
        assert!(check_routes(&top, &a).is_err());
    }
}
