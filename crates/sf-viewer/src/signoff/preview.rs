//! Optional, read-only locator for remote DRC results too large to download.
//! The sample has its own hash and is never substituted for checked/drc.results.
//! A local index cannot attest that a shape really came from a remote file.
use super::{Value, Waivers, digest, run_bytes};
use crate::{locator::Locator, markers::Sample};
use std::{fs, io::ErrorKind, path::Path};

type Evidence<T> = Result<T, &'static str>;

fn exists(path: &Path) -> Evidence<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(_) => Err("Cannot inspect local marker files."),
    }
}

fn hash(value: &Value) -> Evidence<&str> {
    value
        .as_str()
        .filter(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .ok_or("Missing or invalid marker evidence SHA-256.")
}

fn metadata(path: &Path, expected: Option<&Value>) -> Evidence<Value> {
    let bytes = run_bytes(path)?;
    if let Some(h) = expected
        && digest(&bytes) != hash(h)?
    {
        return Err("Marker evidence SHA-256 mismatch.");
    }
    serde_json::from_slice(&bytes).map_err(|_| "Invalid marker evidence JSON.")
}

pub(super) fn load(root: &Path, data: &Value, verified: &Waivers) -> Evidence<Locator> {
    let preview = root.join("preview");
    if !exists(&preview)? {
        return Ok(Locator::default());
    }
    let checked = root.join("checked");
    let stage = &data["checked"];
    let pins = &stage["report_sha256"];
    if pins.get("drc.results").is_some() || exists(&checked.join("drc.results"))? {
        return Err("A complete local database cannot be replaced by a sample.");
    }
    if verified.stage != "checked"
        || verified.rules.is_empty()
        || verified.result_file != root.join("result.json")
        || data["scope"] != "full_chip"
        || data["outcome"] != "CHECKED"
        || !matches!(data["mode"].as_str(), Some("drc" | "both"))
        || stage["drc"]["status"] != "FAIL"
        || stage["drc"]["exit_code"] != 0
        || !data["recheck"].is_null()
    {
        return Err("Sample needs a completed full-chip run and matching DRC table.");
    }
    let manifest = metadata(
        &checked.join("drc.artifacts.json"),
        Some(&pins["drc.artifacts.json"]),
    )?;
    let source = &manifest["drc.results"];
    let source_hash = hash(&source["sha256"])?;
    if source["local"] != false {
        return Err("Sample requires a host-only source database.");
    }
    if let Some(summary) = manifest.get("drc.summary")
        && (summary["local"] != true || summary["sha256"] != pins["drc.summary"])
    {
        return Err("Source manifest does not match the DRC summary.");
    }
    if let Some(job_hash) = pins.get("drc.job.json") {
        let job = metadata(&checked.join("drc.job.json"), Some(job_hash))?;
        if job["mode"] != "drc"
            || job["cell"] != data["cell"]
            || job["layout_sha256"] != stage["layout_sha256"]
            || job["report_sha256"]["drc.summary"] != pins["drc.summary"]
            || job["report_sha256"]["drc.results"] != source_hash
        {
            return Err("Source database does not match the DRC job.");
        }
    }
    let index = metadata(&preview.join("index.json"), None)?;
    if index["schema"] != "siliconforge.drc-sample.v1"
        || index["release_allowed"] != false
        || index["run_id"] != data["run_id"]
        || index["cell"] != data["cell"]
        || index["layout_sha256"] != stage["layout_sha256"]
        || index["result_sha256"] != verified.result_hash
        || index["summary_sha256"] != pins["drc.summary"]
        || index["source_sha256"] != source_hash
        || index["source_count"] != stage["drc"]["count"]
    {
        return Err("Sample does not match the open run, GDS, summary or source database.");
    }
    let sample = Sample {
        source_count: index["source_count"]
            .as_u64()
            .ok_or("Invalid source count.")?,
        sample_count: index["sample_count"]
            .as_u64()
            .ok_or("Invalid sample count.")?,
        per_rule: index["per_rule"].as_u64().ok_or("Invalid sample limit.")?,
        rule_counts: verified
            .rules
            .iter()
            .map(|r| (r.name.clone(), r.count))
            .collect(),
    };
    Ok(Locator::load_sample(
        preview.join("sample.rdb"),
        hash(&index["sample_sha256"])?.into(),
        data["cell"].as_str().ok_or("Invalid DRC top.")?.into(),
        sample,
    ))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{fixture, test_stage, test_summary};
    use super::*;
    use crate::{App, egui};
    use serde_json::json;
    use std::{
        path::PathBuf,
        time::{Duration, Instant},
    };

    const RDB: &[u8] =
        b"ARRAY_CORE 1000\nZ.NEAR\n1 1 0\ne 1 1\n0 0 10 20\nA.MIN\n1 1 0\ne 1 1\n10 10 12 14\n";

    struct Fixture {
        root: PathBuf,
        result: Value,
        manifest: Value,
        index: Value,
        app: App,
    }

    impl Fixture {
        fn new() -> Self {
            let root = fixture("sample");
            let app = App::demo();
            let layout = app.source_sha256.as_ref().unwrap();
            let mut stage = test_stage(layout);
            let summary = &stage["report_sha256"]["drc.summary"];
            let source = digest(b"host-only results");
            let manifest = json!({
                "drc.results":{"local":false, "sha256":source,"bytes":10_000_000_000u64},
                "drc.summary":{"local":true,"sha256":summary}
            });
            let job = json!({"mode":"drc","cell":app.cell.0,"layout_sha256":layout,
                "report_sha256":{"drc.summary":summary,"drc.results":source}});
            let index = json!({"schema":"siliconforge.drc-sample.v1","release_allowed":false,
                "cell":app.cell.0,"run_id":"sf-example","layout_sha256":layout,
                "summary_sha256":summary, "source_sha256":source, "source_count":7,
                "sample_sha256":digest(RDB),"sample_count":2,"per_rule":1});
            stage["report_sha256"]["drc.job.json"] = json!(digest(job.to_string().as_bytes()));
            let result = json!({"schema":"siliconforge.signoff.v1", "run_id":"sf-example",
                "outcome":"CHECKED","cell":app.cell.0,"kit":{"reference_sha256":layout},
                "release_allowed":false,"scope":"full_chip","mode":"both","checked":stage});
            let checked = root.join("checked");
            fs::create_dir(&checked).unwrap();
            fs::create_dir(root.join("preview")).unwrap();
            fs::write(checked.join("drc.summary"), test_summary()).unwrap();
            fs::write(checked.join("lvs.report"), "fixture").unwrap();
            fs::write(checked.join("drc.job.json"), job.to_string()).unwrap();
            fs::write(root.join("preview/sample.rdb"), RDB).unwrap();
            let mut item = Self {
                root,
                result,
                manifest,
                index,
                app,
            };
            item.pin();
            item
        }

        fn pin(&mut self) {
            let manifest = self.manifest.to_string();
            self.result["checked"]["report_sha256"]["drc.artifacts.json"] =
                json!(digest(manifest.as_bytes()));
            fs::write(self.root.join("checked/drc.artifacts.json"), manifest).unwrap();
            let result = self.result.to_string();
            self.index["result_sha256"] = json!(digest(result.as_bytes()));
            fs::write(self.root.join("result.json"), result).unwrap();
        }

        fn open(&mut self) {
            fs::write(self.root.join("preview/index.json"), self.index.to_string()).unwrap();
            self.app.open_run(&self.root.join("result.json"));
            assert!(self.app.review.run.is_some());
        }

        // Capture egui text with no native window or external process.
        fn render(&mut self) -> String {
            let ctx = egui::Context::default();
            let start = Instant::now();
            loop {
                let frame = ctx.run(Default::default(), |ctx| {
                    self.app.marker_panel(ctx);
                    if self.app.review.open {
                        egui::CentralPanel::default()
                            .show(ctx, |ui| self.app.review.locator.launcher(ui));
                    }
                });
                let text = frame
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) => Some(t.galley.text()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                if !text.contains("Checking DRC") {
                    return text;
                }
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn reject(&mut self) {
            self.open();
            let text = self.render();
            assert!(!self.app.review.locator.available());
            assert!(!text.is_empty() && !text.contains("Locate DRC markers"));
            assert_eq!(
                self.app.review.run.as_ref().unwrap().summary["checked"]["drc"]["count"],
                7
            );
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            for name in [
                "result.json",
                "preview/index.json",
                "preview/sample.rdb",
                "checked/drc.summary",
                "checked/drc.artifacts.json",
                "checked/drc.job.json",
                "checked/drc.results",
                "checked/lvs.report",
            ] {
                let _ = fs::remove_file(self.root.join(name));
            }
            for name in ["checked", "preview", ""] {
                let _ = fs::remove_dir(self.root.join(name));
            }
        }
    }

    #[test]
    fn sample_navigates_without_changing_counts_or_the_waiver_record() {
        let mut f = Fixture::new();
        f.open();
        assert!(f.render().contains("Sample only · 2 / 7 markers"));
        let locator = &f.app.review.locator;
        assert!(locator.can_locate("A.MIN") && !locator.can_locate("OK"));
        assert!(locator.hint().contains("Sample only"));
        let run = f.app.review.run.as_mut().unwrap();
        run.waivers.as_mut().unwrap().rules[0].selected = true;
        f.app.review.notes = "Request further review".into();
        f.app.review.decision = Some("REQUEST_CHANGES");
        let record = f.app.review_record().unwrap();
        assert_eq!(record["waiver_candidates"][0]["count"], 5);
        assert_eq!(record["waiver_candidates"][0]["state"], "PENDING");
        assert_eq!(record["external_run"]["checked"]["drc"]["count"], 7);
        assert_eq!(record["external_run"]["checked"]["drc"]["status"], "FAIL");
        assert_eq!(record["release_allowed"], false);
        assert!(!record.to_string().contains("sample.rdb"));
        f.app.review.open = false;
        f.app.review.locator.request("A.MIN".into());
        let label = f.render();
        assert!(label.contains("Sample only · 2 / 7 markers"));
        assert!(label.contains("Sample only · 1 / 2 for this rule"));
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640., 480.));
        assert_eq!(
            f.app.review.locator.focus(rect, 0.001).unwrap().center,
            [11., 12.]
        );
        f.app.review.locator.request("OMIT".into());
        assert!(f.render().contains("No sample for the requested rule"));
        assert!(f.app.review.locator.focus(rect, 0.001).is_none());
        f.open();
        f.app.changed();
        f.render();
        assert!(f.app.review.run.is_none() && !f.app.review.locator.available());
    }

    #[test]
    fn sample_rejects_mismatched_index_hashes_limits_and_host_claims() {
        let mut f = Fixture::new();
        for key in [
            "schema",
            "cell",
            "run_id",
            "result_sha256",
            "layout_sha256",
            "source_sha256",
            "summary_sha256",
            "sample_sha256",
            "source_count",
            "sample_count",
            "per_rule",
            "release_allowed",
        ] {
            let original = f.index[key].clone();
            f.index[key] = match key {
                "source_count" => json!(6),
                "sample_count" => json!(3),
                "per_rule" => json!(2),
                "release_allowed" => json!(true),
                _ => json!(digest(b"different")),
            };
            f.reject();
            f.index[key] = original;
        }
        f.manifest["drc.results"]["local"] = json!(true);
        f.pin();
        f.reject();
        f.manifest["drc.results"]["local"] = json!(false);
        f.manifest["drc.results"]["sha256"] = json!(digest(b"swapped"));
        f.index["source_sha256"] = f.manifest["drc.results"]["sha256"].clone();
        f.pin();
        f.reject(); // DRC job still pins a different result file.
        f.manifest["drc.results"]["sha256"] = json!(digest(b"host-only results"));
        f.index["source_sha256"] = f.manifest["drc.results"]["sha256"].clone();
        f.pin();
        fs::write(f.root.join("checked/drc.artifacts.json"), "{}").unwrap();
        f.reject();
        f.pin();
        fs::write(f.root.join("preview/sample.rdb"), b"other").unwrap();
        f.reject();
    }

    #[test]
    fn preview_never_replaces_a_local_database() {
        let mut f = Fixture::new();
        let mut complete = String::from("ARRAY_CORE 1000\n");
        for (rule, n) in [("A.MIN", 2), ("Z.NEAR", 5)] {
            complete.push_str(&format!("{rule}\n{n} {n} 0\n"));
            for i in 1..=n {
                complete.push_str(&format!("e {i} 1\n0 0 1 1\n"));
            }
        }
        fs::write(f.root.join("checked/drc.results"), &complete).unwrap();
        f.reject(); // A local but unbound file blocks preview loading.
        f.result["checked"]["report_sha256"]["drc.results"] = json!(digest(complete.as_bytes()));
        f.pin();
        f.open();
        let text = f.render();
        assert!(text.contains("Locate DRC markers") && !text.contains("Sample only"));
        assert!(f.app.review.locator.available());
        fs::remove_file(f.root.join("checked/drc.results")).unwrap();
        f.reject();
    }
}
