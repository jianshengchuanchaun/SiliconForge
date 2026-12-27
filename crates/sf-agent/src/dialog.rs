//! Typed, bounded, in-session commands. A flow intent is a preview, never a grant.
mod sequence;
pub use sequence::steps;

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    Help,
    ProjectInfo,
    VerifyInfo,
    LayoutInfo,
    Summary,
    History,
    Status,
    Pause,
    Plan,
    Open(&'static str),
    Tab(usize),
    Check,
    Line(usize),
    Find(String),
    Timing {
        hold: Option<bool>,
        post: Option<bool>,
        temp: Option<i64>,
    },
    WorstTiming {
        hold: bool,
        post: Option<bool>,
    },
    TracePath {
        hold: Option<bool>,
        focus: TraceFocus,
    },
    HoldEcoPreview,
    PortfolioPreview,
    EcoReport,
    LayoutDiff(char),
    CompareTiming {
        hold: Option<bool>,
        temp: Option<i64>,
    },
    Critical,
    Finding {
        layout: bool,
    },
    Fit,
    Zoom(bool),
    Grid(Option<bool>),
    Solo(u16, u16),
    ShowAll,
    Tool(&'static str),
    Back,
    Budget(usize),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceFocus {
    All,
    Start,
    End,
    Nodes,
    /// One-based ordinal in STA order, including launch-clock nodes.
    Node(usize),
}
const DESTINATIONS: &[(&str, &str)] = &[
    ("home", "首页|工作台|home"),
    ("agent", "agent中心|智能体中心|agent|agent center"),
    (
        "rtl",
        "rtl|代码编辑器|rtl编辑|rtl编辑器|源代码|源码|verilog|rtl editor",
    ),
    ("synthesis", "综合|逻辑综合|synthesis|logic synthesis"),
    ("floorplan", "布图规划|平面规划|floorplan|floorplanning"),
    (
        "placement",
        "布局|单元布局|标准单元布局|placement|cell placement",
    ),
    (
        "cts",
        "时钟树|时钟树综合|cts|clock tree|clock tree synthesis",
    ),
    ("routing", "布线|信号布线|routing"),
    (
        "layout",
        "版图|gds|版图编辑|版图编辑器|layout|layout editor",
    ),
    (
        "timing",
        "sta|时序|时序分析|静态时序分析|多工况sta|timing|timing analysis|static timing analysis",
    ),
    (
        "verify",
        "验证|验证管理器|验证报告|验证结果|verify|verification|verification manager",
    ),
    ("closure", "自动修复|时序收敛|自动修复与收敛|closure"),
    ("flow", "运行流程|流程|flow"),
    ("pdk", "pdk|工艺库|工艺库管理"),
    ("db", "设计库|数据库|设计数据库|db|design database|database"),
    ("row", "单元行|标准单元行|cell row"),
    ("review", "人工复核|review|manual review"),
    ("netlist", "网表|网表实现|netlist"),
    ("assistant", "ai讨论|多模型讨论|ai discussion"),
    ("rtl-flow", "rtl验证流程|rtl流程|rtl flow"),
];
fn any(s: &str, choices: &str) -> bool {
    choices.split('|').any(|v| v == s)
}
fn strip<'a>(s: &'a str, prefixes: &str) -> Option<&'a str> {
    prefixes
        .split('|')
        .find_map(|p| s.strip_prefix(p))
        .map(str::trim_start)
}

// Space may separate a number from its unit, but never join two digits,
// a detached sign or fragments of an English word into a new command.
fn command_words(s: &str) -> String {
    let boundary = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.');
    let mut out = String::with_capacity(s.len());
    for word in s.split_whitespace() {
        if out.ends_with(boundary) && word.starts_with(boundary) {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn unsigned<T: std::str::FromStr>(s: &str) -> Option<T> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

// Keep the original compact Chinese forms, but do not treat a noun
// inside an identifier such as "net:CLK" as a selector.
fn search_term(s: &str) -> Option<&str> {
    if let Some(q) = strip(s, "定位模块|定位实例|定位网络|定位规则") {
        return Some(q);
    }
    let q = strip(
        s,
        "搜索一下|查找一下|筛选一下|搜索|查找|筛选|find |search for |search |filter by |filter ",
    )?;
    let attached = !s[..s.len() - q.len()].ends_with(char::is_whitespace);
    if attached {
        return Some(strip(q, "模块|单元|网络|实例|端点|时钟分支|规则|对象").unwrap_or(q));
    }
    if let Some((kind, arg)) = q.split_once(char::is_whitespace)
        && any(
            kind,
            "模块|单元|网络|实例|端点|时钟分支|规则|对象|module|cell|net|instance|endpoint|rule|object",
        )
    {
        return Some(arg.trim_start());
    }
    Some(q)
}

fn temperature(s: &str) -> Option<(i64, &str)> {
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    let rest = digits.trim_start_matches(|c: char| c.is_ascii_digit());
    let value: i64 = s[..s.len() - rest.len()].parse().ok()?;
    // The report lookup compares against nominal_c as f64. Distinct integer
    // temperatures must not be rounded to the same corner.
    if value.unsigned_abs() >= 1 << f64::MANTISSA_DIGITS {
        return None;
    }
    Some((value, strip(rest.trim_start(), "°c|℃|摄氏度|度|c")?))
}

fn timing(s: &str) -> Option<Request> {
    let comparison = strip(s, "对比一下|比较一下|对比|比较|对照|compare");
    let mut tail = comparison.unwrap_or(s);
    let mut pair = false;
    let mut subject = false;
    let mut path = false;
    let mut hold = None;
    let mut post = None;
    let mut temp = None;
    while !tail.is_empty() {
        if let Some(t) = strip(
            tail,
            concat!(
                "金属填充前后|填充前后|填充前和填充后|填充前与填充后|填充前对比填充后|填充前、填充后|",
                "pre-fill and post-fill|pre-fill vs post-fill|pre-fill vs. post-fill|",
                "pre- and post-fill|pre/post-fill|pre and post fill|before and after metal fill|before and after fill",
            ),
        ) {
            if pair || post.is_some() {
                return None;
            }
            pair = true;
            tail = t;
        } else if let Some(t) = strip(tail, "保持时间|保持|hold|建立时间|建立|setup") {
            if hold.is_some() {
                return None;
            }
            hold = Some(tail.starts_with("hold") || tail.starts_with("保持"));
            tail = t;
        } else if let Some(t) = strip(tail, "填充后|填充前|post-fill|pre-fill|postfill|prefill")
        {
            if pair || post.is_some() {
                return None;
            }
            post = Some(tail.starts_with("填充后") || tail.starts_with("post"));
            tail = t;
        } else if let Some(t) = strip(tail, "关键路径|最差路径|路径|critical path|criticalpath")
        {
            path = true;
            tail = t;
        } else if let Some(t) = strip(
            tail,
            "静态时序分析|时序分析|时序摘要|时序|裕量|余量|sta|wns|timing summary|timing|slack",
        ) {
            subject = true;
            tail = t;
        } else if let Some(t) = strip(tail, "分析|最差|最紧张|的|下|在|worst ") {
            if t.is_empty() {
                return None;
            }
            tail = t;
        } else if any(tail, "是多少|多少|如何|怎么样")
            || pair
                && any(
                    tail,
                    "对比|比较|差异|差多少|相差多少|变化|有何变化|有什么变化|有什么区别|有什么差异|有何差异",
                )
        {
            break;
        } else {
            if temp.is_some() {
                return None;
            }
            let value = strip(tail, "温度为|温度|工况|at ").unwrap_or(tail);
            let (degrees, rest) = temperature(value)?;
            temp = Some(degrees);
            tail = strip(rest, "工况|温度").unwrap_or(rest);
        }
    }
    if pair || comparison.is_some() {
        return (pair && !path && (subject || hold.is_some()))
            .then_some(Request::CompareTiming { hold, temp });
    }
    if let Some(hold) = hold
        && temp.is_none()
        && (s.contains("最差") || s.contains("最紧张") || s.contains("worst "))
    {
        return Some(Request::WorstTiming { hold, post });
    }
    (hold.is_some() || post.is_some() || temp.is_some()).then_some(Request::Timing {
        hold,
        post,
        temp,
    })
}

// Only complete, explicit references. A partial match risks dropping a
// negation, a different path qualifier or another requested operation.
fn trace_path(s: &str) -> Option<Request> {
    use TraceFocus::*;
    let request = |hold, focus| Some(Request::TracePath { hold, focus });
    if let Some(ordinal) = strip(s, "定位第|高亮第|定位路径第|定位这条路径的第|查看第")
        .and_then(|v| v.strip_suffix("个节点").or_else(|| v.strip_suffix("节点")))
        .or_else(|| strip(s, "定位节点|高亮节点|locate node |highlight node "))
    {
        return request(None, Node(unsigned(ordinal)?));
    }
    match s {
        "查看这条路径的节点"
        | "查看刚才这条路径的节点"
        | "查看路径节点"
        | "列出路径节点"
        | "节点列表"
        | "show path nodes"
        | "list path nodes" => {
            return request(None, Nodes);
        }
        "恢复整条高亮"
        | "恢复整条路径高亮"
        | "高亮整条路径"
        | "恢复整条路径"
        | "重新高亮整条路径"
        | "highlight full path" => return request(None, All),
        "定位路径起点" | "高亮路径起点" | "定位这条路径的起点" | "locate path start" =>
        {
            return request(None, Start);
        }
        "定位路径终点" | "高亮路径终点" | "定位这条路径的终点" | "locate path end" =>
        {
            return request(None, End);
        }
        "highlight this path" | "highlight the last path in layout" => return request(None, All),
        "highlight this hold path" => return request(Some(true), All),
        "highlight this setup path" => return request(Some(false), All),
        _ => {}
    }
    let clause = if let Some(rest) = strip(s, "在版图上高亮|在版图中高亮|版图高亮|高亮")
    {
        rest
    } else {
        let rest = strip(s, "把|将").unwrap_or(s);
        rest.strip_suffix("在版图上高亮")
            .or_else(|| rest.strip_suffix("在版图中高亮"))
            .or_else(|| rest.strip_suffix("高亮到版图"))?
    };
    let path = strip(
        clause,
        "刚才这条|刚才那条|刚才的|刚才|上一条|这条|那条|上条|该|它",
    )
    .or_else(|| (clause == "路径" || clause == "关键路径").then_some(clause))?;
    if path.is_empty() && clause == "它" {
        return request(None, All);
    }
    let (mode, suffix) = if let Some(rest) = strip(path, "hold|保持时间|保持") {
        (Some(true), rest)
    } else if let Some(rest) = strip(path, "setup|建立时间|建立") {
        (Some(false), rest)
    } else {
        (None, path)
    };
    any(suffix, "路径|关键路径").then_some(Request::TracePath {
        hold: mode,
        focus: All,
    })
}

// An unpunctuated connector can be part of a case-sensitive object name.
// Only reject it when both sides are complete commands. Use the single-command
// grammar here, so input with many connectors never recurses.
fn ambiguous_search(text: &str) -> bool {
    let text = text.trim_start();
    let text = text.strip_prefix('先').unwrap_or(text).trim_start();
    text.match_indices(['并', '再', '若', '如'])
        .any(|(i, marker)| {
            let (left, tail) = text.split_at(i);
            let action = match marker {
                "并" | "再" => &tail[marker.len()..],
                _ => {
                    // e.g. "查找 CLK 若存在则打开版图". A conditional suffix
                    // is neither a literal search term nor a confirmed step.
                    let Some(condition) = strip(tail, "如果|若") else {
                        return false;
                    };
                    let Some((_, action)) = condition.split_once(['就', '则']) else {
                        return false;
                    };
                    action
                }
            };
            let action = action.trim_end().trim_end_matches(['?', '？']);
            matches!(single(left), Some(Request::Find(_))) && single(action).is_some()
        })
}

pub fn parse(text: &str) -> Option<Request> {
    if text.chars().count() > 512 || ambiguous_search(text) {
        return None;
    }
    single(text)
}

// Scope numeric requests to the implemented portfolio. Never round a new
// threshold into a default or interpret additional actions as authorization.
fn portfolio_goals(s: &str) -> bool {
    let mut seen = 0;
    for part in s.split(['，', ',', '、', '；', ';']) {
        let v = strip(part, "把|将").unwrap_or(part);
        let goal = if let Some(q) = strip(v, "hold裕量|hold|保持裕量|保持时间") {
            if !any(
                q,
                "提高到100ps以上|提高至100ps以上|至少100ps|不低于100ps|>=100ps|≥100ps|达到100ps",
            ) {
                return false;
            }
            1
        } else if let Some(q) = strip(v, "setup裕量|setup|建立裕量|建立时间") {
            if !any(q, "不低于1.8ns|至少1.8ns|>=1.8ns|≥1.8ns|≥1.80ns|>=1.80ns") {
                return false;
            }
            2
        } else if let Some(q) = strip(v, "版图面积增长|面积增长|面积增幅") {
            if !any(q, "控制在1%以内|不超过1%|≤1%|<=1%|在1%以内") {
                return false;
            }
            4
        } else {
            return false;
        };
        if seen & goal != 0 {
            return false;
        }
        seen |= goal;
    }
    seen == 7
}

fn single(text: &str) -> Option<Request> {
    use Request::*;
    let raw = text
        .trim()
        .trim_end_matches(['。', '？', '?', '！', '!'])
        .trim_end();
    if raw.is_empty() || text.chars().count() > 512 || text.chars().any(char::is_control) {
        return None;
    }
    let normalized = raw.to_ascii_lowercase();
    // Keep status queries available without changing the canvas or a task.
    let question = normalized.starts_with("请问") || text.contains(['?', '？']);
    let polite = strip(
        &normalized,
        "请帮我|麻烦帮我|请问|帮我|给我|请|麻烦|please ",
    )
    .unwrap_or(&normalized);
    let compact = command_words(polite.trim_end_matches('.'));
    let s = compact.as_str();
    let eco = s
        .replace("100 ps", "100ps")
        .replace("1.8 ns", "1.8ns")
        .replace("1.80 ns", "1.80ns");
    if portfolio_goals(&eco)
        || any(
            &eco,
            "生成三个hold方案|生成三个100ps的hold优化方案|生成三个100ps的holdeco方案|生成三个100ps方案|生成三个100ps优化方案|生成三个100ps的hold eco方案|预览多策略eco|多策略eco|生成三个多策略eco方案|preview eco portfolio|预览100ps方案",
        )
    {
        return (!question).then_some(PortfolioPreview);
    }
    if any(
        &eco,
        "查看eco排名|推荐三个最好的方案|比较三个方案|查看方案排名|查看mcmm结果|查看eco结果|查看mcmm时序|查看三方案结果|show eco ranking",
    ) {
        return Some(EcoReport);
    }
    for key in ['a', 'b', 'c'] {
        if [
            format!("对比方案{key}的版图"),
            format!("查看方案{key}的版图差异"),
            format!("查看方案{key}版图差异"),
            format!("显示方案{key}的版图差异"),
            format!("显示方案{key}版图差异"),
            format!("查看{key}的版图差异"),
            format!("版图差异{key}"),
            format!("show layout diff {key}"),
        ]
        .contains(&eco)
        {
            return (!question).then_some(LayoutDiff(key));
        }
    }
    if let Some(req) = trace_path(s) {
        return (!question).then_some(req);
    }
    if any(
        s,
        "生成三个hold eco方案|生成三个holdeco方案|生成三个80ps的hold优化方案|生成三个80 ps的hold优化方案|生成三个hold优化方案|生成3个hold eco方案|preview three hold eco plans",
    ) {
        return (!question).then_some(HoldEcoPreview);
    }
    if let Some(req) = strip(s, "找到|找出|找一下|find the ")
        .and_then(timing)
        .filter(|r| matches!(r, WorstTiming { .. }))
    {
        return Some(req);
    }
    // Match only the prefix on the lowercased input. Never compact, case-fold
    // or drop a trailing '.' from the actual design identifier.
    if let Some(q) = search_term(polite) {
        let arg = raw[raw.len() - q.len()..].trim();
        return (!arg.trim_matches('.').is_empty()
            && arg.len() <= 192
            && arg.chars().count() <= 180
            && !["然后", "接着", "并且", "并删除", "并运行", "并执行"]
                .iter()
                .any(|w| arg.contains(w))
            && arg
                .chars()
                .all(|c| c.is_alphanumeric() || "_$[]:./-*".contains(c)))
        .then(|| Find(arg.into()));
    }
    let rest = strip(
        s,
        "切换到|切换为|切到|换成|打开|转到|跳转到|进入|显示|查看一下|查看|查询|看看|看一下|带我去|go to|goto|open|show me|show|switch to|switchto",
    ).unwrap_or(s);
    if let Some((code, _)) = DESTINATIONS.iter().find(|(_, words)| any(rest, words)) {
        return (!question).then_some(Open(code));
    }
    let line = strip(
        s,
        "跳转到|跳到|跳至|定位到|定位|转到|去|go to|goto|jump to|jumpto",
    )
    .unwrap_or(s);
    let line = strip(line, "rtl|源码|代码").unwrap_or(line);
    if let Some(n) = strip(line, "line").or_else(|| {
        let n = line.strip_suffix('行')?;
        n.strip_prefix('第')
            .or_else(|| n.starts_with(|c: char| c.is_ascii_digit()).then_some(n))
    }) {
        return unsigned(n).filter(|n| !question && *n > 0).map(Line);
    }
    if let Some(v) = strip(
        s,
        "只显示图层|仅显示图层|独显图层|只显示层|仅显示层|独显|solo layer|sololayer|solo",
    ) {
        let (a, b) = v.split_once('/')?;
        return (!question).then_some(Solo(unsigned(a)?, unsigned(b)?));
    }
    if any(
        s,
        "暂停运行|暂停任务|暂停当前任务|暂停当前运行|pause|pause task|pause current task",
    ) {
        return (!question).then_some(Pause);
    }
    if let Some(v) = strip(
        s,
        "候选数设置为|候选数设为|将候选数设置为|将候选数设为|把候选数设为|设置候选数为|设置候选数|最多候选数|set candidate limit to ",
    ) {
        return unsigned(v)
            .filter(|n| !question && (1..=8).contains(n))
            .map(Budget);
    }
    let action = match rest {
        "帮助" | "你能做什么" | "有哪些操作" | "help" => Help,
        "摘要" | "概况" | "当前状态" | "当前视图" | "当前模块" | "当前模块摘要" | "当前页面"
        | "当前工具" | "当前页面摘要" | "当前视图摘要" | "summary" | "current view"
        | "current module" => Summary,
        "当前工程" | "当前项目" | "工程概况" | "项目概况" | "工程摘要" | "项目摘要"
        | "当前工程概况" | "当前项目概况" | "project summary" | "project info" => {
            ProjectInfo
        }
        "验证摘要"
        | "验证状态"
        | "检查结果"
        | "验证结论"
        | "物理验证结果"
        | "verification summary"
        | "verification status" => VerifyInfo,
        "网格" | "grid" | "关闭网格" | "隐藏网格" | "切换网格" | "开启网格" | "打开网格"
        | "gridon" | "grid on" | "gridoff" | "grid off" | "hide grid" | "toggle grid"
            if question || strip(s, "查看|查询|看看|看一下|show me ").is_some() =>
        {
            LayoutInfo
        }
        "当前版图有多少图层"
        | "当前版图有多少个图层"
        | "版图有多少图层"
        | "有多少个图层"
        | "图层数量"
        | "网格状态"
        | "当前网格状态"
        | "grid status"
        | "版图摘要"
        | "当前版图信息"
        | "layout info"
        | "layout summary"
        | "layer count" => LayoutInfo,
        "工程运行记录" | "最近一次运行" | "上次运行" | "历史运行记录" | "运行历史" | "history"
        | "run history" | "last run" => History,
        "运行状态" | "任务状态" | "当前任务" | "当前任务状态" | "任务进度" | "运行进度"
        | "status" | "task status" | "run status" => Status,
        "连接" | "模型连接" | "连接管理" | "模型设置" | "connections" => Tab(0),
        "计划" | "任务编排" | "任务计划" | "plan" => Tab(1),
        "运行记录" | "任务记录" | "runs" => Tab(2),
        "检查rtl语法"
        | "检查当前rtl语法"
        | "检查语法"
        | "检查一下语法"
        | "检查一下rtl语法"
        | "检查当前代码语法"
        | "检查verilog语法"
        | "rtl语法检查"
        | "语法检查"
        | "检查代码"
        | "checksyntax"
        | "check syntax"
        | "check rtl syntax"
        | "check verilog syntax"
        | "lint rtl"
        | "lint"
        | "lintrtl" => Check,
        "定位最近修复记录的rtl" | "定位到源码" | "定位报错到rtl" | "定位rtl" | "定位到rtl" => {
            Finding { layout: false }
        }
        "定位最近修复记录的版图" | "定位到版图" | "定位报错到版图" | "定位版图" => {
            Finding { layout: true }
        }
        "关键路径" | "最差路径" | "当前关键路径" | "criticalpath" | "critical path" | "wns"
        | "时序裕量" => Critical,
        "网格" | "开启网格" | "打开网格" | "gridon" | "grid on" | "grid" => {
            Grid(Some(true))
        }
        "隐藏网格" | "关闭网格" | "gridoff" | "grid off" | "hide grid" => Grid(Some(false)),
        "切换网格" | "toggle grid" => Grid(None),
        "放大" | "放大版图" | "放大一级" | "再放大" | "zoomin" | "zoom in" => {
            Zoom(true)
        }
        "缩小" | "缩小版图" | "缩小一级" | "再缩小" | "zoomout" | "zoom out" => {
            Zoom(false)
        }
        "适配" | "适配窗口" | "版图适配窗口" | "适配版图" | "全图" | "fit" | "fitlayout"
        | "fit layout" | "fit to window" => Fit,
        "所有图层" | "全部图层" | "恢复全部图层" | "恢复所有图层" | "全显" | "alllayers"
        | "all layers" => ShowAll,
        "平移" | "平移工具" | "pan" => Tool("pan"),
        "选择工具" | "选择" | "select" => Tool("select"),
        "测量" | "测量工具" | "标尺" | "ruler" => Tool("ruler"),
        "矩形工具" | "box" => Tool("box"),
        "移动工具" | "move" => Tool("move"),
        "返回上一级" | "返回上层" | "返回父单元" | "up one level" => Back,
        _ => return timing(rest).or_else(|| crate::intent::parse(text).ok().map(|_| Plan)),
    };
    match action {
        Fit | Zoom(_) | ShowAll | Tool(_) | Back | Finding { .. } | Tab(_) if question => None,
        _ => Some(action),
    }
}

/// A model's short answer can request only a single unqualified view. Check
/// the original utterance independently. Unknown words may encode a condition,
/// object name, extra action or negation, so never drop them to obtain a match.
pub fn confirms_model_action(text: &str, request: &Request) -> bool {
    use Request::*;
    if text.chars().count() > 512
        || text.chars().any(char::is_control)
        || text.contains(['?', '？'])
        || text.trim_start().starts_with("请问")
    {
        return false;
    }
    const PATH: &str = "最紧张|最差|最危险|最关键|最紧|最小|关键|路径|裕量|余量|那条|这条|一条|条|时序|时间|路径图|worst|critical|tightest|path|timing|time|slack|wns";
    const PAGE: &str = "页面|界面|窗口|面板|视图|工具|那页|页|page|panel|view|window";
    let (target, qualifiers, verbs) = match request {
        Timing {
            hold: Some(true),
            post: None,
            temp: None,
        } => ("保持时间|保持裕量|保持路径|hold", PATH, ""),
        Timing {
            hold: Some(false),
            post: None,
            temp: None,
        } => ("建立时间|建立裕量|建立路径|setup", PATH, ""),
        Open("verify") => (
            "验证管理器|验证结果|验证报告|验证|verification manager|verification|verify",
            PAGE,
            "",
        ),
        Open("layout") => ("版图编辑器|版图|layout editor|layout|gds", PAGE, ""),
        Open("rtl") => (
            "rtl编辑器|代码编辑器|rtl|源代码|源码|verilog|rtl editor|source code|code editor",
            PAGE,
            "",
        ),
        Open("timing") => (
            "静态时序分析|时序分析|时序|timing analysis|timing|sta",
            PAGE,
            "",
        ),
        Check => (
            "语法|syntax",
            "这段|这份|代码|代码的|源码|rtl|verilog|文件|code|file|of this|of the",
            "检查|查一查|检测|校验|check|lint",
        ),
        Summary => (
            "概况|摘要|总结|小结|概览|summary|overview",
            "视图|界面|页面|工具|当前页面|当前页|view|page|screen",
            "概括|总结一下|summarize",
        ),
        Fit => (
            "适配|铺满|完整显示|fit",
            "整张|整个|全图|版图|窗口|画布|当前窗口|到|在|里|内|layout|canvas|window|to|entire",
            "",
        ),
        _ => return false,
    };
    if let Some(parsed) = parse(text) {
        // The unqualified model HOLD/SETUP codes select the worst row.
        // Explicit temperature and fill qualifiers still cannot be dropped.
        if let WorstTiming { hold, post: None } = parsed {
            return matches!(request, Timing { hold: Some(mode), post: None, temp: None } if *mode == hold);
        }
        return parsed == *request;
    }
    let normalized = text.to_ascii_lowercase();
    let mut tail = normalized
        .trim()
        .trim_end_matches(['。', '！', '!', '.'])
        .trim_end();
    let mut found = false;
    let mut action = false;
    const VIEW: &str = "调出来|调出|打开|切换到|切到|跳转到|进入|带我去|查看|显示|展示|看看|看下|看一下|看一眼|看|找出|找一下|列出|拉出来|切过去|open|show|bring up|display|switch to|go to|pull up|take me to";
    const GLUE: &str = "请|给我|帮我|麻烦|帮忙|把|将|让我|我想|我要|当前|这个|这张|一下|的|吧|一下子|please|could you|can you|me|the|this|current|my|for";
    #[derive(Clone, Copy)]
    enum Part {
        Target,
        Verb,
        Modifier,
    }
    let vocabulary = [
        (Part::Target, target),
        (Part::Modifier, qualifiers),
        (Part::Verb, verbs),
        (Part::Verb, VIEW),
        (Part::Modifier, GLUE),
    ];
    // Consume entire English words. "STA" in "status" and "hold" in
    // "threshold" cannot stand in for a named tool or timing check.
    while !tail.is_empty() {
        let Some((kind, rest)) = vocabulary
            .into_iter()
            .flat_map(|(kind, list)| list.split('|').map(move |word| (kind, word)))
            .filter(|(_, word)| !word.is_empty())
            .filter_map(|(kind, word)| {
                let rest = tail.strip_prefix(word)?;
                if word.ends_with(|c: char| c.is_ascii_alphanumeric())
                    && rest.starts_with(|c: char| c.is_ascii_alphanumeric())
                {
                    return None;
                }
                Some((kind, rest))
            })
            .min_by_key(|(_, rest)| rest.len())
        else {
            return false;
        };
        match kind {
            Part::Target if found => return false,
            Part::Target => {
                found = true;
                // "Fit" itself is the request and the action.
                action |= matches!(request, Fit);
            }
            Part::Verb => action = true,
            Part::Modifier => {}
        }
        tail = rest.trim_start();
    }
    found && action
}

#[cfg(test)]
mod tests {
    use super::{Request::*, parse};

    #[test]
    fn path_context_node_requests_do_not_lose_ordinals_or_qualifiers() {
        use super::TraceFocus::*;
        for (q, focus) in [
            ("查看这条路径的节点", Nodes),
            ("查看路径节点", Nodes),
            ("定位第 8 个节点", Node(8)),
            ("请定位这条路径的第 12 个节点", Node(12)),
            ("高亮节点 0", Node(0)),
            ("locate node 17", Node(17)),
            ("恢复整条高亮", All),
        ] {
            assert_eq!(parse(q), Some(TracePath { hold: None, focus }), "{q}");
        }
        for q in [
            "定位第-1个节点",
            "定位第 1 2 个节点",
            "定位第 1.5 个节点",
            "定位第 8 个节点后修复它",
            "如果有问题再定位第8个节点",
            "不要恢复整条高亮",
            "定位第8个节点？",
        ] {
            assert_eq!(parse(q), None, "{q}");
        }
    }

    #[test]
    fn timing_followups_require_an_explicit_action() {
        use super::TraceFocus::*;
        for q in ["查看填充后最差的 Hold 关键路径", "找到填充后最差Hold路径"] {
            assert_eq!(
                parse(q),
                Some(WorstTiming {
                    hold: true,
                    post: Some(true)
                })
            );
        }
        assert_eq!(
            parse("找到最差的 Hold 路径"),
            Some(WorstTiming {
                hold: true,
                post: None
            })
        );
        for q in [
            "把刚才这条 Hold 路径在版图上高亮",
            "在版图上高亮刚才那条保持路径",
            "highlight this hold path",
        ] {
            assert_eq!(
                parse(q),
                Some(TracePath {
                    hold: Some(true),
                    focus: All
                })
            );
        }
        assert_eq!(
            parse("高亮这条路径"),
            Some(TracePath {
                hold: None,
                focus: All
            })
        );
        assert_eq!(
            parse("定位路径终点"),
            Some(TracePath {
                hold: None,
                focus: End
            })
        );
        for q in [
            "生成三个100ps的Hold优化方案",
            "预览多策略 ECO",
            "把Hold裕量提高到100ps以上，Setup不低于1.8ns，面积增长控制在1%以内",
            "面积增幅 ≤ 1%, Hold ≥ 100 ps, Setup ≥ 1.8 ns",
            "请将 Setup 裕量至少 1.8 ns、面积增长不超过 1%、保持裕量不低于 100 ps",
        ] {
            assert_eq!(parse(q), Some(PortfolioPreview));
        }
        assert_eq!(parse("查看 ECO 排名"), Some(EcoReport));
        assert_eq!(parse("查看方案 B 的版图差异"), Some(LayoutDiff('b')));
        for q in ["生成三个 Hold ECO 方案", "生成三个80ps的Hold优化方案"] {
            assert_eq!(parse(q), Some(HoldEcoPreview));
        }
        for q in [
            "请问把刚才这条 Hold 路径在版图上高亮？",
            "不要高亮这条路径",
            "高亮上一条路径吗？",
            "如果失败就高亮这条路径",
            "生成三个 Hold ECO 方案并立刻执行",
            "不要生成三个 Hold ECO 方案",
            "不要预览多策略 ECO",
            "Hold ≥ 1 00 ps,Setup ≥ 1.8 ns,面积增长≤1%",
            "Hold ≥ 100 ps,Setup ≥ 1.7 ns,面积增长≤1%",
            "Hold ≥ 100 ps,Setup ≥ 1.8 ns,面积增长≤1%,并执行",
            "Hold ≥ 100 ps,Setup ≥ 1.8 ns,Setup ≥ 1.8 ns",
            "显示方案 D 的版图差异",
            "预览多策略 ECO 并立即执行",
            "在版图上高亮刚才这条 Hold 路径并保存副本",
        ] {
            assert_eq!(parse(q), None, "{q}");
        }
        assert!(
            super::steps("查看最差 Hold 路径；高亮这条路径")
                .unwrap()
                .is_some()
        );
        assert!(super::steps("查看最差 Hold 路径；生成三个 Hold ECO 方案").is_err());
    }

    #[test]
    fn semantic_boundary_each_model_code_needs_its_own_target() {
        let cases = [
            (
                "请把保持时间最紧张的那条路径调出来给我看看",
                Timing {
                    hold: Some(true),
                    post: None,
                    temp: None,
                },
            ),
            (
                "Please bring up the worst Setup path",
                Timing {
                    hold: Some(false),
                    post: None,
                    temp: None,
                },
            ),
            ("Check the syntax of this RTL file", Check),
            ("给我展示一下当前页面的摘要", Summary),
            ("请帮我把整张版图适配到窗口", Fit),
            ("让我看一下 GDS 视图", Open("layout")),
            ("Bring up the RTL editor", Open("rtl")),
            ("帮忙调出 STA 页面", Open("timing")),
            ("带我去看一下验证结果", Open("verify")),
        ];
        for (q, expected) in &cases {
            for (_, action) in &cases {
                assert_eq!(
                    super::confirms_model_action(q, action),
                    action == expected,
                    "{q} -> {action:?}"
                );
            }
        }
    }

    #[test]
    fn semantic_boundary_model_never_drops_qualifiers_or_identifier_boundaries() {
        let hold = Timing {
            hold: Some(true),
            post: None,
            temp: None,
        };
        for q in [
            "show hold in SS",
            "show hold if timing fails",
            "hold or setup",
            "show worst hold path then exit",
            "show worst hold path of U_TOP",
            "hold path post fill",
            "给我看看-40℃的Hold",
            "请显示 Hold 和 Setup",
            "请调出保持时间最紧张的两条路径",
            "只输出hold",
            "请解释保持时间",
            "find HOld",
            "showholdpath",
            "show threshold",
            "show holdable",
            "给我看hold_en",
            "保持当前版图",
            "调出保持时间\n路径",
            "hold??",
        ] {
            assert!(!super::confirms_model_action(q, &hold), "{q}");
        }
        for q in [
            "show status",
            "open state",
            "show globalSTA",
            "find the STA page",
            "open STA if needed",
        ] {
            assert!(!super::confirms_model_action(q, &Open("timing")), "{q}");
        }
        assert!(super::confirms_model_action(
            "帮我看一下最差的 HOLD 路径",
            &hold
        ));
        assert!(!super::confirms_model_action(
            "查看 HOLD 关键路径",
            &Timing {
                hold: Some(true),
                post: Some(false),
                temp: None
            }
        ));
        assert!(!super::confirms_model_action("只跑到布局", &Plan));
        assert!(!super::confirms_model_action("暂停任务", &Pause));
    }

    #[test]
    fn semantic_boundary_inquiry_about_navigation_keeps_current_page() {
        for q in [
            "请问任务编排",
            "请问连接管理",
            "去验证管理器？",
            "打开 RTL？",
            "open verification manager?",
            "请问静态时序分析",
            "show me agent center?",
            "打开工作台？",
            "请问运行记录",
            "plan?",
        ] {
            assert_eq!(parse(q), None, "{q}");
        }
        assert_eq!(parse("请打开 RTL"), Some(Open("rtl")));
        assert_eq!(parse("请打开连接管理"), Some(Tab(0)));
        assert_eq!(parse("请问当前工程概况？"), Some(ProjectInfo));
        assert_eq!(parse("请问验证摘要？"), Some(VerifyInfo));
    }

    #[test]
    fn compare_timing_uses_an_explicit_stage_pair() {
        for (q, hold, temp) in [
            ("对比填充前后时序", None, None),
            ("查看填充前后的时序摘要", None, None),
            ("比较填充前后 -40 ℃ 的 Hold 裕量", Some(true), Some(-40)),
            ("对比一下金属填充前后的建立时间裕量", Some(false), None),
            ("请问填充前与填充后的保持裕量差多少？", Some(true), None),
            ("填充前和填充后 25 摄氏度下的时序有何变化？", None, Some(25)),
            ("compare pre-fill and post-fill timing", None, None),
            (
                "Compare Setup WNS before and after fill at +125 °C",
                Some(false),
                Some(125),
            ),
            (
                "show pre-fill vs. post-fill Hold slack at 0 C",
                Some(true),
                Some(0),
            ),
        ] {
            assert_eq!(parse(q), Some(CompareTiming { hold, temp }), "{q}");
        }
        assert_eq!(
            parse("show pre-fill setup slack at 25 °C"),
            Some(Timing {
                hold: Some(false),
                post: Some(false),
                temp: Some(25)
            })
        );
        for q in ["切换到 -40 ℃ 工况", "查看温度为 -40 摄氏度的关键路径"] {
            assert_eq!(
                parse(q),
                Some(Timing {
                    hold: None,
                    post: None,
                    temp: Some(-40)
                }),
                "{q}"
            );
        }
    }

    #[test]
    fn reject_ambiguous_or_unsupported_comparisons() {
        for q in [
            "对比填充前后",
            "比较填充前后 25 度",
            "对比填充后的 Hold 裕量",
            "比较时序",
            "比较填充前填充后 Setup",
            "对比填充前后与填充后时序",
            "对比填充前后填充前时序",
            "对比填充前填充前后时序",
            "填充前后填充前后时序",
            "对比填充前后 Hold Setup 裕量",
            "填充前后 -40 ℃ 25 ℃ 的时序差异",
            "比较填充前后 Hold 关键路径",
            "compare pre-fill vs post-fill critical path",
            "比较填充前后功耗",
            "不要比较填充前后时序",
            "对比填充前后时序并修复",
            "对比填充前后时序然后删除原件",
            "compare pre-fill and post-fill timing then export",
        ] {
            assert_eq!(parse(q), None, "{q}");
        }
    }

    #[test]
    fn common_engineering_requests_keep_the_requested_target() {
        for (q, request) in [
            ("请打开时钟树综合", Open("cts")),
            ("go to design database", Open("db")),
            ("switch to static timing analysis", Open("timing")),
            ("show verification summary", VerifyInfo),
            ("看看当前项目概况", ProjectInfo),
            ("查看最近一次运行", History),
            ("上次运行", History),
            ("当前任务状态", Status),
            ("暂停运行", Pause),
            ("请问当前版图有多少个图层？", LayoutInfo),
            ("查看网格", LayoutInfo),
            ("请问网格状态？", LayoutInfo),
            ("打开网格", Grid(Some(true))),
            ("show all layers", ShowAll),
            ("solo layer 65535 / 0", Solo(65535, 0)),
            ("将候选数设为 8", Budget(8)),
            ("check RTL syntax", Check),
            ("跳转到源码第 12 行", Line(12)),
            ("jump to RTL line 12", Line(12)),
            ("查找模块Top", Find("Top".into())),
            ("搜索实例U_42", Find("U_42".into())),
            ("筛选　单元　U_TOP", Find("U_TOP".into())),
            ("查找网络 clkEn", Find("clkEn".into())),
            ("查找实例 U_CORE/U_Ff[2]", Find("U_CORE/U_Ff[2]".into())),
            ("查找时钟分支 CLK_A", Find("CLK_A".into())),
            ("find net:CLK_A", Find("net:CLK_A".into())),
            ("search for pin:U_Dff/D", Find("pin:U_Dff/D".into())),
            ("筛选规则 M1.W.1", Find("M1.W.1".into())),
            ("查找 M1.W.", Find("M1.W.".into())),
            ("查找 网络控制器", Find("网络控制器".into())),
        ] {
            assert_eq!(parse(q), Some(request), "{q}");
        }
    }

    #[test]
    fn do_not_repair_bad_arguments_or_execute_questions() {
        for q in [
            "跳到第 1 2 行",
            "line 1　2",
            "跳到第 +2 行",
            "solo layer 2/0 1",
            "独显图层 6 5535 / 1",
            "独显图层 +1/0",
            "候选数设为 0 3",
            "候选数设为 +3",
            "候选数设为 3？",
            "请问暂停任务",
            "查看暂停当前任务",
            "pause task?",
            "pa use",
            "查看 -4 0 ℃ Hold",
            "查看 - 40°C Hold",
            "查看 -40.5 ℃ Hold",
            "查看温度为 Hold",
            "切换到工况的 Setup",
            "查看 9007199254740993 °C 的 Setup",
            "对比填充前后 1　25 °C 的 Setup",
            "对比填充前后 9223372036854775808 度的时序",
            "查找网络 clk En",
            "查找实例 U_1 / Q",
            "查找模块 M　2",
            "查找 pin:U_Dff/ D",
            "查找 U_1然后删除原件",
            "查找模块",
            "查找实例",
            "find .",
            "find net:clk\n",
        ] {
            assert_eq!(parse(q), None, "{q}");
        }
    }

    #[test]
    fn bounded_dialog() {
        assert_eq!(
            parse("请帮我查看填充后 -40 °C 的 Hold 关键路径"),
            Some(Timing {
                hold: Some(true),
                post: Some(true),
                temp: Some(-40)
            })
        );
        assert_eq!(
            parse("换成建立时间"),
            Some(Timing {
                hold: Some(false),
                post: None,
                temp: None
            })
        );
        assert_eq!(parse("检查 RTL 语法"), Some(Check));
        assert_eq!(parse("跳到第 52 行"), Some(Line(52)));
        assert_eq!(parse("go to line 52"), Some(Line(52)));
        assert_eq!(parse("查找 U_Dff_01/Q"), Some(Find("U_Dff_01/Q".into())));
        assert_eq!(parse("独显图层 2/0"), Some(Solo(2, 0)));
        assert_eq!(parse("打开验证管理器"), Some(Open("verify")));
        assert_eq!(parse("从 RTL 到 GDS"), Some(Plan));
        for bad in [
            "不要打开版图",
            "只显示图层 65536/2",
            "跳到第 0 行",
            "执行 shell",
            "删除原件，打开版图",
            "关闭网格\\n运行",
            "查看 hold setup",
            "查看 -40°C 和 25°C 的 Hold",
            "查找 U1 && 发送",
            "打开版图然后运行",
            "候选数设为 9",
            "查看 --2°C 的 Hold",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
