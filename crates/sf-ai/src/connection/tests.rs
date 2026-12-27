use super::*;
use std::io::{BufRead, BufReader, Read, Write};

fn sample(url: &str) -> Endpoint {
    Endpoint {
        model: "demo".into(),
        url: url.into(),
        key: "sample-session-credential".into(),
    }
}

#[test]
fn secure_addresses_only() {
    assert!(sample("http://127.0.0.1:8001/v1/chat/completions").is_local());
    assert!(sample("http://[::1]:8001/v1/chat/completions").is_local());
    let remote = sample("https://api.example.org/v1/chat/completions");
    assert!(!remote.is_local());
    assert!(remote.config().is_ok());
    for address in [
        concat!(
            "https://",
            "user:pw@",
            "api.example.org/v1/chat/completions"
        ),
        "http://localhost/v1/chat/completions",
        "http://127.0.0.1.example.org/v1/chat/completions",
        "http://127.1/v1/chat/completions",
        "http://api.example.org/v1/chat/completions",
        "file:///v1/chat/completions",
        "https://example.org/v1/chat/completions?secret=/chat/completions",
        "http://127.0.0.1/unknown",
    ] {
        assert!(sample(address).config().is_err());
        assert!(!sample(address).is_local());
    }
}

#[test]
fn preflight_before_any_request() {
    let mut endpoint = sample("https://api.openai.com/v1/chat/completions");
    endpoint.key.clear();
    assert!(endpoint.test().unwrap_err().contains("密钥"));
    endpoint.key = "unsafe\nheader".into();
    assert!(endpoint.test().unwrap_err().contains("密钥"));
    endpoint.key = "sample-session-credential".into();
    assert!(endpoint.ask(&endpoint.key).unwrap_err().contains("密钥"));
    assert!(
        endpoint
            .ask(&"a".repeat(8193))
            .unwrap_err()
            .contains("8192")
    );
    assert!(endpoint.ask("\t").unwrap_err().contains("8192"));
}

fn mock(
    status: u16,
    body: &str,
    extra_headers: &str,
) -> (Endpoint, thread::JoinHandle<serde_json::Value>) {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = sample(&format!(
        "http://{}/v1/chat/completions",
        socket.local_addr().unwrap()
    ));
    let response = format!(
        "HTTP/1.1 {status} Test\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let task = thread::spawn(move || {
        let (mut stream, _) = socket.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut incoming = BufReader::new(&stream);
        let mut size = None;
        let mut auth = false;
        loop {
            let mut line = String::new();
            assert!(incoming.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            if line.eq_ignore_ascii_case("authorization: Bearer sample-session-credential\r\n") {
                auth = true;
            }
            if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
                size = Some(n.trim().parse::<usize>().unwrap());
            }
        }
        assert!(auth);
        let mut data = vec![0u8; size.unwrap()];
        incoming.read_exact(&mut data).unwrap();
        stream.write_all(response.as_bytes()).unwrap();
        assert!(!String::from_utf8_lossy(&data).contains("sample-session-credential"));
        serde_json::from_slice(&data).unwrap()
    });
    (endpoint, task)
}

#[test]
fn direct_request_has_one_explicit_message_and_redacts_echoed_key() {
    let (endpoint, task) = mock(
        200,
        r#"{"choices":[{"message":{"content":"sample-session-credential is hidden"}}]}"#,
        "",
    );
    assert_eq!(endpoint.ask("设计建议").unwrap(), "[redacted] is hidden");
    let request = task.join().unwrap();
    assert_eq!(
        request,
        json!({"model":"demo","messages":[{"role":"user","content":"设计建议"}],"max_tokens":1024,"stream":false})
    );
}

#[test]
fn test_connection_uses_fixed_content_and_hides_provider_text() {
    let (endpoint, task) = mock(
        200,
        r#"{"choices":[{"message":{"content":"arbitrary text"}}]}"#,
        "",
    );
    assert_eq!(endpoint.test().unwrap(), "已收到模型响应");
    assert_eq!(
        task.join().unwrap()["messages"],
        json!([{"role":"user","content":"Reply with the single word OK."}])
    );
    let (endpoint, task) = mock(403, r#"{"error":{"message":"private details"}}"#, "");
    let msg = endpoint.test().unwrap_err();
    assert!(msg.contains("403") && !msg.contains("private"));
    task.join().unwrap();
}

#[test]
fn redirect_never_reaches_target() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let link = format!(
        "Location: http://{}/unexpected\r\n",
        listener.local_addr().unwrap()
    );
    let (endpoint, task) = mock(307, "", &link);
    assert!(endpoint.ask("hi").unwrap_err().contains("307"));
    task.join().unwrap();
    assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
}

#[test]
fn offline_launch_uses_loopback_and_excludes_credentials_from_arguments() {
    let path = std::env::current_dir().unwrap();
    let cmd = command(
        &path.join("llama-server"),
        &path.join("demo.gguf"),
        "demo",
        8081,
        "ephemeral",
    );
    let args = cmd
        .get_args()
        .map(|a| a.to_string_lossy())
        .collect::<Vec<_>>();
    assert!(args.iter().any(|a| a == "--offline"));
    assert_eq!(args[1], "127.0.0.1");
    assert!(!args.iter().any(|a| a.contains("ephemeral")));
    assert!(cmd.get_envs().all(|(n, _)| matches!(
        n.to_str(),
        Some("SystemRoot" | "WINDIR" | "TEMP" | "TMP" | "TMPDIR" | "LLAMA_API_KEY")
    )));
    assert!(local_file(Path::new("relative")).is_err());
}

#[test]
#[ignore = "requires trusted local llama-server and GGUF in SF_LOCAL_SERVER and SF_LOCAL_GGUF"]
fn managed_real_local_model() {
    let server = LocalServer::start(
        &PathBuf::from(std::env::var_os("SF_LOCAL_SERVER").unwrap()),
        &PathBuf::from(std::env::var_os("SF_LOCAL_GGUF").unwrap()),
        "Qwen3.5-4B",
    )
    .unwrap();
    let endpoint = server.endpoint();
    assert!(endpoint.is_local());
    assert_eq!(endpoint.test().unwrap(), "已收到模型响应");
    let reply = endpoint
        .ask("Reply with just the number equal to 12 + 5.")
        .unwrap();
    assert!(reply.contains("17"));
    let url = url::Url::parse(&endpoint.url).unwrap();
    let addr = (std::net::Ipv4Addr::LOCALHOST, url.port().unwrap());
    drop(server);
    assert!(
        std::net::TcpStream::connect_timeout(&addr.into(), Duration::from_millis(300)).is_err()
    );
    eprintln!("Qwen loopback inference succeeded, 12 + 5 = 17, temporary server stopped");
}
