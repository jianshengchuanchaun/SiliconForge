//! Read only the pinned artifacts needed for an engineering view. The large
//! object index is never decoded here. Tracing goes through the DB CLI.
use super::*;
use serde::Deserialize;
use sf_core::sha256::digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Component;

type Result<T> = std::result::Result<T, String>;

fn path(root: &Path, file: &str) -> Result<PathBuf> {
    if file.is_empty()
        || file.contains(['\\', ':'])
        || file.chars().any(char::is_control)
        || file
            .split('/')
            .any(|s| s.is_empty() || s.ends_with([' ', '.']))
        || !Path::new(file)
            .components()
            .all(|p| matches!(p, Component::Normal(_)))
    {
        return Err(format!("工程内只允许相对路径  {file}"));
    }
    let mut p = root.to_path_buf();
    for part in file.split('/') {
        p.push(part);
        if p.is_symlink() {
            return Err(format!("拒绝链接文件  {file}"));
        }
    }
    Ok(p)
}
fn read(file: &Path, mb: u64) -> Result<Vec<u8>> {
    let mut data = vec![];
    let limit = mb << 20;
    let err = |e: std::io::Error| format!("{}  {e}", file.display());
    let m = file.symlink_metadata().map_err(err)?;
    if !m.is_file() || m.len() > limit {
        return Err(format!("文件无效或过大  {}", file.display()));
    }
    File::open(file)
        .map_err(err)?
        .take(limit + 1)
        .read_to_end(&mut data)
        .map_err(err)?;
    if data.len() as u64 != m.len() {
        return Err("读取期间文件发生变化，请刷新".into());
    }
    Ok(data)
}
fn pinned(root: &Path, file: &str, pin: &Value, mb: u64) -> Result<Vec<u8>> {
    let data = read(&path(root, file)?, mb)?;
    if pin != &digest(&data) {
        return Err(format!("文件与工程摘要不符  {file}"));
    }
    Ok(data)
}
fn parse(data: &[u8]) -> Result<Value> {
    serde_json::from_slice(data).map_err(|e| format!("无法解析 JSON  {e}"))
}
fn write(root: &Path, file: &str, bytes: &[u8]) -> Result<()> {
    let p = path(root, file)?;
    let dest = p.parent().ok_or("无效输出路径")?;
    fs::create_dir_all(dest)
        .and_then(|_| File::create_new(&p))
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|e| format!("无法写入 {}  {e}", p.display()))
}

#[derive(Clone)]
pub(crate) struct Inputs {
    pub root: PathBuf,
    snapshot: bool,
    pub sha: String,
    pub project: Value,
    pub rtl: String,
    pub tech: Value,
    pub map: Value,
}
impl Inputs {
    pub(crate) fn load(file: &Path, snapshot: bool) -> Result<Self> {
        let src = read(file, 1)?;
        let p = parse(&src)?;
        if !matches!(
            p["schema"].as_str(),
            Some("siliconforge.rtl-project.v1" | "siliconforge.counter-project.v1")
        ) || p["sha256"].as_object().map(|m| m.len()) != Some(4)
        {
            return Err("请选择 SiliconForge RTL 工程的 project.json".into());
        }
        let root = file.parent().ok_or("缺少工程目录")?;
        let mut names = BTreeSet::from(["project.json".to_owned()]);
        for key in ["rtl", "tech", "map", "library"] {
            let name = p[key].as_str().ok_or("缺少工程输入路径")?;
            path(root, name)?;
            if !names.insert(name.to_ascii_lowercase()) || !p["sha256"][name].is_string() {
                return Err("工程文件重复或缺少 SHA-256".into());
            }
        }
        if let Some(t) = p.get("timing") {
            for key in ["sdc", "library"] {
                let name = t[key].as_str().ok_or("时序文件路径无效")?;
                path(root, name)?;
                if !names.insert(name.to_ascii_lowercase()) {
                    return Err("时序文件名重复".into());
                }
            }
        }
        let input = |key: &str| {
            let name = p[key].as_str().ok_or("缺少工程输入路径")?;
            pinned(
                root,
                name,
                &p["sha256"][name],
                if key == "tech" { 2 } else { 1 },
            )
        };
        let rtl = String::from_utf8(input("rtl")?).map_err(|_| "RTL 要求 UTF-8 文本")?;
        let tech = parse(&input("tech")?)?;
        let map = parse(&input("map")?)?;
        if tech["schema"] != "siliconforge.fabric.v1"
            || tech["library_sha256"]
                != p["sha256"][p["library"].as_str().ok_or("缺少单元库路径")?]
            || !tech["rows"].is_u64()
            || !tech["row_sites"].is_u64()
        {
            return Err("工艺模板缺少有效行参数".into());
        }
        Ok(Self {
            root: root.to_path_buf(),
            snapshot,
            sha: digest(&src),
            project: p,
            rtl,
            tech,
            map,
        })
    }
    /// Copy pinned assets to a brand new directory. Publish the project last.
    pub(super) fn save(&self, dest: &Path, draft: &Draft) -> Result<PathBuf> {
        if draft.rtl.trim().is_empty() || draft.rtl.len() > 1 << 20 {
            return Err("RTL 内容为空或超过 1 MiB".into());
        }
        let mut p = self.project.clone();
        let mut tech = self.tech.clone();
        draft.apply(&mut p, &mut tech)?;
        let mut assets = vec![];
        for key in ["rtl", "tech", "map", "library"] {
            let name = self.project[key].as_str().ok_or("输入字段缺失")?;
            let mut data = pinned(
                &self.root,
                name,
                &p["sha256"][name],
                if key == "library" { 512 } else { 2 },
            )?;
            match key {
                "rtl" => data = draft.rtl.as_bytes().to_vec(),
                "tech" if tech != self.tech => {
                    data = serde_json::to_vec_pretty(&tech).map_err(|e| e.to_string())?
                }
                _ => {}
            }
            p["sha256"][name] = Value::String(digest(&data));
            assets.push((name, data));
        }
        if let Some(t) = self.project.get("timing") {
            for (k, snapshot, mb) in [
                ("sdc", "constraints.sdc", 1),
                ("library", "timing-library.json", 32),
            ] {
                let name = t[k].as_str().ok_or("缺少时序输入")?;
                let (root, file) = if self.snapshot {
                    (self.root.parent().ok_or("缺少输入快照")?, snapshot)
                } else {
                    (self.root.as_path(), name)
                };
                assets.push((name, pinned(root, file, &t[format!("{k}_sha256")], mb)?));
            }
        }
        let content = serde_json::to_vec_pretty(&p).map_err(|e| e.to_string())?;
        fs::create_dir(dest).map_err(|e| format!("请选择一个新的副本名称  {e}"))?;
        for (file, data) in assets {
            write(dest, file, &data)?;
        }
        write(dest, "project.json", &content)?;
        Ok(dest.join("project.json"))
    }
}
#[derive(Clone, Default)]
pub(super) struct Draft {
    pub rtl: String,
    pub rows: u64,
    pub sites: u64,
    pub clock: u64,
    pub signal: u64,
    pub margin: u64,
}
impl Draft {
    pub fn new(d: &Inputs) -> Self {
        Self {
            rtl: d.rtl.clone(),
            rows: d.tech["rows"].as_u64().unwrap_or(0),
            sites: d.tech["row_sites"].as_u64().unwrap_or(0),
            clock: d.project["cts_fanout"].as_u64().unwrap_or(0),
            signal: d.project["signal_fanout"].as_u64().unwrap_or(0),
            margin: d.tech["channel_margin"].as_u64().unwrap_or(0),
        }
    }
    fn apply(&self, p: &mut Value, t: &mut Value) -> Result<()> {
        if !(2..=1024).contains(&self.rows)
            || !(1..=50_000).contains(&self.sites)
            || t["site"]
                .as_u64()
                .and_then(|v| v.checked_mul(self.sites))
                .is_none_or(|w| w > 500_000_000)
        {
            return Err("行数或站点数超出范围".into());
        }
        if t["rows"] != self.rows
            && (t["panel_heights"].as_array().is_some_and(|a| !a.is_empty())
                || t["panel_rows"]
                    .as_u64()
                    .is_some_and(|n| n == 0 || !self.rows.is_multiple_of(n) || self.rows / n > 128))
        {
            return Err("等高分区要求行数为分区高度的整数倍。可变分区需保留原行数。".into());
        }
        t["rows"] = self.rows.into();
        t["row_sites"] = self.sites.into();
        if t["global_route"] == true {
            let grid = t["grid"]
                .as_u64()
                .filter(|n| *n > 0)
                .ok_or("工艺网格无效")?;
            if self.margin > 10_000_000 || !self.margin.is_multiple_of(grid) {
                return Err("通道边距需对齐工艺网格".into());
            }
            if self.margin > 0 || t.get("channel_margin").is_some() {
                t["channel_margin"] = self.margin.into();
            }
        }
        for (key, n) in [("cts_fanout", self.clock), ("signal_fanout", self.signal)] {
            if n > 0 {
                if !(2..=64).contains(&n) {
                    return Err("扇出限制超出范围".into());
                }
                p[key] = n.into();
            }
        }
        Ok(())
    }
}
#[derive(Deserialize)]
pub(super) struct Cell {
    pub name: String,
    pub master: String,
    pub orient: String,
    pub role: String,
    pub row: i64,
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}
#[derive(Deserialize)]
struct Wire {
    kind: String,
    net: String,
    layer: [u32; 2],
}
#[derive(Deserialize)]
struct State {
    schema: String,
    phase: String,
    project_sha256: String,
    synth: Value,
    build: Option<Build>,
}
#[derive(Deserialize)]
struct Build {
    schema: String,
    project_sha256: String,
    mapped_sha256: String,
    layout_sha256: Option<String>,
    release_allowed: bool,
    stage: String,
    rows: usize,
    instances: Vec<Cell>,
    wires: Vec<Wire>,
    counts: Value,
    global_route: Option<Value>,
    die: [i64; 4],
}
#[derive(Default)]
pub(super) struct Net {
    pub name: String,
    pub segments: usize,
    pub vias: usize,
    pub layers: BTreeSet<[u32; 2]>,
}
#[derive(Default)]
pub(super) struct Results {
    pub revision: usize,
    pub heads: [String; 6],
    pub(super) verification_head: Option<String>,
    pub layout_pin: String,
    pub checked_pin: String,
    pub physical: Value,
    pub physical_error: Option<String>,
    pub receipts: Vec<(PathBuf, Result<Value>)>,
    pub latest_repair: Option<usize>,
    pub synth: Value,
    pub rows: usize,
    pub cells: Vec<Cell>,
    pub counts: Value,
    pub die: [i64; 4],
    pub route: Value,
    pub nets: Vec<Net>,
    pub timing: Value,
    pub timing_pin: String,
    pub postfill: Option<Postfill>,
    pub postfill_error: Option<String>,
}

pub(crate) struct Postfill {
    pub root: PathBuf,
    pub timing: Value,
    pub timing_pin: String,
    pub delta_ff: f64,
}

// Keep only the extraction header. A large block's per-net map can contain
// millions of entries and is not needed to compare the two STA runs.
#[derive(Deserialize)]
struct Extraction {
    schema: String,
    estimated: bool,
    release_allowed: bool,
    top: String,
    checked_sha256: String,
    base_layout_sha256: String,
    build_sha256: String,
    tech_sha256: String,
    fill_report_sha256: String,
    total_delta_ff: f64,
    net_count: usize,
}

fn near(v: &Value, target: f64) -> bool {
    v.as_f64()
        .is_some_and(|x| (x - target).abs() <= 1e-8 * target.abs().max(1.))
}

// Both Studio views consume this loader. A positive summary must agree
// with the path metrics and the electrical checks at every corner.
fn clean(t: &Value) -> bool {
    t["status"] == "PASS"
        && [
            "max_cap_violations",
            "max_slew_violations",
            "clamped_lookups",
        ]
        .iter()
        .all(|k| t[*k] == 0)
        && ["setup", "hold"].iter().all(|k| {
            let path = &t[*k];
            path["endpoints"].as_u64().is_some_and(|n| n > 0)
                && path["violations"] == 0
                && path["wns_ns"].as_f64().is_some_and(|v| v >= 0.)
                && path["tns_ns"].as_f64() == Some(0.)
        })
}

// sf-sta selects an independent minimum for each path type. Recheck the
// named row against every corner before using it as an aggregate.
pub(super) fn worst_corner(t: &Value, key: &str) -> Result<Option<usize>> {
    let Some(rows) = t.get("corners") else {
        if t["corner"] == "multi" {
            return Err("多工况时序报告缺少明细。".into());
        }
        return Ok(None);
    };
    let rows = rows
        .as_array()
        .filter(|rows| (1..=16).contains(&rows.len()))
        .ok_or("时序报告需要 1 至 16 个工况。")?;
    let summary = &t[key];
    let worst = summary["wns_ns"].as_f64().ok_or("综合最差裕量缺失。")?;
    let mut names = BTreeSet::new();
    let mut found = None;
    for (i, row) in rows.iter().enumerate() {
        let name = row["corner"]
            .as_str()
            .filter(|n| !n.trim().is_empty())
            .ok_or("缺少时序工况名称。")?;
        let check = &row[key];
        let score = check["wns_ns"].as_f64().ok_or("时序工况缺少裕量。")?;
        if !names.insert(name) || (!check["corner"].is_null() && check["corner"] != name) {
            return Err("工况名称重复或路径归属不符。".into());
        }
        if score < worst {
            return Err("综合最差裕量高于工况明细中的最小值。".into());
        }
        if summary["corner"] == name {
            if score != worst
                || [
                    "endpoints",
                    "violations",
                    "tns_ns",
                    "startpoint",
                    "endpoint",
                    "critical_path",
                ]
                .iter()
                .any(|field| summary.get(*field).is_some_and(|v| v != &check[*field]))
            {
                return Err("综合最差路径与对应工况明细不一致。".into());
            }
            found = Some(i + 1);
        }
    }
    found
        .map(Some)
        .ok_or_else(|| "综合最差路径没有对应的工况。".into())
}

fn timing_passed(t: &Value) -> Result<bool> {
    if t["schema"] == "siliconforge.sta.v1" {
        for mode in ["setup", "hold"] {
            worst_corner(t, mode)?;
        }
    }
    let corners = t.get("corners").and_then(Value::as_array);
    if corners.is_some_and(|rows| rows.iter().any(|c| c["status"] == "PASS" && !clean(c))) {
        return Err("单个工况的通过结论与时序明细冲突".into());
    }
    match t["status"].as_str() {
        Some("INCONCLUSIVE" | "FAIL") => Ok(false),
        Some("PASS")
            if clean(t)
                && (t.get("corners").is_none()
                    || corners.is_some_and(|c| !c.is_empty() && c.iter().all(clean))) =>
        {
            Ok(true)
        }
        _ => Err("通过结论与工况明细冲突".into()),
    }
}

// A corner name alone cannot distinguish changed operating conditions.
// Synthetic bundles can omit the nominal values and source digest on both sides.
pub(super) fn same_corner(a: &Value, b: &Value) -> bool {
    a["corner"].as_str().is_some_and(|s| !s.trim().is_empty())
        && [
            "corner",
            "source_sha256",
            "library_sha256",
            "mapped_sha256",
            "sdc_sha256",
            "synthetic",
            "top",
        ]
        .iter()
        .all(|k| a[*k] == b[*k])
        && ["nominal_c", "nominal_v", "period_ns"].iter().all(|k| {
            (a[*k].is_null() && b[*k].is_null())
                || a[*k].as_f64().is_some_and(|v| Some(v) == b[*k].as_f64())
        })
}

pub(super) fn timing_pairs<'a>(
    before: &'a Value,
    after: &'a Value,
) -> Result<Vec<(&'a Value, &'a Value)>> {
    let old = before["corners"].as_array().ok_or("缺少填充前时序工况")?;
    let new = after["corners"].as_array().ok_or("缺少填充后时序工况")?;
    if !(1..=16).contains(&old.len()) || old.len() != new.len() {
        return Err("填充前后需有相同的 1 至 16 个独立工况。".into());
    }
    let mut names = BTreeSet::new();
    old.iter()
        .zip(new)
        .map(|(a, b)| {
            let name = a["corner"].as_str().ok_or("缺少时序工况名称。")?;
            if !names.insert(name) || !same_corner(a, b) {
                return Err("填充前后工况重复或输入不匹配，不能逐工况比较。".into());
            }
            Ok((a, b))
        })
        .collect()
}

fn check_comparison(before: &Value, after: &Value, m: &Value, delta: f64) -> Result<()> {
    let cap = before["parasitics"]["total_cap_ff"]
        .as_f64()
        .filter(|n| *n > 0.)
        .ok_or("缺少基准电容")?;
    if !delta.is_finite()
        || delta < 0.
        || !near(&m["total_delta_ff"], delta)
        || !near(&after["parasitics"]["total_cap_ff"], cap + delta)
        || after["parasitics"]["model"] != "post-fill-pi-elmore"
        || after["parasitics"]["spef_sha256"] != m["files"]["postfill.spef"]
        || (delta > 0. && before["parasitics"]["spef_sha256"] == after["parasitics"]["spef_sha256"])
    {
        return Err("填充寄生电容或 SPEF 摘要不一致".into());
    }
    for (brief, t) in [(&m["pre"], before), (&m["post"], after)] {
        if t["schema"] != "siliconforge.sta.v1"
            || t["estimated"] != true
            || t["release_allowed"] != false
            || t["top"] != before["top"]
            || !matches!(t["status"].as_str(), Some("PASS" | "FAIL" | "INCONCLUSIVE"))
            || [
                "status",
                "corner",
                "period_ns",
                "synthetic",
                "estimated",
                "max_cap_violations",
                "max_slew_violations",
                "clamped_lookups",
            ]
            .iter()
            .any(|k| t[*k].is_null() || t[*k] != brief[*k])
            || brief["parasitics"]["spef_sha256"] != t["parasitics"]["spef_sha256"]
            || !t["parasitics"]["total_cap_ff"]
                .as_f64()
                .is_some_and(|n| near(&brief["parasitics"]["total_cap_ff"], n))
        {
            return Err("STA 摘要与报告不一致".into());
        }
        for k in ["setup", "hold"] {
            if ["violations", "endpoints", "corner"]
                .iter()
                .any(|s| t[k][*s].is_null() || t[k][*s] != brief[k][*s])
                || ["wns_ns", "tns_ns"]
                    .iter()
                    .any(|s| !t[k][*s].as_f64().is_some_and(|n| near(&brief[k][*s], n)))
            {
                return Err(format!("{k} 摘要与报告不一致"));
            }
        }
    }
    for (a, b) in timing_pairs(before, after)? {
        if [
            "period_ns",
            "library_sha256",
            "mapped_sha256",
            "sdc_sha256",
            "synthetic",
            "instances",
            "timed_nets",
            "top",
        ]
        .iter()
        .any(|k| a[*k].is_null() || a[*k] != b[*k])
            || ["setup", "hold"]
                .iter()
                .any(|k| !a[*k]["endpoints"].is_u64() || a[*k]["endpoints"] != b[*k]["endpoints"])
            || b["estimated"] != true
            || b["release_allowed"] != false
            || b["parasitics"]["spef_sha256"] != after["parasitics"]["spef_sha256"]
            || a["parasitics"]["sections"] != b["parasitics"]["sections"]
            || !a["parasitics"]["total_res_ohm"]
                .as_f64()
                .is_some_and(|n| near(&b["parasitics"]["total_res_ohm"], n))
        {
            return Err("工况输入、端点或 RC 拓扑不一致".into());
        }
    }
    Ok(())
}

impl Postfill {
    pub(crate) fn load(
        db: &Path,
        design: &Inputs,
        before: &Value,
        sta_head: &Value,
        build_pin: &Value,
        spef_pin: &Value,
    ) -> Result<Option<Self>> {
        let root = path(db.parent().ok_or("缺少数据库父目录")?, "postfill")?;
        if !root.try_exists().map_err(|e| e.to_string())? {
            return Ok(None);
        }
        if before.is_null() {
            return Err("缺少 r5 时序基准".into());
        }
        let m = parse(&read(&path(&root, "manifest.json")?, 1)?)?;
        let r6 = path(db, "r6")?;
        let raw = read(&path(&r6, "manifest.json")?, 1)?;
        let verify = parse(&raw)?;
        let data = &verify["data"];
        let checks = &data["verification"];
        let files = &verify["files"];
        let checked = &data["checked_sha256"];
        let layout = &before["binding"]["layout_sha256"];
        if verify["schema"] != "siliconforge.revision.v1"
            || verify["revision"] != 6
            || verify["stage"] != "verify"
            || &verify["parent"] != sta_head
            || data["project_sha256"] != design.sha
            || data["release_allowed"] != false
            || &data["layout_sha256"] != layout
            || checked == layout
            || checked != &files["input.gds"]
            || data["timing"]["binding"] != before["binding"]
            || checks["run_id"].as_str().is_none_or(str::is_empty)
        {
            return Err("r6 验证未绑定当前时序和版图".into());
        }
        let mut binding = before["binding"].clone();
        binding["stage"] = "post_fill_estimate".into();
        binding["verify_head"] = digest(&raw).into();
        binding["checked_sha256"] = checked.clone();
        binding["fill_sha256"] = files["fill-report.json"].clone();
        binding["pex_sha256"] = m["files"]["extraction.json"].clone();
        binding["run_id"] = checks["run_id"].clone();
        if m["schema"] != "siliconforge.postfill.v1"
            || m["estimated"] != true
            || m["release_allowed"] != false
            || m["top"] != before["top"]
            || m["binding"] != binding
            || m["waivers_applied"] != 0
            || m["human_approval"] != "PENDING"
        {
            return Err("填充报告未绑定当前工程、受检版图或验证任务".into());
        }
        let fill = parse(&pinned(
            &r6,
            "fill-report.json",
            &files["fill-report.json"],
            1,
        )?)?;
        let kit = parse(&pinned(&r6, "result.json", &files["result.json"], 16)?)?;
        if &fill["before"] != layout
            || &fill["after"] != checked
            || fill["release_allowed"] != false
            || kit["run_id"] != checks["run_id"]
            || &kit["checked"]["layout_sha256"] != checked
            || kit["outcome"] != "CHECKED"
            || kit["release_allowed"] != false
            || kit["cell"] != m["top"]
            || m["physical"]["stack_confirmed"] != checks["stack_confirmed"]
            || ["drc", "lvs", "erc"].iter().any(|k| {
                !checks[*k].is_string()
                    || checks[*k] != m["physical"][*k]
                    || kit["checked"][*k]["status"] != checks[*k]
            })
        {
            return Err("填充记录与物理验证结果不符".into());
        }
        let after = parse(&pinned(
            &root,
            "timing.json",
            &m["files"]["timing.json"],
            64,
        )?)?;
        let passed =
            timing_passed(&after)? && ["drc", "lvs", "erc"].iter().all(|k| checks[*k] == "PASS");
        if after["binding"] != binding
            || m["status"] != if passed { "CHECKS_PASSED" } else { "REVIEW" }
        {
            return Err("填充后时序绑定或状态不符".into());
        }
        let pex: Extraction = serde_json::from_slice(&pinned(
            &root,
            "extraction.json",
            &binding["pex_sha256"],
            128,
        )?)
        .map_err(|e| format!("提取报告无效  {e}"))?;
        let tech = design.project["tech"].as_str().ok_or("缺少工艺文件")?;
        if pex.schema != "siliconforge.postfill-pex.v1"
            || !pex.estimated
            || pex.release_allowed
            || m["top"] != pex.top
            || checked != &pex.checked_sha256
            || layout != &pex.base_layout_sha256
            || build_pin != &pex.build_sha256
            || design.project["sha256"][tech] != pex.tech_sha256
            || binding["fill_sha256"] != pex.fill_report_sha256
            || before["parasitics"]["nets"] != pex.net_count
            || spef_pin != &before["parasitics"]["spef_sha256"]
        {
            return Err("提取结果与实际布线、工艺或填充记录不符".into());
        }
        check_comparison(before, &after, &m, pex.total_delta_ff)?;
        pinned(&root, "postfill.spef", &m["files"]["postfill.spef"], 64)?;
        pinned(db, "r5/routing.spef", spef_pin, 64)?;
        pinned(db, "r4/artifacts/build.json", build_pin, 512)?;
        pinned(db, "r4/artifacts/layout.gds", layout, 512)?;
        pinned(&r6, "input.gds", checked, 512)?;
        Ok(Some(Self {
            root,
            timing: after,
            timing_pin: m["files"]["timing.json"]
                .as_str()
                .ok_or("缺少时序摘要")?
                .into(),
            delta_ff: pex.total_delta_ff,
        }))
    }
}

// A verify revision can follow either stream (r5) or STA (r6). A broken
// optional receipt must not make a valid RTL or routed snapshot unusable.
fn physical_snapshot(
    db: &Path,
    n: usize,
    project: &str,
    parent: &Value,
    layout: &Value,
    top: &Value,
    sta: &Value,
) -> Result<Option<(String, Value, String)>> {
    let dir = path(db, &format!("r{n}"))?;
    if !dir.try_exists().map_err(|_| "无法读取验证版本")? {
        return Ok(None);
    }
    let raw = read(&path(&dir, "manifest.json")?, 1)?;
    let m = parse(&raw)?;
    let d = &m["data"];
    let checked = d["checked_sha256"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("缺少受检版图摘要。")?;
    if m["schema"] != "siliconforge.revision.v1"
        || m["stage"] != "verify"
        || m["revision"] != n
        || &m["parent"] != parent
        || d["release_allowed"] != false
        || d["project_sha256"] != project
        || !layout.is_string()
        || &d["layout_sha256"] != layout
        || (n == 6
            && (d["timing"]["binding"] != sta["binding"] || d["timing"]["status"] != sta["status"]))
    {
        return Err("物理验证与当前工程、时序或版图不匹配。".into());
    }
    let summary = sf_agent::read_checked_snapshot(&dir, &m, top)
        .map_err(|_| "验证清单、检查输入或报告文件不一致。")?;
    pinned(db, "r4/artifacts/layout.gds", layout, 512)?;
    Ok(Some((checked.to_owned(), summary, digest(&raw))))
}

impl Results {
    fn load(db: &Path, design: &Inputs) -> Result<Self> {
        let mut result = Self::default();
        let mut parent = Value::Null;
        let mut rev = 0;
        let mut state = None;
        let mut layout = Value::Null;
        let mut stream_top = Value::Null;
        let mut build_pin = Value::Null;
        let mut spef_pin = Value::Null;
        for (n, stage) in ["init", "synth", "place", "route", "stream", "sta"]
            .into_iter()
            .enumerate()
        {
            let dir = path(db, &format!("r{n}"))?;
            if (n == 5 && design.project.get("timing").is_none()) || (n > 0 && !dir.exists()) {
                break;
            }
            let bytes = read(&path(&dir, "manifest.json")?, 1)?;
            let m = parse(&bytes)?;
            if m["schema"] != "siliconforge.revision.v1"
                || m["parent"] != parent
                || m["revision"] != n
                || m["stage"] != stage
                || m["data"]["project_sha256"] != design.sha
                || m["data"]["release_allowed"] != false
            {
                return Err(format!("r{n} 与当前工程或上游阶段不匹配"));
            }
            if n == 4 {
                stream_top = m["data"]["summary"]["top"].clone();
                build_pin = m["files"]["artifacts/build.json"].clone();
                layout = m["data"]["layout_sha256"].clone();
                if !layout.is_string() || layout != m["files"]["artifacts/layout.gds"] {
                    return Err("版图摘要与输出文件不匹配".into());
                }
            }
            if (1..=4).contains(&n) {
                state = Some((dir.clone(), m["files"]["state.json"].clone(), stage));
            }
            if n == 5 {
                spef_pin = m["files"]["routing.spef"].clone();
                let t = parse(&pinned(
                    &dir,
                    "timing.json",
                    &m["files"]["timing.json"],
                    64,
                )?)?;
                let b = &t["binding"];
                if t["schema"] != "siliconforge.sta.v1"
                    || b["stage"] != "pre_fill_routing"
                    || b["layout_sha256"] != layout
                    || b["stream_head"] != parent
                    || b["project_sha256"] != design.sha
                    || b["layout_sha256"] != m["data"]["layout_sha256"]
                    || b["sdc_sha256"] != design.project["timing"]["sdc_sha256"]
                    || b["library_sha256"] != design.project["timing"]["library_sha256"]
                    || t["release_allowed"] != false
                    || t["estimated"] != true
                {
                    return Err("时序报告未绑定此工程、约束或布线结果".into());
                }
                timing_passed(&t)?;
                result.timing_pin = m["files"]["timing.json"]
                    .as_str()
                    .ok_or("缺少时序摘要")?
                    .into();
                result.timing = t;
            }
            result.heads[n] = digest(&bytes);
            parent = Value::String(result.heads[n].clone());
            rev = n;
        }
        result.revision = rev;
        result.layout_pin = layout.as_str().unwrap_or_default().to_owned();
        if rev == 5 || (rev == 4 && design.project.get("timing").is_none()) {
            match physical_snapshot(
                db,
                rev + 1,
                &design.sha,
                &parent,
                &layout,
                &stream_top,
                &result.timing,
            ) {
                Ok(Some((pin, summary, head))) => {
                    result.verification_head = Some(head);
                    result.checked_pin = pin;
                    result.physical = summary;
                }
                Ok(None) => {}
                Err(_) => {
                    result.physical_error =
                        Some(format!("r{} 验证清单、输入或报告未通过校验。", rev + 1))
                }
            }
        }
        if let Some((dir, hash, stage)) = state {
            let data = pinned(&dir, "state.json", &hash, 256)?;
            let state: State =
                serde_json::from_slice(&data).map_err(|e| format!("无效阶段数据  {e}"))?;
            let s = &state.synth;
            if state.schema != "siliconforge.fabric-stage.v1"
                || state.project_sha256 != design.sha
                || s["schema"] != "siliconforge.synthesis.v1"
                || s["stage"] != "mapped"
                || s["verification"]["status"] != "PASS"
                || s["mapped_verilog"]
                    .as_str()
                    .is_none_or(|v| s["mapped_sha256"] != digest(v.as_bytes()))
                || s["rtl_sha256"]
                    != design.project["sha256"]
                        [design.project["rtl"].as_str().ok_or("未指定 RTL")?]
                || s["map_sha256"]
                    != design.project["sha256"]
                        [design.project["map"].as_str().ok_or("未指定映射表")?]
                || state.build.is_some() != (stage != "synth")
                || state.phase != stage
                || state.synth["release_allowed"] != false
                || (!result.timing.is_null()
                    && state.synth["mapped_sha256"] != result.timing["binding"]["mapped_sha256"])
            {
                return Err("实现数据与工程不匹配".into());
            }
            result.synth = state.synth;
            if let Some(b) = state.build {
                if b.schema != "siliconforge.fabric-result.v1"
                    || b.project_sha256 != design.sha
                    || b.stage != stage
                    || b.release_allowed
                    || b.mapped_sha256 != result.synth["mapped_sha256"]
                    || b.layout_sha256.as_deref() != layout.as_str()
                {
                    return Err("物理实现与网表或版图不匹配".into());
                }
                if !(2..=1024).contains(&b.rows) || b.die[2] <= b.die[0] {
                    return Err("布局行数或芯片边界无效".into());
                }
                result.rows = b.rows;
                result.cells = b
                    .instances
                    .into_iter()
                    .filter(|g| g.role == "active")
                    .collect();
                result.counts = b.counts;
                result.die = b.die;
                result.route = b.global_route.unwrap_or_default();
                let mut nets = BTreeMap::<String, Net>::new();
                for w in b.wires {
                    if w.net.is_empty() {
                        continue;
                    }
                    let n = nets.entry(w.net).or_default();
                    n.layers.insert(w.layer);
                    if w.kind == "via" {
                        n.vias += 1;
                    } else {
                        n.segments += 1;
                    }
                }
                result.nets = nets
                    .into_iter()
                    .map(|(name, net)| Net { name, ..net })
                    .collect();
            }
        }
        if let Some(dir) = db.parent() {
            let mut newest = None;
            for name in [
                "verification-suite",
                "diagnostic-wrong-gate",
                "diagnostic-swap-outputs",
                "diagnostic-missing-via",
            ] {
                let root = dir.join(name);
                if root.join("manifest.json").is_file() {
                    let report = logic::receipt(&root, &result, design);
                    if report.as_ref().is_ok_and(|r| r["stage"] == "repair") {
                        let modified = root
                            .join("manifest.json")
                            .symlink_metadata()
                            .and_then(|m| m.modified())
                            .ok();
                        if result.latest_repair.is_none() || modified > newest {
                            newest = modified;
                            result.latest_repair = Some(result.receipts.len());
                        }
                    }
                    result.receipts.push((root, report));
                }
            }
        }
        if result.physical_error.is_some() {
            if db.parent().is_some_and(|p| p.join("postfill").exists()) {
                result.postfill_error = Some("物理验证记录未采信，无法关联填充后时序。".into());
            }
        } else {
            match Postfill::load(db, design, &result.timing, &parent, &build_pin, &spef_pin) {
                Ok(postfill) => result.postfill = postfill,
                Err(e) => result.postfill_error = Some(e),
            }
        }
        Ok(result)
    }
}
pub(super) struct Loaded {
    pub inputs: Inputs,
    pub results: Results,
    pub db_error: Option<String>,
}
impl Loaded {
    // Run on the reader thread, after any expensive stage/report reads. The
    // same pathname can refer to a new project by the time the read finishes.
    pub(super) fn confirm_source(
        &self,
        project: Option<&Path>,
        db: Option<&Path>,
        project_pin: Option<&str>,
        head_pin: Option<&str>,
    ) -> Result<()> {
        let changed = "读取期间工程或设计库已变更，请刷新后重试。";
        let mismatch = "当前输入或设计库与最近工程快照不一致，请核对工程版本。";
        if project_pin.is_some_and(|pin| pin != self.inputs.sha) {
            return Err(mismatch.into());
        }
        let source = match project {
            Some(p) => p.to_owned(),
            None => path(db.ok_or(mismatch)?, "r0/inputs/project.json")?,
        };
        if Inputs::load(&source, self.inputs.snapshot)?.sha != self.inputs.sha {
            return Err(changed.into());
        }
        let Some(db) = db.filter(|_| self.db_error.is_none()) else {
            // An unbound RTL-only project can still expose implementation errors.
            return if head_pin.is_some() {
                Err(mismatch.into())
            } else {
                Ok(())
            };
        };
        let r = &self.results;
        let head = r.verification_head.as_ref().unwrap_or(&r.heads[r.revision]);
        if head_pin.is_some_and(|pin| pin != head || r.physical_error.is_some()) {
            return Err(mismatch.into());
        }
        let heads = r.heads[..=r.revision]
            .iter()
            .chain(r.verification_head.iter());
        for (n, expected) in heads.enumerate() {
            if digest(&read(&path(db, &format!("r{n}/manifest.json"))?, 1)?) != *expected {
                return Err(changed.into());
            }
        }
        let next = r.revision + 1;
        if r.verification_head.is_none()
            && r.physical_error.is_none()
            && path(db, &format!("r{next}/manifest.json"))?
                .try_exists()
                .map_err(|_| changed)?
        {
            return Err(changed.into());
        }
        Ok(())
    }
}
pub(super) fn load(project: Option<&Path>, db: Option<&Path>) -> Result<Loaded> {
    let inputs = if let Some(file) = project {
        Inputs::load(
            file,
            db.is_some_and(|db| file == db.join("r0/inputs/project.json")),
        )?
    } else {
        Inputs::load(
            &path(db.ok_or("未选择工程")?, "r0/inputs/project.json")?,
            true,
        )?
    };
    let (results, db_error) = match db.map(|d| Results::load(d, &inputs)) {
        Some(Ok(data)) => (data, None),
        Some(Err(e)) => (Results::default(), Some(e)),
        None => (Results::default(), None),
    };
    Ok(Loaded {
        inputs,
        results,
        db_error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // This fixture exercises byte bindings only. No external checker is run.
    fn exercise_receipt(revision: usize, filled: bool) {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp = std::env::temp_dir().canonicalize().unwrap();
        let db = tmp.join(format!("sf-receipt-{}-{stamp}", std::process::id()));
        fs::create_dir(&db).unwrap();
        let dir = db.join(format!("r{revision}"));
        let base = digest(b"base");
        let top = serde_json::json!("example");
        let parent = json!(digest(b"parent"));
        let timing = json!({"binding":{"stage":"pre_fill_routing"},"status":"PASS"});
        let load = || {
            physical_snapshot(
                &db,
                revision,
                "project",
                &parent,
                &json!(base),
                &top,
                &timing,
            )
        };
        assert!(load().unwrap().is_none());
        fs::create_dir(&dir).unwrap();
        write(&db, "r4/artifacts/layout.gds", b"base").unwrap();
        let mut files = json!({});
        let mut put = |name: &str, bytes: &[u8]| {
            write(&dir, name, bytes).unwrap();
            let hash = digest(bytes);
            files[name] = json!(hash);
            hash
        };
        let layout = put("input.gds", if filled { b"filled" } else { b"base" });
        let source = put("source.cdl", b"reference");
        let mut hashes = json!({});
        for name in [
            "drc.summary",
            "drc.log",
            "drc.results",
            "lvs.report",
            "lvs.log",
            "ERC_results.rep",
            "ERC_results.asc",
        ] {
            hashes[name] = json!(put(&format!("checked/{name}"), name.as_bytes()));
        }
        if filled {
            put("fill-report.json",json!({"before":base,"after":layout,"release_allowed":false,"changes":{"M1":[0,1]}}).to_string().as_bytes());
        }
        let deck = digest(b"deck");
        let active = digest(b"active");
        let mut run = json!({"schema":"siliconforge.signoff.v1","scope":"hierarchical_block",
            "mode":"both","release_allowed":false,"outcome":"CHECKED","run_id":"test",
            "cell":top,"source_primary":top,"input_sha256":{"input.gds":layout,"source.cdl":source},
            "kit":{"reference_sha256":layout,"source_sha256":source,"stack_confirmed":true,
                "cell":top,"stack":"example","deck_hashes":{"drc":deck,"lvs":deck}},
            "checked":{"report_sha256":hashes,"layout_sha256":layout}});
        for key in ["drc", "lvs", "erc"] {
            run["checked"][key] = json!({"status":"PASS","count":0,"exit_code":0,"deck_sha256":deck,
                "rules":{"A":0},"evidence":{"primary":top,"layout_primary":top,"source_primary":top,
                "checks_not_executed":0,"checks_executed":1,"checks_complete":true,
                "executed_rules_sha256":active,"expected_rules_sha256":active,
                "database_sha256":hashes["ERC_results.asc"]}});
        }
        put("result.json", run.to_string().as_bytes());
        let summary = json!({"drc":"PASS","lvs":"PASS","erc":"PASS","drc_count":0,"lvs_count":0,"erc_count":0,
            "stack":"example","stack_confirmed":true,"run_id":"test","scope":"hierarchical_block","origin":"operator_import",
            "checks_not_executed":0,"source_sha256":source,"external_voltage_assumptions":null,
            "drc_checks":1,"erc_checks":1,"drc_rules":{"A":0}});
        let manifest = json!({"files":files,"parent":parent,"schema":"siliconforge.revision.v1",
            "stage":"verify","revision":revision,"data":{"checked_sha256":layout,"project_sha256":"project",
            "layout_sha256":base,"timing":if revision==6 {timing.clone()}else{Value::Null},"summary":{"top":top},
            "verification":summary,"release_allowed":false}});
        let save = |m: &Value| fs::write(dir.join("manifest.json"), m.to_string()).unwrap();
        save(&manifest);
        let (actual, record, head) = load().unwrap().unwrap();
        assert_eq!(head, digest(manifest.to_string().as_bytes()));
        assert_eq!(layout, actual);
        assert_eq!(record, summary);
        for (pointer, value) in [
            ("/parent", json!("other")),
            ("/data/project_sha256", json!("other")),
            ("/data/verification/drc_count", json!(1)),
            ("/data/verification/checks_not_executed", json!(42)),
            ("/files/result.json", Value::Null),
        ] {
            let mut m = manifest.clone();
            *m.pointer_mut(pointer).unwrap() = value;
            save(&m);
            assert!(load().is_err(), "{pointer}");
        }
        let mut empty = manifest.clone();
        empty["data"]["checked_sha256"] = Value::Null;
        empty["files"]["input.gds"] = Value::Null;
        save(&empty);
        assert!(load().is_err());
        save(&manifest);
        for file in [
            "input.gds",
            "source.cdl",
            "result.json",
            "checked/drc.results",
            "checked/lvs.report",
            "checked/ERC_results.asc",
        ] {
            let file = dir.join(file);
            let original = fs::read(&file).unwrap();
            fs::write(&file, b"stale").unwrap();
            assert!(load().is_err(), "{file:?}");
            fs::write(&file, &original).unwrap();
        }
        if filled {
            fs::write(dir.join("fill-report.json"), b"stale").unwrap();
            assert!(load().is_err());
        }
        assert_eq!(db.canonicalize().unwrap().parent(), Some(tmp.as_path()));
        fs::remove_dir_all(db).unwrap();
    }

    #[test]
    fn evidence_boundary_untimed_verify_after_stream() {
        exercise_receipt(5, false);
    }

    #[test]
    fn evidence_boundary_timed_verify_after_fill() {
        exercise_receipt(6, true);
    }

    #[test]
    fn postfill_pass_requires_clean_totals_and_all_corners() {
        let path = json!({"wns_ns":0.02,"tns_ns":0.0,"endpoints":4,"violations":0});
        let mut t = json!({"status":"PASS","max_slew_violations":0,"max_cap_violations":0,
            "clamped_lookups":0,"setup":path,"hold":path});
        // Single-corner pre-fill STA has no corners field.
        assert!(timing_passed(&t).unwrap());
        t["setup"]["wns_ns"] = json!(-1e-14);
        assert!(timing_passed(&t).is_err());
        t["setup"]["wns_ns"] = json!(-0.0);
        assert!(timing_passed(&t).unwrap());
        t["corners"] = json!([t, t, t]);
        assert!(timing_passed(&t).unwrap());
        for (ptr, bad) in [
            ("/max_cap_violations", json!(1)),
            ("/corners", json!([])),
            ("/corners/0/status", json!("FAIL")),
            ("/corners/1/status", json!("INCONCLUSIVE")),
            ("/corners/2/max_slew_violations", json!(6)),
            ("/corners/1/max_cap_violations", json!(1)),
            ("/corners/2/clamped_lookups", json!(3)),
            ("/corners/0/hold/violations", json!(1)),
            ("/corners/1/setup/tns_ns", json!(-0.4)),
            ("/corners/2/hold/wns_ns", json!(-0.2)),
            ("/corners/1/hold/endpoints", json!(0)),
            ("/corners/1/setup/endpoints", Value::Null),
        ] {
            let mut changed = t.clone();
            *changed.pointer_mut(ptr).unwrap() = bad;
            assert!(timing_passed(&changed).is_err(), "{ptr}");
        }
        for status in ["FAIL", "INCONCLUSIVE"] {
            t["status"] = status.into();
            assert!(!timing_passed(&t).unwrap());
        }
        t["corners"][0]["hold"]["wns_ns"] = json!(-1e-14);
        assert!(timing_passed(&t).is_err());
    }

    #[test]
    fn postfill_requires_consistent_corners_and_capacitance() {
        let check = json!({"corner":"ss","wns_ns":0.2,"tns_ns":0.0,"endpoints":4,"violations":0});
        let rc =
            json!({"total_cap_ff":10.0,"total_res_ohm":100.0,"sections":5,"spef_sha256":"base"});
        let mut pre = json!({"schema":"siliconforge.sta.v1","top":"counter","corner":"ss","estimated":true,
            "nominal_c":125.0,"nominal_v":0.7,"source_sha256":"source",
            "synthetic":true,"release_allowed":false,"status":"PASS","period_ns":2.5,
            "max_slew_violations":0,"max_cap_violations":0,"clamped_lookups":0,
            "setup":check,"hold":check,"parasitics":rc,"library_sha256":"lib","mapped_sha256":"mapped",
            "sdc_sha256":"sdc","instances":4,"timed_nets":1});
        pre["corners"] = json!([pre]);
        let mut post = pre.clone();
        post["status"] = "INCONCLUSIVE".into();
        post["max_slew_violations"] = 1.into();
        post["parasitics"]["total_cap_ff"] = 11.5.into();
        post["parasitics"]["spef_sha256"] = "after".into();
        post["parasitics"]["model"] = "post-fill-pi-elmore".into();
        post["corners"][0]["parasitics"] = post["parasitics"].clone();
        let m =
            json!({"pre":pre,"post":post,"total_delta_ff":1.5,"files":{"postfill.spef":"after"}});
        check_comparison(&pre, &post, &m, 1.5).unwrap();
        assert!(check_comparison(&pre, &post, &m, 1.6).is_err());
        for (ptr, bad) in [
            ("/status", json!("PASS")),
            ("/release_allowed", json!(true)),
            ("/setup/wns_ns", json!(-0.1)),
            ("/parasitics/spef_sha256", json!("other")),
            ("/corners/0/nominal_c", json!(-40)),
            ("/corners/0/nominal_v", json!(0.8)),
            ("/corners/0/source_sha256", json!("other")),
            ("/corners/0/sdc_sha256", json!("other")),
            ("/corners/0/hold/endpoints", json!(3)),
            ("/corners/0/parasitics/total_res_ohm", json!(120.0)),
        ] {
            let mut changed = post.clone();
            *changed.pointer_mut(ptr).unwrap() = bad;
            assert!(check_comparison(&pre, &changed, &m, 1.5).is_err(), "{ptr}");
        }
    }
}
