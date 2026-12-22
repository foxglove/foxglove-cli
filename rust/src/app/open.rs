//! `foxglove app open`: start the app or open a file in it, then wait until it is ready.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::time::Instant;

use super::client::Client;
use super::descriptor::{self, State};
use super::launch::launch;
use super::status::{app_tabs, call_status, tab_arguments, AppTab};
use super::{connect, endpoint, json_outcome, AppError, Failure};
use crate::cli::AppOpenArgs;
use crate::Outcome;

const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// The app does not answer a call when its tab reloads, so one request must not use all the time.
const POLL_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a running app can take to become ready before the CLI starts it. On Windows and Linux,
/// starting an app that runs opens a second window.
const SETTLE_TIME: Duration = Duration::from_secs(5);

/// A file to open in the app.
struct OpenFile {
    path: PathBuf,
    /// The name that the app reports for the data source.
    name: String,
}

impl OpenFile {
    fn new(path: &Path) -> Result<Self, AppError> {
        let failed = |error: &dyn std::fmt::Display| {
            AppError::other(format!("Failed to open {}: {error}", path.display()))
        };
        // The app reports the name of the file that a symlink points to. On Windows,
        // `canonicalize` returns a `\\?\` path, which the app does not accept.
        let resolved = if cfg!(windows) {
            std::path::absolute(path)
        } else {
            std::fs::canonicalize(path)
        }
        .map_err(|error| failed(&error))?;
        if !std::fs::metadata(&resolved)
            .map_err(|error| failed(&error))?
            .is_file()
        {
            return Err(failed(&"not a file"));
        }
        // The app does not report a file that it cannot read.
        std::fs::File::open(&resolved).map_err(|error| failed(&error))?;
        let name = resolved
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            path: resolved,
            name,
        })
    }

    /// Whether the app opens the file as a data source in a new tab. An extension installs in the
    /// current tab.
    fn is_recording(&self) -> bool {
        !self
            .path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("foxe"))
    }
}

pub(super) async fn run(args: &AppOpenArgs) -> Result<Outcome, AppError> {
    let file = args.file.as_deref().map(OpenFile::new).transpose()?;
    let path = file.as_ref().map(|file| file.path.as_path());
    let timeout = Duration::from_secs(args.timeout);
    let descriptor = descriptor::load()?;
    if descriptor.state == State::Disabled && path.is_some() {
        launch(&descriptor, path, Instant::now() + timeout).await?;
    }
    let known_tabs = match endpoint(&descriptor) {
        Ok(_) => match check_running_app(file.is_some()).await? {
            RunningApp::Ready(outcome) => return Ok(outcome),
            RunningApp::Start { known_tabs } => known_tabs,
        },
        Err(error) if is_final(&error) => return Err(error),
        Err(_) => HashSet::new(),
    };

    let deadline = Instant::now() + timeout;
    launch(&descriptor, path, deadline).await?;
    let recording = file.filter(OpenFile::is_recording);
    loop {
        let cause = match poll(recording.as_ref(), &known_tabs, deadline).await {
            Ok(Some(outcome)) => return Ok(outcome),
            Ok(None) => AppError::other("No new tab has the file open.".to_owned())
                .with_hint("Look at the app to see if it opened the file, then try again."),
            Err(error) if is_final(&error) => return Err(error),
            Err(error) => error,
        };
        if Instant::now() + POLL_INTERVAL >= deadline {
            return Err(timed_out(args.timeout, recording.as_ref(), cause));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Whether waiting cannot help.
fn is_final(error: &AppError) -> bool {
    match &error.failure {
        Failure::Unavailable | Failure::OpenFailed => true,
        Failure::Tool(code) => code == "APP_NOT_ALLOWED",
        _ => false,
    }
}

fn timed_out(seconds: u64, recording: Option<&OpenFile>, cause: AppError) -> AppError {
    let message = match recording {
        Some(file) => format!(
            "Foxglove did not report {} as open within {seconds} s.",
            file.name
        ),
        None => format!("Foxglove was not ready within {seconds} s."),
    };
    AppError {
        failure: Failure::Timeout,
        message: format!("{message} Last result: {}", cause.message),
        // The hint of a closed app is to run this command.
        hints: if cause.failure == Failure::NotRunning {
            Vec::new()
        } else {
            cause.hints
        },
    }
}

/// What to do with an app that accepts connections.
enum RunningApp {
    Ready(Outcome),
    Start {
        /// The tabs that are ready now, which cannot be the new tab for the file.
        known_tabs: HashSet<String>,
    },
}

async fn check_running_app(has_file: bool) -> Result<RunningApp, AppError> {
    let deadline = Instant::now() + SETTLE_TIME;
    loop {
        match read_status(deadline).await {
            Ok((_, tabs)) if has_file => {
                return Ok(RunningApp::Start {
                    known_tabs: tabs.into_iter().map(|tab| tab.tab_id).collect(),
                })
            }
            Ok((_, tabs)) => return ready(None, &tabs).map(RunningApp::Ready),
            Err(error) if is_final(&error) => return Err(error),
            Err(error) => {
                let no_tab = matches!(&error.failure, Failure::Tool(code) if code == "NO_CONSUMER");
                if error.failure == Failure::NotRunning
                    || (has_file && no_tab)
                    || Instant::now() + POLL_INTERVAL >= deadline
                {
                    return Ok(RunningApp::Start {
                        known_tabs: HashSet::new(),
                    });
                }
            }
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn read_status(deadline: Instant) -> Result<(Client, Vec<AppTab>), AppError> {
    let mut client = connect(POLL_REQUEST_TIMEOUT, Some(deadline)).await?;
    let status = call_status(&mut client, None).await?;
    let tabs = app_tabs(&status)?;
    Ok((client, tabs))
}

/// Check once if the app is ready and, for a recording, if a new tab has it open.
async fn poll(
    recording: Option<&OpenFile>,
    known_tabs: &HashSet<String>,
    deadline: Instant,
) -> Result<Option<Outcome>, AppError> {
    let (mut client, tabs) = read_status(deadline).await?;
    let Some(recording) = recording else {
        return ready(None, &tabs).map(Some);
    };
    for tab in tabs.iter().filter(|tab| !known_tabs.contains(&tab.tab_id)) {
        match has_open(&mut client, &tab.tab_id, recording).await {
            Ok(true) => return ready(Some(&tab.tab_id), &tabs).map(Some),
            Ok(false) => {}
            Err(error) if is_final(&error) => return Err(error),
            // The tab is not ready yet. A tab that does not answer must not hide the next one.
            Err(error) => match error.failure {
                Failure::Tool(_) => {}
                Failure::Timeout => {
                    client = connect(POLL_REQUEST_TIMEOUT, Some(deadline)).await?;
                }
                _ => return Err(error),
            },
        }
    }
    Ok(None)
}

async fn has_open(client: &mut Client, tab: &str, file: &OpenFile) -> Result<bool, AppError> {
    let info = client
        .call_tool("client__get_data_source_info", &tab_arguments(Some(tab)))
        .await?;
    // An old tab can also look new, because only ready tabs are listed, and it can restore its own
    // recording. So the state of a tab counts only when the tab has this file.
    let has_file = info.data["sources"]
        .as_array()
        .is_some_and(|sources| sources.iter().any(|source| source["name"] == file.name));
    if !has_file {
        return Ok(false);
    }
    let status = call_status(client, Some(tab)).await?;
    let source_state = &status["data"]["sourceState"];
    match source_state["presence"].as_str() {
        Some("PRESENT" | "BUFFERING") => Ok(true),
        Some("ERROR") => {
            let reason = source_state["rangeReadError"]
                .as_str()
                .unwrap_or("see the problems that the app shows");
            Err(AppError::new(
                Failure::OpenFailed,
                format!("Foxglove could not open {}: {reason}", file.name),
            ))
        }
        _ => Ok(false),
    }
}

fn ready(tab: Option<&str>, tabs: &[AppTab]) -> Result<Outcome, AppError> {
    let tab = tab.or(match tabs {
        [only] => Some(&only.tab_id),
        _ => None,
    });
    let mut result = json!({ "appTabs": tabs });
    if let Some(tab) = tab {
        result["tabId"] = Value::from(tab);
    }
    json_outcome(&result, &[])
}
