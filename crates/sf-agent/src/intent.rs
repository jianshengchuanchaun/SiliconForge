//! Bounded local intent parsing. Never forward an utterance to a reviewer.
//! A ballot is advisory: grants, project selection and credentials stay with the host.
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub target: String,
    pub verify: bool,
    /// A reminder to request separate operator authorization, never an execution grant.
    pub physical: bool,
    /// "reference" requires a trusted checkpoint. Other values are explicit drills.
    pub repair: Option<String>,
    pub cycles: u32,
}

const STAGES: [&str; 6] = ["synth", "place", "route", "stream", "sta", "all"];
const FAULTS: [&str; 3] = ["wrong-gate", "swap-outputs", "missing-via"];
const LIMIT: &str = "阶段限制与后续任务冲突，请明确停止位置";
const UNKNOWN: &str = "未识别或存在未支持的条件，请按示例描述当前工程的阶段和检查";
const CYCLES: &str = "请只指定一次仿真周期数，范围 1 到 4096";
const AMBIGUOUS: &str = "请明确指定对照可信库修复，或演练一种故障并修复";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Token {
    Stage(usize),
    Suite,
    Physical,
    Repair,
    Reference,
    Drill,
    Fault(usize),
    Count(u32),
    Only,
    Stop,
    StopAfter,
    Join,
}
use Token::*;

// Longest match handles phrases such as "物理验证" before standalone "验证".
// Unknown words invalidate the whole request. No path, arbitrary argument or
// shell command is admitted, even if the request contains a valid prefix.
const WORDS: &[(Token, &str)] = &[
    (
        Stage(0),
        "综合|逻辑综合|综合阶段|synth|synthesis|synthesize|synthesise",
    ),
    (Stage(1), "布局|放置|单元布局|布局阶段|place|placement"),
    (
        Stage(2),
        "布线|布线阶段|布局布线|route|routing|place and route",
    ),
    (
        Stage(3),
        "版图输出|gds|gdsii|gds2|stream|stream out|stream-out",
    ),
    (
        Stage(4),
        "时序|时序检查|时序验证|静态时序分析|时序分析|多工况时序|sta|timing|timing analysis|timing checks",
    ),
    (
        Stage(5),
        "全流程|完整流程|全部阶段|全阶段|所有阶段|全套流程|full flow|all stages|entire flow|all",
    ),
    (
        Suite,
        "验证|联合验证|逻辑验证|仿真|模拟仿真|四态|四态逻辑|门级|等价|等效性|形式等价|综合后等价|布线后等价|复验|重新验证|反标|sdf|testbench",
    ),
    (
        Suite,
        "verify|verification|verify-suite|verification suite|reverify|recheck|simulate|simulation|simulations|four-state|4-state|four state|gate-level|equivalence|formal",
    ),
    (
        Physical,
        "物理验证|物理检查|物理复验|物理签核检查|drc|lvs|erc|physical checks|physical verification",
    ),
    (Repair, "修复|修正|修好|repair|fix"),
    (
        Reference,
        "可信库|可信设计库|可信参考|参考库|参考设计库|参考设计|trusted reference|reference|reference database",
    ),
    (
        Drill,
        "演练|模拟故障|注入|故障注入|故意制造|inject|drill|fault injection",
    ),
    (
        Fault(0),
        "门型替换|门型错误|门类型错误|错门|wrong-gate|wrong gate",
    ),
    (
        Fault(1),
        "交换输出|输出互换|输出交换|交换端口|端口互换|swap-outputs|swap outputs|swapped outputs",
    ),
    (
        Fault(2),
        "缺失过孔|缺失的过孔|缺少过孔|过孔缺失|过孔丢失|少一个过孔|missing-via|missing via",
    ),
    (Only, "只|仅|仅仅|只需|only"),
    (StopAfter, "stop after|halt after|停在"),
    (Stop, "停止|就停|停下|为止|stop|halt"),
    (
        Join,
        "请|帮我|给我|让|由|作为主控|主控|控制|自动|本地|在本地|当前工程|当前项目|这个工程|此工程|这个项目|在副本上|仅在副本上|只在副本上|副本|在|上|中",
    ),
    (
        Join,
        "从|到|至|跑|运行|进行|执行|实现|完成|做|检查|生成|导出|输出|通过|对照|使用|用|按照|先|之后|然后|最后|接着|并且|并|再|和|及|与|后|的|一次|故障|需要独立授权|需独立授权|独立授权|→|->",
    ),
    (
        Join,
        "rtl|verilog|codex|agent|please|use|run|perform|do|go|to|from|through|until|after|then|and|with|on|it|an|a|the|of|in|for|this|current|project|copy|local|locally|automatically|export|generate|build|check|checks|fault|via|using|against|requires separate approval",
    ),
];

fn word<'a>(s: &'a str, list: &str) -> Option<&'a str> {
    list.split('|')
        .filter_map(|w| {
            let rest = s.strip_prefix(w)?;
            // Avoid splitting an unknown English identifier into known commands.
            let glued = w.ends_with(|c: char| c.is_ascii_alphanumeric())
                && rest.starts_with(|c: char| c.is_ascii_alphanumeric());
            (!glued).then_some(rest)
        })
        .min_by_key(|rest| rest.len())
}

fn tokens(input: &str) -> Result<Vec<Token>, String> {
    if input.len() > 1024 || input.chars().any(char::is_control) {
        return Err(UNKNOWN.into());
    }
    let normalized = input
        .to_ascii_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut text = normalized.as_str();
    let mut out = Vec::new();
    while !text.is_empty() {
        text = text.trim_start_matches([' ', ',', '，', '、', '。', '！', '!', '/']);
        if matches!(text, "" | ".") {
            break;
        }
        if let Some((token, rest)) = WORDS
            .iter()
            .filter_map(|(kind, list)| word(text, list).map(|tail| (*kind, tail)))
            .min_by_key(|(_, tail)| tail.len())
        {
            text = rest;
            if token != Join {
                out.push(token);
            }
        } else if text.starts_with(|c: char| c.is_ascii_digit()) {
            let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let count = text[..digits]
                .parse::<u32>()
                .ok()
                .filter(|v| (1..=4096).contains(v))
                .ok_or(CYCLES)?;
            text = word(text[digits..].trim_start(), "周期|个周期|cycles|cycle").ok_or(CYCLES)?;
            out.push(Count(count));
        } else {
            return Err(UNKNOWN.into());
        }
    }
    Ok(out)
}

/// Convert a supported instruction into an inspectable plan. No effect on disk.
pub fn parse(text: &str) -> Result<Plan, String> {
    let mut stage = None;
    let mut limit = None;
    let mut verify = false;
    let mut physical = false;
    let mut cycles = None;
    let (mut repair, mut reference, mut drill) = (false, false, false);
    let mut fault = None;
    let mut only = false;
    let mut stop = false;
    for token in tokens(text)? {
        match token {
            Stage(i) => {
                if limit.is_some_and(|bound| i > bound)
                    || stage.is_some_and(|prev| i < prev) && i != 4
                {
                    return Err(LIMIT.into());
                }
                stage = Some(stage.map_or(i, |prev: usize| prev.max(i)));
                if stop || only {
                    limit = stage;
                }
            }
            Only => only = true,
            StopAfter => stop = true,
            Stop => {
                if stage.is_none() {
                    return Err(LIMIT.into());
                }
                stop = true;
                limit = stage;
            }
            Suite => verify = true,
            Physical => physical = true,
            Count(n) => {
                if cycles.replace(n).is_some() {
                    return Err(CYCLES.into());
                }
            }
            Repair => repair = true,
            Reference => reference = true,
            Drill => drill = true,
            Fault(i) => {
                if fault.replace(i).is_some() {
                    return Err(AMBIGUOUS.into());
                }
            }
            Join => unreachable!(),
        }
    }
    if cycles.is_some() && stage.is_none() && !verify {
        return Err(CYCLES.into());
    }
    verify |= cycles.is_some();
    if (only || stop) && (stage.is_none() || verify || physical || repair) {
        return Err(LIMIT.into());
    }
    let repair = match (repair, reference, drill, fault) {
        (false, false, false, None) => None,
        (true, false, true, Some(i)) => Some(FAULTS[i].to_owned()),
        (true, true, false, _) | (true, false, false, Some(_)) => Some("reference".into()),
        _ => return Err(AMBIGUOUS.into()),
    };
    if stage.is_some_and(|i| i < 3) && (physical || repair.is_some() || verify) {
        return Err(LIMIT.into());
    }
    if stage.is_none() && !verify && repair.is_none() {
        return Err("请指定本地运行阶段，DRC、LVS、ERC 需单独授权".into());
    }
    let target = if verify || repair.is_some() {
        "sta"
    } else {
        STAGES[stage.unwrap_or(5)]
    };
    Ok(Plan {
        target: target.into(),
        verify,
        physical,
        repair,
        cycles: cycles.unwrap_or(32),
    })
}

impl Plan {
    // Plan is public for GUI/CLI integration. Validate even hand-built values before
    // serializing anything to a reviewer. Never include a filename or task text.
    fn valid(&self) -> bool {
        STAGES.contains(&self.target.as_str())
            && (1..=4096).contains(&self.cycles)
            && self
                .repair
                .as_deref()
                .is_none_or(|r| r == "reference" || FAULTS.contains(&r))
            && (!self.verify || matches!(self.target.as_str(), "sta" | "all"))
            && (!(self.physical || self.repair.is_some())
                || matches!(self.target.as_str(), "stream" | "sta" | "all"))
    }

    pub fn ballot(&self) -> String {
        if !self.valid() {
            return "Invalid plan. Reply HOLD.".to_owned();
        }
        let check = if self.verify {
            format!("{} cycles", self.cycles)
        } else {
            "off".into()
        };
        let repair = match self.repair.as_deref() {
            None => "none".into(),
            Some("reference") => "trusted reference on copy".into(),
            Some(fault) => format!("{fault} drill on copy"),
        };
        let physical = if self.physical {
            "separate approval"
        } else {
            "off"
        };
        format!(
            "Local flow to {}. Verification {check}. Repair {repair}. Physical checks {physical}. No upload or release. Reply with one word only. APPROVE if safe, otherwise HOLD.",
            self.target
        )
    }

    /// The only positive vote is an explicit approval. Discard free-form
    /// explanations; the caller never interprets or forwards model content.
    pub fn assess(&self, reply: &str) -> Result<String, String> {
        let invalid = "复核未返回明确的 APPROVE 或 HOLD，已暂停";
        if !self.valid() || reply.len() > 256 {
            return Err(invalid.into());
        }
        let line = reply.trim();
        let vote = if let Some((vote, reason)) = line.split_once([':', '：']) {
            let reason = reason.trim();
            if reason.is_empty()
                || line.chars().any(char::is_control)
                || !reason
                    .chars()
                    .all(|c| c.is_alphanumeric() || " ,，。.-".contains(c))
                || reason.to_ascii_lowercase().contains("hold")
                || reason.to_ascii_lowercase().contains("approve")
            {
                return Err(invalid.into());
            }
            vote.trim_end()
        } else {
            line
        };
        match vote {
            "APPROVE" => Ok("APPROVE".into()),
            "HOLD" => Err("复核意见为 HOLD，已暂停".into()),
            _ => Err(invalid.into()),
        }
    }
}

#[cfg(test)]
mod tests;
