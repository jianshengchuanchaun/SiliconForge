//! Direct, single-question connections for Studio. These endpoints own no
//! project, file, environment credential, chat history or tool permissions.
use crate::{Config, transport};
use serde_json::json;
use std::{
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

/// Session values only. Deliberately lacks Debug and serde implementations.
#[derive(Clone, Default)]
pub struct Endpoint {
    pub url: String,
    pub model: String,
    pub key: String,
}

impl Endpoint {
    fn config(&self) -> Result<Config, String> {
        if self.url.len() > 2048
            || self.model.chars().any(char::is_control)
            || self.model.starts_with('-')
            || !self.url.ends_with("/chat/completions")
        {
            return Err("请检查模型名和完整的 Chat Completions 地址".into());
        }
        // Reuse the profile validator's strict URL canonicalization. The
        // official provider requires a declared key name in a profile. The
        // interactive transport never reads the named environment variable.
        let official = self.url == "https://api.openai.com/v1/chat/completions";
        let data = json!({"models":[{
            "id":"studio",
            "model":self.model,
            "endpoint":self.url,
            "key_env":official.then_some("OPENAI_API_KEY"),
        }]});
        Config::parse(data.to_string().as_bytes())
    }

    /// Only canonical numeric loopback addresses are local. A hostname
    /// resolving to a loopback address today may point elsewhere next time.
    pub fn is_local(&self) -> bool {
        self.config().is_ok_and(|config| config.models()[0].local())
    }

    /// Run one fixed, content-free probe. Neither the model reply nor server
    /// error bodies are shown to the caller. This can use paid tokens.
    pub fn test(&self) -> Result<String, String> {
        self.request("Reply with the single word OK.", 512)?;
        Ok("已收到模型响应".into())
    }

    /// Submit exactly the supplied task, without implicit context. For an
    /// external endpoint callers must first obtain approval for this text.
    pub fn ask(&self, prompt: &str) -> Result<String, String> {
        self.request(prompt, 1024)
    }

    fn request(&self, prompt: &str, limit: u32) -> Result<String, String> {
        if prompt.trim().is_empty() || prompt.chars().count() > 8192 {
            return Err("问题长度应为 1 至 8192 个字符".into());
        }
        let config = self.config()?;
        let model = &config.models()[0];
        let key = self.key.as_str();
        if (model.openai() && key.is_empty())
            || key.len() > 8192
            || !key.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err("请检查 API 密钥，不能包含空格或换行".into());
        }
        if key.len() >= 8
            && (prompt.contains(key) || self.model.contains(key) || self.url.contains(key))
        {
            return Err("请勿将密钥写入问题、模型名或服务地址".into());
        }
        let messages = json!([{"role":"user","content":prompt}]);
        transport::complete_with_key(
            &transport::make_client(120, false),
            model,
            messages,
            limit,
            (!key.is_empty()).then_some(key),
        )
        .map(|(text, _)| text)
    }
}

/// The owner of a local inference process. Drop stops and reaps only the
/// process started by this handle, including after an unsuccessful startup.
pub struct LocalServer {
    process: Child,
    endpoint: Endpoint,
}

fn local_file(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("请指定本机文件的绝对路径".into());
    }
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err("请指定本机磁盘上的文件".into());
    }
    let file = path
        .canonicalize()
        .map_err(|_| "找不到本地模型或推理程序")?;
    if !file.is_file() {
        return Err("请选择本地文件".into());
    }
    Ok(file)
}

fn extension(path: &Path, suffix: &str) -> bool {
    path.extension()
        .and_then(|v| v.to_str())
        .is_some_and(|v| v.eq_ignore_ascii_case(suffix))
}

fn command(executable: &Path, weights: &Path, model: &str, port: u16, key: &str) -> Command {
    let mut cmd = Command::new(executable);
    // Explicitly exclude provider keys, proxies and inherited llama-server
    // settings. Pass neither the API key nor the local token on argv.
    cmd.env_clear();
    for name in ["SystemRoot", "WINDIR", "TEMP", "TMP", "TMPDIR"] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    cmd.current_dir(executable.parent().expect("absolute executable"))
        .env("LLAMA_API_KEY", key)
        .args(["--host", "127.0.0.1", "--port"])
        .arg(port.to_string())
        .args(["--alias", model, "-m"])
        .arg(weights)
        .args([
            "--offline",
            "--no-webui",
            "--reasoning",
            "off",
            "-c",
            "8192",
            "-np",
            "1",
            "-ngl",
            "99",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

impl LocalServer {
    /// Start a trusted llama-server with a GGUF chosen by the operator.
    /// This call blocks until ready and belongs on a worker thread.
    pub fn start(executable: &Path, weights: &Path, model: &str) -> Result<Self, String> {
        let executable = local_file(executable)?;
        let weights = local_file(weights)?;
        if !extension(&weights, "gguf") || (cfg!(windows) && !extension(&executable, "exe")) {
            return Err("请检查 llama-server 程序和 GGUF 模型文件".into());
        }
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map_err(|_| "无法分配本机服务端口")?
            .port();
        let base = format!("http://127.0.0.1:{port}");
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|_| "无法创建本地会话令牌")?;
        let key: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let endpoint = Endpoint {
            model: model.to_owned(),
            url: format!("{base}/v1/chat/completions"),
            key,
        };
        endpoint.config()?;
        let process = command(&executable, &weights, model, port, &endpoint.key)
            .spawn()
            .map_err(|_| "无法启动本地 llama-server")?;
        let mut server = Self { process, endpoint };
        let agent = transport::make_client(2, false);
        let deadline = Instant::now() + Duration::from_secs(90);
        while Instant::now() < deadline {
            server.check_process()?;
            if agent
                .get(format!("{base}/health"))
                .call()
                .is_ok_and(|r| r.status().as_u16() == 200)
            {
                // The public health endpoint alone is not evidence that our
                // inference endpoint is authenticated. Fail closed if the
                // local engine ignores the session credential setting.
                let probe = agent
                    .post(&server.endpoint.url)
                    .header("Content-Type", "application/json")
                    .send(b"{}");
                if !probe.is_ok_and(|r| matches!(r.status().as_u16(), 401 | 403)) {
                    return Err("本机模型服务未确认访问令牌，已停止".into());
                }
                server.check_process()?;
                return Ok(server);
            }
            thread::sleep(Duration::from_millis(400));
        }
        Err("本地模型启动超时，已停止服务".into())
    }

    fn check_process(&mut self) -> Result<(), String> {
        match self.process.try_wait() {
            Ok(None) => Ok(()),
            _ => Err("本地服务已退出，请核对 llama-server 版本、模型和可用内存".into()),
        }
    }

    pub fn endpoint(&self) -> Endpoint {
        self.endpoint.clone()
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
