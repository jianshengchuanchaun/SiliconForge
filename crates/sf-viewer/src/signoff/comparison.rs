//! Read-only comparison of two completed full-chip DRC reports.
//! Owned by one loaded Run. Changing designs drops the receiver and all derived data.
use super::{ACCENT, Value, digest, egui, local_file, run_bytes, run_label};
use crate::locator::Locator;
use std::{
    cmp::Reverse,
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::Duration,
};

#[derive(Clone)]
struct Current {
    path: PathBuf,
    id: String,
    layout: String,
    result: String,
    summary: String,
    rdb: Option<String>,
    count: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Counts {
    before: i64,
    after: i64,
    before_expanded: i64,
    after_expanded: i64,
    retained: Option<i64>,
}

impl Counts {
    fn read(v: &Value, exact: bool) -> Option<Self> {
        let count = |k: &str| {
            v[k].as_i64()
                .filter(|n| (0..10_000_000_000_000_000).contains(n))
        };
        let before = count("before")?;
        let after = count("after")?;
        let before_expanded = count("before_expanded")?;
        let after_expanded = count("after_expanded")?;
        if before_expanded < before
            || after_expanded < after
            || v["delta"] != after - before
            || v["delta_expanded"] != after_expanded - before_expanded
        {
            return None;
        }
        let retained = if exact {
            let n = count("retained")?;
            if n > before.min(after) || v["added"] != after - n || v["removed"] != before - n {
                return None;
            }
            Some(n)
        } else {
            if ["added", "removed", "retained"]
                .iter()
                .any(|k| !v[k].is_null())
            {
                return None;
            }
            None
        };
        Some(Self {
            before,
            after,
            before_expanded,
            after_expanded,
            retained,
        })
    }

    fn ordered(self, reverse: bool) -> Self {
        if reverse {
            Self {
                before: self.after,
                after: self.before,
                before_expanded: self.after_expanded,
                after_expanded: self.before_expanded,
                retained: self.retained,
            }
        } else {
            self
        }
    }

    fn changes(self) -> i64 {
        self.retained.map_or_else(
            || (self.after - self.before).abs(),
            |kept| self.before + self.after - 2 * kept,
        )
    }

    fn columns(self) -> [i128; 5] {
        [
            self.before,
            self.after,
            self.before_expanded,
            self.after_expanded,
            self.retained.unwrap_or(0),
        ]
        .map(i128::from)
    }

    fn expanded(self) -> String {
        format!(
            "Expanded   {} → {}   ({:+})",
            self.before_expanded,
            self.after_expanded,
            self.after_expanded - self.before_expanded
        )
    }
}

struct Delta {
    other_id: String,
    same_layout: bool,
    totals: Counts,
    rules: Vec<(String, Counts)>,
}

impl Current {
    fn parse(&self, data: &Value, other_hash: &str) -> Option<Delta> {
        let current = &data["after"];
        let old = &data["before"];
        if data["schema"] != "siliconforge.drc-comparison.v1"
            || data["release_allowed"] != false
            || current["run_id"] != self.id
            || current["layout_sha256"] != self.layout
            || current["result_sha256"] != self.result
            || current["summary_sha256"] != self.summary
            || current["count"] != self.count
            || old["result_sha256"] != other_hash
        {
            return None;
        }
        let exact = match data["marker_comparison"].as_str()? {
            "EXACT" => true,
            "UNAVAILABLE" => false,
            _ => return None,
        };
        // A local preview is never evidence for marker identity.
        if exact
            && (old["rdb_local"] != true
                || current["rdb_local"] != true
                || current["rdb_sha256"] != self.rdb.as_deref()?)
        {
            return None;
        }
        let totals = Counts::read(&data["totals"], exact)?;
        if old["count"] != totals.before
            || current["count"] != totals.after
            || old["expanded"] != totals.before_expanded
            || current["expanded"] != totals.after_expanded
        {
            return None;
        }
        let mut rules = Vec::new();
        let mut sums = [0i128; 5];
        for (name, value) in data["rules"].as_object()? {
            if name.is_empty() || name.len() > 512 || !name.bytes().all(|b| b.is_ascii_graphic()) {
                return None;
            }
            let row = Counts::read(value, exact)?;
            for (sum, n) in sums.iter_mut().zip(row.columns()) {
                *sum += n;
            }
            rules.push((name.clone(), row));
        }
        if sums != totals.columns() {
            return None;
        }
        rules.sort_by_key(|(_, c)| {
            (
                Reverse(c.changes()),
                Reverse(c.after_expanded.abs_diff(c.before_expanded)),
            )
        });
        Some(Delta {
            other_id: run_label(&old["run_id"]).ok()?.to_owned(),
            same_layout: old["layout_sha256"] == self.layout,
            totals,
            rules,
        })
    }

    fn compare(&self, other: &Path) -> Result<Delta, String> {
        if other.file_name().and_then(|v| v.to_str()) != Some("result.json") {
            return Err("Select the result.json of a completed full-chip run.".into());
        }
        let other_hash = digest(&run_bytes(other)?);
        if digest(&run_bytes(&self.path)?) != self.result {
            return Err("The open result changed. Reopen the run.".into());
        }
        let relative = "scripts/sf_signoff/compare.py";
        let mut script = env::current_exe()
            .map_err(|_| "Missing viewer path.")?
            .with_file_name(relative);
        if cfg!(debug_assertions) && !script.is_file() {
            script = Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .nth(2)
                .ok_or("Missing source directory.")?
                .join(relative);
        }
        local_file(&script).map_err(|_| "Install the comparison script beside the viewer.")?;
        let mut cmd = Command::new(if cfg!(windows) { "python" } else { "python3" });
        cmd.args(["-I", "-B"])
            .arg(script)
            .arg("--")
            .arg(other)
            .arg(&self.path)
            .stdin(Stdio::null());
        for (key, _) in env::vars_os() {
            if key
                .to_str()
                .is_some_and(|k| k.ends_with("_KEY") || k.ends_with("_TOKEN"))
            {
                cmd.env_remove(key);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let out = cmd
            .output()
            .map_err(|_| "Could not start Python for DRC comparison.")?;
        if !out.status.success() {
            let err = serde_json::from_slice::<Value>(&out.stderr).unwrap_or_default();
            let reason = run_label(&err["message"])
                .unwrap_or("Check the bundled worker and both run folders.");
            return Err(format!("Comparison unavailable. {reason}"));
        }
        let value: Value =
            serde_json::from_slice(&out.stdout).map_err(|_| "Invalid comparison output.")?;
        self.parse(&value, &other_hash)
            .ok_or_else(|| "Comparison evidence differs from the selected runs.".into())
    }
}

type Reply = Result<Delta, String>;

pub(super) struct Comparison {
    current: Current,
    task: Option<Receiver<Reply>>,
    result: Option<Reply>,
    filter: String,
    reverse: bool,
}

impl Comparison {
    pub(super) fn for_run(path: &Path, bytes: &[u8], data: &Value) -> Option<Self> {
        let drc = &data["checked"]["drc"];
        if path.file_name()?.to_str()? != "result.json"
            || data["scope"] != "full_chip"
            || data["outcome"] != "CHECKED"
            || !matches!(data["mode"].as_str()?, "drc" | "both")
            || !matches!(drc["status"].as_str()?, "PASS" | "FAIL")
            || drc["exit_code"] != 0
            || drc["evidence"]["checks_executed"].as_u64()? == 0
            || data["checked"]["report_sha256"]["drc.job.json"]
                .as_str()?
                .len()
                != 64
            || !data["recheck"].is_null()
        {
            return None;
        }
        Some(Self {
            current: Current {
                path: path.to_owned(),
                id: data["run_id"].as_str()?.to_owned(),
                layout: data["checked"]["layout_sha256"].as_str()?.to_owned(),
                result: digest(bytes),
                summary: data["checked"]["report_sha256"]["drc.summary"]
                    .as_str()?
                    .to_owned(),
                rdb: data["checked"]["report_sha256"]["drc.results"]
                    .as_str()
                    .map(str::to_owned),
                count: drc["count"].as_u64()?,
            },
            task: None,
            result: None,
            filter: String::new(),
            reverse: false,
        })
    }

    pub(super) fn start(&mut self, other: PathBuf) {
        self.filter.clear();
        self.reverse = false;
        self.result = None;
        let current = self.current.clone();
        let (tx, rx) = mpsc::channel();
        self.task = Some(rx);
        std::thread::spawn(move || {
            let other = if other.is_dir() {
                other.join("result.json")
            } else {
                other
            };
            let _ = tx.send(current.compare(&other));
        });
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, locator: &mut Locator) {
        ui.separator();
        if let Some(rx) = &self.task {
            match rx.try_recv() {
                Ok(reply) => self.result = Some(reply),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.result = Some(Err("Comparison stopped.".into()))
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        ui.label("Checking reports and matching DRC geometry…");
                    });
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                    return;
                }
            }
            self.task = None;
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("Compare DRC runs…")
                .on_hover_text(
                    "Select another full-chip result.json. The open run is shown second.",
                )
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_title("Choose another full-chip result.json")
                    .add_filter("Full-chip run", &["json"])
                    .pick_file()
            {
                self.start(path);
                ui.ctx().request_repaint();
            }
            if self.result.as_ref().is_some_and(Result::is_ok) && ui.button("Swap order").clicked()
            {
                self.reverse = !self.reverse;
            }
            if self.result.is_some() && ui.small_button("Clear").clicked() {
                self.result = None;
            }
        });
        let Some(result) = &self.result else { return };
        let data = match result {
            Ok(d) => d,
            Err(e) => {
                ui.colored_label(crate::theme::color(ui, egui::Color32::LIGHT_RED), e);
                return;
            }
        };
        let now = format!("{} (open)", self.current.id);
        let (a, b) = if self.reverse {
            (&now, &data.other_id)
        } else {
            (&data.other_id, &now)
        };
        ui.colored_label(crate::theme::color(ui, ACCENT), format!("{a} → {b}"));
        if data.same_layout {
            ui.small("Same GDS SHA-256 on both sides.");
        }
        let t = data.totals.ordered(self.reverse);
        ui.strong(format!(
            "DRC results   {} → {}   ({:+})",
            t.before,
            t.after,
            t.after - t.before
        ));
        ui.label(t.expanded());
        if let Some(k) = t.retained {
            ui.label(format!(
                "Added {}    Removed {}    Retained {k}",
                t.after - k,
                t.before - k
            ));
            ui.small("Raw geometry by rule, before waivers. Links locate the first open-run marker for the rule.");
        } else {
            ui.colored_label(
                crate::theme::color(ui, egui::Color32::LIGHT_YELLOW),
                "Counts only. Comparing geometry requires complete marker files for both runs.",
            );
        }
        if data.rules.is_empty() {
            return;
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .desired_width(f32::INFINITY)
                .hint_text("Find a rule · largest changes first"),
        );
        let q = self.filter.trim().to_ascii_lowercase();
        let rows: Vec<_> = data
            .rules
            .iter()
            .filter(|(n, _)| q.is_empty() || n.to_ascii_lowercase().contains(&q))
            .collect();
        if rows.is_empty() {
            ui.small("No matching rules.");
            return;
        }
        let height = ui.text_style_height(&egui::TextStyle::Body);
        egui::ScrollArea::both()
            .id_salt(("comparison", &self.current.id, &data.other_id))
            .max_height(155.)
            .show_rows(ui, height, rows.len(), |ui, range| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                for (name, c) in &rows[range] {
                    let n = c.ordered(self.reverse);
                    let mut text = format!(
                        "{name}    {} → {}   ({:+})",
                        n.before,
                        n.after,
                        n.after - n.before
                    );
                    if let Some(k) = n.retained {
                        text.push_str(&format!(
                            "    +{}  −{}  kept {k}",
                            n.after - k,
                            n.before - k
                        ));
                    }
                    if c.after > 0 && locator.can_locate(name) {
                        if ui
                            .link(text)
                            .on_hover_text(format!("{}\n{}", n.expanded(), locator.hint()))
                            .clicked()
                        {
                            locator.request(name.clone());
                        }
                    } else {
                        ui.add(egui::Label::new(text).extend())
                            .on_hover_text(n.expanded());
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(a: i64, b: i64, k: i64) -> Value {
        json!({"before":a, "after":b, "delta":b-a, "before_expanded":2*a,
               "after_expanded":2*b, "delta_expanded":2*(b-a),
               "retained":k, "added":b-k, "removed":a-k})
    }

    fn synthetic() -> (Comparison, Value) {
        let input = json!({"scope":"full_chip", "outcome":"CHECKED","mode":"drc",
            "run_id":"sf-new","checked":{"layout_sha256":"layout", "drc":{"status":"FAIL","count":2,
            "exit_code":0,"evidence":{"checks_executed":3}},
            "report_sha256":{"drc.summary":"summary","drc.job.json":digest(b"job"),
                             "drc.results":digest(b"rdb")}}});
        let raw = input.to_string();
        let c = Comparison::for_run(Path::new("result.json"), raw.as_bytes(), &input).unwrap();
        let response = json!({"schema":"siliconforge.drc-comparison.v1","release_allowed":false,
            "marker_comparison":"EXACT", "totals":row(3,2,1),
            "rules":{"A":row(1,0,0), "B":row(1,1,0), "C":row(1,1,1)},
            "after":{"count":2,"expanded":4,"run_id":"sf-new","layout_sha256":"layout",
                     "result_sha256":c.current.result,"summary_sha256":"summary",
                     "rdb_local":true,"rdb_sha256":digest(b"rdb")},
            "before":{"count":3,"expanded":6,"run_id":"sf-old",
                      "layout_sha256":"old","result_sha256":"earlier","rdb_local":true}});
        (c, response)
    }

    #[test]
    fn reordered_view_preserves_active_side_and_counts_displaced_markers() {
        let (c, data) = synthetic();
        let d = c.current.parse(&data, "earlier").unwrap();
        assert_eq!(d.rules[0].0, "B");
        assert_eq!(d.rules[0].1.changes(), 2);
        assert_eq!(d.rules[1].0, "A");
        let reversed = d.totals.ordered(true);
        assert_eq!(
            (reversed.before, reversed.after, reversed.retained),
            (2, 3, Some(1))
        );
        assert_eq!(d.rules[1].1.after, 0);
        assert_eq!(reversed.ordered(true), d.totals);
    }

    #[test]
    fn rejects_stale_or_inconsistent_evidence() {
        let (c, data) = synthetic();
        assert!(c.current.parse(&data, "wrong").is_none());
        let mut omitted = data.clone();
        omitted["rules"].as_object_mut().unwrap().remove("C");
        assert!(c.current.parse(&omitted, "earlier").is_none());
        for field in [
            "run_id",
            "result_sha256",
            "layout_sha256",
            "summary_sha256",
            "count",
        ] {
            let mut changed = data.clone();
            changed["after"][field] = json!("stale");
            assert!(c.current.parse(&changed, "earlier").is_none());
        }
        for field in ["added", "delta", "removed", "retained", "after_expanded"] {
            let mut changed = data.clone();
            changed["rules"]["B"][field] = json!(999);
            assert!(c.current.parse(&changed, "earlier").is_none());
        }
    }

    #[test]
    fn no_rdb_means_summary_only() {
        let (mut c, mut data) = synthetic();
        c.current.rdb = None;
        assert!(c.current.parse(&data, "earlier").is_none());
        data["after"]["rdb_local"] = json!(false);
        data["marker_comparison"] = json!("UNAVAILABLE");
        assert!(c.current.parse(&data, "earlier").is_none());
        for key in ["added", "retained", "removed"] {
            data["totals"][key] = Value::Null;
            for r in data["rules"].as_object_mut().unwrap().values_mut() {
                r[key] = Value::Null;
            }
        }
        let d = c.current.parse(&data, "earlier").unwrap();
        assert_eq!(d.totals.retained, None);
        assert_eq!(d.rules[0].0, "A");
        assert_eq!(d.rules[1].1.changes(), 0);
    }

    #[test]
    fn narrow_frame_and_receiver_do_not_require_a_display() {
        let (mut c, data) = synthetic();
        let (tx, rx) = mpsc::channel();
        let d = c.current.parse(&data, "earlier").unwrap();
        c.task = Some(rx);
        let mut locator = Locator::default();
        let ctx = egui::Context::default();
        let frame = |c: &mut Comparison, locator: &mut Locator| {
            let size = egui::vec2(248., 528.);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    c.show(ui, locator);
                    assert!(ui.min_rect().width() <= size.x);
                });
            });
        };
        frame(&mut c, &mut locator);
        assert!(c.task.is_some());
        assert!(tx.send(Ok(d)).is_ok());
        frame(&mut c, &mut locator);
        assert!(c.task.is_none());
        assert!(c.result.as_ref().is_some_and(Result::is_ok));
        c.filter = "unmatched".into();
        frame(&mut c, &mut locator);
    }

    #[test]
    fn clicking_the_current_rule_focuses_its_marker_even_after_swapping() {
        let dir = super::super::tests::fixture("comparison-locator");
        let path = dir.join("drc.results");
        let raw = b"TOP 1000\nC\n1 1 0\ne 1 1\n100 100 120 100\nB\n1 1 0\ne 1 1\n0 0 10 20\n";
        std::fs::write(&path, raw).unwrap();
        let mut app = crate::App::demo();
        app.review.locator = Locator::load(path.clone(), digest(raw), "TOP".into(), 2);
        let (mut c, data) = synthetic();
        c.result = Some(Ok(c.current.parse(&data, "earlier").unwrap()));
        c.reverse = true;
        let ctx = egui::Context::default();
        let render = |app: &mut crate::App, c: &mut Comparison, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(650., 530.),
                )),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                app.marker_panel(ctx);
                egui::CentralPanel::default().show(ctx, |ui| c.show(ui, &mut app.review.locator));
            })
        };
        let start = std::time::Instant::now();
        while !app.review.locator.available() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
            render(&mut app, &mut c, vec![]);
        }
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
        let frame = render(&mut app, &mut c, vec![]);
        let pos = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with("B    ") => {
                    Some(t.pos + egui::vec2(3., 5.))
                }
                _ => None,
            })
            .expect("Rule B link");
        for pressed in [true, false] {
            render(
                &mut app,
                &mut c,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert!(app.review.locator.visible());
        render(&mut app, &mut c, vec![]);
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480., 360.));
        let camera = app.review.locator.focus(viewport, 0.001).unwrap();
        assert_eq!(camera.center, [5., 10.]);
    }

    #[test]
    #[ignore = "requires an explicitly selected local full-chip DRC run and Python"]
    fn verify_local_comparison() {
        let dir = PathBuf::from(env::var_os("SF_REVIEW_RUN").unwrap());
        let mut app = crate::App::demo();
        app.load(dir.join("input.gds"));
        app.open_run(&dir.join("result.json"));
        app.compare_run(&dir);
        assert!(app.review.open);
        let c = app.review.run.unwrap().comparison.unwrap();
        let d = c
            .task
            .unwrap()
            .recv_timeout(Duration::from_secs(240))
            .unwrap()
            .unwrap();
        assert!(d.same_layout);
        assert_eq!(d.totals.changes(), 0);
        assert_eq!(
            d.totals.retained,
            c.current.rdb.is_some().then_some(d.totals.after)
        );
        assert!(d.rules.iter().all(|(_, row)| row.changes() == 0));
    }
}
