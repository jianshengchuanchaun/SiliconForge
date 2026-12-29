//! Native launcher for the trusted sibling CLI. Only explicit user actions start a check.
use super::{ACCENT, App, MUTED, egui, sha256::digest};
use crate::theme;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    time::{Duration, Instant},
};

const WARN: egui::Color32 = egui::Color32::LIGHT_YELLOW;

#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    host: String,
    profile: Option<Kit>,
    pending: Option<Task>,
    result: Option<Run>,
    error: String,
    recent: Vec<(PathBuf, String)>,
    refreshed: Option<Instant>,
}

#[derive(Clone)]
struct Kit {
    path: PathBuf,
    info: Value,
    source: Option<(PathBuf, String)>,
    labels: Arc<Labels>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    path: PathBuf,
    sha: String,
    cell: String,
    isolated: bool,
}

struct Run {
    input: Snapshot,
    path: PathBuf,
    data: Value,
}

enum Update {
    Progress(&'static str),
    Profile(Kit),
    Checked(Run),
}
type Reply = Result<Update, String>;
struct Task {
    messages: Receiver<Reply>,
    label: &'static str,
    start: Instant,
    bound: Option<Snapshot>,
    stale: bool,
}

pub(super) fn cli() -> Result<Command, String> {
    let bin = env::current_exe()
        .map_err(|_| "Cannot locate the viewer.")?
        .with_file_name(format!("siliconforge{}", env::consts::EXE_SUFFIX));
    #[cfg(test)]
    let bin = bin
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join(bin.file_name().unwrap());
    if !bin.is_file() || bin.is_symlink() {
        return Err("Install siliconforge beside the viewer.".into());
    }
    let mut cmd = Command::new(bin);
    cmd.env_remove("SF_EXPECT_GDS_SHA256")
        .env_remove("SF_EXPECT_PROFILE_SHA256")
        .env_remove("SF_EXPECT_SOURCE_SHA256");
    cmd.stdin(Stdio::null());
    for (name, _) in env::vars_os() {
        if name
            .to_str()
            .is_some_and(|n| n.ends_with("_KEY") || matches!(n, "GH_TOKEN" | "GITHUB_TOKEN"))
        {
            cmd.env_remove(name);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    Ok(cmd)
}

pub(super) fn invoke(cmd: &mut Command) -> Result<Value, String> {
    let out = cmd
        .output()
        .map_err(|_| "Could not start the bundled SiliconForge CLI.")?;
    if !out.status.success() {
        let msg = serde_json::from_slice::<Value>(&out.stderr).unwrap_or_default();
        return Err(msg["message"]
            .as_str()
            .unwrap_or("CLI failed. Check Python 3 and the bundled verification scripts.")
            .chars()
            .take(500)
            .collect());
    }
    serde_json::from_slice(&out.stdout).map_err(|_| "Invalid verification response.".into())
}

fn file_hash(path: &Path) -> Result<String, String> {
    Ok(digest(&limited_read(path, 512)?))
}

fn limited_read(path: &Path, limit_mib: u64) -> Result<Vec<u8>, String> {
    let limit = limit_mib * 1024 * 1024;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|_| format!("Cannot read {}.", path.display()))?;
    if bytes.len() as u64 > limit {
        return Err(format!("Input exceeds {limit_mib} MiB."));
    }
    Ok(bytes)
}

// Only the desktop holds the private labels. The CLI has already validated
// the Stream map format. Recheck both pinned files before showing any names.
type Labels = BTreeMap<(u16, u16), String>;

fn load_labels(path: &Path, expected: &str) -> Result<Labels, String> {
    let manifest = limited_read(path, 1)?;
    if digest(&manifest) != expected {
        return Err("Profile changed. Reload the profile.".into());
    }
    let profile: Value =
        serde_json::from_slice(manifest.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&manifest))
            .map_err(|_| "Invalid profile JSON.")?;
    let root = path.parent().ok_or("Missing profile directory.")?;
    let name = profile["layermap"].as_str().ok_or("Missing layer map.")?;
    let map = root
        .join(name)
        .canonicalize()
        .map_err(|_| "Layer map unavailable.")?;
    if !map.starts_with(root) {
        return Err("Layer map outside the selected profile.".into());
    }
    let bytes = limited_read(&map, 16)?;
    if profile["asset_hashes"][name] != digest(&bytes) {
        return Err("Layer map changed. Reload the profile.".into());
    }
    Ok(parse_map(&bytes)?.labels())
}

fn parse_map(bytes: &[u8]) -> Result<sf_gds::layer_map::StreamMap<'_>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "Invalid map encoding.")?;
    sf_gds::layer_map::StreamMap::parse(text)
}

pub(super) fn host_valid(host: &str) -> bool {
    let valid = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    let machine = match host.split_once('@') {
        Some((user, machine)) if valid(user) && !user.starts_with(['-', '.']) => machine,
        Some(_) => return false,
        None => host,
    };
    valid(machine) && machine.as_bytes()[0].is_ascii_alphanumeric()
}

impl Kit {
    fn map_only(&self) -> bool {
        self.info["scope"] == "map_only"
    }
    fn from_map(path: PathBuf, doc: &sf_gds::Document, sha: String) -> Result<Self, String> {
        let bytes = limited_read(&path, 16)?;
        let map = parse_map(&bytes)?;
        let coverage = map.coverage(doc);
        let info = serde_json::json!({
            "scope":"map_only","reference_sha256":sha,"map_sha256":digest(&bytes),
            "map_rows":map.rows,"used_pairs":coverage.used,
            "covered_pairs":coverage.used-coverage.missing.len(),
            "ambiguous_pairs":coverage.ambiguous,"missing_count":coverage.missing.len(),
            "missing_pairs":coverage.missing,"lvs_ready":false,"release_allowed":false
        });
        Ok(Self {
            path,
            info,
            labels: Arc::new(map.labels()),
            source: None,
        })
    }
    fn block(&self) -> bool {
        self.info["scope"] == "hierarchical_block"
    }
    fn full(&self) -> bool {
        self.info["scope"] == "full_chip"
    }
    fn lvs_ready(&self) -> bool {
        self.info["lvs_ready"].as_bool().unwrap_or(!self.full())
    }
    fn load(
        path: PathBuf,
        source: Option<PathBuf>,
        expected: Option<String>,
    ) -> Result<Self, String> {
        let file = if path.is_dir() {
            path.join("profile.json")
        } else {
            path
        };
        let path = file
            .canonicalize()
            .map_err(|_| "Choose a profile JSON file or a folder containing profile.json.")?;
        let mut cmd = cli()?;
        cmd.arg("pdk-check").arg(&path);
        let source = if let Some(file) = source {
            cmd.arg("--source").arg(&file);
            let hash = file_hash(&file)?;
            Some((file, hash))
        } else {
            None
        };
        let info = invoke(&mut cmd)?;
        if info["schema"] != "siliconforge.pdk-check.v1"
            || info["release_allowed"] != false
            || info["cell"].as_str().is_none_or(str::is_empty)
            || expected.is_some_and(|h| info["profile_sha256"] != h)
        {
            return Err("Profile changed or invalid. Reload the profile.".into());
        }
        let labels = Arc::new(load_labels(
            &path,
            info["profile_sha256"]
                .as_str()
                .ok_or("Missing profile hash.")?,
        )?);
        let kit = Self {
            path,
            info,
            source,
            labels,
        };
        if let Some((_, hash)) = &kit.source
            && (!kit.full() || !kit.lvs_ready() || kit.info["source_sha256"] != *hash)
        {
            return Err("Reference netlist did not validate for this top cell.".into());
        }
        Ok(kit)
    }

    fn blocker(&self, input: &Snapshot, host: &str) -> Option<&'static str> {
        if self.map_only() {
            return Some("A layer map alone cannot run verification.");
        }
        if self.info["cell"] != input.cell {
            return Some("Select the profile's top cell in the hierarchy.");
        }
        if self.full() && self.info["reference_sha256"] != input.sha {
            return Some("This full-chip profile requires its original GDS. SHA-256 differs.");
        }
        if self.block() && (input.isolated || self.info["reference_sha256"] != input.sha) {
            return Some("This block profile requires the exact hierarchical GDS.");
        }
        if !self.full() && !self.block() && !input.isolated {
            return Some("This profile requires a single cell without instances.");
        }
        if self.full() && host.is_empty() {
            return Some("An authorized SSH host is required for full-chip checks.");
        }
        if !host.is_empty() && !host_valid(host) {
            return Some("Enter a host or user@host without command options.");
        }
        if !self.full()
            && (self.info["missing_count"].as_u64().unwrap_or(0) > 0
                || self.info["ambiguous_pairs"].as_u64().unwrap_or(0) > 0)
        {
            return Some("Resolve missing or ambiguous Stream mappings before running checks.");
        }
        None
    }

    fn check(
        self,
        input: Snapshot,
        host: String,
        mode: &str,
        tx: &Sender<Reply>,
    ) -> Result<Run, String> {
        if let Some(issue) = self.blocker(&input, &host) {
            return Err(issue.into());
        }
        if mode != "drc" && !self.lvs_ready() {
            return Err("LVS requires a matching reference netlist.".into());
        }
        if self.info["profile_sha256"] != digest(&limited_read(&self.path, 1)?) {
            return Err("Profile changed. Reload it before running.".into());
        }
        let mut cmd = cli()?;
        cmd.arg("signoff")
            .arg(&input.path)
            .arg(&self.path)
            .args(["--mode", mode]);
        if self.full() || self.block() {
            cmd.env("SF_EXPECT_GDS_SHA256", &input.sha);
        }
        cmd.env(
            "SF_EXPECT_PROFILE_SHA256",
            self.info["profile_sha256"]
                .as_str()
                .ok_or("Missing profile hash.")?,
        );
        if !host.is_empty() {
            cmd.args(["--eda-host", &host]);
        }
        if let Some((file, sha)) = &self.source
            && mode != "drc"
        {
            if file_hash(file)? != *sha {
                return Err("Reference netlist changed. Select it again.".into());
            }
            cmd.env("SF_EXPECT_SOURCE_SHA256", sha)
                .arg("--source")
                .arg(file);
        }
        // Isolated-cell CLI runs use Document::encode. Full-chip checks use raw bytes.
        let bytes = limited_read(&input.path, if self.full() { 512 } else { 32 })?;
        if digest(&bytes) != input.sha {
            return Err("GDS changed on disk. Reopen the layout before running.".into());
        }
        let checked_hash = if self.full() || self.block() {
            input.sha.clone()
        } else {
            digest(
                &sf_gds::decode(&bytes)
                    .map_err(|_| "Unable to recheck the isolated GDS.")?
                    .encode(),
            )
        };
        drop(bytes);
        tx.send(Ok(Update::Progress("Running Calibre")))
            .map_err(|_| "Panel closed.")?;
        let data = invoke(&mut cmd)?;
        let _ = tx.send(Ok(Update::Progress("Verifying run association")));
        if file_hash(&input.path)? != input.sha
            || self.info["profile_sha256"] != digest(&limited_read(&self.path, 1)?)
        {
            return Err("Profile or layout changed during execution. Results detached.".into());
        }
        let path = self.run_path(&data, &input, mode, &checked_hash)?;
        Ok(Run { input, path, data })
    }

    fn run_path(
        &self,
        data: &Value,
        input: &Snapshot,
        mode: &str,
        encoded: &str,
    ) -> Result<PathBuf, String> {
        let id = data["run_id"]
            .as_str()
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= 128
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            })
            .ok_or("Invalid run identifier.")?;
        if data["schema"] != "siliconforge.signoff.v1"
            || data["release_allowed"] != false
            || data["cell"] != input.cell
            || data["mode"] != mode
            || data["kit"]["profile_sha256"] != self.info["profile_sha256"]
            || (mode != "drc" && data["kit"]["source_sha256"] != self.info["source_sha256"])
        {
            return Err("Run does not match the selected profile, cell or check.".into());
        }
        if !data["checked"].is_null()
            && data["checked"]["layout_sha256"] != encoded
            && data["checked"]["layout_sha256"] != input.sha
        {
            return Err("Result SHA-256 differs from the loaded layout.".into());
        }
        Ok(self
            .path
            .parent()
            .ok_or("Invalid profile location.")?
            .join("runs")
            .join(id)
            .join("result.json"))
    }
}

impl Panel {
    pub(super) fn layer_label(&self, key: (u16, u16)) -> Option<&str> {
        self.profile.as_ref()?.labels.get(&key).map(String::as_str)
    }
    pub(super) fn matches_layout(&self, sha: Option<&str>) -> bool {
        self.profile.as_ref().is_some_and(|kit| {
            sha.is_some_and(|s| !s.is_empty() && kit.info["reference_sha256"] == s)
        })
    }
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn set_profile(&mut self, path: PathBuf, host: String) {
        self.open = true;
        if self.busy() {
            return;
        }
        self.recent.clear();
        self.refreshed = None;
        self.host = host;
        self.profile = None;
        self.spawn("Verifying profile assets", None, move |_| {
            Kit::load(path, None, None).map(Update::Profile)
        });
    }
    fn spawn(
        &mut self,
        label: &'static str,
        bound: Option<Snapshot>,
        work: impl FnOnce(&Sender<Reply>) -> Reply + Send + 'static,
    ) {
        let (tx, messages) = mpsc::channel();
        self.pending = Some(Task {
            messages,
            bound,
            label,
            stale: false,
            start: Instant::now(),
        });
        self.error.clear();
        self.result = None;
        std::thread::spawn(move || {
            let _ = tx.send(work(&tx));
        });
    }
    fn tick(&mut self, ctx: &egui::Context, current: Option<&Snapshot>) {
        if self
            .result
            .as_ref()
            .is_some_and(|r| Some(&r.input) != current)
        {
            self.result = None;
        }
        let Some(task) = &mut self.pending else {
            return;
        };
        task.stale |= task.bound.is_some() && task.bound.as_ref() != current;
        ctx.request_repaint_after(Duration::from_millis(150));
        let reply = match task.messages.try_recv() {
            Ok(Ok(Update::Progress(s))) => {
                task.label = s;
                return;
            }
            Ok(done) => done,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Verification worker stopped.".into()),
        };
        if task.stale {
            self.error = "The layout changed while the check was running. Results detached.".into();
        } else {
            match reply {
                Ok(Update::Profile(p)) => {
                    self.profile = Some(p);
                    self.refreshed = None;
                }
                Ok(Update::Checked(r)) => self.result = Some(r),
                Ok(Update::Progress(_)) => unreachable!(),
                Err(e) => self.error = e,
            }
        }
        self.pending = None;
    }
}

fn progress_line(dir: &Path, id: &str) -> Option<String> {
    let path = dir.join("progress.json");
    if path.canonicalize().ok()? != path {
        return None;
    }
    let data: Value = serde_json::from_slice(&limited_read(&path, 1).ok()?).ok()?;
    if data["run_id"] != id {
        return None;
    }
    let kind = match data["kind"].as_str()? {
        "drc" => "DRC",
        "lvs" => "LVS",
        _ => return None,
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let age = now.checked_sub(data["timestamp"].as_u64()?)?;
    let ops = match (data["ops"].as_u64(), data["total"].as_u64()) {
        (Some(a), Some(b)) if b > 0 && a <= b => format!("  {a}/{b} ops"),
        _ => String::new(),
    };
    let state = if age > 90 { "stale" } else { "no verdict" };
    let mut line = format!("{id}   {kind}{ops} · {age}s ago · {state}");
    if let Some(n) = data["rdb_bytes"].as_u64() {
        let size = n as f64 / 1048576.0;
        line.push_str(&format!("\nMarkers  {size:.1} MiB"));
        if n > 64 * 1024 * 1024 {
            line.push_str(" · Full results stay on the EDA host");
        }
    }
    if let Some(t) = data["log_age_s"].as_u64().filter(|t| *t >= 90) {
        line.push_str(&format!("\nLast checker log update  {}m ago", t / 60));
    }
    Some(line)
}

fn label(v: &Value) -> &str {
    v.as_str().unwrap_or("—")
}

fn coverage(v: &Value) -> String {
    let Some(found) = v["covered_pairs"].as_u64() else {
        return "Coverage unavailable".into();
    };
    let missing = v["missing_count"].as_u64().unwrap_or(0);
    let total = v["used_pairs"]
        .as_u64()
        .unwrap_or_else(|| found.saturating_add(missing));
    let pct = if total == 0 {
        String::new()
    } else {
        format!("  ({:.1}%)", found as f64 * 100.0 / total as f64)
    };
    format!(
        "{found} / {total}{pct}   ·   {missing} missing   ·   {} ambiguous",
        v["ambiguous_pairs"].as_u64().unwrap_or(0)
    )
}

impl Kit {
    fn show(&self, ui: &mut egui::Ui) {
        let v = &self.info;
        if self.map_only() {
            ui.colored_label(
                crate::theme::color(ui, ACCENT),
                format!(
                    "Stream layer map   ·   {} rows   ·   read only",
                    v["map_rows"]
                ),
            );
            ui.small(self.path.display().to_string());
            ui.label(format!("Layer pairs   {}", coverage(v)));
            if let Some(list) = v["missing_pairs"].as_array().filter(|a| !a.is_empty()) {
                ui.colored_label(
                    crate::theme::color(ui, WARN),
                    format!(
                        "Missing (first 10)   {}",
                        list.iter()
                            .take(10)
                            .map(Value::to_string)
                            .collect::<Vec<_>>()
                            .join(" ")
                    ),
                );
            }
            ui.label("Layer names are shown in the sidebar. Open a verification profile to run DRC or LVS.");
            return;
        }
        let scope = if self.full() {
            "Full chip"
        } else if self.block() {
            "Hierarchical block"
        } else {
            "Isolated cell"
        };
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(
                crate::theme::color(ui, ACCENT),
                v["kit"].as_str().unwrap_or("PDK profile"),
            );
            ui.label(format!(
                "{scope}   ·   Top {}   ·   {} assets verified",
                label(&v["cell"]),
                v["assets_verified"]
            ));
        });
        ui.add(
            egui::Label::new(
                egui::RichText::new(self.path.display().to_string())
                    .small()
                    .color(crate::theme::color(ui, MUTED)),
            )
            .wrap(),
        );
        ui.label(format!(
            "Stack {}    DRC {}    LVS {}",
            label(&v["stack"]),
            label(&v["deck_versions"]["drc"]),
            label(&v["deck_versions"]["lvs"])
        ));
        ui.label(format!("Layer pairs   {}", coverage(v)));
        if let Some(missing) = v["absent_context_layers"]
            .as_array()
            .filter(|a| !a.is_empty())
        {
            let names = missing
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            ui.colored_label(
                crate::theme::color(ui, WARN),
                format!("Missing process context   {names}"),
            );
            if v["boundary_context"] == "MISSING_INNER" {
                ui.strong("CHIPEDGE 存在，未找到 GUARDEDG。");
                ui.label("若规则用两层之差定义防裂环，检查范围可能扩大到芯片内部。提交前请核对边界单元及层映射。");
            } else {
                ui.small("Check boundary and companion layers before full-chip verification. Missing layers can change the region being checked.");
            }
        }
        if let Some(list) = v["missing_pairs"].as_array().filter(|a| !a.is_empty()) {
            let pairs = list
                .iter()
                .take(10)
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join(" ");
            ui.colored_label(
                crate::theme::color(ui, WARN),
                format!("Missing (first 10)   {pairs}"),
            );
        }
        if self.full()
            && (v["missing_count"].as_u64().unwrap_or(0) > 0
                || v["ambiguous_pairs"].as_u64().unwrap_or(0) > 0)
        {
            ui.colored_label(
                crate::theme::color(ui, WARN),
                "Unresolved layers. Inspect mapping before interpreting results.",
            );
        }
        if v["stack_confirmed"] != true {
            ui.colored_label(
                crate::theme::color(ui, WARN),
                "Stack unconfirmed. Diagnostic checks only.",
            );
        }
        ui.small("Coverage refers to the profile reference. No check authorizes release.");
    }
}

impl Run {
    fn show(&self, ui: &mut egui::Ui) -> bool {
        let data = &self.data;
        ui.separator();
        ui.strong(format!(
            "{}    {}",
            label(&data["outcome"]),
            label(&data["run_id"])
        ));
        if let Some(reason) = data["reason"].as_str() {
            ui.colored_label(crate::theme::color(ui, WARN), reason);
        }
        if let Some(note) = crate::signoff::module_note(data) {
            ui.small(note);
        }
        if matches!(
            data["outcome"].as_str(),
            Some("PREFLIGHT_ONLY" | "SUBMITTED" | "RUNNING" | "QUEUED" | "BLOCKED")
        ) {
            ui.colored_label(
                crate::theme::color(ui, WARN),
                "No final verification report.",
            );
            return false;
        }
        let stage = &data["checked"];
        if stage.is_null() {
            return false;
        }
        ui.horizontal_wrapped(|ui| {
            for (k, name) in [("drc", "DRC"), ("lvs", "LVS"), ("erc", "ERC")] {
                let status = if k == "erc" {
                    crate::signoff::recorded_erc_status(stage)
                } else {
                    label(&stage[k]["status"])
                };
                let color = match status {
                    "FAIL" => crate::theme::color(ui, egui::Color32::LIGHT_RED),
                    "PASS" => crate::theme::color(ui, ACCENT),
                    _ => crate::theme::color(ui, WARN),
                };
                let count = stage[k]["count"]
                    .as_u64()
                    .filter(|_| matches!(status, "PASS" | "FAIL"))
                    .map(|v| format!(" ({v})"))
                    .unwrap_or_default();
                ui.colored_label(color, format!("{name}   {status}{count}"));
            }
        });
        if crate::signoff::recorded_erc_status(stage) == "UNKNOWN" {
            ui.colored_label(
                crate::theme::color(ui, WARN),
                "ERC evidence is incomplete. Inspect the separate check in Review.",
            );
        }
        ui.small(self.path.display().to_string());
        ui.button("Open in Review")
            .on_hover_text("Match the loaded GDS and report hashes")
            .clicked()
    }
}

impl Panel {
    fn refresh_recent(&mut self, current: Option<&Snapshot>) {
        self.refreshed = Some(Instant::now());
        self.recent.clear();
        let (Some(kit), Some(input)) = (&self.profile, current) else {
            return;
        };
        if (!kit.full() && !kit.block())
            || kit.info["reference_sha256"] != input.sha
            || kit.info["cell"] != input.cell
        {
            return;
        }
        let Some(base) = kit.path.parent() else {
            return;
        };
        let runs = base.join("runs");
        if runs.is_symlink() || runs.canonicalize().ok().as_deref() != Some(runs.as_path()) {
            return;
        }
        let Ok(available) = fs::read_dir(&runs) else {
            return;
        };
        let mut dirs: Vec<_> = available
            .flatten()
            .filter_map(|entry| {
                if !entry.file_type().ok()?.is_dir() {
                    return None;
                }
                let id = entry.file_name().into_string().ok()?;
                if !id.starts_with("sf-")
                    || !id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
                {
                    return None;
                }
                Some((entry.metadata().ok()?.modified().ok()?, entry.path(), id))
            })
            .collect();
        dirs.sort_unstable_by_key(|v| std::cmp::Reverse(v.0));
        for (_, dir, id) in dirs.into_iter().take(24) {
            if dir.canonicalize().ok().as_deref() != Some(dir.as_path()) {
                continue;
            }
            let result = dir.join("result.json");
            let mut path = if result.exists() {
                result
            } else {
                dir.join("request.json")
            };
            if path.canonicalize().ok().as_deref() != Some(path.as_path()) {
                continue;
            }
            let Ok(bytes) = limited_read(&path, 1) else {
                continue;
            };
            let Ok(mut data) = serde_json::from_slice::<Value>(&bytes) else {
                continue;
            };
            // Old module runs keep the original result. Use a later, offline
            // interpretation only when bound to the same input and raw reports.
            let derived = dir.join("reviewed.json");
            if path.ends_with("result.json")
                && data["scope"] == "hierarchical_block"
                && derived.canonicalize().ok().as_deref() == Some(derived.as_path())
                && let Ok(raw) = limited_read(&derived, 1)
                && let Ok(parsed) = serde_json::from_slice::<Value>(&raw)
                && parsed["derived_from_sha256"] == digest(&bytes)
                && parsed["run_id"] == data["run_id"]
                && parsed["checked"]["report_sha256"] == data["checked"]["report_sha256"]
                && parsed["checked"]["layout_sha256"] == data["checked"]["layout_sha256"]
                && parsed["checked"]["drc"] == data["checked"]["drc"]
                && parsed["checked"]["lvs"] == data["checked"]["lvs"]
            {
                path = derived;
                data = parsed;
            }
            if data["kit"]["profile_sha256"] != kit.info["profile_sha256"]
                || (data["mode"] != "drc"
                    && data["kit"]["source_sha256"] != kit.info["source_sha256"])
                || data["run_id"] != id
                || data["cell"] != input.cell
                || data["release_allowed"] != false
                || data["kit"]["reference_sha256"] != input.sha
            {
                continue;
            }
            let summary = if path.ends_with("result.json") || path.ends_with("reviewed.json") {
                if data["checked"]["layout_sha256"] != input.sha
                    || data["schema"] != "siliconforge.signoff.v1"
                {
                    continue;
                }
                let condition = crate::signoff::module_note(&data).unwrap_or_default();
                format!(
                    "{id}   DRC {}   LVS {}   ERC {}   {condition}",
                    label(&data["checked"]["drc"]["status"]),
                    label(&data["checked"]["lvs"]["status"]),
                    crate::signoff::recorded_erc_status(&data["checked"])
                )
            } else if let Some(progress) = progress_line(&dir, &id) {
                progress
            } else {
                format!(
                    "{id}   {} · no final report yet",
                    label(&data["mode"]).to_uppercase()
                )
            };
            self.recent.push((path, summary));
            if self.recent.len() >= 4 {
                break;
            }
        }
    }
    pub(super) fn open_kit(
        &mut self,
        path: PathBuf,
        host: String,
        doc: Arc<sf_gds::Document>,
        sha: Option<String>,
    ) {
        let raw = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("layermap") || e.eq_ignore_ascii_case("map"));
        if !raw || path.is_dir() {
            self.set_profile(path, host);
            return;
        }
        if self.busy() {
            return;
        }
        self.open = true;
        self.host = host;
        self.profile = None;
        self.result = None;
        self.recent.clear();
        if let Some(sha) = sha {
            self.spawn("Reading Stream map", None, move |_| {
                Kit::from_map(path, &doc, sha).map(Update::Profile)
            });
        } else {
            self.error = "Open or save a layout before loading a layer map.".into();
        }
    }
    fn settings(&mut self, ui: &mut egui::Ui, doc: Arc<sf_gds::Document>, sha: Option<String>) {
        theme::section(ui, "PDK 配置");
        ui.horizontal_wrapped(|ui| {
            let file = if ui.add(theme::primary(ui, "打开配置…")).clicked() {
                rfd::FileDialog::new()
                    .add_filter("PDK 配置", &["json"])
                    .pick_file()
            } else if ui.button("导入图层映射…").clicked() {
                rfd::FileDialog::new()
                    .set_title("选择四列 Stream 图层映射")
                    .add_filter("图层映射", &["layermap", "map"])
                    .pick_file()
            } else if ui.button("打开目录…").clicked() {
                rfd::FileDialog::new()
                    .set_title("选择包含 profile.json 的目录")
                    .pick_folder()
            } else if ui
                .add_enabled(self.profile.is_some(), egui::Button::new("重新加载"))
                .on_disabled_hover_text("请先打开配置或图层映射。")
                .clicked()
            {
                self.profile.as_ref().map(|kit| kit.path.clone())
            } else {
                None
            };
            if let Some(path) = file {
                self.open_kit(path, self.host.clone(), doc, sha.clone());
            }
        });
        let full = self.profile.as_ref().is_some_and(Kit::full);
        if let Some(kit) = &self.profile {
            if kit.map_only() && sha.as_deref() != kit.info["reference_sha256"].as_str() {
                ui.colored_label(
                    crate::theme::color(ui, WARN),
                    "当前版图已变更。请重新加载图层映射。",
                );
                return;
            }
            kit.show(ui);
            if kit.map_only() {
                return;
            }
        } else if !self.busy() {
            ui.label("尚未加载 PDK。请选择可信的 profile.json 或包含该文件的目录。");
            ui.small("图层映射仅供查看。运行检查需要随附的命令行工具、验证脚本和 Python 3。");
        }
        ui.add_space(6.);
        ui.separator();
        theme::section(ui, "运行环境");
        ui.horizontal(|ui| {
            ui.label("EDA 主机");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.host)
                        .hint_text(if full {
                            "全片检查需填写 user@host"
                        } else {
                            "user@host，留空使用本机 Calibre"
                        })
                        .desired_width(f32::INFINITY),
                )
                .changed()
            {
                self.result = None;
                self.error.clear();
            }
        });
        if !self.host.trim().is_empty() {
            ui.colored_label(
                theme::palette(ui).warn,
                if full {
                    "运行时将通过 SSH 发送版图和所选的 LVS 源网表。请仅使用已获授权的主机。"
                } else {
                    "运行时将通过 SSH 发送设计和工艺输入文件。请仅使用已获授权的主机。"
                },
            );
        }
        if full {
            ui.horizontal_wrapped(|ui| {
                let kit = self.profile.as_ref().unwrap();
                if ui.button("选择网表…").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("选择匹配的 CDL 或 SPICE 参考网表")
                        .pick_file()
                    {
                        let profile = kit.path.clone();
                        let hash = kit.info["profile_sha256"].as_str().map(str::to_owned);
                        self.profile = None;
                        self.recent.clear();
                        self.spawn("Validating reference netlist", None, move |_| {
                            Kit::load(profile, Some(path), hash).map(Update::Profile)
                        });
                    }
                } else if let Some((source, _)) = &kit.source {
                    ui.label(
                        source
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .as_ref(),
                    );
                    if ui.button("使用配置中的网表").clicked() {
                        self.set_profile(kit.path.clone(), self.host.clone());
                    }
                } else if kit.lvs_ready() {
                    ui.label("配置中的参考网表已就绪");
                }
            });
        }
    }
    fn actions(&mut self, ui: &mut egui::Ui, current: Option<&Snapshot>) {
        let Some(kit) = &self.profile else { return };
        if kit.map_only() {
            return;
        }
        let host = self.host.trim().to_owned();
        let warning = current.and_then(|input| kit.blocker(input, &host));
        if let Some(text) = warning {
            ui.colored_label(crate::theme::color(ui, WARN), text);
        }
        if kit.full()
            && let Some(input) = current
            && input.cell == kit.info["cell"]
            && kit.info["reference_sha256"] != input.sha
        {
            ui.small(
                "顶层名称相同，但 GDS 已修改。可用同一 PDK 新建私有配置，再选择新的 LVS 源网表。",
            );
            if ui.button("将本修订绑定到 PDK…").clicked()
                && let Some(parent) = rfd::FileDialog::new()
                    .set_title("选择新修订配置的父目录")
                    .pick_folder()
            {
                let path = kit.path.clone();
                let snapshot = input.clone();
                let hash = kit.info["profile_sha256"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                self.recent.clear();
                self.spawn(
                    "Binding revision to the process kit",
                    Some(snapshot.clone()),
                    move |_| {
                        let id = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_err(|e| e.to_string())?
                            .as_nanos();
                        let output = parent.join(format!("sf-pdk-{id}"));
                        let v = invoke(
                            cli()?
                                .arg("bind-layout")
                                .arg(&snapshot.path)
                                .arg(path)
                                .arg(&output)
                                .env("SF_EXPECT_GDS_SHA256", &snapshot.sha)
                                .env("SF_EXPECT_PROFILE_SHA256", hash),
                        )?;
                        let pinned = v["profile_sha256"]
                            .as_str()
                            .ok_or("Missing new profile hash")?
                            .to_owned();
                        Kit::load(output.join("profile.json"), None, Some(pinned))
                            .map(Update::Profile)
                    },
                );
                return;
            }
        }
        if !kit.lvs_ready() {
            ui.colored_label(
                crate::theme::color(ui, WARN),
                "缺少参考网表。选择匹配的 CDL 或 SPICE 源网表后可运行 LVS。",
            );
        }
        let mut requested = None;
        ui.horizontal_wrapped(|ui| {
            for (mode, caption) in [
                ("drc", "运行 DRC"),
                ("lvs", "运行 LVS"),
                ("both", "运行 DRC 和 LVS"),
            ] {
                let enabled =
                    current.is_some() && warning.is_none() && (mode == "drc" || kit.lvs_ready());
                if ui
                    .add_enabled(enabled, egui::Button::new(caption))
                    .clicked()
                {
                    requested = Some(mode);
                }
            }
        });
        if let (Some(mode), Some(input)) = (requested, current) {
            let kit = kit.clone();
            let input = input.clone();
            self.spawn("Checking input SHA-256", Some(input.clone()), move |tx| {
                kit.check(input, host, mode, tx).map(Update::Checked)
            });
        }
    }
}

impl App {
    fn pdk_snapshot(&self) -> Option<Snapshot> {
        if self.dirty {
            return None;
        }
        let doc = self.editor.document();
        Some(Snapshot {
            path: self.source_path.clone()?,
            sha: self.source_sha256.clone()?,
            cell: self.cell.0.clone(),
            isolated: doc.layout().cells.len() == 1
                && doc
                    .layout()
                    .cells
                    .get(&self.cell)
                    .is_some_and(|c| c.instances.is_empty()),
        })
    }
    pub(super) fn matching_checks(&mut self, ui: &mut egui::Ui) -> Option<PathBuf> {
        let mut existing = None;
        if !self
            .pdk
            .profile
            .as_ref()
            .is_some_and(|k| k.full() || k.block())
        {
            return None;
        }
        let current = self.pdk_snapshot();
        if current.as_ref().is_none_or(|v| {
            self.pdk.profile.as_ref().is_none_or(|kit| {
                kit.info["cell"] != v.cell || kit.info["reference_sha256"] != v.sha
            })
        }) {
            self.pdk.recent.clear();
            self.pdk.refreshed = None;
            return None;
        }
        let ctx = ui.ctx().clone();
        if self
            .pdk
            .refreshed
            .is_none_or(|t| t.elapsed() > Duration::from_secs(5))
        {
            self.pdk.refresh_recent(current.as_ref());
        }
        {
            ui.separator();
            ui.horizontal(|ui| {
                theme::section(ui, "当前版图的本机记录");
                if ui.small_button("刷新").clicked() {
                    self.pdk.refresh_recent(current.as_ref());
                }
            });
            if self.pdk.recent.is_empty() {
                ui.weak("暂无匹配的运行记录。");
            }
            for (path, line) in &self.pdk.recent {
                ui.horizontal_wrapped(|ui| {
                    ui.monospace(line);
                    if (path.ends_with("result.json") || path.ends_with("reviewed.json"))
                        && ui.small_button("复核…").clicked()
                    {
                        existing = Some(path.clone());
                    }
                });
            }
            ctx.request_repaint_after(Duration::from_secs(5));
        }
        existing
    }
    pub(super) fn pdk_window(&mut self, ctx: &egui::Context) {
        if !self.pdk.open && !self.pdk.busy() && self.pdk.result.is_none() {
            return;
        }
        let current = self.pdk_snapshot();
        self.pdk.tick(ctx, current.as_ref());
        let mut open = self.pdk.open;
        if !open {
            return;
        }
        let mut review = false;
        let mut existing = None;
        theme::tool_window(ctx, "PDK & verification", "工艺库与物理验证")
            .open(&mut open)
            .default_size([
                620.,
                if self.pdk.profile.is_some() {
                    540.
                } else {
                    260.
                },
            ])
            .vscroll(true)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    theme::section(ui, &self.name);
                    ui.colored_label(theme::palette(ui).muted, "当前单元");
                    let cell = ui.colored_label(theme::palette(ui).accent, &self.cell.0);
                    theme::active_line(ui, cell.rect.expand2(egui::vec2(0., 3.)));
                    if let Some(input) = &current {
                        ui.monospace(format!(
                            "SHA-256 {}…",
                            input.sha.chars().take(12).collect::<String>()
                        ));
                    }
                });
                if self.dirty {
                    ui.colored_label(
                        crate::theme::color(ui, WARN),
                        "版图有未保存的修改。请另存副本或撤销修改。",
                    );
                } else if current.is_none() {
                    ui.colored_label(
                        crate::theme::color(ui, WARN),
                        "运行检查前，请先打开或保存 GDS 文件。",
                    );
                }
                ui.separator();
                ui.add_enabled_ui(!self.pdk.busy(), |ui| {
                    self.pdk.settings(
                        ui,
                        self.editor.snapshot(),
                        if self.dirty {
                            None
                        } else {
                            self.source_sha256.clone()
                        },
                    )
                });
                ui.add_enabled_ui(!self.pdk.busy(), |ui| {
                    self.pdk.actions(ui, current.as_ref())
                });
                if let Some(job) = &self.pdk.pending {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!(
                            "{}   ·   {} s",
                            job.label,
                            job.start.elapsed().as_secs()
                        ));
                    });
                    if job.stale {
                        ui.colored_label(
                            crate::theme::color(ui, WARN),
                            "设计已变更，本次后台结果不会关联到当前版图。",
                        );
                    }
                }
                if !self.pdk.error.is_empty() {
                    ui.colored_label(
                        crate::theme::color(ui, egui::Color32::LIGHT_RED),
                        &self.pdk.error,
                    );
                }
                if let Some(run) = &self.pdk.result {
                    review = run.show(ui);
                }
                existing = self.matching_checks(ui);
            });
        self.pdk.open = open && !review && existing.is_none();
        if let Some(path) = existing {
            self.open_run(&path);
        }
        if review && let Some(run) = &self.pdk.result {
            self.open_run(&run.path.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    #[ignore = "requires explicit licensed host, isolated profile and real GDS"]
    fn run_selected_pair() {
        let env =
            |key: &str| PathBuf::from(std::env::var_os(key).expect("set private fixture path"));
        let mut app = App::demo();
        app.load(env("SF_TEST_LAYOUT"));
        let snapshot = app.pdk_snapshot().unwrap();
        let kit = Kit::load(env("SF_TEST_PROFILE"), None, None).unwrap();
        assert!(!kit.full());
        let (tx, _rx) = mpsc::channel();
        let run = kit
            .check(snapshot, std::env::var("SF_TEST_EDA").unwrap(), "both", &tx)
            .unwrap();
        assert_eq!(run.data["outcome"], "CHECKED");
        println!(
            "run={} drc={} count={} lvs={}",
            run.data["run_id"],
            run.data["checked"]["drc"]["status"],
            run.data["checked"]["drc"]["count"],
            run.data["checked"]["lvs"]["status"]
        );
        assert!(matches!(
            run.data["checked"]["drc"]["status"].as_str(),
            Some("PASS" | "FAIL")
        ));
        assert!(matches!(
            run.data["checked"]["lvs"]["status"].as_str(),
            Some("PASS" | "FAIL")
        ));
        app.open_run(&run.path);
        assert!(app.review.open);
    }

    fn sample() -> (Kit, Snapshot) {
        let info = json!({"scope":"full_chip","cell":"TOP","kit":"DEMO","lvs_ready":false,
            "reference_sha256":"raw","profile_sha256":"fingerprint","used_pairs":4,"covered_pairs":3,
            "missing_count":1,"ambiguous_pairs":0,"stack_confirmed":false});
        let kit = Kit {
            path: PathBuf::from("local/profile.json"),
            info,
            source: None,
            labels: Default::default(),
        };
        let input = Snapshot {
            path: "chip.gds".into(),
            sha: "raw".into(),
            cell: "TOP".into(),
            isolated: false,
        };
        (kit, input)
    }
    #[test]
    fn erc_result_is_separate_from_lvs_and_zero_needs_rule_evidence() {
        let hash = digest(b"database");
        let mut run = Run {
            input: sample().1,
            path: "result.json".into(),
            data: json!({"checked":{"lvs":{"status":"PASS","count":0},
                "report_sha256":{"erc.db":hash},
                "erc":{"status":"FAIL","count":2,"exit_code":0,
                    "evidence":{"database_sha256":hash}}}}),
        };
        let ctx = egui::Context::default();
        let render = |run: &Run| {
            let frame = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| run.show(ui));
            });
            frame
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        let message = render(&run);
        assert!(message.contains("ERC   FAIL (2)") && message.contains("LVS   PASS (0)"));
        run.data["checked"]["erc"]["status"] = json!("PASS");
        run.data["checked"]["erc"]["count"] = json!(0);
        assert!(render(&run).contains("ERC   UNKNOWN"));
        run.data["scope"] = json!("hierarchical_block");
        run.data["external_voltage_assumptions"] = json!({"BIAS_N":0.8,"BIAS_P":0.0});
        assert!(render(&run).contains("BIAS_N 0.8 V"));
        run.data["outcome"] = json!("SUBMITTED");
        let pending = render(&run);
        assert!(
            pending.contains("No final verification report.") && !pending.contains("LVS   PASS")
        );
    }

    #[test]
    fn layer_names_are_local_unambiguous_and_hash_bound() {
        let dir = env::temp_dir().join(format!("sf-pdk-labels-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let map = dir.join("layers.map");
        let profile = dir.join("profile.json");
        let rows = "# comment\nDemo draw 7 0\nDemo pin 7 0\nA draw 8 0\nB pin 8 0\nA pin 8 0\n";
        let manifest =
            json!({"layermap":"layers.map","asset_hashes":{"layers.map":digest(rows.as_bytes())}})
                .to_string();
        fs::write(&map, rows).unwrap();
        fs::write(&profile, &manifest).unwrap();
        let view = Kit::from_map(
            map.clone(),
            App::demo().editor.document(),
            "fingerprint".into(),
        )
        .unwrap();
        assert!(view.map_only() && !view.lvs_ready() && view.blocker(&sample().1, "eda").is_some());
        assert_eq!(view.info["map_rows"], 5);
        assert_eq!(view.labels.len(), 1);
        let hash = digest(manifest.as_bytes());
        let (mut kit, _) = sample();
        kit.labels = Arc::new(load_labels(&profile, &hash).unwrap());
        let panel = Panel {
            profile: Some(kit),
            ..Default::default()
        };
        assert_eq!(panel.layer_label((7, 0)), Some("Demo"));
        assert_eq!(panel.layer_label((8, 0)), None);
        assert_eq!(panel.layer_label((7, 1)), None);
        assert!(panel.matches_layout(Some("raw")));
        assert!(!panel.matches_layout(Some("different")) && !panel.matches_layout(None));
        assert!(load_labels(&profile, "wrong hash").is_err());
        fs::write(&map, "Changed draw 7 0").unwrap();
        assert!(load_labels(&profile, &hash).is_err());
        fs::remove_file(map).unwrap();
        fs::remove_file(profile).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn run_browser_requires_matching_design_profile_and_lvs_source() {
        let root = env::temp_dir().join(format!("sf-history-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let dir = root.join("runs").join("sf-abc");
        fs::create_dir_all(&dir).unwrap();
        let (mut kit, input) = sample();
        kit.path = root.join("profile.json");
        let request = dir.join("request.json");
        let progress = dir.join("progress.json");
        let data = json!({"mode":"drc", "run_id":"sf-abc", "cell":"TOP", "kit":kit.info, "release_allowed":false});
        fs::write(&request, data.to_string()).unwrap();
        fs::write(
            &progress,
            json!({"kind":"drc","run_id":"sf-abc","ops":12,"total":98,"timestamp":1}).to_string(),
        )
        .unwrap();
        let mut panel = Panel {
            profile: Some(kit),
            ..Default::default()
        };
        panel.refresh_recent(Some(&input));
        assert_eq!(panel.recent.len(), 1);
        assert!(panel.recent[0].1.contains("12/98 ops") && panel.recent[0].1.contains("stale"));
        for field in ["profile_sha256", "reference_sha256", "source_sha256"] {
            let mut diff = data.clone();
            diff["mode"] = json!("lvs");
            diff["kit"][field] = json!("other");
            fs::write(&request, diff.to_string()).unwrap();
            panel.refresh_recent(Some(&input));
            assert!(panel.recent.is_empty());
        }
        fs::remove_file(request).unwrap();
        fs::remove_file(progress).unwrap();
        fs::remove_dir(dir).unwrap();
        fs::remove_dir(root.join("runs")).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn full_chip_requires_pinned_gds_and_explicit_host() {
        let (kit, mut input) = sample();
        assert!(kit.blocker(&input, "").is_some());
        assert!(kit.blocker(&input, "-oProxyCommand=cmd").is_some());
        assert!(kit.blocker(&input, "user@eda-host").is_none());
        assert!(!kit.lvs_ready());
        assert!(coverage(&kit.info).contains("75.0%"));
        input.sha = "changed".into();
        assert!(kit.blocker(&input, "user@eda-host").is_some());
        input.sha = "raw".into();
        input.cell = "CHILD".into();
        assert!(kit.blocker(&input, "user@eda-host").is_some());
    }
    #[test]
    fn isolated_profiles_keep_local_checks_and_require_flat_input() {
        let (mut kit, mut input) = sample();
        kit.info = json!({"cell":"TOP","covered_pairs":3});
        assert!(kit.lvs_ready());
        assert!(kit.blocker(&input, "").is_some());
        input.isolated = true;
        assert!(kit.blocker(&input, "").is_none());
        assert!(coverage(&kit.info).contains("3 / 3"));
    }
    #[test]
    fn only_attach_bound_result_inside_kit_runs() {
        let (kit, input) = sample();
        let mut result = json!({"schema":"siliconforge.signoff.v1","mode":"drc","cell":"TOP",
            "run_id":"sf-123","kit":{"profile_sha256":"fingerprint"},"release_allowed":false,
            "checked":{"layout_sha256":"raw"}});
        let check = |v: &Value| kit.run_path(v, &input, "drc", "raw");
        assert_eq!(
            check(&result).unwrap(),
            PathBuf::from("local/runs/sf-123/result.json")
        );
        for id in ["../bad", "C:\\bad", "..", "/bad", ""] {
            result["run_id"] = json!(id);
            assert!(check(&result).is_err());
        }
        result["run_id"] = json!("sf-123");
        result["checked"]["layout_sha256"] = json!("other");
        assert!(check(&result).is_err());
        result["checked"]["layout_sha256"] = json!("raw");
        result["kit"]["profile_sha256"] = json!("other");
        assert!(check(&result).is_err());
    }
    #[test]
    fn editing_while_running_permanently_detaches_result() {
        let (_, input) = sample();
        let (sender, rx) = mpsc::channel();
        let mut panel = Panel {
            pending: Some(Task {
                messages: rx,
                label: "Test",
                start: Instant::now(),
                bound: Some(input.clone()),
                stale: false,
            }),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        panel.tick(&ctx, None);
        sender
            .send(Ok(Update::Checked(Run {
                input: input.clone(),
                data: Value::Null,
                path: "result.json".into(),
            })))
            .unwrap();
        panel.tick(&ctx, Some(&input));
        assert!(panel.result.is_none() && !panel.busy());
        assert!(panel.error.contains("detached"));
    }
}
