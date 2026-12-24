//! Internal SiliconForge coordinator. All tool invocations use argv, never a shell.
mod flow;
mod tools;
use flow::Start;
use serde_json::{Value, json};
use std::{
    env,
    ffi::{OsStr, OsString},
    io::{self, Write},
    path::Path,
    process::{Command, ExitCode, Stdio},
};
use tools::Tools;

const USAGE: &str = "rtl2gds [--root DIR] tools | plan rtl|netlist|gds | inspect FILE.gds | review-status FILE.gds | backend ARGS...";
fn child(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

fn layout_output(action: &str, bytes: &[u8]) -> Result<Value, String> {
    let data: Value = serde_json::from_slice(bytes).map_err(|_| "Invalid SiliconForge JSON")?;
    let valid = match action {
        "inspect" => {
            data["schema"] == "siliconforge.layout.summary.v1"
                && data["cells"].is_array()
                && data["dbu_m"].as_f64().is_some_and(|v| v > 0.0)
        }
        "review-status" => {
            data["schema"] == "siliconforge.review.v1"
                && data["release_allowed"] == false
                && data["human_approval"] == "PENDING"
        }
        _ => false,
    };
    if !valid
        || data["verification"]["drc"] != "NOT_RUN"
        || data["verification"]["lvs"] != "NOT_RUN"
    {
        return Err("Unexpected layout schema or verification claim.".into());
    }
    Ok(data)
}

fn layout(tools: &Tools, action: &str, file: &OsStr) -> Result<Value, String> {
    let bin = tools.layout.first().ok_or("SiliconForge CLI is missing.")?;
    let path = Path::new(file);
    if !path.is_file() {
        return Err("Expected an existing GDS file.".into());
    }
    let result = child(bin)
        .arg(action)
        .arg(path)
        .output()
        .map_err(|e| e.to_string())?;
    if !result.status.success() {
        let diagnostic: Value = serde_json::from_slice(&result.stderr).unwrap_or(Value::Null);
        let code = diagnostic["error"].as_str().unwrap_or("unknown failure");
        return Err(format!("SiliconForge {action} failed ({code})."));
    }
    layout_output(action, &result.stdout)
}

fn dispatch(args: &[OsString]) -> Result<Option<Value>, String> {
    if matches!(args,[a] if a=="-h" || a=="--help") {
        return Ok(Some(json!({"usage":USAGE})));
    }
    let (root, args) = match args {
        [flag, root, rest @ ..] if flag == "--root" => (
            Path::new(root)
                .canonicalize()
                .map_err(|_| "Invalid installation root.")?,
            rest,
        ),
        _ => (tools::installed_root()?, args),
    };
    let tools = Tools::discover(&root);
    let data = match args {
        [cmd] if cmd == "tools" => tools.describe(),
        [cmd, entry] if cmd == "plan" => {
            flow::plan(Start::parse(entry.to_str().unwrap_or(""))?, &tools)
        }
        [cmd, file] if cmd == "inspect" || cmd == "review-status" => {
            layout(&tools, cmd.to_str().unwrap(), file)?
        }
        [cmd, rest @ ..] if cmd == "backend" && !rest.is_empty() => {
            let bin = tools.backend.first().ok_or("Backend CLI is missing.")?;
            let status = child(bin).args(rest).status().map_err(|e| e.to_string())?;
            if !status.success() {
                return Err(format!("Physical backend failed ({status})."));
            }
            return Ok(None);
        }
        _ => return Err(USAGE.into()),
    };
    Ok(Some(data))
}

fn run() -> Result<(), String> {
    if let Some(value) = dispatch(&env::args_os().skip(1).collect::<Vec<_>>())? {
        writeln!(io::stdout(), "{value:#}").map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            let _ = writeln!(
                io::stderr(),
                "{}",
                json!({"error":"Coordinator","message":message})
            );
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_and_unbound_pass_claims_are_rejected() {
        assert!(layout_output("inspect", b"{}").is_err());
        let mut v = json!({"schema":"siliconforge.review.v1","release_allowed":false,"human_approval":"PENDING",
                         "verification":{"drc":"NOT_RUN","lvs":"NOT_RUN"}});
        assert!(layout_output("review-status", v.to_string().as_bytes()).is_ok());
        v["verification"]["drc"] = json!("PASS");
        assert!(layout_output("review-status", v.to_string().as_bytes()).is_err());
    }
}
