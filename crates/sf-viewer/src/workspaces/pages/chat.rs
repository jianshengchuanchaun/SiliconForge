//! Local, typed operations over the active snapshot. No raw chat text is executed.
use super::*;
use sf_physical::synthesis::check_rtl;
mod timing;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChatAction {
    Summary,
    CheckSyntax,
    JumpLine(usize),
    Find(String),
    Timing {
        hold: Option<bool>,
        post_fill: Option<bool>,
        corner: Option<i64>,
    },
    WorstTiming {
        hold: bool,
        post: Option<bool>,
    },
    Critical,
}

impl Workspaces {
    pub(crate) fn chat_ready(&self, project: Option<&Path>, db: Option<&Path>) -> bool {
        (project.is_some() || db.is_some())
            && self.project.as_deref() == project
            && self.db.as_deref() == db
            && self.pending.is_none()
            && !self.saving()
            && self.loaded.is_some()
    }

    pub(crate) fn chat_read_error(&self, project: Option<&Path>, db: Option<&Path>) -> String {
        if self.project.as_deref() == project
            && self.db.as_deref() == db
            && self.pending.is_none()
            && self.loaded.is_none()
            && !self.error.is_empty()
        {
            if self.error.contains("快照") || self.error.contains("读取期间") {
                return self.error.clone();
            }
            return "工程读取失败，请核对页面中的错误并刷新。".into();
        }
        "当前工程尚未读取完成，请检查页面上的加载状态。".into()
    }

    pub(crate) fn chat_finding(&mut self, layout: bool) -> Result<Action, String> {
        if !self.chat_ready(self.project.as_deref(), self.db.as_deref()) {
            return Err("请先加载验证记录。".into());
        }
        if self.dirty {
            return Err("当前草稿有修改，历史修复位置仅适用于原工程。".into());
        }
        let d = self.loaded.as_ref().ok_or("当前没有已加载的验证记录。")?;
        let loc = self.form.logic.recent_location(d, layout)?;
        Ok(loc.action(&mut self.form.outline, &self.draft.rtl))
    }

    pub(crate) fn chat_action(
        &mut self,
        module: Module,
        action: ChatAction,
    ) -> Result<String, String> {
        if !self.chat_ready(self.project.as_deref(), self.db.as_deref()) {
            return Err("请先载入数字工程，等待读取或保存完成。".into());
        }
        let d = self.loaded.as_ref().ok_or("当前没有已加载的工程。")?;
        if module == Module::Rtl {
            return self.form.rtl_action(&self.draft.rtl, action);
        }
        if module == Module::Floorplan && action == ChatAction::Summary {
            let mut info = format!(
                "当前规划草稿为 {} 行，每行 {} 个站点。",
                self.draft.rows, self.draft.sites
            );
            if let Some((w, h)) = core_size(&d.inputs.tech, &self.draft) {
                info.push_str(&format!(
                    "\n核心区 {w:.3} × {h:.3} µm，面积 {:.2} µm²。",
                    w * h
                ));
            }
            return Ok(info);
        }
        let r = implementation(d, self.db.as_deref())?;
        match module {
            Module::Synthesis if !r.synth["instances"].is_array() => {
                return Err("请先加载已完成逻辑综合的设计库。".into());
            }
            Module::Placement if r.revision < 2 => {
                return Err("请先加载已完成布局的设计库。".into());
            }
            Module::Cts if r.synth["cts"].is_null() => {
                return Err("当前实现没有时钟树记录。".into());
            }
            Module::Routing if r.revision < 3 => return Err("请先加载已完成布线的设计库。".into()),
            Module::Timing if r.timing.is_null() => {
                return Err("暂无有效 STA 报告，请先完成时序分析。".into());
            }
            _ => {}
        }
        let form = &mut self.form;
        let reply = match (module, action) {
            (
                Module::Timing,
                ChatAction::Timing {
                    hold,
                    post_fill,
                    corner,
                },
            ) => form.select_timing(r, hold, post_fill, corner, false)?,
            (Module::Timing, ChatAction::WorstTiming { hold, post }) => {
                form.select_timing(r, Some(hold), post, None, true)?
            }
            (Module::Timing, ChatAction::Critical) => {
                form.select_timing(r, None, None, None, false)?
            }
            (_, ChatAction::Find(query)) => form.filter_view(r, module, valid_query(&query)?)?,
            (_, ChatAction::Summary) => form.summary(r, module)?,
            _ => return Err("这项操作不适用于当前页面，请先切换工具。".into()),
        };
        Ok(self.implementation_reply(reply))
    }

    fn implementation_reply(&self, reply: String) -> String {
        if self.dirty {
            format!("当前草稿有修改，以下为原工程的实现记录。\n{reply}")
        } else {
            reply
        }
    }
}

fn implementation<'a>(d: &'a Loaded, db: Option<&Path>) -> Result<&'a Results, String> {
    if d.db_error.is_some() {
        return Err("设计库与工程不匹配或读取失败，不能使用该实现结果。".into());
    }
    if db.is_none() {
        return Err("当前只有输入工程，请运行流程或加载已有设计库。".into());
    }
    Ok(&d.results)
}

fn valid_query(query: &str) -> Result<&str, String> {
    let q = query.trim();
    if q.is_empty() || q.chars().count() > 180 || q.chars().any(char::is_control) {
        Err("请输入 1 至 180 个字符的单行搜索词。".into())
    } else {
        Ok(q)
    }
}
fn metric(v: &Value) -> String {
    if v.is_number() {
        v.to_string()
    } else {
        "—".into()
    }
}

impl Controls {
    fn rtl_action(&mut self, source: &str, action: ChatAction) -> Result<String, String> {
        let names = || {
            self.rtl_index
                .iter()
                .take(6)
                .map(|e| e.0.as_str())
                .collect::<Vec<_>>()
                .join("、")
        };
        match action {
            ChatAction::Summary => {
                let count = self.rtl_index.len();
                let preview = if count == 0 {
                    String::new()
                } else {
                    format!("\n{}{}", names(), if count > 6 { "…" } else { "" })
                };
                Ok(format!(
                    "当前 RTL 草稿共 {} 行，已索引 {count} 个模块。{preview}",
                    source.lines().count()
                ))
            }
            ChatAction::CheckSyntax => match check_rtl(source) {
                Ok(()) => Ok(format!(
                    "当前 RTL 草稿通过 Verilog 子集语法检查，共 {} 行。此次只检查语法。",
                    source.lines().count()
                )),
                Err(issue) => {
                    self.outline = Some(rtl::selection(source, &issue));
                    Err(format!(
                        "已定位到第 {} 行，第 {} 列。{}",
                        issue.line,
                        issue.column,
                        rtl::diagnostic_text(&issue.message)
                    ))
                }
            },
            ChatAction::JumpLine(n) => {
                let line = n
                    .checked_sub(1)
                    .and_then(|i| source.lines().nth(i))
                    .ok_or_else(|| {
                        format!("行号超出范围，草稿共 {} 行。", source.lines().count())
                    })?;
                let col = line.chars().take_while(|c| c.is_whitespace()).count() + 1;
                let range = logic::range(source, n, col).ok_or("该行没有可定位的位置。")?;
                self.outline = Some(range);
                Ok(format!("已定位到当前 RTL 草稿第 {n} 行。"))
            }
            ChatAction::Find(query) => {
                let q = valid_query(&query)?;
                let (range, kind) =
                    if let Some((_, a, b)) = self.rtl_index.iter().find(|(name, ..)| name == q) {
                        ((*a, *b), "模块声明")
                    } else {
                        let byte = source
                            .find(q)
                            .ok_or("当前 RTL 草稿中没有匹配文本，标识符区分大小写。")?;
                        let a = source[..byte].chars().count();
                        ((a, a + q.chars().count()), "首次匹配")
                    };
                let n = 1 + source.chars().take(range.0).filter(|&c| c == '\n').count();
                self.outline = Some(range);
                Ok(format!("已定位到第 {n} 行的{kind}「{q}」。"))
            }
            _ => Err("RTL 编辑器支持检查语法、跳转行号和查找模块或文本。".into()),
        }
    }

    fn summary(&self, r: &Results, module: Module) -> Result<String, String> {
        let c = &r.synth["cts"];
        match module {
            Module::Synthesis => Ok(format!(
                "顶层 {}，门级网表包含 {} 个实例。\n映射功能检查 {}",
                txt(&r.synth["top"]),
                list(&r.synth["instances"]).len(),
                txt(&r.synth["verification"]["status"])
            )),
            Module::Placement => Ok(format!(
                "{} 行布局中共有 {} 个逻辑单元。\nTap {} · Filler {}",
                r.rows,
                r.cells.len(),
                metric(&r.counts["tap"]),
                metric(&r.counts["filler"])
            )),
            Module::Cts => Ok(format!(
                "时钟树根节点 {}，深度 {}。\n负载 {} · 缓冲单元 {}",
                txt(&c["root"]),
                metric(&c["depth"]),
                metric(&c["sinks"]),
                metric(&c["buffers"])
            )),
            Module::Routing => Ok(format!(
                "已布线 {} 个网络。\n峰值需求 {} · 容量 {} · 溢出 {}",
                r.nets.len(),
                metric(&r.route["peak_demand"]),
                metric(&r.route["capacity"]),
                metric(&r.route["overflow"])
            )),
            Module::Timing => self.timing_summary(r),
            Module::Verification => self.logic.verify_summary(r),
            _ => Err("当前页面没有可读取的实现摘要。".into()),
        }
    }

    fn filter_view(&mut self, r: &Results, module: Module, q: &str) -> Result<String, String> {
        let (label, count) = match module {
            Module::Synthesis => {
                self.gate = q.into();
                (
                    "门级网表",
                    self.gate_filter.gates(list(&r.synth["instances"]), q).len(),
                )
            }
            Module::Placement => {
                self.cell = q.into();
                self.row = None;
                ("全部布局行", self.cell_filter.cells(r, q, None).len())
            }
            Module::Cts => {
                self.branch = q.into();
                let (key, label) = [
                    ("groups", "叶组"),
                    ("branches", "时钟分支"),
                    ("signal_groups", "信号缓冲"),
                ][self.branch_type];
                (
                    label,
                    self.tree_filter
                        .branches(list(&r.synth["cts"][key]), q, self.branch_type)
                        .len(),
                )
            }
            Module::Routing => {
                self.signal = q.into();
                ("物理网络", self.net_filter.nets(r, q).len())
            }
            Module::Timing => {
                let (t, post) = self.timing_stage(r, None)?;
                let c = &timing::current_corner(t, self.corner)?[["setup", "hold"][self.mode]];
                let (key, label) = if self.violations_only {
                    ("violating_endpoints", "违规端点")
                } else {
                    ("critical_path", "关键路径")
                };
                let scope = self.path_scope(post);
                let rows = c[key].as_array().ok_or("当前时序表没有可搜索的记录。")?;
                self.endpoint = q.into();
                self.reveal = Some(TimingTarget::Path);
                (label, self.path_filter.paths(rows, q, scope).len())
            }
            _ => return Err("此页面没有可筛选的对象表。".into()),
        };
        Ok(format!("已按「{q}」筛选{label}，匹配 {count} 项。"))
    }
}
