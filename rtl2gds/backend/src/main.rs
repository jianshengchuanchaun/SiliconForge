#![forbid(unsafe_code)]
mod preview;
use rtl2gds_backend::{place, Options, Result};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

const HELP: &str = "rtl2gds-backend 0.2.0
Usage:
  rtl2gds-backend run --lef FILE --netlist FILE --out-dir DIR [--util PCT | --grid COLSxROWS] [--svg] [--route FILE [--routed-def]]

  --lef FILE      Combined technology and standard-cell LEF subset
  --netlist FILE  Single flat gate-level Verilog module
  --out-dir DIR   Write placed.def and report.json
  --svg           Also write placement.svg
  --route FILE    Route signal nets with a JSON technology file into a fresh directory
  --routed-def    Also write routed.def and upper_layers.lef (requires --route)
  --util PCT      Target core utilization as an integer from 1 to 100 (default 65)
  --grid CxR      Use exactly C sites per row and R rows instead of automatic sizing
  -h, --help      Show this help
  -V, --version   Print version";

fn read(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

struct Staged(PathBuf);
impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn stage(dir: &Path, name: &str, data: &str) -> Result<Staged> {
    let path = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let staged = Staged(path);
    file.write_all(data.as_bytes())
        .map_err(|e| format!("cannot write {name}: {e}"))?;
    file.flush().map_err(|e| e.to_string())?;
    Ok(staged)
}

fn run() -> Result<()> {
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("-h" | "--help") => {
            println!("{HELP}");
            return Ok(());
        }
        Some("-V" | "--version") => {
            println!("rtl2gds-backend {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("run") => (),
        _ => return Err(HELP.into()),
    }
    let (mut lef, mut netlist, mut out) = (None, None, None);
    let mut route = None;
    let mut opt = Options::default();
    let mut seen = std::collections::BTreeSet::new();
    while let Some(key) = args.next() {
        if key == "--help" || key == "-h" {
            println!("{HELP}");
            return Ok(());
        }
        if !seen.insert(key.clone()) {
            return Err(format!("duplicate option {key}"));
        }
        if matches!(key.as_str(), "--svg" | "--routed-def") {
            continue;
        }
        let val = args
            .next()
            .filter(|v| !v.is_empty() && !v.starts_with("--"))
            .ok_or_else(|| format!("missing value for {key}"))?;
        match key.as_str() {
            "--lef" => lef = Some(PathBuf::from(val)),
            "--netlist" => netlist = Some(PathBuf::from(val)),
            "--out-dir" => out = Some(PathBuf::from(val)),
            "--route" => route = Some(PathBuf::from(val)),
            "--util" => {
                opt.utilization = val
                    .parse()
                    .map_err(|_| "invalid --util, expected integer percent")?
            }
            "--grid" => {
                let (x, y) = val.split_once('x').ok_or("expected --grid COLSxROWS")?;
                opt.grid = Some((
                    x.parse().map_err(|_| "invalid columns")?,
                    y.parse().map_err(|_| "invalid rows")?,
                ));
            }
            _ => return Err(format!("unknown option {key}")),
        }
    }
    let with_def = seen.contains("--routed-def");
    if with_def && route.is_none() {
        return Err("--routed-def requires --route FILE".into());
    }
    if opt.grid.is_some() && seen.contains("--util") {
        return Err("choose either --util or --grid".into());
    }
    let lef = lef.ok_or("missing --lef")?;
    let netlist = netlist.ok_or("missing --netlist")?;
    let out = out.ok_or("missing --out-dir")?;
    let p = place(&read(&lef)?, &read(&netlist)?, opt)?;
    let routed = route
        .as_ref()
        .map(|path| p.route(&read(path)?))
        .transpose()?;
    let report = routed
        .as_ref()
        .map_or_else(|| p.report_json(), |r| r.report_json.clone());
    fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut names = vec!["placed.def"];
    // Never leave a physical stream in place when superseding a placement.
    if out.join("physical.json").symlink_metadata().is_ok() {
        return Err("use a new output directory instead of overwriting physical.json".into());
    }
    if routed.is_some() {
        if fs::read_dir(&out)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
        {
            return Err("routing requires a fresh output directory".into());
        }
        names.push("physical.json");
        if with_def {
            names.extend(["routed.def", "upper_layers.lef"]);
        }
    }
    if seen.contains("--svg") {
        names.push("placement.svg");
    }
    names.push("report.json");
    let paths: Vec<_> = names.iter().map(|name| out.join(name)).collect();
    for path in &paths {
        if path.exists() {
            let dst = path.canonicalize().map_err(|e| e.to_string())?;
            if !dst.is_file()
                || dst == lef.canonicalize().map_err(|e| e.to_string())?
                || dst == netlist.canonicalize().map_err(|e| e.to_string())?
            {
                return Err(format!("refusing to replace {}", path.display()));
            }
        }
    }
    let mut staged = vec![stage(&out, "placed.def", &p.def())?];
    if let Some(route) = routed {
        staged.push(stage(&out, "physical.json", &route.physical_json)?);
        if with_def {
            staged.push(stage(&out, "routed.def", &route.routed_def)?);
            staged.push(stage(&out, "upper_layers.lef", &route.upper_layers_lef)?);
        }
    }
    if seen.contains("--svg") {
        staged.push(stage(&out, "placement.svg", &preview::render(&p))?);
    }
    staged.push(stage(&out, "report.json", &report)?);
    for (file, dest) in staged.iter().zip(&paths) {
        fs::rename(&file.0, dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    print!("{report}");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
