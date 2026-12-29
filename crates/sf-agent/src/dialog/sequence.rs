//! Read-only, one-confirmation-per-step sequences. The host owns progress.
use super::{Request, parse};

/// Do not split plans, identifiers or loosely joined text into partial actions.
pub fn steps(text: &str) -> Result<Option<Vec<String>>, &'static str> {
    if text.chars().count() > 512 {
        return Err("请拆分问题，每次最多 512 个字符。");
    }
    if super::ambiguous_search(text) {
        return Err("搜索词后还有另一条指令。请分行输入，未执行任何操作。");
    }
    let mut normalized = String::with_capacity(text.len());
    for (i, part) in text.split([',', '，']).enumerate() {
        if i == 0 {
            normalized.push_str(part);
        } else if let Some(rest) = ["然后", "接着", "再"]
            .iter()
            .find_map(|prefix| part.trim_start_matches([' ', '　']).strip_prefix(prefix))
        {
            normalized.push(';');
            normalized.push_str(rest);
        } else {
            // A comma without a connector is not a command boundary.
            normalized.push(',');
            normalized.push_str(part);
        }
    }
    let normalized = normalized.replace("然后", ";").replace("接着", ";");
    if !normalized.contains([';', '；', '\n']) {
        return Ok(None);
    }
    // A flow plan is handled by the dedicated approval UI, never by this queue.
    if matches!(super::single(text), Some(Request::Plan)) {
        return Ok(None);
    }
    let mut steps = Vec::new();
    for part in normalized.split([';', '；', '\n']) {
        let part = part.trim();
        let part = if steps.is_empty() {
            part.strip_prefix("先").unwrap_or(part)
        } else {
            part.strip_prefix("再").unwrap_or(part)
        }
        .trim();
        if steps.len() == 6 || part.is_empty() {
            return Err("请给出 2 到 6 个完整步骤，每行一条。未执行任何操作。");
        }
        match parse(part) {
            Some(
                Request::ProjectInfo
                | Request::Summary
                | Request::Status
                | Request::History
                | Request::VerifyInfo
                | Request::LayoutInfo
                | Request::Check
                | Request::Line(_)
                | Request::Timing { .. }
                | Request::WorstTiming { .. }
                | Request::TracePath { .. }
                | Request::CompareTiming { .. }
                | Request::Critical
                | Request::Finding { .. }
                | Request::Fit
                | Request::ShowAll
                | Request::Zoom(_)
                | Request::Grid(_)
                | Request::Solo(_, _)
                | Request::Find(_)
                | Request::Open(
                    "rtl" | "timing" | "verify" | "layout" | "synthesis" | "floorplan"
                    | "placement" | "routing" | "cts" | "db",
                ),
            ) => {}
            Some(Request::Plan) => return Err("流程计划请单独预览。未执行任何操作。"),
            _ => return Err("步骤中含未识别或非查看操作，请拆开输入。未执行任何操作。"),
        }
        steps.push(part.to_owned());
    }
    Ok(Some(steps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_complete_inspection_requests_only() {
        let expected = vec!["检查 RTL 语法", "查看验证摘要", "打开版图"];
        for text in [
            "先检查 RTL 语法，然后查看验证摘要，再打开版图",
            "检查 RTL 语法\r\n查看验证摘要\n打开版图",
            "检查 RTL 语法；查看验证摘要;打开版图",
        ] {
            assert_eq!(steps(text).unwrap().unwrap(), expected);
        }
        assert_eq!(steps("从 RTL 到 GDS").unwrap(), None);
        assert_eq!(steps("查找 U_TOP/clk").unwrap(), None);
    }

    #[test]
    fn invalid_or_mixed_sequences_never_return_partial_work() {
        for text in [
            "打开版图；删除文件",
            "查看任务状态；暂停任务",
            "先检查语法，然后候选数设为 3",
            "打开版图；；放大版图",
            "打开版图；移动工具",
            "查看工程概况；从 RTL 到 GDS",
            "不要打开版图；放大版图",
            "适配窗口；适配窗口；适配窗口；适配窗口；适配窗口；适配窗口；适配窗口",
        ] {
            assert!(steps(text).is_err(), "{text}");
        }
    }
}

#[cfg(test)]
mod language_edges {
    use super::*;

    #[test]
    fn spaced_and_mixed_separators_preserve_steps() {
        for q in [
            "打开版图,接着放大",
            "打开版图， 然后放大",
            "打开版图，　再放大",
            "打开版图,  接着 放大",
            "打开版图 然后 放大",
        ] {
            assert_eq!(
                steps(q),
                Ok(Some(vec!["打开版图".into(), "放大".into()])),
                "{q}"
            );
        }
        for q in [
            "打开版图，，然后放大",
            "打开版图，放大",
            "打开版图；然后放大",
            "打开版图，然后；放大",
            "打开版图，然后\n\n放大",
        ] {
            assert!(!matches!(steps(q), Ok(Some(_))), "{q}");
        }
        assert_eq!(steps("从 RTL 到 GDS，然后验证"), Ok(None));
        assert_eq!(steps("综合，然后布局"), Ok(None));
    }

    #[test]
    fn a_search_must_never_consume_a_second_instruction() {
        for q in [
            "查找 U_TOP/clk再打开版图",
            "查找 U_TOP/clk并暂停任务",
            "查找 U并查找V",
            "查找 CLK 再查看验证摘要",
        ] {
            assert_eq!(parse(q), None, "{q}");
            assert!(steps(q).is_err(), "{q}");
        }
        for id in ["并联网络", "再生电路", "CLK_并联", "输入再生节点"] {
            let q = format!("查找 {id}");
            assert_eq!(parse(&q), Some(Request::Find(id.to_owned())));
            assert_eq!(steps(&q), Ok(None));
        }
    }

    #[test]
    fn grid_status_questions_do_not_toggle_the_canvas() {
        for q in [
            "看看网格",
            "看一下网格",
            "请问隐藏网格？",
            "切换网格？",
            "grid off?",
            "toggle grid?",
        ] {
            assert_eq!(parse(q), Some(Request::LayoutInfo), "{q}");
        }
        assert_eq!(parse("关闭网格"), Some(Request::Grid(Some(false))));
        assert_eq!(parse("切换网格"), Some(Request::Grid(None)));
    }

    #[test]
    fn semantic_boundary_questions_never_change_the_view_or_tool() {
        for q in [
            "请问只显示图层 2/0？",
            "请问移动工具",
            "zoom in?",
            "fit layout?",
            "显示所有图层？",
            "返回父单元？",
            "定位到版图？",
            "跳到第 7 行？",
            "go to line 13?",
        ] {
            assert_eq!(parse(q), None, "{q}");
            assert!(steps(&format!("打开版图；{q}")).is_err(), "{q}");
        }
        assert_eq!(parse("移动工具"), Some(Request::Tool("move")));
        assert_eq!(parse("solo layer 2/0"), Some(Request::Solo(2, 0)));
        assert_eq!(parse("zoom in"), Some(Request::Zoom(true)));
        assert_eq!(parse("请跳到第 7 行"), Some(Request::Line(7)));
    }

    #[test]
    fn semantic_boundary_grid_inquiries_keep_both_grid_states() {
        for q in [
            "查看打开网格",
            "请问查看打开网格？",
            "show me toggle grid",
            "show me grid off",
            "show grid on?",
        ] {
            assert_eq!(parse(q), Some(Request::LayoutInfo), "{q}");
        }
        assert_eq!(parse("show grid"), Some(Request::Grid(Some(true))));
        assert_eq!(parse("hide grid"), Some(Request::Grid(Some(false))));
        assert!(matches!(
            parse("请问 Hold 裕量是多少？"),
            Some(Request::Timing {
                hold: Some(true),
                ..
            })
        ));
    }

    #[test]
    fn semantic_boundary_conditional_search_needs_clarification() {
        for q in [
            "查找 U_TOP/clk如果通过就打开版图",
            "查找 U_TOP/clk若失败则暂停任务",
            "find CLK 如果通过就打开版图",
            "先查找 U_TOP/clk再打开版图",
            "先 查找 U_TOP/clk 并暂停任务",
            "先搜索实例U_CORE若通过就打开验证管理器",
            "查找 U_CORE再放大？",
        ] {
            assert_eq!(parse(q), None, "{q}");
            assert!(steps(q).is_err(), "{q}");
        }
        for id in [
            "如果模块",
            "net:IF_STAGE",
            "CLK_若有所思",
            "U_TOP/clk再生",
            "若通过则门控",
        ] {
            let q = format!("查找 {id}");
            assert_eq!(parse(&q), Some(Request::Find(id.into())), "{q}");
            assert_eq!(steps(&q), Ok(None));
        }
        assert_eq!(
            steps("先查找 U_TOP/clk，然后打开版图"),
            Ok(Some(vec!["查找 U_TOP/clk".into(), "打开版图".into()]))
        );
    }
}
