//! Discover local records without executing a runner or accepting paths in a result.
use super::*;
use sf_core::sha256::digest;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Component,
    time::{SystemTime, UNIX_EPOCH},
};

#[path = "postfill.rs"]
mod postfill;
pub(crate) use postfill::Postfill;

const CAP: usize = 128;
const MIB: u64 = 1 << 20;

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn local(path: &Path) -> bool {
    let s = path.to_string_lossy();
    !["//", "\\\\", "\\/", "/\\"]
        .iter()
        .any(|prefix| s.starts_with(prefix))
        && path.components().all(|c| match c {
            Component::ParentDir => false,
            Component::Normal(s) => !s.to_string_lossy().contains(':'),
            Component::RootDir | Component::Prefix(_) => path.is_absolute(),
            _ => true,
        })
}

fn linked(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.is_symlink()
}

pub(super) fn bytes(file: &Path, limit: u64) -> Result<Vec<u8>, String> {
    if !local(file) {
        return Err("只允许无链接的本地文件".into());
    }
    let mut data = Vec::new();
    let input = crate::signoff::local_file(file)?;
    let size = input.metadata().map_err(|e| e.to_string())?.len();
    if size == 0 || size > limit * MIB {
        return Err(format!("文件为空或超过 {limit} MiB"));
    }
    input
        .take(limit * MIB + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if size != data.len() as u64 {
        return Err("读取期间文件已变更".into());
    }
    Ok(data)
}

fn string(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
}

fn pin(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[derive(Default)]
pub(super) struct Listing {
    pub tasks: Vec<Record>,
    pub warnings: Vec<String>,
}

pub(super) struct Record {
    pub path: PathBuf,
    pub data: Value,
    pub sha: String,
    pub trial: Option<u64>,
    pub sta: Option<String>,
    pub post: Postfill,
    pub modified: u64,
}

impl Record {
    pub fn id(&self) -> &str {
        self.data["run_id"].as_str().unwrap_or_default()
    }
    pub fn final_report(&self) -> bool {
        self.data["outcome"] == "CHECKED"
    }
    pub fn progress(&self) -> bool {
        self.data["timestamp"].is_u64() && self.data["outcome"].is_null()
    }
    pub fn layout(&self) -> Option<&str> {
        pin(&self.data["checked"]["layout_sha256"])
    }
    pub fn candidate(&self, p: &Project) -> bool {
        self.final_report()
            && p.gds.is_some()
            && (p
                .gds_sha256
                .as_deref()
                .is_none_or(|pin| Some(pin) == self.layout()))
    }
    pub fn matches(&self, p: &Project) -> bool {
        p.review.as_ref() == Some(&self.path)
            || self
                .layout()
                .is_some_and(|s| p.gds_sha256.as_deref() == Some(s))
            || (self.trial.is_some()
                && p.history
                    .as_deref()
                    .and_then(Path::parent)
                    .is_some_and(|root| self.path.starts_with(root)))
    }
    pub fn state(&self, at: u64) -> &str {
        if self.progress() {
            match self.data["state"].as_str() {
                Some("RECEIPT_READY") => return "有回执待收取",
                Some("RECEIPT_ERROR") => return "回执异常",
                Some("NO_CONTACT") => return "未检测到进程",
                _ => {}
            }
            let Some(age) = at.checked_sub(self.data["timestamp"].as_u64().unwrap_or_default())
            else {
                return "时钟偏差";
            };
            if age > 90 {
                return "心跳过期";
            }
            if self.data["state"] == "PAUSED" {
                return "已暂停";
            }
            if self.data["state"] == "LOG_STALE" {
                return "运行中 · 日志停更";
            }
            if self.data["state"] == "RUNNING" {
                return "运行中";
            }
            if self.data["log_age_s"]
                .as_u64()
                .is_some_and(|age| age >= 300)
            {
                return "日志停更";
            }
            return "进度更新";
        }
        if !self.final_report() {
            return string(&self.data["outcome"]).unwrap_or("无结论");
        }
        let stage = &self.data["checked"];
        if self.sta.as_deref() == Some("FAIL")
            || self.post.label() == "FAIL"
            || ["drc", "lvs", "erc"]
                .iter()
                .any(|k| stage[*k]["status"] == "FAIL")
        {
            "有报错"
        } else if ["drc", "lvs", "erc"]
            .iter()
            .all(|k| stage[*k]["status"] == "PASS")
        {
            if self.post.applies() && !self.post.passed() {
                return match &self.post {
                    Postfill::Missing => "物理通过 · 未做填充后 STA",
                    Postfill::Invalid(_) => "填充后报告异常",
                    _ => "物理通过 · 填充后 STA 待确认",
                };
            }
            match self.sta.as_deref() {
                Some("PASS") => "四项通过",
                Some("INCONCLUSIVE") => "物理通过 · STA 待确认",
                _ => "物理通过 · STA 未记录",
            }
        } else {
            "部分检查"
        }
    }
}

fn check_status(v: &Value) -> bool {
    match v["status"].as_str() {
        Some("PASS") => v["count"] == 0,
        Some("FAIL") => v["count"].as_u64().is_some_and(|n| n > 0),
        Some("NOT_RUN" | "UNKNOWN") => v["count"].is_null(),
        _ => false,
    }
}

fn valid(data: &Value) -> Result<(), String> {
    string(&data["run_id"]).ok_or("缺少任务编号")?;
    if data["release_allowed"] == true {
        return Err("拒绝带放行声明的记录".into());
    }
    if data["schema"] != "siliconforge.signoff.v1" {
        if data["schema"] == "siliconforge.monitor-progress.v1" {
            let valid = match data["state"].as_str() {
                Some("RUNNING" | "LOG_STALE" | "PAUSED") => {
                    data["pid"].as_u64().is_some_and(|n| n > 0)
                }
                Some("RECEIPT_READY" | "RECEIPT_ERROR" | "NO_CONTACT") => data["pid"].is_null(),
                _ => false,
            };
            if !valid || data["release_allowed"] != false {
                return Err("监控采样缺少有效状态".into());
            }
        }
        let ops = match (data["ops"].as_u64(), data["total"].as_u64()) {
            (None, None) => data["ops"].is_null() && data["total"].is_null(),
            (Some(a), Some(b)) => b > 0 && a <= b,
            _ => false,
        };
        if ops
            && data["timestamp"].is_u64()
            && matches!(data["kind"].as_str(), Some("drc" | "lvs" | "erc"))
            && data["outcome"].is_null()
            && data["checked"].is_null()
        {
            return Ok(());
        }
        return Err("进度或报告格式无效".into());
    }
    if data["release_allowed"] != false {
        return Err("缺少放行限制".into());
    }
    if matches!(
        data["outcome"].as_str(),
        Some(
            "PREFLIGHT_ONLY"
                | "SUBMITTED"
                | "QUEUED"
                | "RUNNING"
                | "BLOCKED"
                | "ERROR"
                | "FAILED"
                | "CANCELLED"
        )
    ) {
        return Ok(());
    }
    let c = &data["checked"];
    let kit = &data["kit"];
    if data["outcome"] != "CHECKED"
        || string(&data["cell"]).is_none()
        || pin(&c["layout_sha256"]).is_none()
        || !check_status(&c["drc"])
        || !check_status(&c["lvs"])
        || (!c["erc"].is_null() && !check_status(&c["erc"]))
        || [("drc", "drc.summary"), ("lvs", "lvs.report")]
            .iter()
            .any(|&(key, name)| {
                c[key]["status"] != "NOT_RUN" && pin(&c["report_sha256"][name]).is_none()
            })
        || !matches!(
            (
                data["mode"].as_str(),
                c["drc"]["status"] != "NOT_RUN",
                c["lvs"]["status"] != "NOT_RUN"
            ),
            (Some("both"), true, true) | (Some("drc"), true, false) | (Some("lvs"), false, true)
        )
        || (matches!(
            data["scope"].as_str(),
            Some("full_chip" | "hierarchical_block")
        ) && kit["reference_sha256"] != c["layout_sha256"])
        || (!kit["cell"].is_null() && kit["cell"] != data["cell"])
        || (!c["drc"]["evidence"]["primary"].is_null()
            && c["drc"]["evidence"]["primary"] != data["cell"])
        || (!c["lvs"]["evidence"]["layout_primary"].is_null()
            && c["lvs"]["evidence"]["layout_primary"] != data["cell"])
    {
        return Err("任务模式、状态、顶层或版图摘要不一致".into());
    }
    Ok(())
}

fn pinned(path: &Path, hash: &Value, limit: u64) -> Result<Vec<u8>, String> {
    let expected = pin(hash).ok_or("缺少文件摘要")?;
    let data = bytes(path, limit)?;
    if digest(&data) != expected {
        return Err(format!("{} 摘要不一致", path.display()));
    }
    Ok(data)
}

fn previous(db: &Path, revision: u64, head: &Value, stage: &str) -> Result<Value, String> {
    let raw = pinned(&db.join(format!("r{revision}/manifest.json")), head, 1)?;
    let v: Value = serde_json::from_slice(&raw).map_err(|_| "数据库父版本格式无效")?;
    if v["schema"] != "siliconforge.revision.v1"
        || v["revision"] != revision
        || v["stage"] != stage
        || v["data"]["release_allowed"] != false
    {
        return Err("验证记录与数据库父版本不一致".into());
    }
    Ok(v)
}

// STA is performed on the routed stream, before the verification fill. Never
// copy the STA result from a different trial just because the top matches.
fn bound_db(
    db: &Path,
    report: &Value,
    sha: &str,
    step: Option<&Value>,
) -> Result<(Option<String>, Postfill), String> {
    let checked = catalog::verified(db)?.ok_or("缺少已绑定验证版本")?;
    let folder = &checked.dir;
    let revision = &checked.manifest;
    let m = &revision["data"];
    let files = &revision["files"];
    let tests = &report["checked"];
    let py = &m["verification"];
    if files["result.json"] != sha
        || report["cell"] != m["summary"]["top"]
        || py["source_sha256"] != report["kit"]["source_sha256"]
        || files["source.cdl"] != py["source_sha256"]
        || py["stack"] != report["kit"]["stack"]
        || py["stack_confirmed"] != report["kit"]["stack_confirmed"]
        || py["drc_rules"] != tests["drc"]["rules"]
        || py["drc_checks"] != tests["drc"]["evidence"]["checks_executed"]
        || py["erc_checks"] != tests["erc"]["evidence"]["checks_executed"]
        || step.is_some_and(|s| {
            s["database"]["head"] != checked.head
                || s["database"]["revision"] != revision["revision"]
        })
    {
        return Err("报告与数据库的顶层、网表或检查范围不符".into());
    }
    for name in [
        "drc.summary",
        "lvs.report",
        "ERC_results.asc",
        "ERC_results.rep",
    ] {
        let rel = format!("checked/{name}");
        let hash = &files[&rel];
        if hash != &tests["report_sha256"][name] {
            return Err(format!("{name} 与数据库的摘要不一致"));
        }
        pinned(&folder.join(rel), hash, 64)?;
    }
    pinned(&folder.join("source.cdl"), &files["source.cdl"], 64)?;
    // The history path already has a separately pinned run, layout digest
    // and head. Newly opened DB candidates lack that independent snapshot.
    if step.is_none() {
        pinned(&folder.join("input.gds"), &files["input.gds"], 512)?;
    }
    let timed = revision["revision"] == 6;
    let parent = &revision["parent"];
    let sta = if timed {
        Some(previous(db, 5, parent, "sta")?)
    } else {
        None
    };
    let stream_head = sta.as_ref().map_or(parent, |t| &t["parent"]);
    let stream = previous(db, 4, stream_head, "stream")?;
    if pin(&m["layout_sha256"]).is_none()
        || pin(&m["project_sha256"]).is_none()
        || stream["files"]["artifacts/layout.gds"] != m["layout_sha256"]
        || stream["data"]["layout_sha256"] != m["layout_sha256"]
        || stream["data"]["project_sha256"] != m["project_sha256"]
    {
        return Err("验证阶段与布线版图或工程不一致".into());
    }
    let Some(sta) = sta.as_ref() else {
        return Ok((None, Postfill::default()));
    };
    let raw = pinned(&db.join("r5/timing.json"), &sta["files"]["timing.json"], 32)?;
    let full: Value = serde_json::from_slice(&raw).map_err(|_| "时序记录格式无效")?;
    let t = &m["timing"];
    let binding = &t["binding"];
    let status = string(&t["status"]).ok_or("缺少时序结论")?;
    if !matches!(status, "PASS" | "FAIL" | "INCONCLUSIVE")
        || binding["stage"] != "pre_fill_routing"
        || binding["stream_head"] != *stream_head
        || binding["layout_sha256"] != m["layout_sha256"]
        || binding["project_sha256"] != m["project_sha256"]
        || binding["mapped_sha256"] != stream["data"]["summary"]["mapped_sha256"]
        || full["top"] != report["cell"]
        || ["mapped_sha256", "sdc_sha256", "library_sha256"]
            .iter()
            .any(|&k| pin(&binding[k]).is_none() || binding[k] != full[k])
        || [t, &sta["data"]["timing"], &full].into_iter().any(|v| {
            v["schema"] != "siliconforge.sta.v1"
                || v["binding"] != *binding
                || v["release_allowed"] != false
                || v["status"] != status
        })
        || step.is_some_and(|s| s["timing"] != *t)
    {
        return Err("时序报告与布线、网表或工况绑定不一致".into());
    }
    if !t["parasitics"].is_null() {
        let hash = &sta["files"]["routing.spef"];
        if &t["parasitics"]["spef_sha256"] != hash || &full["parasitics"]["spef_sha256"] != hash {
            return Err("寄生参数与时序不一致".into());
        }
        pinned(&db.join("r5/routing.spef"), hash, 32)?;
    }
    let post = if m["layout_sha256"] == m["checked_sha256"] {
        Postfill::default()
    } else {
        Postfill::read(
            db,
            &full,
            parent,
            &stream["files"]["artifacts/build.json"],
            &sta["files"]["routing.spef"],
        )
        .unwrap_or_else(Postfill::Invalid)
    };
    Ok((Some(status.to_owned()), post))
}

fn parse(path: &Path, step: Option<&Value>) -> Result<Option<Record>, String> {
    let raw = bytes(path, 1)?;
    let mut data: Value = serde_json::from_slice(&raw).map_err(|_| "JSON 损坏或正在写入")?;
    // The stream writer and the physical checker both use "result.json".
    if step.is_none() && data["schema"] == "siliconforge.fabric-result.v1" {
        return Ok(None);
    }
    if path.file_name().is_some_and(|n| n == "submitted.json")
        && data["schema"].is_null()
        && data["release_allowed"].is_null()
        && data["checked"].is_null()
        && string(&data["top"]).is_some()
        && data["started"].is_u64()
        && matches!(data["mode"].as_str(), Some("both" | "drc" | "lvs"))
    {
        data = serde_json::json!({"schema":"siliconforge.signoff.v1","release_allowed":false,"outcome":"SUBMITTED",
            "run_id":data["run_id"], "cell":data["top"],"mode":data["mode"],"timestamp":data["started"]});
    }
    valid(&data)?;
    if path.file_name().is_some_and(|n| n == "progress.json")
        && let Some(dir) = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
        && dir.starts_with("sf-")
        && data["run_id"] != dir
    {
        return Err("进度任务号与目录不符".into());
    }
    let sha = digest(&raw);
    let mut trial = None;
    let mut sta = None;
    let mut post = Postfill::default();
    if let Some(t) = step {
        let checked = &data["checked"];
        if t["result_sha256"] != sha
            || t["layout_sha256"] != checked["layout_sha256"]
            || t["run_id"] != data["run_id"]
            || t["source_sha256"] != data["kit"]["source_sha256"]
            || ["drc", "lvs", "erc"].iter().any(|&k| {
                t[k] != checked[k]["status"] || t[format!("{k}_count")] != checked[k]["count"]
            })
        {
            return Err("报告与修复历史不一致".into());
        }
        trial = t["trial"].as_u64();
        if !t["database"].is_null() {
            let root = path.parent().and_then(Path::parent).ok_or("缺少试验目录")?;
            (sta, post) = bound_db(&root.join("db"), &data, &sha, step)?;
        }
    } else if data["outcome"] == "CHECKED"
        && let Some(folder) = path.parent()
        && let Some(root) = folder.parent()
    {
        if matches!(
            folder.file_name().and_then(|n| n.to_str()),
            Some("r5" | "r6")
        ) {
            (sta, post) = bound_db(root, &data, &sha, None)?;
        } else if root.join("db/r0/manifest.json").is_file() {
            (sta, post) = bound_db(&root.join("db"), &data, &sha, None)?;
        }
    }
    let modified = data["timestamp"]
        .as_u64()
        .or_else(|| {
            path.metadata()
                .ok()?
                .modified()
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|t| t.as_secs())
        })
        .unwrap_or_default();
    Ok(Some(Record {
        path: path.into(),
        data,
        sha,
        trial,
        sta,
        post,
        modified,
    }))
}

#[derive(Default)]
struct Discovery {
    files: BTreeMap<PathBuf, Option<Value>>,
    read: usize,
    warnings: Vec<String>,
}
impl Discovery {
    fn history(&mut self, path: &Path) -> Result<(), String> {
        let h: Value = serde_json::from_slice(&bytes(path, 1)?).map_err(|_| "历史 JSON 损坏")?;
        if h["schema"] != "siliconforge.counter-history.v1" || h["release_allowed"] != false {
            return Err("历史记录格式不支持".into());
        }
        let root = path.parent().ok_or("缺少历史目录")?;
        for step in h["steps"].as_array().ok_or("缺少修复步骤")?.iter().take(32) {
            let name = string(&step["report"]).ok_or("历史条目缺少报告")?;
            let relative = Path::new(name);
            if name.contains([':', '\\'])
                || relative.file_name().is_none_or(|s| s != "result.json")
                || !relative
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)))
            {
                return Err("拒绝越界的历史报告路径".into());
            }
            self.files.insert(root.join(relative), Some(step.clone()));
        }
        Ok(())
    }

    fn scan(&mut self, path: &Path, depth: usize) {
        if self.files.len() >= CAP || self.read >= 2048 {
            return;
        }
        if depth == 0
            && (!local(path)
                || path
                    .ancestors()
                    .skip(1)
                    .filter(|p| !p.as_os_str().is_empty())
                    .collect::<Vec<_>>()
                    .iter()
                    .rev()
                    .any(|p| p.symlink_metadata().is_ok_and(|m| linked(&m))))
        {
            self.warnings
                .push("任务目录需为本机普通路径，不支持网络地址或链接。".into());
            return;
        }
        self.read += 1;
        let Ok(m) = path.symlink_metadata() else {
            if depth == 0 {
                self.warnings.push(format!("找不到 {}", path.display()))
            }
            return;
        };
        if linked(&m) {
            if depth == 0 {
                self.warnings.push("无法读取链接目录或文件".into());
            }
            return;
        }
        if m.is_file() {
            if path.file_name().is_some_and(|s| s == "history.json") {
                if let Err(e) = self.history(path) {
                    self.warnings.push(format!("{} · {e}", path.display()));
                }
            } else if depth == 0
                || matches!(
                    path.file_name().and_then(|s| s.to_str()),
                    Some("result.json" | "progress.json" | "submitted.json")
                )
            {
                self.files.entry(path.to_owned()).or_default();
                if path.file_name().is_some_and(|s| s == "progress.json")
                    && path.with_file_name("result.json").is_file()
                {
                    self.files
                        .entry(path.with_file_name("result.json"))
                        .or_default();
                }
            }
        } else if m.is_dir() && depth <= 3 {
            if let Ok(entries) = fs::read_dir(path) {
                for entry in entries.flatten().take(2048 - self.read) {
                    if self.read >= 2048 || self.files.len() >= CAP {
                        break;
                    }
                    self.scan(&entry.path(), depth + 1);
                }
            } else {
                self.warnings
                    .push(format!("无法列出目录 {}", path.display()))
            }
        }
    }
}

pub(super) fn discover(projects: &[Project], roots: &[PathBuf]) -> Listing {
    let mut d = Discovery::default();
    for p in projects.iter().take(96) {
        if let Some(path) = &p.history {
            d.scan(path, 0)
        }
        if let Some(path) = &p.review {
            d.scan(path, 0)
        } else if let Some(db) = &p.db {
            match catalog::verified(db) {
                Ok(Some(v)) => d.scan(&v.dir.join("result.json"), 0),
                Ok(None) => {}
                Err(e) => d.warnings.push(e),
            }
        }
    }
    for path in roots.iter().take(32) {
        d.scan(path, 0)
    }
    for profile in projects.iter().filter_map(|p| p.profile.as_ref()) {
        let runs = profile.with_file_name("runs");
        if runs.is_dir() {
            d.scan(&runs, 0)
        }
    }
    if d.files.len() >= CAP || d.read >= 2048 {
        d.warnings
            .push("已达到扫描上限，请选择更小的任务目录".into());
    }
    let mut seen = BTreeSet::new();
    let mut tasks = Vec::new();
    // The same run may be in the project, worker and DB directories.
    // Prefer the copy pinned by a history record over its unlinked duplicate.
    for (path, step) in d
        .files
        .iter()
        .filter(|(_, s)| s.is_some())
        .chain(d.files.iter().filter(|(_, s)| s.is_none()))
        .take(CAP)
    {
        match parse(path, step.as_ref()) {
            Ok(Some(r)) if seen.insert(r.sha.clone()) => tasks.push(r),
            Ok(None) if roots.contains(path) => d
                .warnings
                .push(format!("{} · 布线输出缺少物理验证报告", path.display())),
            Ok(_) => {}
            Err(e) => d.warnings.push(format!("{} · {e}", path.display())),
        }
    }
    // The explicitly refreshed copy may sit outside the worker's original
    // folder. Coalesce heartbeats only; never merge two verification results.
    tasks.sort_by_key(|r| std::cmp::Reverse((r.modified, r.data["source"] == "ssh")));
    let finished: BTreeSet<_> = tasks
        .iter()
        .filter(|t| t.final_report())
        .map(|t| t.id().to_owned())
        .collect();
    let sampled: BTreeSet<_> = tasks
        .iter()
        .filter(|t| t.progress())
        .map(|t| t.id().to_owned())
        .collect();
    let mut latest = BTreeSet::new();
    tasks.retain(|t| {
        if t.data["outcome"] == "SUBMITTED" {
            return !finished.contains(t.id()) && !sampled.contains(t.id());
        }
        !t.progress() || (!finished.contains(t.id()) && latest.insert(t.id().to_owned()))
    });
    Listing {
        tasks,
        warnings: d.warnings,
    }
}

pub(super) fn verify(file: &Path, expected: &str, p: &Project) -> Result<(), String> {
    let r = parse(file, None)?.ok_or("不是物理验证记录")?;
    if r.sha != expected || !r.candidate(p) {
        return Err("报告已变更或版图不匹配".into());
    }
    let checked = &r.data["checked"];
    let compare = |path: &Path, hash: &Value, limit| -> Result<(), String> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let expected = pin(hash).ok_or_else(|| format!("{name} 缺少 SHA-256"))?;
        let data = bytes(path, limit).map_err(|e| format!("{name} · {e}"))?;
        if digest(&data) != expected {
            return Err(format!("{name} 摘要不一致"));
        }
        Ok(())
    };
    if let Some(path) = &p.profile {
        compare(path, &r.data["kit"]["profile_sha256"], 1)?;
    }
    let root = file.parent().ok_or("缺少报告目录")?;
    let reports = &checked["report_sha256"];
    for (kind, name) in [
        ("drc", "drc.summary"),
        ("lvs", "lvs.report"),
        ("erc", "ERC_results.asc"),
        ("erc", "ERC_results.rep"),
    ] {
        if !checked[kind].is_null() && checked[kind]["status"] != "NOT_RUN" {
            compare(&root.join("checked").join(name), &reports[name], 64)?;
        }
    }
    if checked["lvs"]["status"] != "NOT_RUN" && root.join("source.cdl").is_file() {
        compare(
            &root.join("source.cdl"),
            &r.data["kit"]["source_sha256"],
            64,
        )?;
    }
    compare(
        p.gds.as_deref().ok_or("请先选择版图")?,
        &checked["layout_sha256"],
        512,
    )
}
