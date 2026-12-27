//! A follow-up references verified path objects, never a model's description.
use super::*;
use crate::workspaces::TimingSelection;
use sf_agent::{
    dialog::TraceFocus,
    trace::{PathTrace, resolve},
};

impl Studio {
    pub(super) fn start_trace(&mut self, hold: Option<bool>, focus: TraceFocus) -> Answer {
        let path = self
            .chat
            .path
            .as_ref()
            .ok_or("这次对话还没有可定位的路径。请先说「查看填充后最差的 Hold 关键路径」。")?;
        if hold.is_some_and(|v| v != path.hold) {
            return Err("指定类型与上次路径不一致，请先查询对应的 Hold 或 Setup 关键路径。".into());
        }
        if self.app.dirty || self.workspace.has_drafts() {
            return Err("有未保存的修改，请先另存副本。".into());
        }
        if !self
            .chat
            .owner
            .matches(self.active.as_ref(), self.detached_input())
            || self.scope() == "timing"
                && self.workspace.chat_selected_path().as_ref() != Some(path)
        {
            return Err("当前选择已变更，请重新查询关键路径。".into());
        }
        if focus == TraceFocus::Nodes {
            self.chat.node_page = Some(0);
            let check = if path.hold { "Hold" } else { "Setup" };
            return Ok(format!(
                "{check} · {} · 共 {} 个节点\n从 1 开始按 STA 顺序排列，含时钟节点。点击任一行，查看引脚与关联网络。",
                path.condition,
                path.nodes.len()
            ));
        }
        if let TraceFocus::Node(n) = focus {
            node_index(n, path.nodes.len())?;
        }
        let active = self.active.as_ref().ok_or("请打开已关联版图的工程。")?;
        let db = active.db.clone().ok_or("当前工程未关联设计库。")?;
        if active.snapshot_head.as_ref() != Some(&path.head)
            || active.gds_sha256.as_ref() != Some(&path.gds_sha256)
            || active.gds.is_none()
        {
            return Err("当前 GDS 或修订与时序阶段不符。请核对工程版本和填充前后选择。".into());
        }
        if self
            .chat
            .trace_worker
            .as_ref()
            .is_some_and(|w| !w.is_finished())
        {
            return Err("上次只读解析仍在退出，请稍后再试。".into());
        }
        let path = path.clone();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("studio-path-trace".into())
            .spawn(move || {
                let result = resolve(
                    &db,
                    &path.head,
                    &path.gds_sha256,
                    path.post,
                    path.hold,
                    Some(&path.corner),
                )
                .map_err(|e| format!("路径与设计库核对失败，请刷新工程。\n{e}"))
                .and_then(|trace| issue(&path, &trace, focus));
                let _ = tx.send(result);
            })
            .map_err(|_| "无法启动只读路径解析。")?;
        self.chat.trace_worker = Some(worker);
        self.chat.pending = Some(Pending::Trace(self.scope(), Instant::now(), rx));
        Ok(String::new())
    }
}

fn node_index(n: usize, len: usize) -> Result<usize, String> {
    n.checked_sub(1).filter(|&i| i < len).ok_or_else(|| {
        format!("节点编号 {n} 超出范围。请指定 1 到 {len} 之间的整数，已保留当前路径。")
    })
}

fn issue(path: &TimingSelection, trace: &PathTrace, focus: TraceFocus) -> Answer {
    if path.head != trace.head
        || path.timing_sha256 != trace.timing_sha256
        || path.gds_sha256 != trace.gds_sha256
        || path.hold != trace.hold
        || path.post != trace.post_fill
        || path.corner != trace.corner
        || path.startpoint != trace.startpoint
        || path.endpoint != trace.endpoint
        || path.wns_ns != trace.wns_ns
        || path.nodes.len() != trace.nodes.len()
        || path
            .nodes
            .iter()
            .zip(&trace.nodes)
            .any(|((id, net), n)| id != &n.id || net != &n.net)
    {
        return Err("路径对象或时序证据已变化，请刷新工程后重新查看关键路径。".into());
    }
    let kind = if path.hold { "Hold" } else { "Setup" };
    let stage = if path.post { "填充后" } else { "填充前" };
    let slack = if path.hold {
        format!("{:.2} ps", path.wns_ns * 1000.)
    } else {
        format!("{:.4} ns", path.wns_ns)
    };
    let (bounds, target, description) = match focus {
        TraceFocus::Nodes => return Err("节点列表不需要版图定位。".into()),
        TraceFocus::Node(n) => {
            let node = &trace.nodes[node_index(n, trace.nodes.len())?];
            let [x, y] = node
                .anchor
                .ok_or("节点没有可核对的引脚坐标，已保留当前视图。")?;
            let bounds = node.boxes.iter().fold([x, y, x, y], |[l, b, r, t], rect| {
                [
                    l.min(rect[0]),
                    b.min(rect[1]),
                    r.max(rect[2]),
                    t.max(rect[3]),
                ]
            });
            let detail = if node.boxes.is_empty() {
                "缺少网络几何，仅定位引脚或端口。".into()
            } else {
                format!("已高亮 {} 个关联图形，含网络分支。", node.boxes.len())
            };
            (
                bounds,
                Some(&node.id),
                format!(
                    "{kind} · 节点 {n} / {} · {}\n{}\n{}\nDBU  ({x}, {y})\n{detail}",
                    trace.nodes.len(),
                    path.condition,
                    node.id,
                    node.net_id()
                ),
            )
        }
        TraceFocus::All => {
            let count = trace.nodes.len();
            let missing = trace.missing.len();
            let mut detail = format!(
                "已高亮 {kind} 路径 · {stage}估算\n{} · {slack}\n{} → {}\n完整映射 {} / {count} 个节点，缺失 {missing}。\n蓝色标出时钟，粉色标出数据。显示关联网络及分支。",
                path.condition,
                path.startpoint,
                path.endpoint,
                count.saturating_sub(missing)
            );
            if missing > 0 {
                detail.push_str("\n缺少引脚位置或走线的节点包括 ");
                detail.push_str(
                    &trace
                        .missing
                        .iter()
                        .take(5)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("、"),
                );
            }
            (trace.bounds, None, detail)
        }
        TraceFocus::Start | TraceFocus::End => {
            let (key, name) = if focus == TraceFocus::Start {
                (&trace.startpoint, "起点")
            } else {
                (&trace.endpoint, "终点")
            };
            let [x, y] = trace
                .nodes
                .iter()
                .find(|node| node.id == *key)
                .and_then(|node| node.anchor)
                .ok_or("没有可核对的引脚坐标，未猜测位置。")?;
            (
                [x, y, x, y],
                Some(key),
                format!(
                    "已定位 {kind} 路径{name} · {}\n{key}\nDBU  ({x}, {y})",
                    path.condition
                ),
            )
        }
    };
    let node = match focus {
        TraceFocus::Node(n) => Some(n),
        _ => None,
    };
    let geometry =
        crate::digital::database::PathOverlay::from_trace(trace, target, node, description)?;
    let raw = serde_json::json!({
        "top": trace.top, "layout_sha256": trace.gds_sha256,
        "label": format!("{kind}  ·  {slack}"),
        "bbox_dbu": bounds, "dbu_per_micron": trace.dbu_per_micron,
        "path_overlay": geometry,
    });
    Ok(raw.to_string())
}
