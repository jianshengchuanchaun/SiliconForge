//! Chat reads the same pinned STA snapshots and selected row as the timing page.
use super::*;

const MODES: [(&str, &str, &str); 2] = [("setup", "Setup", "ns"), ("hold", "Hold", "ps")];

impl Workspaces {
    pub(crate) fn chat_selected_path(&self) -> Option<TimingSelection> {
        if self.dirty || !self.chat_ready(self.project.as_deref(), self.db.as_deref()) {
            return None;
        }
        let r = implementation(self.loaded.as_ref()?, self.db.as_deref()).ok()?;
        let form = &self.form;
        let (timing, post) = form.timing_stage(r, None).ok()?;
        let key = MODES[form.mode].0;
        let index = if form.corner == 0 {
            data::worst_corner(timing, key).ok()?.unwrap_or(0)
        } else {
            form.corner
        };
        let row = current_corner(timing, index).ok()?;
        let path = &row[key];
        let steps = path["critical_path"].as_array()?;
        if steps.is_empty() || steps.len() > 4096 {
            return None;
        }
        Some(TimingSelection {
            head: r
                .verification_head
                .as_ref()
                .unwrap_or(&r.heads[r.revision])
                .clone(),
            gds_sha256: if post { &r.checked_pin } else { &r.layout_pin }.clone(),
            timing_sha256: if post {
                &r.postfill.as_ref()?.timing_pin
            } else {
                &r.timing_pin
            }
            .clone(),
            post,
            hold: form.mode == 1,
            corner: row["corner"].as_str()?.to_owned(),
            condition: condition(timing, index),
            startpoint: path["startpoint"].as_str()?.to_owned(),
            endpoint: path["endpoint"].as_str()?.to_owned(),
            wns_ns: path["wns_ns"].as_f64()?,
            nodes: steps
                .iter()
                .map(|s| Some((s["id"].as_str()?.to_owned(), s["net"].as_str()?.to_owned())))
                .collect::<Option<_>>()?,
        })
    }

    pub(crate) fn chat_show_comparison(
        &mut self,
        hold: Option<bool>,
        temp: Option<i64>,
    ) -> Result<String, String> {
        let answer = self.chat_compare_timing(hold, temp)?;
        if let Some(temp) = temp {
            let r = &self.loaded.as_ref().ok_or("未载入工程。")?.results;
            let selected = by_temperature(&r.timing, temp)?;
            if self.form.corner != selected {
                self.form.corner = selected;
                self.form.endpoint.clear();
            }
        }
        self.form.reveal = Some(TimingTarget::Comparison);
        Ok(answer)
    }

    pub(crate) fn chat_compare_timing(
        &self,
        hold: Option<bool>,
        temp: Option<i64>,
    ) -> Result<String, String> {
        if !self.chat_ready(self.project.as_deref(), self.db.as_deref()) {
            return Err("请先载入数字工程，等待读取或保存完成。".into());
        }
        let d = self.loaded.as_ref().ok_or("当前没有已加载的工程。")?;
        let r = implementation(d, self.db.as_deref())?;
        let (before, _) = self.form.timing_stage(r, Some(false))?;
        let (after, _) = self.form.timing_stage(r, Some(true))?;
        let pairs = data::timing_pairs(before, after)?;
        // Index zero is an aggregate. Its two extrema can come from different
        // corners, and either extremum can move to a new corner after fill.
        let index = match temp {
            Some(t) => by_temperature(before, t)?,
            None => self.form.corner,
        };
        current_corner(before, index)?;
        let mut lines = vec!["同工况 STA 估算 · 填充前 → 填充后（变化为后减前）".to_owned()];
        for (i, (a, b)) in pairs.into_iter().enumerate() {
            if index != 0 && index != i + 1 {
                continue;
            }
            let mut header = condition(before, i + 1);
            if let (Some(pre), Some(post)) = (a["status"].as_str(), b["status"].as_str()) {
                header.push_str(&format!(" · 工况状态 {pre} → {post}"));
            }
            lines.push(header);
            for (mode, (key, title, unit)) in MODES.into_iter().enumerate() {
                let ps = mode == 1;
                if hold.is_some_and(|h| h != ps) {
                    continue;
                }
                let x = &a[key];
                let y = &b[key];
                if x["endpoints"] != y["endpoints"]
                    || x["endpoints"].as_u64().is_none_or(|n| n == 0)
                {
                    return Err(format!("{title} 的端点数量不一致或为零，不能比较。"));
                }
                if !x["violations"].is_u64() || !y["violations"].is_u64() {
                    return Err(format!("{title} 缺少有效的违规端点计数，不能比较。"));
                }
                let pre = slack(a, mode)?;
                let post = slack(b, mode)?;
                let delta = post - pre;
                if !delta.is_finite() {
                    return Err(format!("{title} 裕量变化超出范围。"));
                }
                let digits = if ps { 2 } else { 4 };
                lines.push(format!(
                    "{title} WNS {} → {} {unit}（{}{} {unit}）· 违规 {} → {}",
                    timing_number(pre, digits),
                    timing_number(post, digits),
                    if delta > 0. { "+" } else { "" },
                    timing_number(delta, digits),
                    metric(&x["violations"]),
                    metric(&y["violations"])
                ));
            }
        }
        lines.push("仅比较各工况最差裕量，关键路径可能改变。估算不能作为签核依据。".into());
        Ok(self.implementation_reply(lines.join("\n")))
    }
}

pub(super) fn current_corner(t: &Value, index: usize) -> Result<&Value, String> {
    if index > list(&t["corners"]).len() {
        return Err("已选工况不在当前报告中，请重新选择。".into());
    }
    Ok(selected_corner(t, index))
}

fn by_temperature(t: &Value, temp: i64) -> Result<usize, String> {
    let corners = list(&t["corners"]);
    let at_temp = |c: &Value| c["nominal_c"].as_f64() == Some(temp as f64);
    if corners.is_empty() && at_temp(t) {
        return Ok(0);
    }
    let mut hits = corners.iter().enumerate().filter(|(_, c)| at_temp(c));
    let (i, _) = hits
        .next()
        .ok_or_else(|| format!("报告没有 {temp} °C 工况，请在工况表中选择。"))?;
    if hits.next().is_some() {
        return Err("该温度下有多个工况，请在工况表中选定具体工况后省略温度。".into());
    }
    Ok(i + 1)
}

fn slack(c: &Value, mode: usize) -> Result<f64, String> {
    let (key, title, _) = MODES[mode];
    let check = &c[key];
    if list(&c["corners"]).is_empty()
        && !check["corner"].is_null()
        && check["corner"] != c["corner"]
    {
        return Err(format!("{title} 路径与所选工况不匹配。"));
    }
    let wns = check["wns_ns"]
        .as_f64()
        .ok_or_else(|| format!("目标工况缺少有效的 {title} 时序裕量。"))?;
    if let Some(count) = check.get("violations") {
        let n = count
            .as_u64()
            .ok_or_else(|| format!("{title} 违规端点计数无效。"))?;
        if (n > 0) != (wns < 0.)
            || check
                .get("endpoints")
                .is_some_and(|total| total.as_u64().is_none_or(|total| total == 0 || n > total))
        {
            return Err(format!("{title} 违规数与裕量或端点数冲突。"));
        }
    }
    let display = if mode == 1 { wns * 1000. } else { wns };
    if !display.is_finite() {
        return Err(format!("{title} 时序裕量超出范围。"));
    }
    Ok(display)
}

fn condition(report: &Value, index: usize) -> String {
    let c = selected_corner(report, index);
    let mut labels = vec![];
    for (key, unit) in [("nominal_c", "°C"), ("nominal_v", "V")] {
        if let Some(n) = c[key].as_f64() {
            labels.push(format!("{n} {unit}"));
        }
    }
    // Two libraries can share the same voltage and temperature. Keep their
    // report row numbers distinct without copying long internal names to chat.
    let ambiguous = list(&report["corners"])
        .iter()
        .enumerate()
        .any(|(i, other)| {
            index != i + 1
                && ["nominal_c", "nominal_v"]
                    .iter()
                    .all(|k| c[*k].as_f64() == other[*k].as_f64())
        });
    if labels.is_empty() || ambiguous {
        labels.push(if index == 0 {
            "单一工况".to_owned()
        } else {
            format!("工况 {index}")
        });
    }
    labels.join(" · ")
}

fn timing_label(post: bool, report: &Value, index: usize) -> String {
    let stage = if post {
        "填充后估算"
    } else {
        "填充前估算"
    };
    let scope = if index > 0 || list(&report["corners"]).is_empty() {
        condition(report, index)
    } else {
        "综合最差值".into()
    };
    format!("{stage} · {scope}")
}

fn mode_label(c: &Value, mode: usize) -> Result<String, String> {
    let (key, title, unit) = MODES[mode];
    let value = timing_number(slack(c, mode)?, if mode == 1 { 2 } else { 4 });
    let mut label = format!("{title} WNS {value} {unit}");
    if let Some(i) = data::worst_corner(c, key)? {
        label.push_str(&format!("（{}）", condition(c, i)));
    }
    Ok(label)
}

impl Controls {
    pub(super) fn timing_stage<'a>(
        &self,
        r: &'a Results,
        requested: Option<bool>,
    ) -> Result<(&'a Value, bool), String> {
        if r.timing.is_null() {
            return Err("暂无有效的填充前 STA 报告，请先完成时序分析。".into());
        }
        if requested.or(self.post_fill).unwrap_or(r.postfill.is_some()) {
            if r.postfill_error.is_some() {
                return Err("填充后报告未通过校验，请在时序页查看原因。".into());
            }
            let p = r
                .postfill
                .as_ref()
                .ok_or("没有已采信的填充后时序报告，保留当前视图。")?;
            Ok((&p.timing, true))
        } else {
            Ok((&r.timing, false))
        }
    }

    pub(super) fn timing_summary(&self, r: &Results) -> Result<String, String> {
        let (t, post) = self.timing_stage(r, None)?;
        let c = current_corner(t, self.corner)?;
        Ok(format!(
            "{} · 共 {} 个工况\n{} · {}\n负载超限 {} · 转换超限 {}",
            timing_label(post, t, self.corner),
            list(&t["corners"]).len().max(1),
            mode_label(c, 0)?,
            mode_label(c, 1)?,
            metric(&c["max_cap_violations"]),
            metric(&c["max_slew_violations"])
        ))
    }

    pub(super) fn select_timing(
        &mut self,
        r: &Results,
        hold: Option<bool>,
        post_fill: Option<bool>,
        corner: Option<i64>,
        worst: bool,
    ) -> Result<String, String> {
        let (t, post) = self.timing_stage(r, post_fill)?;
        let mode = hold.map_or(self.mode, usize::from);
        let index = if worst {
            data::worst_corner(t, MODES[mode].0)?.unwrap_or(0)
        } else if let Some(temp) = corner {
            by_temperature(t, temp)?
        } else if self.corner > 0 && self.post_fill.is_some_and(|old| old != post) {
            let (previous, _) = self.timing_stage(r, None)?;
            let selected = current_corner(previous, self.corner)?;
            let target = current_corner(t, self.corner)?;
            if !data::same_corner(selected, target) {
                return Err("填充前后所选工况不匹配，保留当前视图。".into());
            }
            self.corner
        } else {
            self.corner
        };
        let c = current_corner(t, index)?;
        let check = &c[MODES[mode].0];
        let label = mode_label(c, mode)?;
        let path = check["critical_path"]
            .as_array()
            .filter(|p| !p.is_empty())
            .ok_or("目标工况未记录关键路径，保留当前视图。")?;
        if path
            .iter()
            .any(|step| step["id"].as_str().is_none_or(|id| id.trim().is_empty()))
            || check
                .get("endpoint")
                .is_some_and(|end| path.last().is_none_or(|last| &last["id"] != end))
            || check
                .get("startpoint")
                .is_some_and(|start| !path.iter().any(|step| &step["id"] == start))
        {
            return Err("关键路径节点或起止点与报告不一致，保留当前视图。".into());
        }
        self.post_fill = Some(post);
        self.corner = index;
        self.mode = mode;
        self.violations_only = false;
        self.endpoint.clear();
        self.reveal = Some(TimingTarget::Path);
        Ok(format!(
            "{}\n{label} · 违规 {} 项\n关键路径 {} 个节点\n{} → {}",
            timing_label(post, t, index),
            metric(&check["violations"]),
            path.len(),
            txt(&check["startpoint"]),
            txt(&check["endpoint"])
        ))
    }
}
