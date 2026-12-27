use crate::{Config, Model};
use serde_json::{Value, json};
use std::{env, time::Duration};
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

impl Model {
    pub(crate) fn key(&self) -> Result<Option<String>, String> {
        self.key_env
            .as_ref()
            .map(|name| {
                env::var(name)
                    .ok()
                    .filter(|v| !v.is_empty() && v.bytes().all(|c| c.is_ascii_graphic()))
                    .ok_or_else(|| format!("Set {name} before using {}", self.id))
            })
            .transpose()
    }
    fn payload(&self, messages: Value, limit: u32) -> Value {
        let mut payload = json!({"model":self.model,"messages":messages,"stream":false});
        if self.openai() {
            payload["max_completion_tokens"] = json!(limit);
            payload["store"] = json!(false);
        } else {
            payload["max_tokens"] = json!(limit);
        }
        payload
    }
}

pub(crate) fn client(config: &Config, remote: bool) -> Agent {
    make_client(config.0.timeout_secs.unwrap_or(120), remote)
}

pub(crate) fn make_client(timeout_secs: u64, allow_env_proxy: bool) -> Agent {
    Agent::config_builder()
        .proxy(if allow_env_proxy {
            ureq::Proxy::try_from_env()
        } else {
            None
        })
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

pub(crate) fn complete(
    client: &Agent,
    model: &Model,
    messages: Value,
    limit: u32,
) -> Result<(String, Value), String> {
    let key = model.key()?;
    complete_with_key(client, model, messages, limit, key.as_deref())
}

/// An interactive session passes a memory-only credential. It must never be
/// installed into the process environment or used for a different model.
pub(crate) fn complete_with_key(
    client: &Agent,
    model: &Model,
    messages: Value,
    limit: u32,
    key: Option<&str>,
) -> Result<(String, Value), String> {
    let mut req = client
        .post(&model.endpoint)
        .header("Content-Type", "application/json");
    if let Some(k) = key {
        req = req.header("Authorization", format!("Bearer {k}"));
    }
    let payload = model.payload(messages, limit).to_string();
    let mut res = req.send(payload.as_bytes()).map_err(|e| match e {
        ureq::Error::Timeout(_) => "Request timed out. Check the server or raise timeout_secs.",
        ureq::Error::Io(_) => "Network I/O failed. Check the endpoint and HTTPS proxy.",
        ureq::Error::NativeTls(_) => {
            "TLS handshake failed. Check network and platform certificates."
        }
        _ => "Connection failed. Check the model server and proxy.",
    })?;
    let status = res.status().as_u16();
    if !(200..300).contains(&status) {
        let error = res
            .body_mut()
            .with_config()
            .limit(65536)
            .read_to_vec()
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .unwrap_or_default();
        let reason = match (status, error["error"]["code"].as_str()) {
            (429, Some("insufficient_quota" | "credit_balance_exhausted")) => {
                "API quota or balance exhausted. Check billing in the linked organization."
            }
            (429, Some("rate_limit_exceeded")) => "request or token rate limit exceeded",
            (401, Some("invalid_api_key")) => "invalid API key",
            (404, Some("model_not_found")) => "model unavailable for this project",
            (300..=399, _) => "redirects disabled",
            (400, _) => "check model parameters and context length",
            (401 | 403, _) => "check key and model access",
            (429, _) => "check rate limits, quota or API balance",
            _ => "check endpoint and model",
        };
        return Err(format!("HTTP {status}, {reason}"));
    }
    let data = res
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_vec()
        .map_err(|_| "Failed to read response (2 MiB limit)")?;
    let result: Value = serde_json::from_slice(&data).map_err(|_| "Invalid JSON response")?;
    let choice = &result["choices"][0];
    if choice["finish_reason"] == "length" {
        return Err("Output truncated. Raise max_tokens or shorten the request.".into());
    }
    let mut answer = choice["message"]["content"]
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.len() <= 65536)
        .ok_or("Missing or oversized answer")?
        .to_string();
    if let Some(k) = key {
        answer = answer.replace(k, "[redacted]");
    }
    Ok((
        answer,
        json!({"input":result["usage"]["prompt_tokens"].as_u64(),"output":result["usage"]["completion_tokens"].as_u64()}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn openai_limit_and_storage() {
        let config = Config::parse(include_bytes!("../../../examples/ai.openai.json")).unwrap();
        let m = &config.models()[1];
        let p = m.payload(json!([]), 123);
        assert_eq!(p["max_completion_tokens"], 123);
        assert_eq!(p["store"], false);
        assert!(p.get("max_tokens").is_none());
        assert_eq!(
            config.models()[0].payload(json!([]), 123)["max_tokens"],
            123
        );
    }
}
