//! A client for the app's local socket: MCP JSON-RPC, one JSON message on each line.

use std::io;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::time::Instant;

use super::{names, AppError, Failure};

/// The app closes the connection after a longer request line.
const MAX_REQUEST_BYTES: usize = 10 * 1024 * 1024;
/// Leaves room for a full-size screenshot, which is one line of base64.
const MAX_REPLY_BYTES: u64 = 128 * 1024 * 1024;
/// Longer than the 60 seconds after which the app itself stops waiting for a tool.
pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(70);
const PROTOCOL_VERSION: &str = "2025-06-18";

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// One entry of `tools/list`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Tool {
    pub(super) name: String,
    #[serde(default)]
    pub(super) description: String,
    #[serde(default)]
    pub(super) input_schema: Value,
    #[serde(default)]
    pub(super) annotations: Value,
    #[serde(default, rename = "_meta")]
    pub(super) meta: Value,
}

/// The result of a tool that succeeded.
#[derive(Debug)]
pub(super) struct ToolReply {
    pub(super) data: Value,
    pub(super) hints: Vec<String>,
    /// The tab that ran the tool.
    pub(super) tab_id: Option<String>,
    /// The base64 text of the MCP image block.
    pub(super) image: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Envelope {
    ok: bool,
    data: Value,
    hints: Vec<String>,
    target: Option<Target>,
    error: String,
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Target {
    tab_id: String,
}

#[derive(Deserialize)]
struct CallResult {
    content: Vec<ContentBlock>,
}

#[derive(Deserialize)]
struct ContentBlock {
    #[serde(rename = "type")]
    kind: String,
    text: Option<String>,
    data: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    id: Option<Value>,
    method: Option<String>,
    result: Option<Value>,
    error: Option<RpcError>,
}

#[derive(Deserialize)]
struct RpcError {
    message: String,
    data: Option<Value>,
}

pub(super) struct Client {
    stream: BufReader<Box<dyn Stream>>,
    next_id: u64,
    request_timeout: Duration,
    deadline: Option<Instant>,
}

impl Client {
    /// Connect to the app that runs as `pid` and complete the MCP handshake. Each request ends
    /// after `request_timeout`, or at `deadline` if that is earlier. Do not use the client after a
    /// timeout, because part of a reply can be lost.
    pub(super) async fn connect(
        endpoint: &str,
        pid: u32,
        request_timeout: Duration,
        deadline: Option<Instant>,
    ) -> Result<Self, AppError> {
        let limit = request_limit(request_timeout, deadline);
        let stream = tokio::time::timeout_at(limit, open_stream(endpoint, pid))
            .await
            .map_err(|_| timed_out("the connection"))?
            .map_err(|error| connect_error(&error))?;
        let mut client = Self {
            stream: BufReader::new(stream),
            next_id: 1,
            request_timeout,
            deadline,
        };
        let params = json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "foxglove-cli", "version": crate::runtime::version() },
        });
        client.request("initialize", &params).await?;
        client
            .send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await?;
        Ok(client)
    }

    pub(super) async fn list_tools(&mut self) -> Result<Vec<Tool>, AppError> {
        #[derive(Deserialize)]
        struct ToolList {
            tools: Vec<Tool>,
        }
        let result = self.request("tools/list", &json!({})).await?;
        let mut tools = serde_json::from_value::<ToolList>(result)
            .map_err(|error| malformed("tools/list", &error))?
            .tools;
        for tool in &mut tools {
            tool.description = names::shorten(&tool.description);
            names::shorten_all(&mut tool.input_schema);
        }
        Ok(tools)
    }

    pub(super) async fn call_tool(
        &mut self,
        name: &str,
        arguments: &Map<String, Value>,
    ) -> Result<ToolReply, AppError> {
        let params = json!({ "name": name, "arguments": arguments });
        let result = self.request("tools/call", &params).await?;
        let mut reply = parse_call_result(result)?;
        names::shorten_result(name, &mut reply.data);
        Ok(reply)
    }

    async fn request(&mut self, method: &str, params: &Value) -> Result<Value, AppError> {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let limit = request_limit(self.request_timeout, self.deadline);
        tokio::time::timeout_at(limit, async {
            self.send(&request).await?;
            self.receive(id).await
        })
        .await
        .unwrap_or_else(|_| Err(timed_out(method)))
    }

    async fn send(&mut self, message: &Value) -> Result<(), AppError> {
        let mut line = message.to_string();
        line.push('\n');
        if line.len() > MAX_REQUEST_BYTES {
            return Err(AppError::other(format!(
                "The input is too large: the request has {} bytes, and Foxglove accepts {MAX_REQUEST_BYTES}.",
                line.len()
            )));
        }
        self.stream
            .write_all(line.as_bytes())
            .await
            .map_err(|error| connection_lost(&error))
    }

    async fn receive(&mut self, id: u64) -> Result<Value, AppError> {
        loop {
            let mut line = Vec::new();
            (&mut self.stream)
                .take(MAX_REPLY_BYTES)
                .read_until(b'\n', &mut line)
                .await
                .map_err(|error| connection_lost(&error))?;
            if line.last() != Some(&b'\n') {
                if line.len() as u64 == MAX_REPLY_BYTES {
                    return Err(AppError::other(format!(
                        "Foxglove sent a reply longer than {MAX_REPLY_BYTES} bytes."
                    )));
                }
                return Err(connection_lost(&io::ErrorKind::UnexpectedEof.into()));
            }
            let message: Message =
                serde_json::from_slice(&line).map_err(|error| malformed("JSON-RPC", &error))?;
            // Notifications and requests from the app have a method. The app can use any ID for
            // its own requests.
            if message.method.is_some() || message.id != Some(id.into()) {
                continue;
            }
            return match (message.result, message.error) {
                (_, Some(error)) => Err(rpc_error(error)),
                (Some(result), None) => Ok(result),
                (None, None) => Err(AppError::other(
                    "Foxglove sent a reply with no result.".to_owned(),
                )),
            };
        }
    }
}

fn request_limit(timeout: Duration, deadline: Option<Instant>) -> Instant {
    let limit = Instant::now() + timeout;
    deadline.map_or(limit, |deadline| limit.min(deadline))
}

fn timed_out(what: &str) -> AppError {
    AppError::new(
        Failure::Timeout,
        format!("Foxglove did not answer {what} in time."),
    )
}

fn parse_call_result(result: Value) -> Result<ToolReply, AppError> {
    let CallResult { content } =
        serde_json::from_value(result).map_err(|error| malformed("tools/call", &error))?;
    let mut text = None;
    let mut image = None;
    for block in content {
        match block.kind.as_str() {
            "text" if text.is_none() => text = block.text,
            "image" if image.is_none() => image = block.data,
            _ => {}
        }
    }
    let text = text.ok_or_else(|| {
        AppError::other("Foxglove sent a tool result with no text block.".to_owned())
    })?;
    let envelope: Envelope =
        serde_json::from_str(&text).map_err(|error| malformed("tool", &error))?;
    if !envelope.ok {
        if envelope.error.is_empty() {
            return Err(AppError::other(
                "Foxglove sent a tool result that is not valid.".to_owned(),
            ));
        }
        return Err(AppError::tool(
            envelope.error,
            &names::shorten(&envelope.message),
            shorten_hints(&envelope.hints),
        ));
    }
    Ok(ToolReply {
        data: envelope.data,
        hints: shorten_hints(&envelope.hints),
        tab_id: envelope.target.map(|target| target.tab_id),
        image,
    })
}

fn shorten_hints(hints: &[String]) -> Vec<String> {
    hints.iter().map(|hint| names::shorten(hint)).collect()
}

/// The app reports denied access as a JSON-RPC error that holds the same fields as a failed tool.
fn rpc_error(error: RpcError) -> AppError {
    let envelope = error
        .data
        .and_then(|data| serde_json::from_value::<Envelope>(data).ok())
        .filter(|envelope| !envelope.error.is_empty());
    match envelope {
        Some(envelope) => AppError::tool(
            envelope.error,
            &names::shorten(&envelope.message),
            shorten_hints(&envelope.hints),
        ),
        None => AppError::other(format!(
            "Foxglove returned an error: {}",
            names::shorten(&error.message)
        )),
    }
}

fn malformed(what: &str, error: &serde_json::Error) -> AppError {
    AppError::other(format!(
        "Foxglove sent a {what} reply that the CLI cannot read: {error}"
    ))
}

fn connection_lost(error: &io::Error) -> AppError {
    AppError::new(
        Failure::ConnectionLost,
        format!("The connection to Foxglove closed before the reply: {error}"),
    )
}

fn connect_error(error: &io::Error) -> AppError {
    match error.kind() {
        io::ErrorKind::PermissionDenied => AppError::new(
            Failure::Unavailable,
            format!("Permission denied when connecting to Foxglove ({error})."),
        )
        .with_hint("An agent sandbox can block this connection. Allow it, or run the command outside the sandbox."),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => AppError::not_running(),
        _ => AppError::new(
            Failure::Unreachable,
            format!("Failed to connect to Foxglove: {error}"),
        ),
    }
}

#[cfg(unix)]
async fn open_stream(endpoint: &str, _pid: u32) -> io::Result<Box<dyn Stream>> {
    Ok(Box::new(tokio::net::UnixStream::connect(endpoint).await?))
}

/// Open the app's named pipe. After the app crashes, any user of the computer can create a pipe
/// with the same name. So check that the app owns the pipe before anything is sent, and do not let
/// the pipe's server act as the user.
#[cfg(windows)]
async fn open_stream(endpoint: &str, pid: u32) -> io::Result<Box<dyn Stream>> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::OwnedHandle;

    use interprocess::os::windows::named_pipe::{pipe_mode, tokio::DuplexPipeStream};

    const ERROR_PIPE_BUSY: i32 = 231;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;

    let limit = Instant::now() + Duration::from_secs(2);
    let pipe = loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(endpoint)
        {
            Err(error)
                if error.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < limit =>
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            result => break result?,
        }
    };
    let stream = DuplexPipeStream::<pipe_mode::Bytes>::try_from(OwnedHandle::from(pipe))
        .map_err(|error| error.cause.unwrap_or_else(|| io::ErrorKind::Other.into()))?;
    if stream.server_process_id()? != pid {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(Box::new(stream))
}
