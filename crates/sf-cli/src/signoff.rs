//! Expose a host-selected, content-pinned process kit. An agent can request
//! a fixed operation only. Neither the job location nor a command is an RPC option.
use super::{Failure, USAGE, io_error, load, repair};
use serde::Deserialize;
use serde_json::Value;
use sf_gds::Document;
use std::{
    env,
    ffi::OsString,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(super) struct Kit {
    profile: PathBuf,
    host: Option<OsString>,
    fingerprint: Option<String>,
    source: Option<PathBuf>,
    source_hash: Option<String>,
    pub(super) full: bool,
    pub(super) block: bool,
    pub(super) lvs: bool,
}

fn usage() -> Failure {
    ("Usage", USAGE.into())
}

pub(super) fn row_pin(plan: &Path) -> Result<String, Failure> {
    let mut bytes = Vec::new();
    std::fs::File::open(plan)
        .map_err(io_error)?
        .take(1_048_577)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    let v: Value =
        serde_json::from_slice(&bytes).map_err(|_| ("Row", "Expected a row project".into()))?;
    if bytes.len() > 1_048_576 || v["schema"] != "siliconforge.row-project.v1" {
        return Err(("Row", "Expected a row project up to 1 MiB".into()));
    }
    Ok(sf_core::sha256::digest(&bytes))
}

pub(super) fn feedback(args: &[OsString]) -> Result<Value, Failure> {
    let (op, rest) = args.split_first().ok_or_else(usage)?;
    let valid = match op.to_str() {
        Some("inspect") => matches!(rest, [_, _]) || matches!(rest,[_,_,f,_] if f=="--plan"),
        Some("compare") => matches!(rest, [_, _, _]) || matches!(rest,[_,_,_,f,_] if f=="--plan"),
        Some("hold-review") => matches!(rest, [_, _]),
        Some("hold" | "eco") => {
            matches!(rest,[_,_,_,_,pin,f,opts @ ..] if f=="--authorize-verify"
                && (opts.is_empty() || matches!(opts, [j,n] if j=="--jobs" && matches!(n.to_str(),Some("1"|"2"|"3"))))
                && pin.to_str().is_some_and(|s|s.len()==64 && s.bytes().all(|b|b.is_ascii_hexdigit())))
        }
        Some("repair" | "auto") => {
            matches!(rest,[_,_,_,_,pin,f] if f=="--authorize-verify" && pin.to_str().is_some_and(|s|s.len()==64 && s.bytes().all(|b|b.is_ascii_hexdigit())))
        }
        _ => false,
    };
    if !valid {
        return Err(usage());
    }
    let exe = env::current_exe().map_err(io_error)?;
    let hold = matches!(op.to_str(), Some("hold" | "hold-review" | "eco"));
    let script = if hold {
        "scripts/sf_signoff/hold_loop.py"
    } else {
        "scripts/sf_signoff/feedback.py"
    };
    let mut path = exe.parent().ok_or_else(usage)?.join(script);
    if cfg!(debug_assertions) && !path.is_file() {
        path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(script);
    }
    if !path.is_file() || path.is_symlink() {
        return Err((
            "Feedback",
            "Install the bundled verification scripts.".into(),
        ));
    }
    let mut cmd = Command::new(if cfg!(windows) { "python" } else { "python3" });
    cmd.args(["-I", "-B"])
        .arg(path)
        .arg(op)
        .arg(exe)
        .args(rest)
        .stdin(Stdio::null());
    for (k, _) in env::vars_os() {
        if k.to_str().is_some_and(|s| {
            s.ends_with("_KEY") || s.ends_with("_TOKEN") || s.starts_with("SF_EXPECT_")
        }) {
            cmd.env_remove(k);
        }
    }
    let r = cmd.output().map_err(io_error)?;
    if !r.status.success() {
        let msg = String::from_utf8_lossy(&r.stderr);
        return Err((
            "Feedback",
            msg.trim()
                .lines()
                .last()
                .unwrap_or("Feedback failed.")
                .chars()
                .take(260)
                .collect(),
        ));
    }
    let value: Value =
        serde_json::from_slice(&r.stdout).map_err(|_| ("Feedback", "Invalid response".into()))?;
    let schema = if hold {
        "siliconforge.hold-loop.v1"
    } else {
        "siliconforge.verification-feedback.v1"
    };
    if value["schema"] != schema
        || value["release_allowed"] != false
        || value["human_approval"] != "PENDING"
        || value["waivers_applied"] != 0
    {
        return Err(("Feedback", "Invalid feedback boundary.".into()));
    }
    Ok(value)
}

pub(super) fn closure(
    plan: &Path,
    out: &Path,
    opts: &[OsString],
    row_pin: Option<&str>,
) -> Result<Value, Failure> {
    worker(plan, out, opts, row_pin, false)
}

pub(super) fn counter_flow(
    plan: &Path,
    out: &Path,
    driver: &OsString,
    pin: &OsString,
) -> Result<Value, Failure> {
    worker(
        plan,
        out,
        &["--adapter".into(), driver.clone(), pin.clone()],
        None,
        true,
    )
}
fn worker(
    plan: &Path,
    out: &Path,
    opts: &[OsString],
    row_pin: Option<&str>,
    counter: bool,
) -> Result<Value, Failure> {
    let exe = env::current_exe().map_err(io_error)?;
    let (worker, schema) = if counter {
        (
            "scripts/sf_signoff/counter.py",
            "siliconforge.counter-history.v1",
        )
    } else if row_pin.is_some() {
        (
            "scripts/sf_signoff/row_flow.py",
            "siliconforge.row-result.v1",
        )
    } else {
        (
            "scripts/sf_signoff/closure.py",
            "siliconforge.closure-result.v1",
        )
    };
    let mut path = exe.parent().ok_or_else(usage)?.join(worker);
    if cfg!(debug_assertions) && !path.is_file() {
        path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(worker);
    }
    if !path.is_file() || path.is_symlink() {
        return Err((
            "Closure",
            "Install the bundled verification scripts.".into(),
        ));
    }
    let mut cmd = Command::new(if cfg!(windows) { "python" } else { "python3" });
    cmd.args(["-I", "-B"])
        .arg(path)
        .arg(exe)
        .arg(plan)
        .arg(out)
        .stdin(Stdio::null());
    match opts {
        [_, driver, pin]
            if counter
                && pin
                    .to_str()
                    .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())) =>
        {
            cmd.arg(driver).arg(pin);
        }
        [] => {}
        [flag, host] if flag == "--eda-host" && !host.is_empty() => {
            cmd.arg(host);
        }
        _ => return Err(usage()),
    }
    for (k, _) in env::vars_os() {
        if k.to_str().is_some_and(|s| {
            s.ends_with("_KEY") || s.ends_with("_TOKEN") || s.starts_with("SF_EXPECT_")
        }) {
            cmd.env_remove(k);
        }
    }
    if let Some(hash) = row_pin {
        cmd.env("SF_EXPECT_ROW_PROJECT", hash);
    }
    let data = cmd.output().map_err(io_error)?;
    if !data.status.success() {
        let message = String::from_utf8_lossy(&data.stderr);
        let message = message.trim();
        return Err((
            "Closure",
            if message.is_empty() || message.len() > 500 || message.contains(['\n', '\r']) {
                "Closure stopped. Review the local evidence.".into()
            } else {
                message.to_string()
            },
        ));
    }
    let result: Value = serde_json::from_slice(&data.stdout)
        .map_err(|_| ("Closure", "Invalid closure response.".to_string()))?;
    if result["release_allowed"] != false
        || result["schema"] != schema
        || row_pin.is_some_and(|h| result["plan_sha256"] != h)
    {
        return Err(("Closure", "Unexpected closure record.".into()));
    }
    Ok(result)
}

pub(super) fn bind_layout(
    layout: &Path,
    template: &Path,
    output: &Path,
    source: Option<&Path>,
    template_hash: Option<&str>,
    layout_hash: Option<&str>,
) -> Result<Value, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let worker = "scripts/sf_signoff/bind.py";
    let mut script = exe.parent().ok_or("No program directory")?.join(worker);
    if cfg!(debug_assertions) && !script.is_file() {
        script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(worker);
    }
    if !script.is_file() || script.is_symlink() {
        return Err("Install the bundled profile builder.".into());
    }
    let mut cmd = Command::new(if cfg!(windows) { "python" } else { "python3" });
    cmd.args(["-I", "-B"])
        .arg(script)
        .arg("--cli")
        .arg(exe)
        .arg("--layout")
        .arg(layout)
        .arg("--template")
        .arg(template)
        .arg("--output")
        .arg(output)
        .stdin(Stdio::null());
    for (key, _) in env::vars_os() {
        if key.to_str().is_some_and(|s| {
            s.ends_with("_KEY") || s.ends_with("_TOKEN") || s.starts_with("SF_EXPECT_")
        }) {
            cmd.env_remove(key);
        }
    }
    if let Some(path) = source {
        cmd.arg("--source").arg(path);
    }
    if let Some(h) = template_hash {
        cmd.arg("--fingerprint").arg(h);
    }
    if let Some(h) = layout_hash {
        cmd.arg("--expected-layout").arg(h);
    }
    let out = cmd
        .output()
        .map_err(|_| "Python 3 is required to build a profile.")?;
    if !out.status.success() {
        let message = String::from_utf8_lossy(&out.stderr);
        let message = message.trim();
        return Err(
            if message.is_empty() || message.len() > 500 || message.contains(['\n', '\r']) {
                "Unable to bind the layout. Check the selected template, top, layer map, GDS and output directory.".into()
            } else {
                message.to_owned()
            },
        );
    }
    let data: Value =
        serde_json::from_slice(&out.stdout).map_err(|_| "Invalid profile builder response.")?;
    if data["scope"] != "full_chip"
        || data["release_allowed"] != false
        || layout_hash.is_some_and(|h| data["reference_sha256"] != h)
        || !output.join("profile.json").is_file()
    {
        return Err("New profile does not match the requested layout.".into());
    }
    Ok(data)
}

impl Kit {
    /// A new build never inherits a previous design's LVS source.
    pub(super) fn for_build(&self, dir: &Path, hash: &str) -> Result<Self, String> {
        if !self.full {
            return Err("A full-layout template is required.".into());
        }
        let target = dir.join("verification");
        let info = bind_layout(
            &dir.join("layout.gds"),
            &self.profile,
            &target,
            self.source.as_deref(),
            self.fingerprint.as_deref(),
            Some(hash),
        )?;
        let kit = Self::bind(target.join("profile.json"), self.host.clone(), None)
            .map_err(|(_, msg)| msg)?;
        if kit.fingerprint.as_deref() != info["profile_sha256"].as_str()
            || !kit.full
            || kit.lvs != self.source.is_some()
            || (kit.lvs
                && (kit.source_hash != self.source_hash
                    || info["source_sha256"].as_str() != self.source_hash.as_deref()))
        {
            return Err("Verification template or reference changed during the build.".into());
        }
        Ok(kit)
    }
    pub(super) fn bind(
        profile: PathBuf,
        host: Option<OsString>,
        source: Option<PathBuf>,
    ) -> Result<Self, Failure> {
        let mut kit = Self {
            profile: profile.canonicalize().map_err(io_error)?,
            host,
            fingerprint: None,
            source_hash: None,
            source,
            full: false,
            block: false,
            lvs: true,
        };
        let v = kit.invoke("pdk", None).map_err(|e| ("Profile", e))?;
        kit.fingerprint = Some(v["profile_sha256"].as_str().ok_or_else(usage)?.to_owned());
        kit.full = v["scope"] == "full_chip";
        kit.block = v["scope"] == "hierarchical_block";
        kit.lvs = v["lvs_ready"] != false;
        if kit.full {
            kit.source_hash = v["source_sha256"].as_str().map(String::from);
        }
        Ok(kit)
    }

    pub(super) fn invoke(
        &self,
        mode: &str,
        input: Option<(&Document, &[u8])>,
    ) -> Result<Value, String> {
        let exe = env::current_exe().map_err(|e| e.to_string())?;
        let worker = "scripts/sf_signoff/bridge.py";
        let mut bridge = exe.parent().ok_or("No program directory")?.join(worker);
        if !bridge.is_file() && cfg!(debug_assertions) {
            bridge = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(worker);
        }
        if !bridge.is_file() {
            return Err("Install the bundled signoff worker beside the CLI".into());
        }
        let mut cmd = Command::new(if cfg!(windows) { "python" } else { "python3" });
        cmd.args(["-I", "-B"])
            .arg(bridge)
            .arg("--cli")
            .arg(&exe)
            .arg("--profile")
            .arg(&self.profile)
            .arg("--mode")
            .arg(mode)
            .env_remove("OPENAI_API_KEY")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GH_TOKEN");
        if let Some(host) = &self.host {
            cmd.arg("--eda-host").arg(host);
        }
        if let Some(hash) = &self.fingerprint {
            cmd.arg("--fingerprint").arg(hash);
        }
        if let Some(source) = &self.source {
            cmd.arg("--source").arg(source);
        }
        if let Some(hash) = &self.source_hash {
            cmd.env("SF_EXPECT_SOURCE_SHA256", hash);
        }
        let encoded;
        let bytes = match input {
            Some((_, raw)) if (self.full || self.block) && mode != "pdk" => raw,
            Some((doc, _)) if mode != "pdk" => {
                encoded = doc.encode();
                &encoded[..]
            }
            _ => &[],
        };
        if bytes.len() > (if self.full { 512 } else { 32 }) * 1024 * 1024 {
            return Err("Layout exceeds profile size limit".into());
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| "Python 3 required for Calibre integration")?;
        let input = child
            .stdin
            .take()
            .ok_or("Missing worker pipe")?
            .write_all(bytes);
        let out = child
            .wait_with_output()
            .map_err(|_| "Worker did not finish")?;
        if !out.status.success() {
            let reason = String::from_utf8_lossy(&out.stderr);
            let msg = reason.trim();
            return Err(
                if !msg.is_empty() && msg.len() <= 200 && !msg.contains(['\n', '\r']) {
                    msg.to_owned()
                } else {
                    "Kit validation or check runner failed".into()
                },
            );
        }
        input.map_err(|_| "Could not send layout to worker")?;
        if out.stdout.len() > 1024 * 1024 {
            return Err("Oversized worker response".into());
        }
        serde_json::from_slice(&out.stdout).map_err(|_| "Invalid worker response".into())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    cell: String,
    allowed: Vec<[u16; 2]>,
    markers: Vec<[i64; 4]>,
    lvs_mismatch: bool,
}

pub(super) fn execute(args: &[OsString]) -> Result<Value, Failure> {
    match args {
        [op, profile, opts @ ..] if op == "pdk-check" => {
            let source = match opts {
                [] => None,
                [flag, path] if flag == "--source" => Some(path.into()),
                _ => return Err(usage()),
            };
            Kit {
                profile: PathBuf::from(profile).canonicalize().map_err(io_error)?,
                host: None,
                fingerprint: None,
                source_hash: None,
                source,
                full: false,
                block: false,
                lvs: true,
            }
            .invoke("pdk", None)
            .map_err(|e| ("Profile", e))
        }
        [op, input, reference, output] if op == "propose-metal" => {
            let req: Evidence = serde_json::from_reader(io::stdin().lock().take(1024 * 1024))
                .map_err(|_| usage())?;
            repair::propose(
                &load(input.as_ref())?,
                &load(reference.as_ref())?,
                &req.cell,
                &req.allowed,
                &req.markers,
                req.lvs_mismatch,
                output.as_ref(),
            )
            .map_err(|e| ("Repair", e))
        }
        [op, input, profile, opts @ ..] if op == "signoff" => {
            let (mut host, mut mode, mut source) = (None, None, None);
            let mut it = opts.iter();
            while let Some(flag) = it.next() {
                let value = it.next().ok_or_else(usage)?;
                match flag.to_str() {
                    Some("--mode") if mode.is_none() => {
                        mode = Some(value.to_str().ok_or_else(usage)?)
                    }
                    Some("--source") if source.is_none() => source = Some(value.into()),
                    Some("--eda-host") if host.is_none() => host = Some(value.clone()),
                    _ => return Err(usage()),
                }
            }
            let mode = mode.unwrap_or("both");
            if !matches!(mode, "drc" | "lvs" | "both" | "repair") {
                return Err(usage());
            }
            let kit = Kit::bind(profile.into(), host, source)?;
            if (kit.full || kit.block) && mode == "repair" {
                return Err(("Profile", "Repairs require an isolated cell.".into()));
            }
            let raw = std::fs::read(input).map_err(io_error)?;
            let doc = sf_gds::decode(&raw).map_err(|e| (e.code(), e.to_string()))?;
            kit.invoke(mode, Some((&doc, &raw)))
                .map_err(|e| ("Signoff", e))
        }
        _ => Err(usage()),
    }
}
