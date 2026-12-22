use serde::Deserialize;
use std::{collections::BTreeSet, fs::File, io::Read, path::Path};
use url::{Host, Url};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub id: String,
    pub model: String,
    pub endpoint: String,
    pub key_env: Option<String>,
    #[serde(default)]
    pub role: String,
}
impl Model {
    pub fn openai(&self) -> bool {
        self.endpoint == "https://api.openai.com/v1/chat/completions"
    }
    pub fn local(&self) -> bool {
        Url::parse(&self.endpoint)
            .ok()
            .is_some_and(|u| match u.host() {
                Some(Host::Ipv4(ip)) => ip.is_loopback(),
                Some(Host::Ipv6(ip)) => ip.is_loopback(),
                _ => false,
            })
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub models: Vec<Model>,
    pub default: Option<String>,
    pub basic: Option<String>,
    pub complex: Option<String>,
    pub participants: Option<Vec<String>>,
    pub moderator: Option<String>,
    pub rounds: Option<usize>,
    pub timeout_secs: Option<u64>,
    pub max_tokens: Option<u32>,
    pub complex_chars: Option<usize>,
    #[serde(default)]
    pub complex_keywords: Vec<String>,
}

#[derive(Clone)]
pub struct Config(pub(crate) Settings);
impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let mut bytes = vec![];
        File::open(path)
            .and_then(|f| f.take(65537).read_to_end(&mut bytes))
            .map_err(|_| "Cannot read AI profile")?;
        Self::parse(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes))
    }
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > 65536 {
            return Err("Profile exceeds 64 KiB".into());
        }
        let raw: Settings = serde_json::from_slice(bytes).map_err(|e| {
            format!(
                "Invalid AI profile at line {}, column {}. Check fields and types.",
                e.line(),
                e.column()
            )
        })?;
        let cfg = Self(raw);
        cfg.validate()?;
        Ok(cfg)
    }
    fn validate(&self) -> Result<(), String> {
        let s = &self.0;
        if !(1..=16).contains(&s.models.len()) {
            return Err("Configure 1 to 16 models".into());
        }
        let mut ids = BTreeSet::new();
        for m in &s.models {
            if m.id.is_empty()
                || m.id.len() > 64
                || !m
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                || !ids.insert(&m.id)
            {
                return Err(
                    "Use unique model IDs with 1–64 letters, digits, dots, dashes or underscores"
                        .into(),
                );
            }
            if m.model.trim().is_empty() || m.model.len() > 256 || m.role.len() > 1024 {
                return Err(format!("Invalid model name or role for {}", m.id));
            }
            let u = Url::parse(&m.endpoint).map_err(|_| "Invalid endpoint URL")?;
            if u.host().is_none()
                || !u.username().is_empty()
                || u.password().is_some()
                || u.query().is_some()
                || u.fragment().is_some()
                || m.endpoint.contains(['\\', '@'])
                || m.endpoint.chars().any(char::is_whitespace)
                || u.as_str() != m.endpoint
                || !(u.scheme() == "https" || (m.local() && u.scheme() == "http"))
            {
                return Err(format!(
                    "{} needs a canonical HTTPS URL or loopback HTTP URL without credentials, query or fragment",
                    m.id
                ));
            }
            if m.openai() && m.key_env.as_deref() != Some("OPENAI_API_KEY") {
                return Err("Set key_env to OPENAI_API_KEY for OpenAI".into());
            }
            if !m.openai()
                && let Some(k) = &m.key_env
                && (!k.starts_with("SF_")
                    || !k.ends_with("_KEY")
                    || k.len() > 100
                    || !k
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'))
            {
                return Err("key_env must be an SF_*_KEY environment variable name".into());
            }
        }
        for id in [&s.default, &s.basic, &s.complex, &s.moderator]
            .into_iter()
            .flatten()
        {
            self.find(id)?;
        }
        let group = self.group();
        if group.is_empty()
            || s.participants.is_some() && group.len() > 6
            || group.iter().collect::<BTreeSet<_>>().len() != group.len()
        {
            return Err("Choose 1–6 distinct participants".into());
        }
        for id in group {
            self.find(id)?;
        }
        if !(1..=3).contains(&self.rounds())
            || !(1..=600).contains(&s.timeout_secs.unwrap_or(120))
            || !(1..=8192).contains(&s.max_tokens.unwrap_or(512))
            || !(1..=8192).contains(&s.complex_chars.unwrap_or(240))
            || s.complex_keywords.iter().any(|k| k.trim().is_empty())
        {
            return Err("Check rounds (1–3), timeout_secs (1–600), max_tokens (1–8192), complex_chars (1–8192) and keywords".into());
        }
        Ok(())
    }
    pub fn models(&self) -> &[Model] {
        &self.0.models
    }
    pub fn default_id(&self) -> &str {
        self.0.default.as_deref().unwrap_or(&self.0.models[0].id)
    }
    pub(crate) fn find(&self, id: &str) -> Result<&Model, String> {
        self.models()
            .iter()
            .find(|m| m.id == id)
            .ok_or_else(|| "Unknown model ID".into())
    }
    pub(crate) fn group(&self) -> Vec<&str> {
        self.0
            .participants
            .as_ref()
            .map(|p| p.iter().map(String::as_str).collect())
            .unwrap_or_else(|| self.models().iter().map(|m| m.id.as_str()).collect())
    }
    pub fn rounds(&self) -> usize {
        self.0.rounds.unwrap_or(2)
    }
}
