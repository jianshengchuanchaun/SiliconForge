//! Explicit, read-only sampling. A project or imported report cannot add an SSH task.
use super::*;
use crate::pdk;
use std::{collections::BTreeSet, process::Stdio, time::Instant};

#[derive(Default)]
pub(super) struct Remote {
    ids: String,
    output: Option<PathBuf>,
    rx: Option<mpsc::Receiver<Result<usize, String>>>,
    note: String,
    periodic: bool,
    last: Option<Instant>,
}
fn parse(input: &str) -> Result<Vec<&str>, String> {
    let mut seen = BTreeSet::new();
    let commands: Vec<_> = input.split_whitespace().collect();
    if !(1..=16).contains(&commands.len()) {
        return Err("需要 1 到 16 个任务编号".into());
    }
    for item in &commands {
        let Some(("chip" | "block", id)) = item.split_once(':') else {
            return Err("请指定 chip:sf-… 或 block:sf-…".into());
        };
        if !id.starts_with("sf-")
            || !(4..=75).contains(&id.len())
            || !id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
            || !seen.insert(id)
        {
            return Err("任务编号无效或重复".into());
        }
    }
    Ok(commands)
}
fn sample(host: &str, entries: &str, directory: &Path) -> Result<usize, String> {
    let ids = parse(entries)?;
    if !pdk::host_valid(host) {
        return Err("需要由启动参数指定可信 EDA 主机".into());
    }
    let name = "scripts/sf_signoff/monitor.py";
    let mut script = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .ok_or("缺少安装目录")?
        .join(name);
    if cfg!(debug_assertions) && !script.is_file() {
        script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(name);
    }
    if !script.is_file() || script.is_symlink() {
        return Err("未找到发行包中的只读监控脚本".into());
    }
    let mut cmd = std::process::Command::new(if cfg!(windows) { "python" } else { "python3" });
    cmd.args(["-I", "-B"])
        .arg(script)
        .arg(host)
        .arg(directory)
        .args(&ids)
        .stdin(Stdio::null());
    for (key, _) in std::env::vars_os() {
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
    let output = cmd.output().map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "监控脚本响应无效，请检查 Python 环境")?;
    if !output.status.success()
        || v["schema"] != "siliconforge.monitor.v1"
        || v["ok"] != true
        || v["release_allowed"] != false
        || v["tasks"].as_array().is_none_or(|t| t.len() != ids.len())
    {
        return Err(format!(
            "只读采样失败，保留上次快照 · {}",
            v["error"].as_str().unwrap_or("invalid_result")
        ));
    }
    Ok(ids.len())
}
impl Remote {
    pub(super) fn new(ids: Vec<String>, dir: Option<&Path>, roots: &mut Vec<PathBuf>) -> Self {
        let output = dir
            .and_then(|p| std::path::absolute(p).ok())
            .map(|p| p.join("monitor"));
        if let Some(path) = &output
            && path.is_dir()
            && !path.is_symlink()
            && !roots.contains(path)
        {
            roots.push(path.clone());
        }
        Self {
            ids: ids.join(" "),
            output,
            ..Default::default()
        }
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui, host: &str, roots: &mut Vec<PathBuf>) -> bool {
        if host.is_empty() {
            return false;
        }
        let Some(directory) = self.output.as_ref() else {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "无法保存远端进度。请配置本机工作目录后再采样。",
            );
            return false;
        };
        let mut changed = false;
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(300))
                }
                reply => {
                    self.rx = None;
                    self.last = Some(Instant::now());
                    match reply {
                        Ok(Ok(n)) => {
                            self.note = format!("已更新 {n} 个任务");
                            if !roots.contains(directory) {
                                roots.push(directory.clone());
                            }
                            changed = true;
                        }
                        Ok(Err(e)) => {
                            self.note = e;
                            self.periodic = false;
                        }
                        Err(_) => {
                            self.note = "采样已中断".into();
                            self.periodic = false;
                        }
                    }
                }
            }
        }
        let mut request = false;
        ui.horizontal_wrapped(|ui| {
            ui.strong("远程进度");
            ui.label(host);
            ui.add_enabled_ui(self.rx.is_none(), |ui| {
                if ui
                    .button("只读刷新")
                    .on_hover_text("通过 SSH 读取指定任务的进度，不会启动验证")
                    .clicked()
                {
                    request = true;
                }
                if ui
                    .checkbox(&mut self.periodic, "本页每 60 秒采样")
                    .changed()
                    && self.periodic
                {
                    request = true;
                }
            });
            if self.rx.is_some() {
                ui.spinner();
            }
            ui.weak(&self.note);
        });
        ui.collapsing("指定监控任务", |ui| {
            ui.label("每项使用 chip:sf-编号 或 block:sf-编号，以空白分隔。");
            if ui
                .add_enabled(
                    self.rx.is_none(),
                    egui::TextEdit::singleline(&mut self.ids).desired_width(f32::INFINITY),
                )
                .changed()
            {
                self.periodic = false;
                self.note.clear();
            }
        });
        if self.periodic {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
            request |= self
                .last
                .is_none_or(|v| v.elapsed() >= Duration::from_secs(60));
        }
        if request && self.rx.is_none() {
            let dir = directory.clone();
            let host = host.to_owned();
            let ids = self.ids.clone();
            let (tx, rx) = mpsc::channel();
            self.rx = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(sample(&host, &ids, &dir));
            });
            ui.ctx().request_repaint();
        }
        changed
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_launch_does_not_add_a_missing_monitor_root() {
        let path = std::env::temp_dir().join(format!(
            "sf-remote-empty-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut watch = vec![];
        let remote = Remote::new(vec![], Some(&path), &mut watch);
        assert_eq!(remote.output, Some(path.join("monitor")));
        assert!(watch.is_empty());
        assert!(!path.exists());
        let disabled = Remote::new(vec![], None, &mut watch);
        assert!(disabled.output.is_none());
        assert!(watch.is_empty());
    }
    #[test]
    fn only_accept_explicit_runs() {
        assert_eq!(parse("block:sf-demo1 chip:sf-other").unwrap().len(), 2);
        for text in [
            "",
            "chip:sf-../job",
            "block:sf-a chip:sf-a",
            "sf-a",
            "chip:sf-a;extra",
            "block:sf-",
        ] {
            assert!(parse(text).is_err());
        }
    }
}
