//! Only the installed CLI can create a revision. MCP sessions carry one
//! allow-listed stage and one expected parent, never a verification grant.
use crate::{digital::database, pdk};
use serde_json::{Value, json};
use sf_core::sha256::digest;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) type Reply = Result<Value, String>;
const AGENT: &str = "studio-agent";
const ENGINEER: &str = "studio-engineer";

pub(super) fn unique(parent: &Path) -> PathBuf {
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    parent.join(format!("sf-{}-{id}", std::process::id()))
}

pub(super) fn example() -> Option<PathBuf> {
    let cmd = pdk::cli().ok()?;
    let root = Path::new(cmd.get_program()).parent()?;
    for file in [
        // The counter fixture includes a self-checking RTL oracle for the full suite.
        "examples/rtl/counter32/project.json",
        "examples/rtl/pipe32/project.json",
        "examples/counter/project.json",
    ] {
        let p = root.join(file);
        if p.is_file() {
            return Some(p);
        }
    }
    #[cfg(debug_assertions)]
    {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()?
            .parent()?
            .join("examples/counter/project.json");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn reserve(folder: &Path, project: &Path) -> Result<(), String> {
    let parent = folder.parent().ok_or("缺少输出目录")?;
    // Check the nearest existing parent before creating any folders inside it.
    let ancestor = parent
        .ancestors()
        .find(|p| p.exists())
        .ok_or("输出路径不可用")?;
    let real = fs::canonicalize(ancestor).map_err(|e| e.to_string())?;
    let source = project
        .parent()
        .and_then(|p| fs::canonicalize(p).ok())
        .ok_or("工程目录不可用")?;
    if real.starts_with(source)
        || real
            .ancestors()
            .any(|p| p.join("r0/manifest.json").exists())
    {
        return Err("请将输出目录设在输入工程和已有数据库之外".into());
    }
    fs::create_dir_all(parent)
        .and_then(|_| fs::create_dir(folder))
        .map_err(|e| format!("无法新建独立任务目录  {e}"))
}

pub(super) fn init(project: &Path, folder: &Path) -> Reply {
    let mut cmd = pdk::cli()?;
    let mut buf = vec![];
    fs::File::open(project)
        .and_then(|f| f.take((1 << 20) + 1).read_to_end(&mut buf))
        .map_err(|e| format!("工程读取失败  {e}"))?;
    if buf.len() > 1 << 20 {
        return Err("工程清单超过 1 MiB".into());
    }
    let pin = digest(&buf);
    let p: Value = serde_json::from_slice(&buf).map_err(|_| "工程 JSON 无法解析")?;
    if !matches!(
        p["schema"].as_str(),
        Some("siliconforge.counter-project.v1" | "siliconforge.rtl-project.v1")
    ) {
        return Err("请选择 SiliconForge RTL 或计数器工程的 project.json".into());
    }
    reserve(folder, project)?;
    let s = pdk::invoke(cmd.args(["db", "init"]).arg(project).arg(folder.join("db")))?;
    database::validate(&s)?;
    if s["stage"] != "init"
        || s["history"][0]["actor"] != "operator"
        || s["project_sha256"] != pin
        || s["human_approval"] != "PENDING"
    {
        return Err("数据库输入快照与待运行工程不一致".into());
    }
    Ok(s)
}

pub(super) fn step(db: &Path, current: &Value, agent: bool) -> Reply {
    database::validate(current)?;
    let stage = current["next"]
        .as_str()
        .filter(|s| matches!(*s, "synth" | "place" | "route" | "stream" | "sta"))
        .ok_or("本地阶段已结束，物理验证必须独立授权")?;
    let head = current["head"].as_str().ok_or("缺少数据库版本")?;
    let (next, actor) = if agent {
        (mcp(db, stage, head)?, AGENT)
    } else {
        (
            pdk::invoke(
                pdk::cli()?
                    .args(["db", "step"])
                    .arg(db)
                    .args([stage, head, ENGINEER]),
            )?,
            ENGINEER,
        )
    };
    database::validate(&next)?;
    let log = current["history"].as_array().ok_or("缺少历史")?;
    let updated = next["history"].as_array().ok_or("缺少新历史")?;
    if next["stage"] != stage
        || next["project_sha256"] != current["project_sha256"]
        || next["timing_enabled"] != current["timing_enabled"]
        || next["human_approval"] != "PENDING"
        || updated.len() != log.len() + 1
        || !updated.starts_with(log)
        || updated[log.len()]["actor"] != actor
        || (stage == "sta" && current["layout_sha256"] != next["layout_sha256"])
    {
        return Err("新版本的工程、执行人或历史与任务不一致，后续阶段已停止".into());
    }
    Ok(next)
}

fn mcp(db: &Path, stage: &str, head: &str) -> Reply {
    // A fresh process for each transition. stdin is closed before waiting, so
    // the server drains the batch and exits even when a tool rejects the call.
    let mut child = pdk::cli()?
        .args(["mcp", "--design-db"])
        .arg(db)
        .args(["--allow-step", stage, AGENT])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动 MCP  {e}"))?;
    let input = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"studio","version":env!("CARGO_PKG_VERSION")}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_module","arguments":{"expected_head":head}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/list","params":{}}),
    ];
    let sent = child
        .stdin
        .take()
        .ok_or("无法打开 MCP 输入")
        .and_then(|mut stdin| {
            input
                .into_iter()
                .try_for_each(|msg| writeln!(stdin, "{msg}").map_err(|_| "MCP 输入中断"))
        });
    let out = child
        .wait_with_output()
        .map_err(|e| format!("MCP 中断  {e}"))?;
    if !out.status.success() {
        let msg = serde_json::from_slice::<Value>(&out.stderr).unwrap_or_default();
        return Err(msg["message"]
            .as_str()
            .unwrap_or("MCP 启动失败，请检查数据库当前版本")
            .chars()
            .take(500)
            .collect());
    }
    sent?;
    parse(&out.stdout)
}

fn parse(bytes: &[u8]) -> Reply {
    let events = serde_json::Deserializer::from_slice(bytes)
        .into_iter::<Value>()
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "MCP 响应格式无效")?;
    let [hello, call, notice, list] = &events[..] else {
        return Err("MCP 响应不完整，已停止调度".into());
    };
    if hello["id"] != 1
        || hello["result"]["serverInfo"]["name"] != "siliconforge"
        || call["id"] != 2
        || notice["method"] != "notifications/tools/list_changed"
        || list["id"] != 3
        || !list["result"]["tools"].as_array().is_some_and(|tools| {
            tools.iter().any(|t| t["name"] == "design_status")
                && tools.iter().all(|t| t["name"] != "run_module")
        })
    {
        return Err("无法确认 MCP 单阶段授权已回收".into());
    }
    let result = &call["result"];
    let text = result["content"][0]["text"]
        .as_str()
        .ok_or("MCP 缺少执行记录")?;
    if result["isError"] != false {
        return Err(text.chars().take(500).collect());
    }
    serde_json::from_str(text).map_err(|_| "MCP 未返回数据库状态".into())
}
