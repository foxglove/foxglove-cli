//! `foxglove app status`, and the tab list that other commands read from the same tool.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::client::{Client, REQUEST_TIMEOUT};
use super::input::TAB_FIELD;
use super::{connect, json_outcome, AppError};
use crate::cli::{AppStatusArgs, AppStatusFormat};
use crate::output::{escape_terminal_text, render_table};
use crate::Outcome;

/// A tab that is ready to run tools.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AppTab {
    pub(super) tab_id: String,
    #[serde(default)]
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layout_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layout_id: Option<String>,
    #[serde(default)]
    is_active: bool,
    #[serde(default)]
    window_id: i64,
    #[serde(default)]
    window_focused: bool,
}

/// Call the status tool, for one tab or, when only one is open, for that tab.
pub(super) async fn call_status(client: &mut Client, tab: Option<&str>) -> Result<Value, AppError> {
    let reply = client
        .call_tool("client__status", &tab_arguments(tab))
        .await?;
    Ok(reply.data)
}

pub(super) fn tab_arguments(tab: Option<&str>) -> Map<String, Value> {
    tab.map(|tab| (TAB_FIELD.to_owned(), tab.into()))
        .into_iter()
        .collect()
}

pub(super) fn app_tabs(status: &Value) -> Result<Vec<AppTab>, AppError> {
    Vec::deserialize(&status["appTabs"]).map_err(|error| {
        AppError::other(format!(
            "Foxglove sent a tab list that the CLI cannot read: {error}"
        ))
    })
}

pub(super) async fn run(args: &AppStatusArgs) -> Result<Outcome, AppError> {
    let mut client = connect(REQUEST_TIMEOUT, None).await?;
    let mut status = call_status(&mut client, None).await?;
    let tabs = app_tabs(&status)?;
    // With several tabs, the first reply has only the tab list.
    if tabs.len() > 1 {
        let tab = tabs.iter().find(|tab| tab.is_active).unwrap_or(&tabs[0]);
        status = call_status(&mut client, Some(&tab.tab_id)).await?;
    }
    match args.format {
        AppStatusFormat::Json => json_outcome(
            &json!({
                "appVersion": status["data"]["appVersion"],
                "account": status["account"],
                "view": status["view"],
                "viewName": status["name"],
                "viewTab": status["tab"],
                "sourceState": status["data"]["sourceState"],
                "appTabs": tabs,
            }),
            &[],
        ),
        AppStatusFormat::Table => table(&status, &tabs),
    }
}

fn table(status: &Value, tabs: &[AppTab]) -> Result<Outcome, AppError> {
    let mut text = String::new();
    for (label, value) in [
        ("App version", &status["data"]["appVersion"]),
        ("Account", &status["account"]["email"]),
        ("Organization", &status["account"]["organization"]),
        ("View", &status["name"]),
    ] {
        let value = escape_terminal_text(value.as_str().unwrap_or("unknown"));
        let _ = writeln!(text, "{label}: {value}");
    }
    text.push('\n');
    let rows = tabs
        .iter()
        .map(|tab| {
            vec![
                tab.tab_id.clone(),
                tab.title.clone(),
                tab.layout_name.clone().unwrap_or_default(),
                tab.window_id.to_string(),
                tab.is_active.to_string(),
            ]
        })
        .collect::<Vec<_>>();
    let mut stdout = text.into_bytes();
    render_table(
        &mut stdout,
        &["Tab ID", "Title", "Layout", "Window", "Active"],
        &rows,
    )
    .map_err(|error| AppError::other(format!("failed to render output: {error}")))?;
    Ok(Outcome::success(stdout))
}
