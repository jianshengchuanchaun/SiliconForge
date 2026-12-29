//! Run a typed plan with narrowly scoped tools. No prompt, paths or secrets
//! enter model requests or the persistent event log. stdout is never a command.
use super::{digest, init, intent, open, read, status, step, write_json};
use serde_json::{Value, json};
use sf_ai::connection::Endpoint;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

type Report = Result<Value, String>;
const STAGES: [&str; 5] = ["synth", "place", "route", "stream", "sta"];

fn command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    for (key, _) in std::env::vars_os() {
        if let Some(s) = key.to_str() {
            let name = s.to_ascii_uppercase();
            if name.ends_with("_KEY")
                || name.contains("TOKEN")
                || name.contains("SECRET")
                || name.contains("PASSWORD")
            {
                cmd.env_remove(key);
            }
        }
    }
    cmd
}

fn bridge(cli: &Path, codex: &Path, stage: Option<(&Path, &str, &str)>) -> Report {
    let file = cli
        .parent()
        .ok_or("无效安装目录")?
        .join("scripts/sf_signoff/codex_bridge.py");
    if !file.is_file() || file.is_symlink() {
        return Err("缺少本地 Codex 连接程序，请使用完整安装包".into());
    }
    let mut cmd = command(Path::new(if cfg!(windows) {
        "python.exe"
    } else {
        "python3"
    }));
    cmd.args(["-I", "-B", "-X", "utf8"]).arg(file);
    if let Some((db, module, head)) = stage {
        cmd.args(["step", "--db"])
            .arg(db)
            .args(["--module", module, "--head", head]);
    } else {
        cmd.arg("probe");
    }
    let o = cmd
        .arg("--cli")
        .arg(cli)
        .arg("--codex")
        .arg(codex)
        .output()
        .map_err(|_| "无法启动本地 Python 3 连接程序")?;
    let r: Value = serde_json::from_slice(&o.stdout)
        .map_err(|_| "Codex 未返回可验证结果，请检查 Python 和 Codex 程序路径")?;
    if !o.status.success()
        || r["ok"] != true
        || r["model_turns"] != 0
        || r["engine"] != "codex-app-server"
        || r["release_allowed"] != false
    {
        let code = r["error"]
            .as_str()
            .filter(|e| e.len() < 70 && e.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            .unwrap_or("connection_error");
        return Err(format!("Codex 本地连接失败 · {code}"));
    }
    Ok(r)
}

pub fn probe(cli: &Path, codex: &Path) -> Report {
    let r = bridge(cli, codex, None)?;
    if r["status"]["stage"] != "init" || r["tools"].as_array().map(Vec::len) != Some(4) {
        return Err("Codex 未通过只读样例检查".into());
    }
    Ok(
        json!({"engine":r["engine"],"version":r["version"],"tools":r["tools"],"calls":r["calls"],"model_turns":0,"release_allowed":false}),
    )
}

fn checked(cmd: &mut Command, out: &Path, stage: &str) -> Report {
    let result = cmd.output().map_err(|_| "无法启动本地验证工具")?;
    if !result.status.success() {
        return Err(format!("{stage} 未完成，请核对安装依赖、工程和报告目录"));
    }
    let r: Value =
        serde_json::from_slice(&result.stdout).map_err(|_| "校验工具输出不是有效 JSON")?;
    let manifest = read(&out.join("manifest.json"), 16 << 20)?;
    if r != serde_json::from_slice::<Value>(&manifest).map_err(|_| "报告无法解析")?
        || r["stage"] != stage
        || r["release_allowed"] != false
    {
        return Err("校验工具回执与落盘文件不一致".into());
    }
    Ok(r)
}

pub struct Task {
    pub cli: PathBuf,
    pub input: PathBuf,
    pub out: PathBuf,
    pub text: String,
    pub codex: Option<PathBuf>,
    pub qwen: Option<Endpoint>,
    /// Only for a managed server with an ephemeral credential.
    pub local_decisions: bool,
    pub api: Option<Endpoint>,
    pub allow_remote_ballot: bool,
    pub reference: Option<PathBuf>,
}

fn revision(root: &Path, n: usize) -> Result<String, String> {
    Ok(digest(&read(
        &root.join(format!("r{n}/manifest.json")),
        1 << 20,
    )?))
}

fn verify_db(cli: &Path, db: &Path, state: &Value, cycles: u32) -> Report {
    let dir = db
        .parent()
        .ok_or("Missing trial")?
        .join("verification-suite");
    let r = checked(
        command(cli)
            .args(["db", "verify-suite"])
            .arg(db)
            .arg(&dir)
            .arg("--cycles")
            .arg(cycles.to_string()),
        &dir,
        "suite",
    )?;
    if r["binding"]["db_head"] != state["head"]
        || r["binding"]["layout_sha256"] != state["layout_sha256"]
        || r["cycles"] != cycles
        || r["binding"]["timing_head"] != revision(db, 5)?
    {
        return Err("联合验证版本不匹配".into());
    }
    Ok(
        json!({"logic":r["logic_status"],"timing":r["timing_status"],"status":r["status"],"cycles":r["cycles"]}),
    )
}

impl Task {
    fn authorize(
        &self,
        stage: &str,
        emit: &mut impl FnMut(Value) -> Result<(), String>,
        decisions: &mut Vec<String>,
    ) -> Result<(), String> {
        if !self.local_decisions {
            return Ok(());
        }
        let model = self
            .qwen
            .as_ref()
            .filter(|m| {
                m.is_local() && m.key.len() == 64 && m.key.bytes().all(|b| b.is_ascii_hexdigit())
            })
            .ok_or("请选择托管的本地模型")?;
        let port = model
            .url
            .strip_prefix("http://127.0.0.1:")
            .and_then(|s| s.strip_suffix("/v1/chat/completions"))
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or("需要独立的本机推理端口")?;
        let codex = self.codex.as_ref().ok_or("缺少主控程序")?;
        let file = self
            .cli
            .parent()
            .ok_or("无效安装目录")?
            .join("scripts/sf_signoff/codex_turn.py");
        if !file.is_file() || file.is_symlink() {
            return Err("缺少 Codex 本机决策程序".into());
        }
        emit(json!({"stage":"decision","next":stage,"state":"START"}))?;
        let mut child = command(Path::new(if cfg!(windows) {
            "python.exe"
        } else {
            "python3"
        }))
        .args(["-I", "-B", "-X", "utf8"])
        .arg(file)
        .arg("--codex")
        .arg(codex)
        .args(["--stage", stage])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "无法启动本机决策程序")?;
        let payload = json!({"port":port,"model":model.model,"key":model.key});
        let sent = child
            .stdin
            .take()
            .is_some_and(|mut stdin| writeln!(stdin, "{payload}").is_ok());
        let output = child.wait_with_output().map_err(|_| "未收到本机决策回执")?;
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
        let code = stage.to_ascii_uppercase().replace('-', "_");
        let decision = if sent
            && output.status.success()
            && reply["ok"] == true
            && reply["model_turns"] == 1
            && reply["release_allowed"] == false
            && reply["engine"] == "codex-exec-local"
        {
            match reply["decision"].as_str() {
                Some(s) if s == code => s,
                Some("STOP") => "STOP",
                _ => "INVALID",
            }
        } else {
            "INVALID"
        };
        emit(
            json!({"stage":"decision","next":stage,"state":decision,"engine":"codex-exec-local","model_turns":u8::from(decision!="INVALID")}),
        )?;
        if decision == "STOP" {
            return Err("本机 Codex 决定停止，已保留现有检查点".into());
        }
        if decision != code {
            return Err("本机 Codex 未明确授权当前阶段，已停止".into());
        }
        decisions.push(code);
        Ok(())
    }

    /// Pin exactly the selected project, or a diagnostic DB for reference repair.
    pub fn pin(&self) -> Result<String, String> {
        if let Some(reference) = &self.reference {
            let n = if revision(&self.input, 1)? != revision(reference, 1)? {
                1
            } else {
                3
            };
            let pair = [
                revision(&self.input, n)?,
                revision(reference, n)?,
                revision(reference, 3)?,
                revision(reference, 4)?,
            ];
            Ok(digest(pair.concat().as_bytes()))
        } else {
            Ok(digest(&read(&self.input, 1 << 20)?))
        }
    }

    /// The caller can block at a stage boundary to pause, or return false to stop.
    pub fn run(&self, pin: &str, mut notify: impl FnMut(&Value) -> bool) -> Report {
        let plan = intent::parse(&self.text)?;
        let mut decisions = Vec::<String>::new();
        if self.local_decisions && (self.codex.is_none() || self.qwen.is_none()) {
            return Err("本机决策同时需要 Codex 和托管 Qwen".into());
        }
        let reference = plan.repair.as_deref() == Some("reference");
        if self.text.to_ascii_lowercase().contains("codex") && self.codex.is_none() {
            return Err("请先连接并选择 Codex".into());
        }
        if reference && self.codex.is_some() {
            return Err("已有库对照修复仅由本地校验器执行，请选择原生主控".into());
        }
        if reference != self.reference.is_some() {
            return Err("对照修复需指定待修设计库与同源可信库".into());
        }
        if self.pin()? != pin {
            return Err("输入已发生变化，请重新生成计划".into());
        }
        if self.qwen.as_ref().is_some_and(|e| !e.is_local()) {
            return Err("Qwen 仅允许本地数字回环地址".into());
        }
        if self.api.as_ref().is_some_and(|e| !e.is_local()) && !self.allow_remote_ballot {
            return Err("未授权发送固定复核摘要".into());
        }
        let source = if reference {
            self.input.as_path()
        } else {
            self.input.parent().ok_or("缺少工程目录")?
        };
        let out_parent = self
            .out
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let parent = fs::canonicalize(out_parent).map_err(|_| "请先创建输出父目录")?;
        if parent.starts_with(source.canonicalize().map_err(|_| "工程位置无效")?)
            || parent
                .ancestors()
                .any(|p| p.join("r0/manifest.json").is_file())
            || self.reference.as_ref().is_some_and(|r| {
                r.canonicalize()
                    .map_or(true, |path| parent.starts_with(path))
            })
        {
            return Err("任务目录须在输入与设计库之外".into());
        }
        fs::create_dir(&self.out).map_err(|_| "需要全新的独立任务目录")?;
        let mut log = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(self.out.join("events.jsonl"))
            .map_err(|_| "无法创建运行记录")?;
        let start = Instant::now();
        let mut emit = |mut e: Value| -> Result<(), String> {
            e["ms"] = json!(start.elapsed().as_millis() as u64);
            writeln!(log, "{e}")
                .and_then(|_| log.flush())
                .map_err(|_| "无法写入任务记录")?;
            if !notify(&e) {
                return Err("任务已在阶段边界停止，已完成的数据保留".into());
            }
            Ok(())
        };
        let engine = if self.codex.is_some() {
            "codex-app-server"
        } else {
            "native"
        };
        let review = plan.ballot();
        let mut votes = vec![];
        write_json(
            &self.out.join("plan.json"),
            &json!({"schema":"siliconforge.agent-plan.v1","plan":plan,"controller":engine,"local_decisions":self.local_decisions,"pin":pin,"release_allowed":false}),
        )?;
        for (role, endpoint) in [("qwen", &self.qwen), ("api", &self.api)] {
            if let Some(ep) = endpoint {
                emit(json!({"stage":role,"state":"START"}))?;
                let vote = match ep.ask(&review).and_then(|answer| plan.assess(&answer)) {
                    Ok(vote) => vote,
                    Err(error) => {
                        let reason = if error.starts_with("复核意见为 HOLD") {
                            "HOLD"
                        } else {
                            "REVIEW_ERROR"
                        };
                        emit(
                            json!({"stage":role,"state":reason,"ballot_sha256":digest(review.as_bytes())}),
                        )?;
                        return Err(error);
                    }
                };
                votes.push(json!({"role":role,"vote":vote,"local":ep.is_local(),"ballot_sha256":digest(review.as_bytes())}));
                emit(json!({"stage":role,"state":vote}))?;
            }
        }
        if self.pin()? != pin {
            return Err("复核期间输入已更改".into());
        }
        let mut db = self.out.join("db");
        let mut state = Value::Null;
        let mut repair_status = "NOT_RUN";
        let mut suite = Value::Null;
        let mut repaired_suite = Value::Null;
        if !reference {
            emit(json!({"stage":"init","state":"START"}))?;
            state = status(&init(&self.input, &db)?);
            if state["project_sha256"] != pin {
                return Err("工程快照摘要不匹配".into());
            }
            emit(json!({"stage":"init","state":"DONE","head":state["head"]}))?;
            if (plan.target == "sta" || plan.repair.is_some()) && state["timing_enabled"] != true {
                return Err("工程未配置时序库与约束，无法执行 STA 或联合验证".into());
            }
            for (index, module) in STAGES.into_iter().enumerate() {
                if module == "sta" && state["timing_enabled"] != true {
                    break;
                }
                let head = state["head"].as_str().ok_or("无版本摘要")?;
                if state["next"] != module {
                    return Err("阶段前置条件不满足".into());
                }
                self.authorize(module, &mut emit, &mut decisions)?;
                emit(json!({"stage":module,"state":"START","controller":engine}))?;
                let (next, trace) = if let Some(codex) = &self.codex {
                    let c = bridge(&self.cli, codex, Some((&db, module, head)))?;
                    if c["calls"]
                        .as_array()
                        .is_none_or(|a| a.iter().filter(|s| **s == "run_module").count() != 1)
                    {
                        return Err("Codex 阶段授权次数错误".into());
                    }
                    (
                        c["status"].clone(),
                        json!({"version":c["version"],"calls":c["calls"],"model_turns":c["model_turns"]}),
                    )
                } else {
                    (
                        status(&step(&open(&db)?, head, module, "studio-agent")?),
                        Value::Null,
                    )
                };
                let n = index + 1;
                if next["revision"] != n
                    || next["stage"] != module
                    || next["project_sha256"] != pin
                    || next["release_allowed"] != false
                    || next["history"][n]["parent"] != head
                    || next["head"]
                        != digest(&read(&db.join(format!("r{n}/manifest.json")), 1 << 20)?)
                {
                    return Err("阶段回执、版本或父版本不匹配".into());
                }
                emit(
                    json!({"stage":module,"state":"DONE","trace":trace,"controller":engine,"head":next["head"],"revision":n}),
                )?;
                state = next;
                if plan.target == module {
                    break;
                }
            }
        }
        if let Some(kind) = &plan.repair {
            self.authorize("repair", &mut emit, &mut decisions)?;
            emit(json!({"stage":"repair","state":"START","mode":kind}))?;
            let dir = self.out.join(format!("diagnostic-{kind}"));
            let mut cmd = command(&self.cli);
            cmd.args(["db", "repair-logic"])
                .arg(if reference { &self.input } else { &db })
                .arg(&dir);
            if let Some(clean) = &self.reference {
                cmd.arg("--reference").arg(clean);
            } else {
                cmd.args(["--fault", kind]);
            }
            let r = checked(&mut cmd, &dir, "repair")?;
            if r["after_status"] != "EQUIVALENT"
                || r["proved"] != r["comparisons"]
                || r["proved"].as_u64().unwrap_or(0) == 0
                || r["restream"]["reference_gds_match"] != true
                || r["status"] != "REVERIFIED"
                || r["restream"]["timing_status"] != "PASS"
            {
                return Err("副本修复或时序复验未通过，已保留诊断证据".into());
            }
            if let Some(clean) = &self.reference {
                let n = if r["fault_stage"] == "syn" { 1 } else { 3 };
                if self.pin()? != pin
                    || r["binding"]["fault_head"] != revision(&self.input, n)?
                    || r["binding"]["reference_head"] != revision(clean, n)?
                {
                    return Err("参考库与修复输入发生改变".into());
                }
            }
            let repaired = dir.join("diagnosis/repaired");
            let restored = status(&open(&repaired)?);
            if restored["layout_sha256"] != r["restream"]["layout_sha256"]
                || restored["head"] != r["restream"]["head"]
                || (!reference
                    && (state["layout_sha256"] != restored["layout_sha256"]
                        || r["binding"]["stage_head"] != state["history"][3]["head"]))
            {
                return Err("修复副本的版图或数据库版本不一致".into());
            }
            repair_status = "REVERIFIED";
            emit(
                json!({"stage":"repair","state":repair_status,"before":r["before_status"],"after":r["after_status"],"proved":r["proved"],"repaired_head":restored["head"]}),
            )?;
            if reference {
                state = restored;
                db = repaired;
            } else if plan.verify {
                self.authorize("verify-repaired", &mut emit, &mut decisions)?;
                emit(json!({"stage":"verify-repaired","state":"START"}))?;
                repaired_suite = verify_db(&self.cli, &repaired, &restored, plan.cycles)?;
                emit(
                    json!({"stage":"verify-repaired","state":repaired_suite["logic"],"timing":repaired_suite["timing"]}),
                )?;
                if repaired_suite["logic"] != "PASS" || repaired_suite["timing"] != "PASS" {
                    return Err("修复副本联合验证未通过".into());
                }
            }
        }
        if plan.verify {
            self.authorize("verify", &mut emit, &mut decisions)?;
            emit(json!({"stage":"verify","state":"START"}))?;
            suite = verify_db(&self.cli, &db, &state, plan.cycles)?;
            emit(json!({"stage":"verify","state":suite["logic"],"timing":suite["timing"]}))?;
        }
        let verdict = if state["timing"]["status"] == "FAIL"
            || suite["logic"] == "FAIL"
            || suite["status"] == "FAIL"
        {
            "FAILED"
        } else if plan.verify && (suite["logic"] != "PASS" || suite["timing"] != "PASS") {
            "INCONCLUSIVE"
        } else if plan.physical {
            "AWAITING_PHYSICAL"
        } else {
            "LOCAL_COMPLETE"
        };
        let summary = json!({"schema":"siliconforge.agent-run.v1","plan":plan,"controller":engine,"votes":votes,"model_turns":decisions.len(),"decisions":decisions,"status":verdict,
            "top":state["top"],"input_sha256":pin,"db_head":state["head"],"revision":state["revision"],"layout_sha256":state["layout_sha256"],
            "physical":"NOT_RUN","timing":state["timing"]["status"],"suite":suite,"repaired_suite":repaired_suite,"repair":repair_status,"human_approval":"PENDING","release_allowed":false});
        write_json(&self.out.join("agent-run.json"), &summary)?;
        Ok(summary)
    }
}
