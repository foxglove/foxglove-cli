//! Commands that control the running Foxglove desktop app over its local socket.

mod client;
mod descriptor;
mod input;
mod launch;
mod names;
mod open;
mod save;
mod status;
mod tool;

use std::future::Future;
use std::io::BufRead;
use std::time::Duration;

use serde::Serialize;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::api::ctrl_c_cancellation_token;
use crate::cli::AppCommand;
use crate::output::{escape_terminal_text, render_json};
use crate::Outcome;
use client::Client;
use descriptor::{Descriptor, DescriptorError, State};

/// Whether a desktop app is installed that the CLI can control.
pub(crate) fn is_available() -> bool {
    descriptor::load().is_ok()
}

/// The result of `foxglove app` when no desktop app is available.
pub(crate) fn unavailable_outcome() -> Outcome {
    let error = match descriptor::load() {
        Ok(_) => DescriptorError::Missing,
        Err(error) => error,
    };
    AppError::from(error).into_outcome()
}

pub(crate) async fn run(command: AppCommand, stdin: &mut dyn BufRead) -> Outcome {
    let result = match command {
        AppCommand::Open(args) => {
            or_interrupted(&ctrl_c_cancellation_token(), open::run(&args)).await
        }
        AppCommand::Status(args) => {
            or_interrupted(&ctrl_c_cancellation_token(), status::run(&args)).await
        }
        AppCommand::Tool(args) => tool::run(&args, stdin).await,
    };
    result.unwrap_or_else(AppError::into_outcome)
}

/// Run `work` until Ctrl+C. The work is dropped then, which removes any partial file.
async fn or_interrupted<T>(
    cancellation: &CancellationToken,
    work: impl Future<Output = Result<T, AppError>>,
) -> Result<T, AppError> {
    tokio::select! {
        // Nested calls share one token. The innermost one must report first, because it knows most.
        biased;
        result = work => result,
        () = cancellation.cancelled() => {
            Err(AppError::new(Failure::Interrupted, String::new()))
        }
    }
}

/// Connect to the app that the descriptor names. Each request ends after `request_timeout`, or at
/// `deadline` if that is earlier.
async fn connect(request_timeout: Duration, deadline: Option<Instant>) -> Result<Client, AppError> {
    let descriptor = descriptor::load()?;
    Client::connect(
        endpoint(&descriptor)?,
        descriptor.pid,
        request_timeout,
        deadline,
    )
    .await
}

fn endpoint(descriptor: &Descriptor) -> Result<&str, AppError> {
    match descriptor.state {
        State::Listening => descriptor.endpoint.as_deref().ok_or_else(|| {
            AppError::new(
                Failure::Unreachable,
                "The Foxglove desktop app did not say where to connect.".to_owned(),
            )
        }),
        State::Closed => Err(AppError::not_running()),
        State::Disabled => Err(AppError::new(
            Failure::Unavailable,
            "The CLI is not allowed to control the Foxglove desktop app.".to_owned(),
        )
        .with_hint(
            "Turn on \"Allow the CLI to control the app\" in the settings of the desktop app.",
        )),
        State::Error => Err(AppError::new(
            Failure::Unavailable,
            format!(
                "The Foxglove desktop app could not accept CLI connections: {}",
                descriptor.error.as_deref().unwrap_or("unknown error")
            ),
        )
        .with_hint("If Foxglove is open, quit it. Then open it again.")),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Failure {
    /// The app is closed.
    NotRunning,
    /// The CLI cannot reach the app now, but a later attempt can succeed.
    Unreachable,
    /// The CLI cannot reach the app until the user changes something.
    Unavailable,
    /// The app returned this error code.
    Tool(String),
    /// The app could not read the file that `app open` gave it.
    OpenFailed,
    /// The connection closed before the reply.
    ConnectionLost,
    Timeout,
    Interrupted,
    Other,
}

#[derive(Debug)]
struct AppError {
    failure: Failure,
    message: String,
    hints: Vec<String>,
}

impl AppError {
    fn new(failure: Failure, message: String) -> Self {
        Self {
            failure,
            message,
            hints: Vec::new(),
        }
    }

    fn other(message: String) -> Self {
        Self::new(Failure::Other, message)
    }

    fn tool(code: String, message: &str, hints: Vec<String>) -> Self {
        Self {
            message: format!("{code}: {message}"),
            failure: Failure::Tool(code),
            hints,
        }
    }

    fn not_running() -> Self {
        Self::new(Failure::NotRunning, "Foxglove is not running.".to_owned())
            .with_hint("Start it with `foxglove app open`.")
    }

    fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hints.push(hint.into());
        self
    }

    fn exit_code(&self) -> u8 {
        match &self.failure {
            Failure::NotRunning | Failure::Unreachable | Failure::Unavailable => 3,
            Failure::Tool(code) => match code.as_str() {
                "NO_CONSUMER" | "APP_NOT_ALLOWED" => 4,
                "APP_TAB_REQUIRED" | "APP_TAB_NOT_FOUND" => 5,
                "TOOL_TIMEOUT" => 6,
                _ => 1,
            },
            Failure::Timeout => 6,
            Failure::Interrupted => 130,
            Failure::OpenFailed | Failure::ConnectionLost | Failure::Other => 1,
        }
    }

    fn into_outcome(self) -> Outcome {
        let exit_code = self.exit_code();
        let mut lines = Vec::with_capacity(self.hints.len() + 1);
        if !self.message.is_empty() {
            lines.push(self.message);
        }
        lines.extend(hint_lines(&self.hints));
        Outcome {
            stdout: Vec::new(),
            stderr: stderr_text(&lines),
            exit_code,
        }
    }
}

impl From<DescriptorError> for AppError {
    fn from(error: DescriptorError) -> Self {
        let failure = match error {
            DescriptorError::UnsupportedSchema(_) => Failure::Unavailable,
            _ => Failure::Unreachable,
        };
        Self::new(failure, error.to_string())
    }
}

fn hint_lines(hints: &[String]) -> impl Iterator<Item = String> + '_ {
    hints.iter().map(|hint| format!("Hint: {hint}"))
}

fn stderr_text(lines: &[String]) -> Vec<u8> {
    let mut text = String::new();
    for line in lines {
        text.push_str(&escape_terminal_text(line));
        text.push('\n');
    }
    text.into_bytes()
}

/// A successful result: JSON on stdout and `notes` as lines on stderr.
fn json_outcome(value: &(impl Serialize + ?Sized), notes: &[String]) -> Result<Outcome, AppError> {
    let mut stdout = Vec::new();
    render_json(&mut stdout, value)
        .map_err(|error| AppError::other(format!("failed to render output: {error}")))?;
    Ok(Outcome {
        stdout,
        stderr: stderr_text(notes),
        exit_code: 0,
    })
}
