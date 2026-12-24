use crate::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sf_core::sha256::digest;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const LARGE: u64 = 512 << 20;
const FORMAT: &str = "siliconforge.revision.v1";

pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 96
        && !s.ends_with('.')
        && !s.starts_with('.')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-+.".contains(&c))
}
fn plain(path: &Path) -> Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path).map_err(|_| "Missing database input")?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err("Reparse points are unsupported".into());
        }
    }
    if meta.is_symlink() || !(meta.is_dir() || meta.is_file()) {
        return Err("Expected a regular file or directory".into());
    }
    Ok(meta)
}
pub fn safe_path(root: &Path, name: &str) -> Result<PathBuf> {
    if name.len() > 480 || !name.split('/').all(valid_name) {
        return Err("Invalid relative asset path".into());
    }
    let mut p = root.to_path_buf();
    for part in name.split('/') {
        p.push(part);
        plain(&p)?;
    }
    Ok(p)
}
pub fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let meta = plain(path)?;
    if !meta.is_file() || meta.len() > limit {
        return Err("Invalid asset size or type".into());
    }
    let mut data = Vec::new();
    File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut data))
        .map_err(|_| "Cannot read input")?;
    if data.len() as u64 != meta.len() {
        return Err("Asset changed while reading".into());
    }
    Ok(data)
}
pub fn read_json(path: &Path) -> Result<Value> {
    serde_json::from_slice(&read(path, 64 << 20)?).map_err(|_| "Malformed design JSON".into())
}
pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    File::create_new(path)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .map_err(|_| "Cannot create new design asset".into())
}
pub fn write_json(path: &Path, v: &Value) -> Result<()> {
    write(path, &serde_json::to_vec(v).map_err(|e| e.to_string())?)
}
fn inventory(root: &Path) -> Result<BTreeMap<String, String>> {
    let mut todo = vec![(root.to_owned(), String::new())];
    let mut files = BTreeMap::new();
    let mut total = 0;
    let mut entries = 0;
    while let Some((p, prefix)) = todo.pop() {
        if !plain(&p)?.is_dir() {
            return Err("Expected revision directory".into());
        }
        for e in fs::read_dir(p).map_err(|_| "Cannot read revision")? {
            let e = e.map_err(|_| "Missing entry")?;
            let file = e
                .file_name()
                .into_string()
                .map_err(|_| "Invalid encoding")?;
            let name = format!("{prefix}{file}");
            if name == "manifest.json" {
                continue;
            }
            entries += 1;
            if entries > 256 || name.len() > 512 || !valid_name(&file) {
                return Err("Invalid revision contents".into());
            }
            let meta = plain(&e.path())?;
            if meta.is_dir() {
                todo.push((e.path(), format!("{name}/")));
            } else {
                if meta.len() > LARGE {
                    return Err("Asset too large".into());
                }
                total += meta.len();
                if total > 1024 << 20 {
                    return Err("Revision size exceeds 1 GiB".into());
                }
                files.insert(name, digest(&read(&e.path(), LARGE)?));
            }
        }
    }
    Ok(files)
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    schema: String,
    pub revision: usize,
    pub parent: Option<String>,
    pub stage: String,
    pub actor: String,
    pub data: Value,
    files: BTreeMap<String, String>,
    #[serde(skip)]
    pub head: String,
}
#[derive(Debug)]
pub struct Database {
    root: PathBuf,
    revisions: Vec<Revision>,
}

fn temporary(root: &Path) -> Result<PathBuf> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let dir = root.join(format!(".tmp-{}-{stamp}", std::process::id()));
    fs::create_dir(&dir).map_err(|_| "Cannot stage revision")?;
    Ok(dir)
}
fn seal(
    path: &Path,
    n: usize,
    parent: Option<String>,
    stage: &str,
    actor: &str,
    data: Value,
) -> Result<()> {
    let manifest = Revision {
        schema: FORMAT.into(),
        revision: n,
        parent,
        stage: stage.into(),
        actor: actor.into(),
        data,
        files: inventory(path)?,
        head: String::new(),
    };
    if manifest.files.is_empty() {
        return Err("Empty revision".into());
    }
    let bytes = serde_json::to_vec(&manifest).map_err(|e| e.to_string())?;
    if bytes.len() > 1 << 20 {
        return Err("Revision manifest too large".into());
    }
    write(&path.join("manifest.json"), &bytes)
}
impl Database {
    /// The first visible state already has a complete, sealed input set.
    pub fn create(root: &Path, build: impl FnOnce(&Path) -> Result<Value>) -> Result<Self> {
        fs::create_dir(root)
            .map_err(|_| "Choose a new database directory with an existing parent")?;
        let tmp = temporary(root)?;
        let data = build(&tmp)?;
        seal(&tmp, 0, None, "init", "operator", data)?;
        fs::rename(&tmp, root.join("r0")).map_err(|_| "Failed to publish initial inputs")?;
        Self::open(root)
    }
    pub fn open(root: &Path) -> Result<Self> {
        if !plain(root)?.is_dir() {
            return Err("Expected a design directory".into());
        }
        let mut ordinals = Vec::new();
        for entry in fs::read_dir(root).map_err(|_| "Cannot open design database")? {
            let name = entry
                .map_err(|_| "Unreadable directory")?
                .file_name()
                .into_string()
                .map_err(|_| "Invalid name")?;
            if name.starts_with(".tmp-") {
                continue;
            }
            let n = name
                .strip_prefix('r')
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or("Unexpected database entry")?;
            if n >= 64 || name != format!("r{n}") {
                return Err("Invalid revision number".into());
            }
            ordinals.push(n);
        }
        ordinals.sort_unstable();
        if ordinals.is_empty() || ordinals.iter().copied().ne(0..ordinals.len()) {
            return Err("Missing revision".into());
        }
        let mut revisions = Vec::new();
        let mut parent = None;
        for n in ordinals {
            let dir = root.join(format!("r{n}"));
            plain(&dir)?;
            let bytes = read(&dir.join("manifest.json"), 1 << 20)?;
            let mut r: Revision =
                serde_json::from_slice(&bytes).map_err(|_| "Invalid revision metadata")?;
            if r.schema != FORMAT
                || r.parent != parent
                || r.revision != n
                || !valid_name(&r.actor)
                || !valid_name(&r.stage)
                || r.files.is_empty()
                || r.files != inventory(&dir)?
            {
                return Err(format!("Revision {n} or its assets changed"));
            }
            r.head = digest(&bytes);
            parent = Some(r.head.clone());
            revisions.push(r);
        }
        Ok(Self {
            root: root.to_owned(),
            revisions,
        })
    }
    pub fn current(&self) -> &Revision {
        self.revisions
            .last()
            .expect("open requires a nonempty revision chain")
    }
    pub fn history(&self) -> &[Revision] {
        &self.revisions
    }
    pub fn path(&self, revision: usize, name: &str) -> Result<PathBuf> {
        let rev = self.revisions.get(revision).ok_or("Unknown revision")?;
        if !rev.files.contains_key(name) {
            return Err("Unknown asset".into());
        }
        safe_path(&self.root.join(format!("r{revision}")), name)
    }
    /// Recheck bytes at the point of use even for an already-open revision.
    pub fn asset(&self, revision: usize, name: &str, limit: u64) -> Result<Vec<u8>> {
        let data = read(&self.path(revision, name)?, limit)?;
        if self.revisions[revision].files[name] != digest(&data) {
            return Err("Stale asset".into());
        }
        Ok(data)
    }
    pub fn json(&self, revision: usize, name: &str) -> Result<Value> {
        let limit = match name {
            "index.json" | "state.json" | "artifacts/build.json" => LARGE,
            _ => 64 << 20,
        };
        let data = self.asset(revision, name, limit)?;
        serde_json::from_slice(&data).map_err(|_| "Invalid database JSON".into())
    }
    /// The revision number is the compare-and-swap slot. A nonempty published
    /// directory is never replaced. Incomplete staging trees are not visible.
    pub fn commit(
        &self,
        expected: &str,
        stage: &str,
        actor: &str,
        build: impl FnOnce(&Path) -> Result<Value>,
    ) -> Result<Self> {
        let current = self.current();
        let n = current.revision + 1;
        if n >= 64 || expected != current.head || !valid_name(actor) || !valid_name(stage) {
            return Err("Stale head or invalid commit".into());
        }
        let tmp = temporary(&self.root)?;
        let data = build(&tmp)?;
        seal(&tmp, n, Some(expected.into()), stage, actor, data)?;
        if Self::open(&self.root)?.current().head != expected {
            return Err("Concurrent update. Reload design status".into());
        }
        fs::rename(&tmp, self.root.join(format!("r{n}")))
            .map_err(|_| "Concurrent or failed commit")?;
        Self::open(&self.root)
    }
    pub fn changes(&self, n: usize) -> Result<Value> {
        if n == 0 || n >= self.history().len() {
            return Err("No such revision delta".into());
        }
        let index = |i: usize| {
            if self.history()[i].files.contains_key("index.json") {
                self.json(i, "index.json")
            } else {
                Ok(json!({"objects":{}}))
            }
        };
        let old = index(n - 1)?;
        let new = index(n)?;
        let a = old["objects"].as_object().ok_or("Missing previous index")?;
        let b = new["objects"].as_object().ok_or("Missing current index")?;
        let sample = |names: Vec<&String>| json!({"count":names.len(),"ids":names.iter().take(32).collect::<Vec<_>>()});
        Ok(
            json!({"schema":"siliconforge.delta.v1","revision":n,"head":self.history()[n].head,"stage":self.history()[n].stage,
            "added":sample(b.keys().filter(|k|!a.contains_key(*k)).collect()),
            "removed":sample(a.keys().filter(|k|!b.contains_key(*k)).collect()),
            "modified":sample(a.keys().filter(|k|b.get(*k).is_some_and(|e|e!=&a[*k])).collect())}),
        )
    }
}
