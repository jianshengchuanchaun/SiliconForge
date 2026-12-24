//! Row jobs use the same pinned CLI entry point as the MCP service.
use super::{
    ACCENT, Duration, Instant, MUTED, PathBuf, Receiver, SystemTime, TryRecvError, UNIX_EPOCH,
    egui, fs, mpsc,
};
use crate::pdk;
use serde_json::Value;
use sf_core::sha256::digest;
use std::path::Path;

#[derive(Default)]
pub(super) struct Rows {
    project: PathBuf,
    pub(super) host: String,
    out: PathBuf,
    pending: Option<(Instant, Receiver<Result<Completion, String>>)>,
    result: Option<Completion>,
    error: String,
}

struct Completion {
    root: PathBuf,
    data: Value,
    host: String,
}

pub(super) struct Open {
    pub layout: PathBuf,
    pub sha: String,
    pub profile: PathBuf,
    pub report: PathBuf,
    pub host: String,
}

fn read_checked(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("Row artifact too large".into());
    }
    Ok(bytes)
}

fn trial(root: &Path, step: &Value, host: &str) -> Result<Open, String> {
    let index = step["trial"]
        .as_u64()
        .filter(|n| *n < 3)
        .ok_or("Invalid trial number")?;
    let id = step["run_id"]
        .as_str()
        .filter(|id| {
            id.starts_with("sf-")
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
        .ok_or("Invalid run name")?;
    let dir = root.join(format!("trial-{index}"));
    let layout = dir.join("layout.gds");
    let kit = dir.join("verification");
    let profile = kit.join("profile.json");
    let report = kit.join("runs").join(id).join("result.json");
    for path in [&layout, &report, &profile] {
        if path.is_symlink() || !path.canonicalize().is_ok_and(|p| p.starts_with(root)) {
            return Err("Missing or external trial file".into());
        }
    }
    let bytes = read_checked(&layout, 32 * 1024 * 1024)?;
    let sha = digest(&bytes);
    if step["layout_sha256"] != sha
        || step["profile_sha256"] != digest(&read_checked(&profile, 1024 * 1024)?)
    {
        return Err("Trial layout or verification profile changed".into());
    }
    let record: Value = serde_json::from_slice(&read_checked(&report, 1024 * 1024)?)
        .map_err(|_| "Invalid trial record")?;
    let checked = &record["checked"];
    if record["schema"] != "siliconforge.signoff.v1"
        || record["outcome"] != "CHECKED"
        || record["release_allowed"] != false
        || record["run_id"] != id
        || checked["layout_sha256"] != sha
        || record["kit"]["profile_sha256"] != step["profile_sha256"]
        || record["source_sha256"] != step["source_sha256"]
        || checked["report_sha256"] != step["report_sha256"]
        || [("drc", "count"), ("lvs", "lvs_count"), ("erc", "erc_count")]
            .iter()
            .any(|&(k, n)| checked[k]["status"] != step[k] || checked[k]["count"] != step[n])
    {
        return Err("Summary does not match the verification run".into());
    }
    Ok(Open {
        layout,
        sha,
        profile,
        report,
        host: host.into(),
    })
}

fn run(project: PathBuf, parent: PathBuf, host: String) -> Result<Completion, String> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let root = parent.join(format!("sf-row-{nonce}"));
    let mut cmd = pdk::cli()?;
    cmd.arg("row-flow").arg(&project).arg(&root);
    if !host.is_empty() {
        cmd.args(["--eda-host", &host]);
    }
    let data = pdk::invoke(&mut cmd)?;
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    if data["schema"] != "siliconforge.row-result.v1"
        || data["release_allowed"] != false
        || data["plan_sha256"] != digest(&fs::read(project).map_err(|e| e.to_string())?)
    {
        return Err("Row evidence does not match the selected project".into());
    }
    Ok(Completion { root, data, host })
}

fn reopen(project: &Path, summary: &Path, host: &str) -> Result<Completion, String> {
    let data: Value = serde_json::from_slice(&read_checked(summary, 1024 * 1024)?)
        .map_err(|_| "Invalid row summary")?;
    let root = summary
        .canonicalize()
        .map_err(|e| e.to_string())?
        .parent()
        .ok_or("Missing result directory")?
        .to_path_buf();
    let steps = data["steps"].as_array().ok_or("No trials")?;
    if data["schema"] != "siliconforge.row-result.v1"
        || data["release_allowed"] != false
        || data["waivers_applied"] != 0
        || data["plan_sha256"] != digest(&read_checked(project, 1024 * 1024)?)
        || !(1..=3).contains(&steps.len())
    {
        return Err("Select the matching project and row-result.json".into());
    }
    for (index, s) in steps.iter().enumerate() {
        if s["trial"] != index {
            return Err("Unexpected trial order".into());
        }
        trial(&root, s, host)?;
    }
    if data["status"] == "CHECKS_PASSED" {
        let last = &steps[steps.len() - 1];
        if data["preferred"] != steps.len() - 1
            || last["accepted"] != true
            || ["drc", "lvs", "erc"].iter().any(|&k| last[k] != "PASS")
            || ["count", "lvs_count", "erc_count"]
                .iter()
                .any(|&k| last[k] != 0)
        {
            return Err("Inconsistent row summary".into());
        }
    }
    Ok(Completion {
        root,
        data,
        host: host.into(),
    })
}

impl Rows {
    pub(super) fn reopen(&mut self, summary: &Path) {
        self.result = None;
        self.error.clear();
        match reopen(&self.project, summary, self.host.trim()) {
            Ok(value) => self.result = Some(value),
            Err(e) => self.error = e,
        }
    }
    pub(super) fn select(&mut self, project: PathBuf) {
        self.project = std::path::absolute(&project).unwrap_or(project);
        self.out = self.project.parent().unwrap_or(Path::new("")).to_path_buf();
        self.result = None;
        self.error.clear();
    }
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        let Some((_, rx)) = &self.pending else { return };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(250));
                return;
            }
            Err(TryRecvError::Disconnected) => self.error = "Row worker stopped".into(),
            Ok(Err(e)) => self.error = e,
            Ok(Ok(c)) => self.result = Some(c),
        }
        self.pending = None;
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui) -> Option<Open> {
        ui.colored_label(
            crate::theme::color(ui, ACCENT),
            "Standard-cell row   /   Build and verify",
        );
        ui.small("Fixed gates  →  row ends and spacers  →  power rails  →  Calibre");
        ui.small("Well and density markers can trigger two new layouts. Each trial keeps its GDS, reference and reports.");
        ui.add_enabled_ui(!self.busy(), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Row project…").clicked()
                    && let Some(p) = rfd::FileDialog::new()
                        .add_filter("Row project", &["json"])
                        .pick_file()
                {
                    self.select(p);
                }
                if ui
                    .add_enabled(
                        self.project.is_file(),
                        egui::Button::new("Open row results…"),
                    )
                    .clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .add_filter("row-result.json", &["json"])
                        .pick_file()
                {
                    self.reopen(&path);
                }
                ui.label(if self.project.as_os_str().is_empty() {
                    "Choose a trusted project".into()
                } else {
                    self.project.display().to_string()
                });
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button("Output folder…").clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_folder()
                {
                    self.out = p;
                    self.result = None;
                }
                ui.small(self.out.display().to_string());
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("EDA host");
                ui.add(
                    egui::TextEdit::singleline(&mut self.host).hint_text("Blank for local Calibre"),
                );
            });
            let host = self.host.trim().to_owned();
            let valid = host.is_empty() || pdk::host_valid(&host);
            if !valid {
                ui.colored_label(
                    crate::theme::color(ui, egui::Color32::LIGHT_RED),
                    "Expected user@host or host",
                );
            }
            if !host.is_empty() {
                ui.small("Running sends design, reference and process files to this SSH host.");
            }
            if ui
                .add_enabled(
                    valid && self.project.is_file() && self.out.is_dir(),
                    egui::Button::new("Run row agent   ·   DRC / LVS / ERC"),
                )
                .clicked()
            {
                let (tx, rx) = mpsc::channel();
                self.pending = Some((Instant::now(), rx));
                self.error.clear();
                self.result = None;
                let plan = self.project.clone();
                let parent = self.out.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(run(plan, parent, host));
                });
            }
        });
        if let Some((t, _)) = &self.pending {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Running checks   ·   {} s", t.elapsed().as_secs()));
            });
        }
        if !self.error.is_empty() {
            ui.colored_label(
                crate::theme::color(ui, egui::Color32::LIGHT_RED),
                &self.error,
            );
        }
        let c = self.result.as_ref()?;
        ui.separator();
        let status = c.data["status"].as_str().unwrap_or("REVIEW");
        ui.strong(format!(
            "{}   ·   {}",
            c.data["top"].as_str().unwrap_or("Row"),
            status
        ));
        if c.data["stack_confirmed"] != true {
            ui.colored_label(
                crate::theme::color(ui, egui::Color32::LIGHT_YELLOW),
                "Unconfirmed process stack. Diagnostic run only.",
            );
        }
        ui.colored_label(
            crate::theme::color(ui, MUTED),
            "Select a trial to review its layout and reports. Release remains blocked.",
        );
        let mut open = None;
        egui::Grid::new("row-trials")
            .spacing([14., 8.])
            .show(ui, |ui| {
                for h in ["Trial", "DRC", "LVS", "ERC", "Layout"] {
                    ui.strong(h);
                }
                ui.end_row();
                for step in c.data["steps"].as_array().into_iter().flatten() {
                    ui.label(step["action"].as_str().unwrap_or("?"));
                    for (k, n) in [("drc", "count"), ("lvs", "lvs_count"), ("erc", "erc_count")] {
                        let s = step[k].as_str().unwrap_or("?");
                        let color = if s == "PASS" {
                            crate::theme::color(ui, ACCENT)
                        } else {
                            crate::theme::color(ui, egui::Color32::LIGHT_RED)
                        };
                        ui.colored_label(
                            color,
                            format!(
                                "{s} {}",
                                step[n].as_u64().map(|n| n.to_string()).unwrap_or_default()
                            ),
                        );
                    }
                    if ui
                        .small_button(if step["accepted"] == true {
                            "Review"
                        } else {
                            "Inspect rejected"
                        })
                        .clicked()
                    {
                        match trial(&c.root, step, &c.host) {
                            Ok(data) => open = Some(data),
                            Err(e) => self.error = e,
                        }
                    }
                    ui.end_row();
                }
            });
        ui.add(
            egui::Label::new(c.root.display().to_string())
                .wrap()
                .selectable(true),
        );
        open
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn refuse_untrusted_trial_paths() {
        let r = std::path::Path::new(".");
        let step = serde_json::json!({"trial":1,"run_id":"sf-../outside"});
        assert!(super::trial(r, &step, "").is_err());
    }
}
