//! A stand-in for the desktop app: a descriptor file and an MCP server on a local socket.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use super::Workspace;

pub enum Answer {
    /// The tool's result envelope.
    Envelope(Value),
    /// A successful envelope and a base64 image.
    Image(Value, String),
    /// A complete line in place of the JSON-RPC reply.
    Line(String),
    Close,
    #[cfg_attr(windows, allow(dead_code))]
    Silence,
}

impl Answer {
    pub fn ok(data: Value) -> Self {
        let mut envelope = json!({ "ok": true });
        envelope["data"] = data;
        Self::Envelope(envelope)
    }

    pub fn error(code: &str) -> Self {
        Self::Envelope(json!({
            "ok": false, "error": code, "message": "It failed.", "hints": ["Call client__echo again."]
        }))
    }
}

type Handler = Box<dyn FnMut(&str, &Value) -> Answer + Send>;

struct Shared {
    tools: Value,
    handler: Mutex<Handler>,
    calls: Mutex<Vec<(String, Value)>>,
}

pub struct FakeApp {
    pub endpoint: String,
    shared: Arc<Shared>,
    _runtime: tokio::runtime::Runtime,
}

impl FakeApp {
    /// Listen, and write a descriptor that says so.
    pub fn start(
        workspace: &Workspace,
        tools: Value,
        handler: impl FnMut(&str, &Value) -> Answer + Send + 'static,
    ) -> Self {
        let app = Self::start_without_descriptor(workspace, tools, handler);
        write_descriptor(workspace, &listening(workspace, &app.endpoint));
        app
    }

    pub fn start_without_descriptor(
        workspace: &Workspace,
        tools: Value,
        handler: impl FnMut(&str, &Value) -> Answer + Send + 'static,
    ) -> Self {
        let endpoint = endpoint(workspace);
        let shared = Arc::new(Shared {
            tools,
            handler: Mutex::new(Box::new(handler)),
            calls: Mutex::new(Vec::new()),
        });
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _guard = runtime.enter();
        listen(&endpoint, Arc::clone(&shared));
        Self {
            endpoint,
            shared,
            _runtime: runtime,
        }
    }

    /// The name and arguments of each tool call since the last time.
    pub fn take_calls(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.shared.calls.lock().unwrap())
    }
}

fn endpoint(workspace: &Workspace) -> String {
    if cfg!(windows) {
        let name = workspace.0.file_name().unwrap().to_str().unwrap();
        format!(r"\\.\pipe\{name}")
    } else {
        workspace.0.join("app.sock").to_str().unwrap().to_owned()
    }
}

#[cfg(unix)]
fn listen(endpoint: &str, shared: Arc<Shared>) {
    let listener = tokio::net::UnixListener::bind(endpoint).unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve(stream, Arc::clone(&shared)));
        }
    });
}

#[cfg(windows)]
fn listen(endpoint: &str, shared: Arc<Shared>) {
    use tokio::net::windows::named_pipe::ServerOptions;

    let mut server = ServerOptions::new().create(endpoint).unwrap();
    let endpoint = endpoint.to_owned();
    tokio::spawn(async move {
        while server.connect().await.is_ok() {
            let next = ServerOptions::new().create(&endpoint).unwrap();
            let stream = std::mem::replace(&mut server, next);
            tokio::spawn(serve(stream, Arc::clone(&shared)));
        }
    });
}

async fn serve(stream: impl AsyncRead + AsyncWrite + Unpin, shared: Arc<Shared>) {
    let mut stream = BufReader::new(stream);
    let mut initialized = false;
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).await.unwrap_or_default() == 0 {
            return;
        }
        let request: Value = serde_json::from_str(&line).unwrap();
        let params = &request["params"];
        let result = match request["method"].as_str().unwrap() {
            "initialize" => {
                assert_eq!(params["protocolVersion"], "2025-06-18");
                assert_eq!(params["clientInfo"]["name"], "foxglove-cli");
                json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {} })
            }
            "notifications/initialized" => {
                initialized = true;
                continue;
            }
            "tools/list" => {
                assert!(initialized);
                json!({ "tools": shared.tools })
            }
            "tools/call" => {
                assert!(initialized);
                let name = params["name"].as_str().unwrap();
                let arguments = &params["arguments"];
                shared
                    .calls
                    .lock()
                    .unwrap()
                    .push((name.to_owned(), arguments.clone()));
                let answer = (shared.handler.lock().unwrap())(name, arguments);
                match answer {
                    Answer::Envelope(envelope) => {
                        json!({ "content": [{ "type": "text", "text": envelope.to_string() }] })
                    }
                    Answer::Image(data, image) => json!({ "content": [
                        { "type": "text", "text": json!({ "ok": true, "data": data }).to_string() },
                        { "type": "image", "data": image, "mimeType": "image/png" },
                    ]}),
                    Answer::Line(line) => {
                        let _ = stream.write_all(format!("{line}\n").as_bytes()).await;
                        let _ = stream.flush().await;
                        continue;
                    }
                    Answer::Close => return,
                    Answer::Silence => continue,
                }
            }
            method => panic!("unexpected method {method}"),
        };
        // The CLI must skip notifications, and requests from the app that use the same ID.
        let messages = [
            json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" }),
            json!({ "jsonrpc": "2.0", "id": request["id"], "method": "ping" }),
            json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }),
        ];
        for message in messages {
            if stream
                .write_all(format!("{message}\n").as_bytes())
                .await
                .is_err()
            {
                return;
            }
        }
        let _ = stream.flush().await;
    }
}

pub fn descriptor_path(workspace: &Workspace) -> PathBuf {
    workspace.0.join(".foxglove").join("app.json")
}

/// A descriptor with a `state` and an executable that exists.
pub fn descriptor(state: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "appVersion": "2.60.0",
        "executablePath": std::env::current_exe().unwrap(),
        "bundlePath": null,
        "pid": std::process::id(),
        "state": state,
        "endpoint": null,
        "error": null,
        "futureField": true,
    })
}

pub fn listening(workspace: &Workspace, endpoint: &str) -> Value {
    let mut value = descriptor("listening");
    value["endpoint"] = endpoint.into();
    let script = workspace.0.join("Foxglove App");
    if script.exists() {
        value["executablePath"] = script.to_str().unwrap().into();
    }
    value
}

pub fn write_descriptor(workspace: &Workspace, value: &Value) {
    let path = descriptor_path(workspace);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, value.to_string()).unwrap();
}
