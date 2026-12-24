//! Private MRU state is separate from the curated, read-only project list.
use super::*;
use serde_json::{Value, json};
use sf_core::sha256::digest;
use std::{
    collections::BTreeSet,
    env,
    io::{Read, Write},
    path::Component,
};

const FORMAT: &str = "siliconforge.studio-recent.v1";
const LOCAL_LIMIT: usize = 20;

pub(super) struct Catalog {
    pub(super) items: Vec<Project>,
    builtins: BTreeSet<String>,
    pub(super) store: Option<PathBuf>,
}

fn default_store() -> Option<PathBuf> {
    #[cfg(windows)]
    let root = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let root = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")));
    root.filter(|p| p.is_absolute())
        .map(|p| p.join("SiliconForge/Studio"))
}

fn local_path(path: &Path) -> bool {
    let name = path.to_string_lossy();
    !name.is_empty()
        && name.len() <= 4096
        && !name.chars().any(char::is_control)
        && !["//", "\\\\", "/\\", "\\/"]
            .iter()
            .any(|s| name.starts_with(s))
        && path.components().all(|part| match part {
            Component::Normal(s) => !s.to_string_lossy().contains(':'),
            Component::ParentDir => false,
            Component::Prefix(_) | Component::RootDir => path.is_absolute(),
            _ => true,
        })
}

fn read_bytes(file: &Path) -> Result<Vec<u8>, String> {
    if !local_path(file) || file.is_symlink() || !file.is_file() {
        return Err(format!("无法读取本地文件 {}", file.display()));
    }
    let mut bytes = Vec::new();
    crate::signoff::local_file(file)?
        .take((1 << 20) + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 1 << 20 {
        return Err("文件超过 1 MiB".into());
    }
    Ok(bytes)
}

fn read(file: &Path) -> Result<Value, String> {
    serde_json::from_slice(&read_bytes(file)?)
        .map_err(|e| format!("无法解析 {} · {e}", file.display()))
}

impl Catalog {
    pub(super) fn open(manifest: Option<PathBuf>, user_store: Option<PathBuf>) -> (Self, String) {
        let mut warnings = Vec::new();
        let store = user_store.or_else(default_store).filter(|p| local_path(p));
        let manifest = manifest.or_else(|| {
            store
                .as_ref()
                .map(|p| p.join("projects.json"))
                .filter(|p| p.is_file())
        });
        let items = manifest
            .map(|p| {
                recent::load(&p).unwrap_or_else(|e| {
                    warnings.push(format!("工程清单 · {e}"));
                    vec![]
                })
            })
            .unwrap_or_default();
        let mut catalog = Self {
            builtins: items.iter().map(|p| p.id.clone()).collect(),
            items,
            store,
        };
        if let Some(file) = catalog.store.as_ref().map(|p| p.join("recent.json"))
            && file.exists()
            && let Err(e) = catalog.restore(&file)
        {
            warnings.push(format!("最近工程 · {e}"));
        }
        (catalog, warnings.join("  "))
    }

    fn restore(&mut self, file: &Path) -> Result<(), String> {
        let data = read(file)?;
        let rows = data["items"]
            .as_array()
            .filter(|rows| rows.len() <= 64 + LOCAL_LIMIT && data["schema"] == FORMAT)
            .ok_or("不支持的最近工程格式")?;
        let mut invalid = 0;
        for row in rows.iter().rev() {
            if let Some(id) = row["id"].as_str() {
                if self.builtins.contains(id)
                    && let Some(i) = self.items.iter().position(|p| p.id == id)
                {
                    let p = self.items.remove(i);
                    self.items.insert(0, p);
                }
            } else if let Ok(p) = restore_path(row)
                && !self.builtins.contains(&p.id)
            {
                self.promote(&p);
            } else {
                invalid += 1;
            }
        }
        if invalid > 0 {
            return Err(format!("已跳过 {invalid} 个无效条目"));
        }
        Ok(())
    }

    fn promote(&mut self, p: &Project) {
        self.items.retain(|q| q.id != p.id);
        self.items.insert(0, p.clone());
        let mut local = 0;
        self.items.retain(|q| {
            if self.builtins.contains(&q.id) {
                return true;
            }
            local += 1;
            local <= LOCAL_LIMIT
        });
    }

    pub(super) fn touch(&mut self, p: &Project) -> Result<(), String> {
        if !self.builtins.contains(&p.id)
            && [&p.project, &p.db, &p.gds]
                .into_iter()
                .flatten()
                .any(|f| !local_path(f) || f.to_str().is_none())
        {
            return Err("仅保存本地工程路径".into());
        }
        self.promote(p);
        let dir = self.store.as_ref().ok_or("没有可用的本地最近工程目录")?;
        let rows: Vec<_> = self
            .items
            .iter()
            .map(|p| {
                if self.builtins.contains(&p.id) {
                    json!({"id":p.id})
                } else {
                    let absolute = |p:&Option<PathBuf>| p.as_ref().and_then(|f| std::path::absolute(f).ok());
                    json!({"project":absolute(&p.project),"db":absolute(&p.db),"gds":absolute(&p.gds)})
                }
            })
            .collect();
        let data = json!({"schema":FORMAT, "items":rows}).to_string();
        let save = || -> std::io::Result<()> {
            fs::create_dir_all(dir)?;
            let tmp = dir.join(format!("recent-{}.tmp", std::process::id()));
            let mut out = fs::File::create_new(&tmp)?;
            let result = out.write_all(data.as_bytes()).and_then(|_| out.sync_all());
            drop(out);
            let result = result.and_then(|_| fs::rename(&tmp, dir.join("recent.json")));
            if result.is_err() {
                let _ = fs::remove_file(tmp);
            }
            result
        };
        save().map_err(|e| format!("无法保存最近工程 · {e}"))
    }
}

fn restore_path(row: &Value) -> Result<Project, String> {
    let get = |key: &str| -> Result<Option<PathBuf>, String> {
        if row[key].is_null() {
            return Ok(None);
        }
        let p = PathBuf::from(row[key].as_str().ok_or("路径格式无效")?);
        if !p.is_absolute() || !local_path(&p) || p.is_symlink() {
            return Err("仅支持本地绝对路径".into());
        }
        Ok(Some(p))
    };
    let project = get("project")?;
    let db = get("db")?;
    let gds = get("gds")?;
    if let Some(p) = &project {
        check_project(p)?;
    }
    if gds.as_ref().is_some_and(|p| !layout(p) || !p.is_file()) {
        return Err("版图丢失".into());
    }
    if let Some(db) = db {
        if !db.join("r0/manifest.json").is_file() {
            return Err("数据库丢失".into());
        }
        Ok(output(db, gds, project))
    } else {
        let mut p = local(project.as_deref().or(gds.as_deref()).ok_or("无文件")?);
        p.gds = gds;
        Ok(p)
    }
}

pub(super) fn layout(p: &Path) -> bool {
    p.extension().is_some_and(|e| {
        ["gds", "strm", "gdsii", "gds2"]
            .iter()
            .any(|ext| e.eq_ignore_ascii_case(ext))
    })
}

fn rtl(file: &Path) -> Result<PathBuf, String> {
    if !file
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    {
        return Err("请选择工程 JSON 文件".into());
    }
    let data = read(file)?;
    if !matches!(
        data["schema"].as_str(),
        Some("siliconforge.rtl-project.v1" | "siliconforge.counter-project.v1")
    ) {
        return Err("请选择 SiliconForge 的 RTL 或计数器工程".into());
    }
    let name = data["rtl"].as_str().ok_or("缺少 RTL 路径")?;
    if name.contains(['\\', ':'])
        || name.split('/').any(|s| matches!(s, "" | "." | ".."))
        || !local_path(Path::new(name))
    {
        return Err("RTL 必须使用工程内相对路径".into());
    }
    let mut path = file.parent().ok_or("缺少工程目录")?.to_owned();
    for part in name.split('/') {
        path.push(part);
        if path.is_symlink() {
            return Err("RTL 路径不能使用链接".into());
        }
    }
    if !path.is_file() {
        return Err(format!("找不到 RTL 文件 {}", path.display()));
    }
    Ok(path)
}

pub(super) fn check_project(file: &Path) -> Result<(), String> {
    rtl(file).map(|_| ())
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

pub(super) fn local(file: &Path) -> Project {
    let file = std::path::absolute(file).unwrap_or_else(|_| file.to_owned());
    let gds = layout(&file);
    let project = file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
    let title = if project {
        rtl(&file).map(|p| stem(&p)).unwrap_or_else(|_| stem(&file))
    } else {
        stem(&file)
    };
    Project {
        id: format!(
            "local-{}",
            &digest(file.as_os_str().as_encoded_bytes())[..24]
        ),
        title,
        subtitle: if gds {
            "本地 GDSII"
        } else if project {
            "RTL 工程"
        } else {
            "设计数据库"
        }
        .into(),
        gds: gds.then(|| file.clone()),
        project: project.then_some(file),
        ..Default::default()
    }
}

/// A verified revision follows the stream directly (r5) or the STA step (r6).
/// Keep this metadata lookup small. Attachment to the editor still hashes the
/// selected GDS and the background verification reader validates the reports.
pub(super) struct Checked {
    pub(super) dir: PathBuf,
    pub(super) manifest: Value,
    pub(super) head: String,
}

pub(super) fn verified(db: &Path) -> Result<Option<Checked>, String> {
    if !local_path(db) {
        return Err("数据库路径无效".into());
    }
    for revision in [6, 5] {
        let dir = db.join(format!("r{revision}"));
        if !dir.join("result.json").exists() && !dir.join("input.gds").exists() {
            if revision == 6 && dir.exists() {
                return Err("r6 缺少验证记录".into());
            }
            continue;
        }
        let raw = read_bytes(&dir.join("manifest.json"))?;
        let manifest: Value = serde_json::from_slice(&raw).map_err(|_| "验证版本格式无效")?;
        let m = &manifest["data"];
        let files = &manifest["files"];
        let result = read_bytes(&dir.join("result.json"))?;
        let run: Value = serde_json::from_slice(&result).map_err(|_| "验证报告格式无效")?;
        let c = &run["checked"];
        let gds = dir.join("input.gds");
        if manifest["schema"] != "siliconforge.revision.v1"
            || manifest["stage"] != "verify"
            || manifest["revision"] != revision
            || m["release_allowed"] != false
            || files["result.json"] != digest(&result)
            || !gds.is_file()
            || gds.is_symlink()
            || !files["input.gds"]
                .as_str()
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            || files["input.gds"] != m["checked_sha256"]
            || m["checked_sha256"] != c["layout_sha256"]
            || run["kit"]["reference_sha256"] != c["layout_sha256"]
            || run["schema"] != "siliconforge.signoff.v1"
            || run["release_allowed"] != false
            || run["outcome"] != "CHECKED"
            || !run["run_id"].is_string()
            || m["verification"]["run_id"] != run["run_id"]
            || ["drc", "lvs", "erc"].iter().any(|&k| {
                !c[k]["status"].is_string()
                    || m["verification"][k] != c[k]["status"]
                    || m["verification"][format!("{k}_count")] != c[k]["count"]
            })
        {
            return Err(format!("r{revision} 验证记录、版图或计数与数据库不符"));
        }
        return Ok(Some(Checked {
            dir,
            manifest,
            head: digest(&raw),
        }));
    }
    Ok(None)
}

pub(super) fn output(db: PathBuf, gds: Option<PathBuf>, source: Option<PathBuf>) -> Project {
    let mut p = local(&db);
    p.project = source;
    let snapshot = db.join("r0/inputs/project.json");
    if let Ok(path) = rtl(p.project.as_deref().unwrap_or(&snapshot)) {
        p.title = stem(&path)
    } else if let Some(parent) = db.parent() {
        p.title = stem(parent)
    }
    let stream = db.join("r4/artifacts/layout.gds");
    p.gds = gds;
    match verified(&db) {
        Ok(Some(v)) if p.gds.as_ref().is_none_or(|g| g == &v.dir.join("input.gds")) => {
            p.gds = Some(v.dir.join("input.gds"));
            p.gds_sha256 = v.manifest["files"]["input.gds"].as_str().map(str::to_owned);
            p.review = Some(v.dir.join("result.json"));
        }
        Ok(None) if p.gds.is_none() && stream.is_file() && !stream.is_symlink() => {
            p.gds = Some(stream.clone())
        }
        Err(e) => p.subtitle = format!("验证待核对 · {e}"),
        _ => {}
    }
    if p.gds.as_ref() == Some(&stream)
        && let Ok(v) = read(&db.join("r4/manifest.json"))
    {
        p.gds_sha256 = v["files"]["artifacts/layout.gds"]
            .as_str()
            .map(str::to_owned);
    }
    p.db = Some(db);
    p
}

pub(super) fn example() -> Option<Project> {
    let file = crate::automation::example()?;
    check_project(&file).ok()?;
    Some(local(&file))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(label: &str) -> Self {
            let t = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir =
                env::temp_dir().join(format!("sf-catalog-{label}-{}-{t}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
        fn write(&self, name: &str, data: &str) -> PathBuf {
            let p = self.0.join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, data).unwrap();
            p
        }
        fn open(&self) -> Catalog {
            let (catalog, error) = Catalog::open(None, Some(self.0.clone()));
            assert!(error.is_empty(), "{error}");
            catalog
        }
        fn project(&self, rtl: &str) -> PathBuf {
            self.write(
                "project.json",
                &json!({"schema":"siliconforge.rtl-project.v1","rtl":rtl}).to_string(),
            )
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn recent_order_keeps_all_curated_entries_and_only_their_ids() {
        let f = Fixture::new("order");
        let projects:Vec<_>=(0..5).map(|i|json!({"id":format!("p{i}"),"title":"Curated","gds":format!("private-{i}.gds")})).collect();
        f.write(
            "projects.json",
            &json!({"schema":"siliconforge.studio-projects.v1","projects":projects}).to_string(),
        );
        let mut c = f.open();
        let pinned = c.items[4].clone();
        let mut extra = local(&f.write("手动.STRM", ""));
        extra.review = Some(f.0.join("private.json"));
        extra.profile = Some(f.0.join("rules.json"));
        extra.lvs = Some("PASS".into());
        c.touch(&extra).unwrap();
        c.touch(&pinned).unwrap();
        let saved = read(&f.0.join("recent.json")).unwrap();
        assert_eq!(saved["items"][0], json!({"id":"p4"}));
        assert_eq!(
            saved["items"][1],
            json!({"project":null,"gds":extra.gds,"db":null})
        );
        assert!(!saved.to_string().contains("private"));
        let restored = f.open();
        assert_eq!(restored.items.len(), 6);
        assert_eq!(restored.items[0].id, "p4");
        assert_eq!(restored.items[1].id, extra.id);
        assert!(restored.items[1].lvs.is_none());
        for i in 0..LOCAL_LIMIT + 1 {
            c.promote(&local(&f.0.join(format!("{i}.gds"))));
        }
        assert_eq!(c.items.len(), LOCAL_LIMIT + 5);
        assert_eq!(
            c.items
                .iter()
                .filter(|p| c.builtins.contains(&p.id))
                .count(),
            5
        );
    }

    #[test]
    fn validate_relative_rtl_and_reject_broken_recents() {
        let f = Fixture::new("paths");
        f.write("rtl/count.v", "module count; endmodule");
        let project = f.project("rtl/count.v");
        check_project(&project).unwrap();
        assert_eq!(local(&project).title, "count");
        for bad in [
            "../count.v",
            "rtl/../rtl/count.v",
            "C:/count.v",
            "//server/rtl.v",
            "missing.v",
            "",
        ] {
            assert!(check_project(&f.project(bad)).is_err());
        }
        assert!(check_project(&f.write("project.json", "{}")).is_err());
        assert!(layout(Path::new("x.GDSII")));
        assert!(!layout(Path::new("x.gds.lnk")));
        f.write(
            "recent.json",
            &json!({"schema":FORMAT,"items":[{"gds":"//server/missing.gds"}]}).to_string(),
        );
        let (catalog, error) = Catalog::open(None, Some(f.0.clone()));
        assert!(catalog.items.is_empty() && !error.is_empty());
    }

    #[test]
    fn db_rejects_detached_verify_stream_and_honors_explicit_source() {
        let f = Fixture::new("db");
        f.write("pipeline.v", "module pipeline; endmodule");
        let project = f.project("pipeline.v");
        let db = f.0.join("db");
        f.write("db/r0/manifest.json", "{}");
        let stream = f.write("db/r4/artifacts/layout.gds", "r4");
        assert_eq!(output(db.clone(), None, None).gds.as_ref(), Some(&stream));
        f.write("db/r6/input.gds", "r6");
        let pin = digest(b"r6");
        f.write(
            "db/r6/manifest.json",
            &json!({"files":{"input.gds":pin}}).to_string(),
        );
        let p = output(db.clone(), None, Some(project.clone()));
        assert!(p.gds_sha256.is_none() && p.gds.is_none() && p.review.is_none());
        f.open().touch(&p).unwrap();
        let saved = f.open().items.remove(0);
        assert!(saved.gds.is_none());
        assert_eq!(saved.project, Some(project));
        assert_eq!(saved.title, "pipeline");
        assert_eq!(output(db, Some(stream.clone()), None).gds, Some(stream));
    }
}
