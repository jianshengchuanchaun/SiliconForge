//! Host-selected inputs for placement, signal routing and stream-out.
use super::{Map, Result, digest, json_input, load, stream_out};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: String,
    netlist: PathBuf,
    lef: PathBuf,
    route: PathBuf,
    stream: PathBuf,
    library: PathBuf,
    utilization: u32,
}

fn resolve(base: &Path, path: &Path) -> Result<PathBuf> {
    if !path.components().all(|c| matches!(c, Component::Normal(_)))
        || path.to_string_lossy().contains(':')
    {
        return Err("Project assets must be relative paths inside the project.".into());
    }
    let real = base.join(path).canonicalize().map_err(|e| e.to_string())?;
    if !real.starts_with(base) || !real.is_file() {
        return Err("Project asset outside its directory or missing.".into());
    }
    Ok(real)
}

/// Never resolve a program relative to a project, working directory or PATH.
pub fn backend() -> Result<PathBuf> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let root = exe.parent().ok_or("Missing program directory.")?;
    #[cfg(test)]
    let root = root.parent().ok_or("Missing build directory.")?;
    let name = format!("rtl2gds-backend{}", env::consts::EXE_SUFFIX);
    let candidate = root.join(&name);
    if candidate.is_file() && !candidate.is_symlink() {
        return candidate.canonicalize().map_err(|e| e.to_string());
    }
    Err(format!("Install {name} alongside SiliconForge."))
}

pub fn command() -> Result<Command> {
    let exe = backend()?;
    let mut cmd = Command::new(&exe);
    cmd.current_dir(exe.parent().ok_or("Invalid backend path.")?)
        .env_clear()
        .stdin(Stdio::null());
    for name in ["SystemRoot", "WINDIR", "TEMP", "TMP", "LANG", "LC_ALL"] {
        if let Some(value) = env::var_os(name) {
            cmd.env(name, value);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    Ok(cmd)
}

pub struct Project {
    files: BTreeMap<&'static str, (PathBuf, u64, String)>,
    utilization: u32,
    demo: bool,
}

impl Project {
    pub fn bind(path: &Path) -> Result<Self> {
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        let base = path.parent().ok_or("Missing project root.")?;
        let bytes = load(&path, 1)?;
        let plan: Manifest = json_input(&bytes)?;
        if plan.schema != "siliconforge.implementation.v1" || !(1..=100).contains(&plan.utilization)
        {
            return Err("Invalid project schema or target utilization.".into());
        }
        let mut files = BTreeMap::new();
        files.insert("project", (path.clone(), 1, digest(&bytes)));
        for (key, rel, limit) in [
            ("lef", plan.lef, 64),
            ("netlist", plan.netlist, 64),
            ("route", plan.route, 1),
            ("library", plan.library, 512),
            ("stream", plan.stream, 1),
        ] {
            let real = resolve(base, &rel)?;
            let hash = digest(&load(&real, limit)?);
            files.insert(key, (real, limit, hash));
        }
        let map: Map = json_input(&load(&files["stream"].0, 1)?)?;
        if map.schema != "siliconforge.stream.v1"
            || !matches!(map.purpose.as_str(), "physical" | "demo")
            || map.route_sha256 != files["route"].2
            || map.library_sha256 != files["library"].2
        {
            return Err("Check stream map purpose, route and master library hashes.".into());
        }
        let program = backend()?;
        let hash = digest(&load(&program, 128)?);
        files.insert("backend", (program, 128, hash));
        Ok(Self {
            files,
            utilization: plan.utilization,
            demo: map.purpose == "demo",
        })
    }

    pub fn demo(&self) -> bool {
        self.demo
    }
    pub fn lef(&self) -> &Path {
        &self.files["lef"].0
    }
    pub fn summary(&self) -> Value {
        let hashes: BTreeMap<_, _> = self.files.iter().map(|(k, x)| (*k, &x.2)).collect();
        json!({"purpose":if self.demo {"demo"} else {"physical"},
            "utilization":self.utilization,"input_sha256":hashes,"release_allowed":false})
    }

    fn check(&self) -> Result<()> {
        for (key, (path, limit, hash)) in &self.files {
            if path.canonicalize().ok().as_ref() != Some(path)
                || digest(&load(path, *limit)?) != *hash
            {
                return Err(format!("Bound {key} changed. Reopen the project."));
            }
        }
        Ok(())
    }

    pub fn run(&self, out: &Path) -> Result<Value> {
        self.check()?;
        let mut cmd = command()?;
        if cmd.get_program() != self.files["backend"].0.as_os_str() {
            return Err("Backend changed. Reopen the project.".into());
        }
        fs::create_dir(out)
            .map_err(|e| format!("Choose a new run directory under an existing parent. {e}"))?;
        let out = out.canonicalize().map_err(|e| e.to_string())?;
        let file = |key: &str| &self.files[key].0;
        let status = cmd
            .arg("run")
            .arg("--lef")
            .arg(file("lef"))
            .arg("--netlist")
            .arg(file("netlist"))
            .arg("--out-dir")
            .arg(&out)
            .arg("--util")
            .arg(self.utilization.to_string())
            .arg("--route")
            .arg(file("route"))
            .arg("--routed-def")
            .output()
            .map_err(|e| format!("Cannot run backend. {e}"))?;
        if !status.status.success() {
            let detail = String::from_utf8_lossy(&status.stderr);
            return Err(format!(
                "Backend failed ({}). {}",
                status.status,
                detail.trim().chars().take(1200).collect::<String>()
            ));
        }
        self.check()?;
        for name in ["placed.def", "report.json", "physical.json"] {
            if !fs::symlink_metadata(out.join(name)).is_ok_and(|m| m.is_file()) {
                return Err(format!("Backend output missing or invalid. {name}"));
            }
        }
        let layout = out.join("layout.gds");
        let mut report = stream_out(
            &out,
            file("library"),
            file("route"),
            file("stream"),
            &layout,
        )?;
        let mut summary = self.summary();
        if summary["purpose"] != report["purpose"]
            || report["layout_sha256"] != digest(&load(&layout, 512)?)
        {
            return Err("Layout readback or stream purpose mismatch.".into());
        }
        for (key, value) in summary["input_sha256"].as_object_mut().unwrap() {
            if report["input_sha256"]
                .get(key)
                .is_some_and(|seen| seen != value)
            {
                return Err(format!("Stream inputs changed. {key}"));
            }
            report["input_sha256"][key] = value.take();
        }
        for name in ["routed.def", "upper_layers.lef"] {
            report["auxiliary_sha256"][name] = digest(&load(&out.join(name), 128)?).into();
        }
        report["schema"] = json!("siliconforge.build.v1");
        report["utilization"] = self.utilization.into();
        report["stage"] = json!("streamed");
        let bytes = serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?;
        let mut manifest =
            fs::File::create_new(out.join("build.json")).map_err(|e| e.to_string())?;
        manifest
            .write_all(&bytes)
            .and_then(|_| manifest.sync_all())
            .map_err(|e| e.to_string())?;
        Ok(report)
    }
}
