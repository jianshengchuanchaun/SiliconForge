//! Launch only the bundled, read-only logic checkers. A completed check can
//! report a difference. Callers must inspect status, not the process exit code.
use serde_json::{Value, json};
use sf_core::sha256::digest;
use sf_db::Result;
use std::{
    ffi::OsString,
    fs,
    path::Path,
    process::{Command, Stdio},
};

pub fn supports(kind: &str) -> bool {
    matches!(
        kind,
        "check-rtl" | "simulate-rtl" | "simulate-gate" | "equiv-synth" | "equiv-route"
    )
}

fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = path.symlink_metadata().map_err(|e| e.to_string())?;
    if !file.is_file() || file.len() > limit {
        return Err("Expected a bounded regular file".into());
    }
    fs::read(path).map_err(|e| e.to_string())
}

fn options(kind: &str, args: &[OsString]) -> Result<()> {
    let mut flags = std::collections::BTreeSet::new();
    for pair in args.chunks(2) {
        let [flag, val] = pair else {
            return Err("Missing option value".into());
        };
        let flag = flag.to_str().unwrap_or_default();
        let ok = match flag {
            "--map" => kind.starts_with("equiv-"),
            "--top" => kind == "simulate-rtl",
            "--cycles" => {
                kind.starts_with("simulate-")
                    && val
                        .to_str()
                        .and_then(|s| s.parse::<u32>().ok())
                        .is_some_and(|n| (1..=4096).contains(&n))
            }
            "--vectors" => kind.starts_with("simulate-"),
            _ => false,
        };
        if !ok || val.is_empty() || val.to_string_lossy().starts_with('-') || !flags.insert(flag) {
            return Err("Invalid or duplicate logic option".into());
        }
    }
    if flags.contains("--cycles") && flags.contains("--vectors") {
        return Err("The vector file already determines the cycle count".into());
    }
    Ok(())
}

pub fn run(kind: &str, args: &[OsString]) -> Result<Value> {
    if let [source] = args
        && kind == "check-rtl"
    {
        let bytes = read(source.as_ref(), 1 << 20)?;
        let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
        let diagnostic = sf_physical::synthesis::check_rtl(text).err();
        return Ok(
            json!({"schema":"siliconforge.rtl-check.v1","rtl_sha256":digest(&bytes),
            "status":if diagnostic.is_some() {"ERROR"} else {"OK"},"diagnostic":diagnostic,"release_allowed":false}),
        );
    }
    let [input, out, opts @ ..] = args else {
        return Err("Expected a logic input and new directory".into());
    };
    let (script, schema, stage, rev) = match kind {
        "simulate-rtl" => ("simulate", "simulation", "rtl", 0),
        "simulate-gate" => ("simulate", "simulation", "gate", 1),
        "equiv-synth" => ("stage_formal", "stage-formal", "syn", 1),
        "equiv-route" => ("stage_formal", "stage-formal", "route", 3),
        _ => return Err("Expected check-rtl SOURCE.v".into()),
    };
    options(kind, opts)?;
    let pin = || {
        if rev == 0 {
            read(input.as_ref(), 1 << 20).map(|b| digest(&b))
        } else {
            read(
                &Path::new(input).join(format!("r{rev}/manifest.json")),
                1 << 20,
            )
            .map(|b| digest(&b))
        }
    };
    let expected = pin()?;
    let output = Path::new(out);
    if output.try_exists().map_err(|e| e.to_string())? {
        return Err("Choose a new output directory".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let rel = format!("scripts/sf_signoff/{script}.py");
    let mut path = exe.parent().ok_or("Invalid installation")?.join(&rel);
    if cfg!(debug_assertions) && !path.exists() {
        path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(rel);
    }
    if !path.is_file() || path.is_symlink() {
        return Err("Install the bundled logic scripts".into());
    }
    let mut cmd = Command::new(if cfg!(windows) { "python" } else { "python3" });
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args(["-I", "-B", "-X", "utf8"])
        .arg(path)
        .stdin(Stdio::null());
    if rev == 0 || stage == "gate" {
        cmd.arg(stage).arg(input);
    } else {
        cmd.arg(input).arg(stage);
    }
    for (key, _) in std::env::vars_os() {
        let s = key.to_string_lossy().to_ascii_uppercase();
        if ["KEY", "TOKEN", "SECRET", "PASSWORD"]
            .iter()
            .any(|suffix| s.ends_with(suffix))
            || s.starts_with("SF_EXPECT_")
        {
            cmd.env_remove(key);
        }
    }
    let result = cmd
        .arg(out)
        .args(opts)
        .output()
        .map_err(|e| format!("Python 3: {e}"))?;
    if !result.status.success() && (schema != "stage-formal" || result.stdout.is_empty()) {
        return Err(String::from_utf8_lossy(&result.stderr)
            .lines()
            .last()
            .unwrap_or("Incomplete logic check")
            .chars()
            .take(480)
            .collect());
    }
    let report: Value = serde_json::from_slice(&result.stdout).map_err(|e| e.to_string())?;
    let stored: Value = serde_json::from_slice(&read(&output.join("manifest.json"), 16 << 20)?)
        .map_err(|e| e.to_string())?;
    if !result.status.success()
        && !(matches!(result.status.code(), Some(1)) && report["status"] == "DIFFERENT"
            || matches!(result.status.code(), Some(2)) && report["status"] == "INCONCLUSIVE")
    {
        return Err("Abnormal proof termination".into());
    }
    if report == stored
        && report["status"] == "INCONCLUSIVE"
        && report["binding"]["stage_head"].is_null()
    {
        return Err(report["reason"]
            .as_str()
            .unwrap_or("Cannot load design stage")
            .to_owned());
    }
    if report != stored
        || report["schema"] != format!("siliconforge.{schema}.v1")
        || report["stage"] != stage
        || report["release_allowed"] != false
        || report["binding"][if rev == 0 { "rtl_sha256" } else { "stage_head" }] != expected
        || pin()? != expected
    {
        return Err("Logic report or stage binding mismatch".into());
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stages_cannot_be_overridden() {
        let check = |s: &str| {
            options(
                "simulate-gate",
                &s.split_whitespace().map(OsString::from).collect::<Vec<_>>(),
            )
            .is_ok()
        };
        assert!(check("--cycles 32"));
        assert!(check("--vectors test.json"));
        for s in [
            "--cycles 0",
            "--cycles 4097",
            "--cycles 2 --cycles 3",
            "--cycles 2 --vectors f",
            "--map f",
            "--route",
            "--top fake",
            "--vectors --help",
        ] {
            assert!(!check(s), "{s}");
        }
    }
}
