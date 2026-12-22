use crate::{Config, Model};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Single,
    #[default]
    Auto,
    Basic,
    Complex,
    Discuss,
}
impl Mode {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Single,
        Self::Basic,
        Self::Complex,
        Self::Discuss,
    ];
    pub fn parse(s: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|m| m.label().eq_ignore_ascii_case(s))
            .ok_or_else(|| "Use auto, single, basic, complex or discuss".into())
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Basic => "Basic",
            Self::Complex => "Complex",
            Self::Single => "Single",
            Self::Discuss => "Discuss",
        }
    }
}

pub struct Plan<'a> {
    pub members: Vec<&'a Model>,
    pub moderator: Option<&'a Model>,
    pub reason: &'static str,
}
impl Plan<'_> {
    pub fn targets(&self) -> impl Iterator<Item = &Model> {
        self.members.iter().copied().chain(self.moderator)
    }
    pub fn remote(&self) -> bool {
        self.targets().any(|m| !m.local())
    }
}
impl Config {
    pub fn plan(
        &self,
        mode: Mode,
        prompt: &str,
        selected: Option<&str>,
    ) -> Result<Plan<'_>, String> {
        if selected.is_some() && mode != Mode::Single {
            return Err("A model override requires single mode".into());
        }
        let s = &self.0;
        let basic = s.basic.as_deref().unwrap_or(self.default_id());
        let complex = s.complex.as_deref().unwrap_or(self.default_id());
        let (id, reason) = match mode {
            Mode::Discuss => {
                let members = self
                    .group()
                    .into_iter()
                    .map(|id| self.find(id))
                    .collect::<Result<Vec<_>, _>>()?;
                if !(2..=6).contains(&members.len()) {
                    return Err("Discussion requires 2–6 participants".into());
                }
                let moderator = Some(self.find(s.moderator.as_deref().unwrap_or(complex))?);
                return Ok(Plan {
                    members,
                    moderator,
                    reason: "cross-review",
                });
            }
            Mode::Single => (selected.unwrap_or(self.default_id()), "single"),
            Mode::Basic => (basic, "explicit basic"),
            Mode::Complex => (complex, "explicit complex"),
            Mode::Auto => {
                let p = prompt.to_lowercase();
                const HARD: &[&str] = &[
                    "analy",
                    "optim",
                    "review",
                    "compare",
                    "trade-off",
                    "debug",
                    "diagnos",
                    "plan ",
                    "strategy",
                    "reason about",
                    "troubleshoot",
                    "complex",
                    "分析",
                    "优化",
                    "审查",
                    "复核",
                    "对比",
                    "比较",
                    "诊断",
                    "排查",
                    "规划",
                    "方案",
                    "复杂",
                    "推理",
                    "权衡",
                    "设计一个",
                ];
                if p.chars().count() >= s.complex_chars.unwrap_or(240) {
                    (complex, "complex: length")
                } else if HARD.iter().any(|w| p.contains(w))
                    || s.complex_keywords
                        .iter()
                        .any(|w| p.contains(&w.to_lowercase()))
                {
                    (complex, "complex: keyword")
                } else {
                    (basic, "basic: short prompt")
                }
            }
        };
        Ok(Plan {
            members: vec![self.find(id)?],
            moderator: None,
            reason,
        })
    }
}
