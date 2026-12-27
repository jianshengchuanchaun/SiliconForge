//! Read a bounded, data-only local project catalog. A snapshot is historical
//! context for Studio. Opening a design still runs the normal GDS, database
//! and report checks; no command, host or approval comes from this file.
use serde_json::Value;
use sf_core::sha256::digest;
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

const MAX_JSON: u64 = 1 << 20;

#[derive(Clone, Debug, Default)]
pub(crate) struct Project {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) subtitle: String,
    pub(crate) project: Option<PathBuf>,
    pub(crate) project_sha256: Option<String>,
    pub(crate) db: Option<PathBuf>,
    pub(crate) snapshot_head: Option<String>,
    pub(crate) gds: Option<PathBuf>,
    pub(crate) gds_sha256: Option<String>,
    pub(crate) history: Option<PathBuf>,
    pub(crate) profile: Option<PathBuf>,
    pub(crate) review: Option<PathBuf>,
    pub(crate) drc: Option<u64>,
    pub(crate) lvs: Option<String>,
    pub(crate) erc: Option<u64>,
    pub(crate) sta: Option<String>,
}

fn json(path: &Path, pin: Option<&str>) -> Result<Value, String> {
    let mut bytes = Vec::new();
    if !path.is_file() || path.is_symlink() {
        return Err(format!("找不到本地文件 {}", path.display()));
    }
    fs::File::open(path)
        .and_then(|f| f.take(MAX_JSON + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("无法读取 {} · {e}", path.display()))?;
    if bytes.len() as u64 > MAX_JSON || pin.is_some_and(|expected| digest(&bytes) != expected) {
        return Err(format!("文件过大或内容已变更 {}", path.display()));
    }
    serde_json::from_slice(&bytes).map_err(|_| format!("JSON 格式无效 {}", path.display()))
}

fn local_path(base: &Path, name: &str) -> Result<PathBuf, String> {
    let invalid = || "工程只支持本地路径，不能包含上级目录或网络地址".to_owned();
    if name.trim().is_empty()
        || name.len() > 4096
        || name.chars().any(char::is_control)
        || name
            .as_bytes()
            .get(..2)
            .is_some_and(|b| b.iter().all(|c| matches!(c, b'\\' | b'/')))
    {
        return Err(invalid());
    }
    let p = Path::new(name);
    for c in p.components() {
        match c {
            Component::ParentDir => return Err(invalid()),
            Component::Normal(s) if s.to_string_lossy().contains(':') => return Err(invalid()),
            Component::Prefix(_) | Component::RootDir if !p.is_absolute() => return Err(invalid()),
            _ => {}
        }
    }
    Ok(base.join(p))
}

fn field(row: &Value, key: &str, limit: usize) -> Result<String, String> {
    row[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= limit && !s.chars().any(char::is_control))
        .map(str::to_owned)
        .ok_or_else(|| format!("工程字段 {key} 无效"))
}

fn snapshot_digest(snapshot: &Value, key: &str) -> Result<String, String> {
    let pin = field(snapshot, key, 64)?;
    if pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("工程快照字段 {key} 摘要无效"));
    }
    Ok(pin.to_ascii_lowercase())
}

fn parse(base: &Path, row: &Value) -> Result<Project, String> {
    let fields = row.as_object().ok_or("工程条目必须是对象")?;
    if fields.keys().any(|key| {
        !matches!(
            key.as_str(),
            "id" | "title"
                | "subtitle"
                | "project"
                | "db"
                | "gds"
                | "history"
                | "profile"
                | "review"
                | "snapshot"
        )
    }) {
        return Err("工程清单包含不支持的字段".into());
    }
    let id = field(row, "id", 96)?;
    if matches!(id.as_str(), "." | "..")
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
    {
        return Err("无效的工程 ID".into());
    }
    let path = |key: &str| -> Result<Option<PathBuf>, String> {
        if row[key].is_null() {
            return Ok(None);
        }
        let p = local_path(base, &field(row, key, 4096)?)?;
        let ext = p
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match key {
            "db" => {}
            "gds" if matches!(ext.as_str(), "gds" | "gdsii" | "gds2") => {}
            _ if ext == "json" && key != "gds" => {}
            _ => return Err(format!("工程文件 {key} 扩展名无效")),
        }
        Ok(Some(p))
    };
    let snapshot = fields.get("snapshot");
    let optional_pin = |key: &str| {
        snapshot
            .filter(|v| v.get(key).is_some())
            .map(|v| snapshot_digest(v, key))
            .transpose()
    };
    let mut entry = Project {
        id,
        title: field(row, "title", 256)?,
        subtitle: if row["subtitle"].is_null() || row["subtitle"] == "" {
            String::new()
        } else {
            field(row, "subtitle", 512)?
        },
        project: path("project")?,
        project_sha256: optional_pin("project_sha256")?,
        db: path("db")?,
        snapshot_head: optional_pin("head")?,
        gds: path("gds")?,
        gds_sha256: snapshot
            .map(|v| snapshot_digest(v, "gds_sha256"))
            .transpose()?,
        history: path("history")?,
        profile: path("profile")?,
        review: path("review")?,
        ..Default::default()
    };
    if entry.project.is_none() && entry.gds.is_none() && entry.db.is_none() {
        return Err("工程须提供 RTL 工程、版图或设计数据库".into());
    }
    let mut missing = Vec::new();
    for (label, file) in [
        ("工程", &entry.project),
        ("GDS", &entry.gds),
        ("历史", &entry.history),
        ("PDK", &entry.profile),
        ("报告", &entry.review),
    ] {
        if file
            .as_ref()
            .is_some_and(|p| !p.is_file() || p.is_symlink())
        {
            missing.push(label);
        }
    }
    if entry
        .db
        .as_ref()
        .is_some_and(|p| !p.is_dir() || p.is_symlink())
    {
        missing.push("数据库");
    }
    if !missing.is_empty() {
        entry.subtitle = format!("缺少{} · {}", missing.join("、"), entry.subtitle);
    } else if let Some(snapshot) = snapshot {
        if let Some((drc, lvs, erc, sta)) = previous_checks(&entry, snapshot) {
            entry.drc = drc;
            entry.lvs = lvs;
            entry.erc = erc;
            entry.sta = sta;
        } else {
            entry.subtitle = format!("历史记录待核对 · {}", entry.subtitle);
        }
    }
    Ok(entry)
}

type PreviousChecks = (Option<u64>, Option<String>, Option<u64>, Option<String>);

// Keep the home screen independent of layout size. Check the small records
// against the saved pins and skip stale badges. No stream data is loaded.
fn previous_checks(p: &Project, snapshot: &Value) -> Option<PreviousChecks> {
    let gds = p.gds.as_ref()?;
    let meta = gds.metadata().ok()?;
    let stamp = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis();
    let pin = p.gds_sha256.as_deref()?;
    if meta.len() != snapshot["gds_size"].as_u64()?
        || stamp != u128::from(snapshot["gds_modified_ms"].as_u64()?)
    {
        return None;
    }
    let read = |file: &Path, key: &str| json(file, Some(snapshot[key].as_str()?)).ok();
    let result = read(p.review.as_ref()?, "review_sha256")?;
    let checked = &result["checked"];
    if result["schema"] != "siliconforge.signoff.v1"
        || result["release_allowed"] != false
        || result["outcome"] != "CHECKED"
        || checked["layout_sha256"] != pin
        || result["kit"]["reference_sha256"] != pin
    {
        return None;
    }
    if let Some(profile) = &p.profile {
        read(profile, "profile_sha256")?;
        if result["kit"]["profile_sha256"] != snapshot["profile_sha256"] {
            return None;
        }
    }
    if let Some(project_pin) = p.project_sha256.as_deref() {
        json(p.project.as_ref()?, Some(project_pin)).ok()?;
    }
    if p.snapshot_head.is_some() && p.db.is_none() {
        return None;
    }
    let mut sta = None;
    if let Some(db) = &p.db {
        let project_pin = p.project_sha256.as_deref()?;
        let head = p.snapshot_head.as_deref()?;
        let history = read(p.history.as_ref()?, "history_sha256")?;
        let preferred = usize::try_from(history["preferred"].as_u64()?).ok()?;
        let trial = history["steps"].as_array()?.get(preferred)?;
        let m = json(&db.join("r6/manifest.json"), Some(head)).ok()?;
        let data = &m["data"];
        if history["schema"] != "siliconforge.counter-history.v1"
            || history["release_allowed"] != false
            || history["waivers_applied"] != 0
            || trial["database"]["head"] != head
            || trial["database"]["revision"] != 6
            || trial["run_id"] != result["run_id"]
            || trial["result_sha256"] != snapshot["review_sha256"]
            || trial["layout_sha256"] != pin
            || trial["accepted"] != true
            || m["schema"] != "siliconforge.revision.v1"
            || m["revision"] != 6
            || m["stage"] != "verify"
            || data["project_sha256"] != project_pin
            || data["checked_sha256"] != pin
            || data["timing"] != trial["timing"]
            || data["verification"]["run_id"] != result["run_id"]
            || ["drc", "lvs", "erc"].iter().any(|&k| {
                let count = format!("{k}_count");
                data["verification"][k] != checked[k]["status"]
                    || data["verification"][&count] != checked[k]["count"]
                    || trial[k] != checked[k]["status"]
                    || trial[&count] != checked[k]["count"]
            })
        {
            return None;
        }
        sta = Some(status(&data["timing"]["status"])?);
    }
    let count = |v: &Value| match v["status"].as_str() {
        Some("PASS") if v["count"].as_u64() == Some(0) => Some(0),
        Some("FAIL") => v["count"].as_u64().filter(|&n| n > 0),
        _ => None,
    };
    Some((
        count(&checked["drc"]),
        status(&checked["lvs"]["status"]),
        count(&checked["erc"]),
        sta,
    ))
}

fn status(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    matches!(s, "PASS" | "FAIL" | "INCONCLUSIVE" | "NOT_RUN" | "BLOCKED").then(|| s.to_string())
}

pub(crate) fn load(path: &Path) -> Result<Vec<Project>, String> {
    let absolute = local_path(
        &std::env::current_dir().map_err(|e| e.to_string())?,
        path.to_str().ok_or("工程清单路径编码无效")?,
    )?;
    let root = absolute.parent().ok_or("缺少工程清单目录")?;
    let data = json(&absolute, None)?;
    if data["schema"] != "siliconforge.studio-projects.v1"
        || data.as_object().is_none_or(|v| v.len() != 2)
    {
        return Err("不支持的 Studio 工程清单格式".into());
    }
    let rows = data["projects"].as_array().ok_or("工程列表无效")?;
    if rows.len() > 64 {
        return Err("工程清单最多支持 64 个条目".into());
    }
    let mut ids = BTreeSet::new();
    let mut projects = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let project = parse(root, row).map_err(|e| format!("第 {} 项 · {e}", i + 1))?;
        if !ids.insert(project.id.clone()) {
            return Err(format!("工程 ID 重复 · {}", project.id));
        }
        projects.push(project);
    }
    Ok(projects)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let id = std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!("studio-{}-{id}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }

        fn catalog(&self, projects: Value) -> Result<Vec<Project>, String> {
            let path = self.0.join("projects.json");
            let data = json!({"schema":"siliconforge.studio-projects.v1","projects":projects});
            fs::write(&path, data.to_string()).unwrap();
            load(&path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            for f in ["projects.json", "layout.gds", "result.json", "project.json"] {
                let _ = fs::remove_file(self.0.join(f));
            }
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn reload_boundary_pins_are_optional_and_normalized_without_badges() {
        let dir = Fixture::new();
        let sha = "aB".repeat(32);
        let head = "Cd".repeat(32);
        let rows = dir
            .catalog(json!([
                {"id":"a","title":"Local","project":"project.json"},
                {"id":"b","title":"Layout","gds":"layout.gds","snapshot":{"gds_sha256":sha}},
                {"id":"c","title":"Bound","project":"project.json","db":"db","gds":"layout.gds",
                 "snapshot":{"gds_sha256":sha,"project_sha256":sha,"head":head}}
            ]))
            .unwrap();
        for row in &rows[..2] {
            assert!(row.project_sha256.is_none() && row.snapshot_head.is_none());
        }
        assert_eq!(rows[2].project_sha256, Some(sha.to_ascii_lowercase()));
        assert_eq!(rows[2].snapshot_head, Some(head.to_ascii_lowercase()));
        assert!(rows.iter().all(|r| r.drc.is_none() && r.sta.is_none()));
    }

    #[test]
    fn reload_boundary_malformed_pins_never_become_unbound_projects() {
        let dir = Fixture::new();
        for key in ["project_sha256", "head", "gds_sha256"] {
            for bad in [
                json!(null),
                json!(123),
                json!(""),
                json!("f".repeat(63)),
                json!("z".repeat(64)),
                json!("1".repeat(65)),
            ] {
                let mut row = json!({"id":"demo","title":"Demo","gds":"layout.gds",
                    "snapshot":{"gds_sha256":"a".repeat(64)}});
                row["snapshot"][key] = bad;
                assert!(dir.catalog(json!([row])).is_err(), "{key}");
            }
        }
    }

    #[test]
    fn relative_and_missing_entries_remain_visible_without_badges() {
        let dir = Fixture::new();
        let rows = dir
            .catalog(json!([{"id":"a","title":"工程一","gds":"layout.gds"},
            {"id":"b","title":"Second","project":"project.json","db":"db"}]))
            .unwrap();
        assert_eq!(rows[0].title, "工程一");
        assert_eq!(
            rows[0].gds.as_deref(),
            Some(dir.0.join("layout.gds").as_path())
        );
        assert!(rows[0].subtitle.contains("缺少GDS"));
        assert!(rows[1].subtitle.contains("数据库"));
        assert!(
            rows.iter()
                .all(|p| p.drc.is_none() && p.gds_sha256.is_none())
        );
    }

    #[test]
    fn rejects_executables_remote_paths_commands_and_duplicate_ids() {
        let dir = Fixture::new();
        let good = json!({"id":"a","title":"Test","gds":"layout.gds"});
        for path in [
            "../out.gds",
            "https://server/file.gds",
            r"\\server\share\file.gds",
            "//server/share/file.gds",
            "action.lnk",
            "cmd.exe",
            "test\nfile.gds",
        ] {
            let mut row = good.clone();
            row["gds"] = json!(path);
            assert!(dir.catalog(json!([row])).is_err(), "{path}");
        }
        for key in ["command", "host", "drc", "release_allowed"] {
            let mut row = good.clone();
            row[key] = json!("unexpected");
            assert!(dir.catalog(json!([row])).is_err());
        }
        assert!(dir.catalog(json!([good, good])).is_err());
        assert!(
            dir.catalog(json!([{"id":"x","title":"Missing input"}]))
                .is_err()
        );
        let path = dir.0.join("projects.json");
        fs::write(&path, vec![b' '; MAX_JSON as usize + 1]).unwrap();
        assert!(load(&path).is_err());
    }

    #[test]
    fn changed_reports_or_streams_never_keep_old_status() {
        let dir = Fixture::new();
        let bytes = b"layout bytes";
        let gds = dir.0.join("layout.gds");
        fs::write(&gds, bytes).unwrap();
        let hash = digest(bytes);
        let modified = gds
            .metadata()
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let checked=json!({"schema":"siliconforge.signoff.v1","release_allowed":false,"outcome":"CHECKED",
            "kit":{"reference_sha256":hash},"checked":{"layout_sha256":hash,"drc":{"status":"FAIL","count":3},
                "lvs":{"status":"NOT_RUN"},"erc":{"status":"PASS","count":0}}}).to_string();
        let report = dir.0.join("result.json");
        fs::write(&report, &checked).unwrap();
        let projects = json!([{"id":"test","title":"Demo","gds":"layout.gds","review":"result.json",
            "snapshot":{"gds_sha256":hash,"gds_size":bytes.len(),"gds_modified_ms":modified,
                        "review_sha256":digest(checked.as_bytes())}}]);
        let project = dir.catalog(projects.clone()).unwrap().pop().unwrap();
        assert_eq!(project.gds_sha256.as_deref(), Some(hash.as_str()));
        assert_eq!(project.drc, Some(3));
        assert_eq!(project.lvs.as_deref(), Some("NOT_RUN"));
        assert_eq!(project.erc, Some(0));
        assert_eq!(project.sta, None);
        let mut bound = projects.clone();
        bound[0]["project"] = json!("project.json");
        bound[0]["snapshot"]["project_sha256"] = json!(digest(b"{}").to_ascii_uppercase());
        let source = dir.0.join("project.json");
        fs::write(&source, "{}").unwrap();
        assert_eq!(dir.catalog(bound.clone()).unwrap()[0].drc, Some(3));
        fs::write(&source, "[]").unwrap();
        let changed = dir.catalog(bound).unwrap().pop().unwrap();
        assert!(changed.subtitle.contains("待核对") && changed.drc.is_none());
        fs::write(&report, "{}").unwrap();
        let changed = dir.catalog(projects.clone()).unwrap().pop().unwrap();
        assert!(changed.subtitle.contains("待核对") && changed.drc.is_none());
        fs::write(&report, &checked).unwrap();
        fs::write(gds, b"different").unwrap();
        let stale = dir.catalog(projects).unwrap().pop().unwrap();
        assert!(stale.drc.is_none() && stale.erc.is_none() && stale.gds_sha256.is_some());
    }
}
