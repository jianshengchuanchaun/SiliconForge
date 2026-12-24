//! Resolve known binaries under the trusted installation, never from the input directory or PATH.
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Tools {
    pub layout: Vec<PathBuf>,
    pub backend: Vec<PathBuf>,
}

fn executable(stem: &str) -> String {
    format!("{stem}{}", env::consts::EXE_SUFFIX)
}

fn builds(base: &Path, stem: &str) -> Vec<PathBuf> {
    ["release", "debug"]
        .into_iter()
        .map(|profile| base.join("target").join(profile).join(executable(stem)))
        .filter(|p| p.is_file())
        .collect()
}

fn version(name: &str) -> Option<[u32; 3]> {
    let mut parts = name.strip_prefix('v')?.split('.');
    let v = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(v)
}

fn packages(base: &Path) -> Vec<PathBuf> {
    let mut packages = Vec::new();
    let Ok(entries) = fs::read_dir(base.join("dist")) else {
        return vec![];
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(v) = version(name) else { continue };
        let dir = format!(
            "SiliconForge-{}-{}-{}",
            &name[1..],
            env::consts::OS,
            env::consts::ARCH
        );
        let path = entry.path().join(dir).join(executable("siliconforge"));
        if path.is_file() {
            packages.push((v, path));
        }
    }
    packages.sort_unstable_by(|a, b| b.cmp(a));
    packages.into_iter().map(|(_, p)| p).collect()
}

impl Tools {
    pub fn discover(root: &Path) -> Self {
        // A single unpacked SiliconForge distribution may contain all four binaries.
        let sibling = |name: &str| root.join(executable(name));
        if sibling("siliconforge").is_file() || sibling("rtl2gds-backend").is_file() {
            let local = |name: &str| {
                Some(sibling(name))
                    .filter(|p| p.is_file())
                    .into_iter()
                    .collect()
            };
            return Self {
                layout: local("siliconforge"),
                backend: local("rtl2gds-backend"),
            };
        }
        if !root.join("coordinator/Cargo.toml").is_file() {
            return Self::default();
        }
        let backend = builds(&root.join("backend"), "rtl2gds-backend");
        let mut layout = Vec::new();
        if let Some(parent) = root.parent() {
            let base = parent.join("SiliconForge");
            layout.extend(builds(&base, "siliconforge"));
            layout.extend(packages(&base));
        }
        Self { backend, layout }
    }
    pub fn describe(&self) -> Value {
        let tool = |list: &[PathBuf]| json!({"selected":list.first(),"candidates":list,"discovered":!list.is_empty()});
        json!({"schema":"rtl2gds.tools.v1","layout":tool(&self.layout),"backend":tool(&self.backend)})
    }
}

pub fn installed_root() -> Result<PathBuf, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    if let Some(parent) = exe.parent()
        && (parent.join(executable("siliconforge")).is_file()
            || parent.join(executable("rtl2gds-backend")).is_file())
    {
        return Ok(parent.to_owned());
    }
    exe.ancestors()
        .find(|dir| {
            dir.join("coordinator/Cargo.toml").is_file() && dir.join("ARCHITECTURE.md").is_file()
        })
        .map(Path::to_owned)
        .ok_or_else(|| "Cannot locate RTL2GDS next to this program. Use --root DIR.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions_are_ordered_numerically() {
        assert!(version("v0.10.0") > version("v0.9.0"));
        assert_eq!(version("v1.0.0-test"), None);
        assert_eq!(version("1.0.0"), None);
        assert_eq!(version("v1.0.0.1"), None);
    }
    #[test]
    fn missing_tools_are_explicit() {
        let tools = Tools::default().describe();
        assert_eq!(tools["backend"]["discovered"], false);
        assert!(tools["layout"]["selected"].is_null());
    }
}
