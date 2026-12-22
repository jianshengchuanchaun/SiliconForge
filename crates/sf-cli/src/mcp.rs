//! A stdio MCP server with a host-bound snapshot and optional single destination.
use super::{Failure, USAGE, assistant, io_error, load};
use serde::Deserialize;
use serde_json::{Value, json};
use sf_ai::{Config, Mode, summary};
use sf_core::{CellId, Point, Rect};
use sf_gds::{Document, Edit, Editor};
use std::{
    ffi::OsString,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
};

struct Server {
    doc: Document,
    output: Option<PathBuf>,
    config: Option<Config>,
    remote: bool,
    initialized: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cell {
    cell: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddBox {
    cell: String,
    layer: u16,
    datatype: u16,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    mode: Mode,
    prompt: String,
    model: Option<String>,
    cell: Option<String>,
}

fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":props,
           "required":required,"additionalProperties":false}})
}
fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
fn args<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, String> {
    serde_json::from_value(v).map_err(|_| "Invalid arguments for tool".into())
}
impl Server {
    fn tools(&self) -> Vec<Value> {
        let string = json!({"type":"string","minLength":1});
        let integer = json!({"type":"integer","minimum":i32::MIN,"maximum":i32::MAX});
        let unsigned = json!({"type":"integer","minimum":0,"maximum":65535});
        let props = json!({"cell":string,"layer":unsigned,"datatype":unsigned,"x1":integer,"x2":integer,"y1":integer,"y2":integer});
        let required = &["cell", "layer", "datatype", "x1", "y1", "x2", "y2"];
        let mut list = vec![
            tool(
                "layout_summary",
                "List cells, layers, counts and bounds of the loaded snapshot.",
                json!({}),
                &[],
            ),
            tool(
                "cell_summary",
                "Read counts and bounds for one cell.",
                json!({"cell":string}),
                &["cell"],
            ),
            tool(
                "preview_box",
                "Validate one new box in integer DBU and return before and after summaries. Writes nothing.",
                props.clone(),
                required,
            ),
        ];
        if self.output.is_some() {
            list.push(tool("save_box","Write a new copy with one box to the host-selected output once. The open snapshot stays unchanged.",props,required));
        }
        if self.config.is_some() {
            list.push(tool("ai_consult","Consult configured models. Optional cell sends a summary. Remote profiles can incur charges when enabled by the host.",json!({
                "mode":{"type":"string","enum":["single","basic","complex","auto","discuss"]},
                "prompt":{"type":"string","minLength":1,"maxLength":8192},"model":string,"cell":string
            }),&["mode","prompt"]));
        }
        list
    }
    fn call(&self, name: &str, input: Value) -> Result<Value, String> {
        match name {
            "layout_summary" if input == json!({}) => Ok(super::report(&self.doc, false)),
            "cell_summary" => summary(&self.doc, &CellId(args::<Cell>(input)?.cell)),
            "preview_box" | "save_box" => {
                let a: AddBox = args(input)?;
                let cell = CellId(a.cell);
                let before = summary(&self.doc, &cell)?;
                let mut draft =
                    Editor::new(sf_gds::decode(&self.doc.encode()).map_err(|e| e.to_string())?);
                draft.apply(
                    &cell,
                    Edit::Box {
                        layer: a.layer,
                        datatype: a.datatype,
                        rect: Rect {
                            min: Point {
                                x: a.x1.into(),
                                y: a.y1.into(),
                            },
                            max: Point {
                                x: a.x2.into(),
                                y: a.y2.into(),
                            },
                        },
                    },
                )?;
                let after = summary(draft.document(), &cell)?;
                let bytes = if name == "save_box" {
                    let path = self.output.as_deref().ok_or("Saving disabled")?;
                    sf_gds::save_copy(draft.document(), path)
                        .map_err(|_| "Cannot save copy. A new writable destination is required.")?
                } else {
                    0
                };
                Ok(
                    json!({"before":before,"after":after,"bytes_written":bytes,"original_unchanged":true}),
                )
            }
            "ai_consult" => {
                let cfg = self.config.as_ref().ok_or("Model access disabled")?;
                let ask: Ask = args(input)?;
                let context = ask
                    .cell
                    .map(|name| summary(&self.doc, &CellId(name)))
                    .transpose()?;
                cfg.run(
                    ask.mode,
                    &ask.prompt,
                    ask.model.as_deref(),
                    context,
                    self.remote,
                )
            }
            _ => Err("Unknown tool or invalid arguments".into()),
        }
    }
    fn rpc(&mut self, v: Value) -> Option<Value> {
        let id = v["id"].clone();
        let method = v["method"].as_str();
        if v["jsonrpc"] != "2.0"
            || method.is_none()
            || v.get("id").is_some() && !(id.is_string() || id.is_i64() || id.is_u64())
        {
            return Some(rpc_error(Value::Null, -32600, "Invalid Request"));
        }
        v.get("id")?; // Notifications never invoke tools or receive responses.
        let p = &v["params"];
        let result = match method? {
            "initialize" => {
                self.initialized = true;
                let version = p["protocolVersion"]
                    .as_str()
                    .filter(|v| matches!(*v, "2025-06-18" | "2025-03-26" | "2024-11-05"))
                    .unwrap_or("2025-11-25");
                json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"siliconforge","version":env!("CARGO_PKG_VERSION")}})
            }
            "ping" => json!({}),
            _ if !self.initialized => return Some(rpc_error(id, -32002, "Initialize first")),
            "tools/list" => json!({"tools":self.tools()}),
            "tools/call" => {
                let Some(name) = p["name"].as_str() else {
                    return Some(rpc_error(id, -32602, "Tool name required"));
                };
                if !self.tools().iter().any(|t| t["name"] == name) {
                    return Some(rpc_error(id, -32602, "Unknown or disabled tool"));
                }
                let input = p.get("arguments").cloned().unwrap_or(json!({}));
                let (failed, text) = match self.call(name, input) {
                    Ok(data) => (false, data.to_string()),
                    Err(e) => (true, e),
                };
                json!({"isError":failed,"content":[{"type":"text","text":text}]})
            }
            _ => return Some(rpc_error(id, -32601, "Method not found")),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}

pub fn serve(values: &[OsString]) -> Result<(), Failure> {
    let usage = || ("Usage", USAGE.into());
    let [input, opts @ ..] = values else {
        return Err(usage());
    };
    let mut server = Server {
        doc: load(input.as_ref())?,
        output: None,
        config: None,
        remote: false,
        initialized: false,
    };
    let mut opts = opts.iter();
    while let Some(flag) = opts.next() {
        match flag.to_str() {
            Some("--output") if server.output.is_none() => {
                server.output = Some(opts.next().ok_or_else(usage)?.into())
            }
            Some("--config") if server.config.is_none() => {
                server.config = Some(
                    Config::load(opts.next().ok_or_else(usage)?.as_ref())
                        .map_err(assistant::error)?,
                )
            }
            Some("--allow-remote") if !server.remote => server.remote = true,
            _ => return Err(usage()),
        }
    }
    if server.remote && server.config.is_none() {
        return Err(usage());
    }
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    loop {
        let mut line = vec![];
        let n = stdin
            .by_ref()
            .take(65537)
            .read_until(b'\n', &mut line)
            .map_err(io_error)?;
        if n == 0 {
            break;
        }
        if n > 65536 {
            return Err(("MCP", "Message exceeds 64 KiB".into()));
        }
        let result = match serde_json::from_slice(&line) {
            Ok(v) => server.rpc(v),
            Err(_) => Some(rpc_error(Value::Null, -32700, "Parse error")),
        };
        if let Some(response) = result {
            writeln!(stdout, "{response}")
                .and_then(|_| stdout.flush())
                .map_err(io_error)?;
        }
    }
    Ok(())
}
