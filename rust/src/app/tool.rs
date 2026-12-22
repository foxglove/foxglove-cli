//! `foxglove app tool`: list, describe and call the app's tools.

use std::fmt::Write as _;
use std::io::{BufRead, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use super::client::{Client, Tool, ToolReply, REQUEST_TIMEOUT};
use super::input::{self, TAB_FIELD};
use super::{connect, hint_lines, json_outcome, or_interrupted, save, AppError, Failure};
use crate::api::ctrl_c_cancellation_token;
use crate::cli::AppToolArgs;
use crate::output::{escape_terminal_text, Format};
use crate::records::{format_output, Record};
use crate::Outcome;

/// Tool names start with this. Users can leave it out.
const NAME_PREFIX: &str = "client__";
const CLI_META_KEY: &str = "foxglove.dev/cli";
/// How long the app holds one request for the status of a job that is not finished.
const JOB_WAIT_MS: u64 = 30_000;
/// The shortest time between two such requests, for a status that the app does not wait on.
const JOB_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// clap uses the same threshold for its suggestions.
const SUGGESTION_THRESHOLD: f64 = 0.7;

/// What `--output` saves. Without this, a tool saves its `data`.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum ToolOutput {
    Image,
    Json {
        path: String,
    },
    Download {
        path: String,
    },
    #[serde(rename_all = "camelCase")]
    Job {
        tool: String,
        id_field: String,
    },
}

/// How to save a result, checked before the tool runs.
enum Save {
    Nothing,
    Data(PathBuf),
    Json(PathBuf, String),
    /// Without a path, the image goes to the temporary folder.
    Image(Option<PathBuf>),
    Download(PathBuf, String),
    Job(Job),
}

struct Job {
    file: PathBuf,
    tool: String,
    id_field: String,
    url_path: String,
}

#[derive(Serialize)]
struct ToolSummary<'a> {
    name: &'a str,
    description: &'a str,
}

impl Record for ToolSummary<'_> {
    fn headers() -> &'static [&'static str] {
        &["Name", "Description"]
    }

    fn fields(&self) -> Vec<String> {
        vec![
            self.name.to_owned(),
            first_sentence(self.description).to_owned(),
        ]
    }
}

pub(super) async fn run(args: &AppToolArgs, stdin: &mut dyn BufRead) -> Result<Outcome, AppError> {
    // Read files and stdin before the Ctrl+C listener starts, because it cannot stop a read.
    let arguments = input::read_input(args.input.as_deref(), stdin)?;
    let fields = input::read_fields(&args.field)?;
    let cancellation = ctrl_c_cancellation_token();
    or_interrupted(&cancellation, async {
        let mut client = connect(REQUEST_TIMEOUT, None).await?;
        let tools = client.list_tools().await?;
        match &args.name {
            None => Ok(list(&tools, args.format)),
            Some(name) if args.help => describe(find_tool(&tools, name)?, args.json),
            Some(name) => {
                let tool = find_tool(&tools, name)?;
                call(
                    &mut client,
                    &tools,
                    tool,
                    arguments,
                    fields,
                    args,
                    &cancellation,
                )
                .await
            }
        }
    })
    .await
}

fn list(tools: &[Tool], format: Format) -> Outcome {
    let summaries = tools
        .iter()
        .map(|tool| ToolSummary {
            name: &tool.name,
            description: &tool.description,
        })
        .collect::<Vec<_>>();
    format_output(&summaries, format)
}

async fn call(
    client: &mut Client,
    tools: &[Tool],
    tool: &Tool,
    mut arguments: Map<String, Value>,
    fields: Vec<(&str, String)>,
    args: &AppToolArgs,
    cancellation: &CancellationToken,
) -> Result<Outcome, AppError> {
    input::add_fields(tool, &mut arguments, fields, args.tab.as_deref())?;
    let save = plan_save(tools, tool, args.output.as_deref())?;
    let reply = client
        .call_tool(&tool.name, &arguments)
        .await
        .map_err(|error| match error.failure {
            Failure::ConnectionLost | Failure::Timeout => error.with_hint("The call may have run."),
            _ => error,
        })?;
    let mut notes = hint_lines(&reply.hints).collect::<Vec<_>>();
    let data = match save {
        Save::Nothing => reply.data,
        Save::Data(file) => {
            save::write_new(&file, &file_contents(&reply.data)?)?;
            with_saved_file(json!({}), &file)
        }
        Save::Json(file, path) => {
            let mut data = reply.data;
            let value = take_at(&mut data, &path).ok_or_else(|| missing_value(&path, &data))?;
            save::write_new(&file, &file_contents(&value)?)?;
            with_saved_file(data, &file)
        }
        Save::Image(file) => save_image(reply, file, &mut notes)?,
        Save::Download(file, path) => save_download(reply.data, &file, &path, &mut notes).await?,
        Save::Job(job) => {
            follow_job(
                client,
                &job,
                reply,
                args.tab.as_deref(),
                &mut notes,
                cancellation,
            )
            .await?
        }
    };
    json_outcome(&data, &notes)
}

fn plan_save(tools: &[Tool], tool: &Tool, file: Option<&Path>) -> Result<Save, AppError> {
    let Some(file) = file else {
        // An output that this CLI does not know matters only when the user asks for a file.
        return Ok(match tool_output(tool) {
            Ok(Some(ToolOutput::Image)) => Save::Image(None),
            _ => Save::Nothing,
        });
    };
    save::check_target(file)?;
    let file = file.to_owned();
    Ok(match tool_output(tool)? {
        None => Save::Data(file),
        Some(ToolOutput::Image) => Save::Image(Some(file)),
        Some(ToolOutput::Json { path }) => Save::Json(file, path),
        Some(ToolOutput::Download { path }) => Save::Download(file, path),
        Some(ToolOutput::Job { tool, id_field }) => {
            let status_tool = tools.iter().find(|candidate| candidate.name == tool);
            match status_tool.map(tool_output).transpose()?.flatten() {
                Some(ToolOutput::Download { path }) => Save::Job(Job {
                    file,
                    tool,
                    id_field,
                    url_path: path,
                }),
                _ => return Err(unknown_output()),
            }
        }
    })
}

fn tool_output(tool: &Tool) -> Result<Option<ToolOutput>, AppError> {
    match &tool.meta[CLI_META_KEY]["output"] {
        Value::Null => Ok(None),
        output => ToolOutput::deserialize(output)
            .map(Some)
            .map_err(|_| unknown_output()),
    }
}

fn unknown_output() -> AppError {
    AppError::other(
        "This CLI cannot save the result of this tool. Update the Foxglove CLI.".to_owned(),
    )
}

/// The bytes that a file gets for `value`: a string as text, any other value as formatted JSON.
fn file_contents(value: &Value) -> Result<Vec<u8>, AppError> {
    if let Value::String(text) = value {
        return Ok(text.clone().into_bytes());
    }
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| AppError::other(format!("Failed to format the result: {error}")))?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Add the absolute path of the saved file to the result.
fn with_saved_file(data: Value, file: &Path) -> Value {
    let mut fields = match data {
        Value::Object(fields) => fields,
        _ => Map::new(),
    };
    let file = std::path::absolute(file).unwrap_or_else(|_| file.to_owned());
    fields.insert("savedTo".to_owned(), file.to_string_lossy().into());
    fields.into()
}

/// Look up a dot path such as `video.url`. A null value counts as absent.
fn value_at<'a>(data: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .try_fold(data, |value, key| value.get(key))
        .filter(|value| !value.is_null())
}

/// Remove and return the value at a dot path.
fn take_at(data: &mut Value, path: &str) -> Option<Value> {
    let (parent, key) = match path.rsplit_once('.') {
        Some((parent, key)) => (
            parent
                .split('.')
                .try_fold(data, |value, key| value.get_mut(key))?,
            key,
        ),
        None => (data, path),
    };
    parent
        .as_object_mut()?
        .remove(key)
        .filter(|value| !value.is_null())
}

fn missing_value(path: &str, data: &Value) -> AppError {
    let status = data["status"]
        .as_str()
        .map(|status| format!(" The status is {status:?}."))
        .unwrap_or_default();
    AppError::other(format!(
        "The result has no {path}, so no file was saved.{status}"
    ))
}

fn save_image(
    reply: ToolReply,
    file: Option<PathBuf>,
    notes: &mut Vec<String>,
) -> Result<Value, AppError> {
    let Some(image) = reply.image else {
        return Err(AppError::other(
            "The result has no image, so no file was saved.".to_owned(),
        ));
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(image)
        .map_err(|error| AppError::other(format!("Foxglove sent an invalid image: {error}")))?;
    let file = if let Some(file) = file {
        save::write_new(&file, &bytes)?;
        notes.extend(extension_warning(&file, Some("image/png")));
        file
    } else {
        save::write_temporary(&bytes, "png")?
    };
    Ok(with_saved_file(reply.data, &file))
}

async fn save_download(
    data: Value,
    file: &Path,
    url_path: &str,
    notes: &mut Vec<String>,
) -> Result<Value, AppError> {
    let url = value_at(&data, url_path)
        .and_then(Value::as_str)
        .ok_or_else(|| missing_value(url_path, &data))?;
    save::download(url, file).await?;
    let mime_type = match url_path.rsplit_once('.') {
        Some((parent, _)) => value_at(&data, parent),
        None => Some(&data),
    }
    .and_then(|parent| parent["mimeType"].as_str());
    notes.extend(extension_warning(file, mime_type));
    Ok(with_saved_file(data, file))
}

/// Wait for a job to finish and save its result. Every error also says how to get the result
/// later, unless the job itself failed.
async fn follow_job(
    client: &mut Client,
    job: &Job,
    started: ToolReply,
    tab: Option<&str>,
    notes: &mut Vec<String>,
    cancellation: &CancellationToken,
) -> Result<Value, AppError> {
    let id = started.data[job.id_field.as_str()]
        .as_str()
        .ok_or_else(|| missing_value(&job.id_field, &started.data))?;
    let tab = started.tab_id.as_deref().or(tab);
    let mut recovery = format!(
        "{}: {id}. Get the result later with `foxglove app tool {} --field {}={id}",
        job.id_field,
        short_name(&job.tool),
        job.id_field
    );
    if let Some(tab) = tab {
        let _ = write!(recovery, " --tab {tab}");
    }
    recovery.push_str(" --output <file>`.");

    let mut arguments = Map::new();
    arguments.insert(job.id_field.clone(), id.into());
    arguments.insert("waitMs".to_owned(), JOB_WAIT_MS.into());
    if let Some(tab) = tab {
        arguments.insert(TAB_FIELD.to_owned(), tab.into());
    }
    let finished = or_interrupted(cancellation, wait_for_job(client, &job.tool, &arguments))
        .await
        .map_err(|error| error.with_hint(recovery.as_str()))?;
    notes.extend(hint_lines(&finished.hints));
    let status = finished.data["status"].as_str().unwrap_or_default();
    if status != "completed" {
        let reason = finished.data["error"].as_str().unwrap_or("no reason given");
        return Err(AppError::other(format!(
            "The job {id} has the status {status:?}: {reason}"
        )));
    }
    or_interrupted(
        cancellation,
        save_download(finished.data, &job.file, &job.url_path, notes),
    )
    .await
    .map_err(|error| error.with_hint(recovery))
}

async fn wait_for_job(
    client: &mut Client,
    tool: &str,
    arguments: &Map<String, Value>,
) -> Result<ToolReply, AppError> {
    let mut progress = String::new();
    loop {
        let next_poll = tokio::time::Instant::now() + JOB_POLL_INTERVAL;
        let reply = client.call_tool(tool, arguments).await?;
        let status = reply.data["status"]
            .as_str()
            .ok_or_else(|| AppError::other(format!("{} returned no status.", short_name(tool))))?;
        if matches!(status, "completed" | "failed" | "cancelled") {
            return Ok(reply);
        }
        let mut line = escape_terminal_text(status);
        if let (Some(done), Some(total)) = (
            reply.data["framesEncoded"].as_u64(),
            reply.data["totalFrames"].as_u64(),
        ) {
            let _ = write!(line, ": {done} of {total} frames");
        }
        if line != progress {
            let _ = writeln!(std::io::stderr(), "{line}");
            progress = line;
        }
        tokio::time::sleep_until(next_poll).await;
    }
}

fn extension_warning(file: &Path, mime_type: Option<&str>) -> Option<String> {
    let expected = match mime_type? {
        "image/gif" => "gif",
        "image/png" => "png",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        _ => return None,
    };
    let matches = file
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(expected));
    (!matches).then(|| {
        format!(
            "Warning: {} has {expected} data, but its name does not end with .{expected}",
            file.display()
        )
    })
}

pub(super) fn short_name(name: &str) -> &str {
    name.strip_prefix(NAME_PREFIX).unwrap_or(name)
}

fn find_tool<'a>(tools: &'a [Tool], name: &str) -> Result<&'a Tool, AppError> {
    let wanted = short_name(name);
    if let Some(tool) = tools.iter().find(|tool| short_name(&tool.name) == wanted) {
        return Ok(tool);
    }
    let mut similar = tools
        .iter()
        .map(|tool| {
            let name = short_name(&tool.name);
            (strsim::jaro(wanted, name), name)
        })
        .filter(|(score, _)| *score > SUGGESTION_THRESHOLD)
        .collect::<Vec<_>>();
    similar.sort_by(|left, right| right.0.total_cmp(&left.0));
    let mut error = AppError::other(format!("Foxglove has no tool {name:?}."));
    if !similar.is_empty() {
        let names = similar
            .iter()
            .take(3)
            .map(|(_, name)| *name)
            .collect::<Vec<_>>();
        error = error.with_hint(format!("Similar tools: {}.", names.join(", ")));
    }
    Err(error.with_hint("List the tools with `foxglove app tool`."))
}

fn describe(tool: &Tool, as_json: bool) -> Result<Outcome, AppError> {
    let output = &tool.meta[CLI_META_KEY]["output"];
    if as_json {
        let mut schema = tool.input_schema.clone();
        if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
            properties.remove(TAB_FIELD);
        }
        let mut description = json!({
            "name": tool.name,
            "description": tool.description,
            "inputSchema": schema,
            "annotations": tool.annotations,
        });
        if !output.is_null() {
            description["output"] = output.clone();
        }
        return json_outcome(&description, &[]);
    }

    let mut help = String::new();
    for line in tool.description.lines() {
        help.push_str(&escape_terminal_text(line));
        help.push('\n');
    }
    let name = short_name(&tool.name);
    let _ = write!(
        help,
        "\nUsage: foxglove app tool {} [OPTIONS]\n",
        escape_terminal_text(name)
    );
    let properties = input::properties(tool);
    let required = tool.input_schema["required"].as_array();
    let mut inputs = String::new();
    for (name, schema) in properties.into_iter().flatten() {
        if name != TAB_FIELD {
            let required = required.is_some_and(|names| names.iter().any(|other| other == name));
            let line = escape_terminal_text(&input_summary(name, schema, required));
            let _ = writeln!(inputs, "  {line}");
        }
    }
    if !inputs.is_empty() {
        let _ = write!(
            help,
            "\nInputs, set with --field <NAME=VALUE> or --input <JSON>:\n{inputs}"
        );
    }
    help.push_str("\nOptions:\n");
    if properties.is_some_and(|properties| properties.contains_key(TAB_FIELD)) {
        help.push_str("  --tab <TAB_ID>  App tab to use, from `foxglove app status`. Necessary when several tabs are open.\n");
    }
    let output = output["description"]
        .as_str()
        .unwrap_or("Save the result as JSON to a new file.");
    let _ = writeln!(help, "  --output <FILE>  {}", escape_terminal_text(output));
    let _ = writeln!(
        help,
        "\nFor the full input schema, run `foxglove app tool {} --help --json`.",
        escape_terminal_text(name)
    );
    Ok(Outcome::success(help))
}

/// One line about an input: name, type, allowed values and the first sentence of its description.
fn input_summary(name: &str, schema: &Value, required: bool) -> String {
    let mut kind = match input::schema_types(schema).as_slice() {
        [] => "JSON".to_owned(),
        types => types.join(" or "),
    };
    if let Some(values) = schema["enum"].as_array() {
        let values = values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned)
            })
            .collect::<Vec<_>>();
        let _ = write!(kind, ": {}", values.join(", "));
    }
    if required {
        kind.push_str("; required");
    }
    let description = first_sentence(schema["description"].as_str().unwrap_or_default());
    format!("{name} ({kind})  {description}")
        .trim_end()
        .to_owned()
}

/// The text up to the first period that ends a sentence, or up to the first line break.
fn first_sentence(text: &str) -> &str {
    let line = text.trim_start().lines().next().unwrap_or_default();
    let end = line.match_indices(". ").find(|(index, _)| {
        // Abbreviations such as "e.g." come before a lowercase letter or a quotation mark.
        line[index + 2..]
            .chars()
            .next()
            .is_some_and(|next| !next.is_lowercase() && !matches!(next, '`' | '\'' | '"'))
    });
    end.map_or(line, |(index, _)| &line[..=index])
}

#[cfg(test)]
mod tests {
    use super::first_sentence;

    #[test]
    fn the_first_sentence_ignores_periods_in_abbreviations() {
        for (text, expected) in [
            ("Move the playhead. Then wait.", "Move the playhead."),
            (
                "Use a view, e.g. `/view`, or a tab. Then wait.",
                "Use a view, e.g. `/view`, or a tab.",
            ),
            (
                "Panel id (e.g. 'Plot!abc'). Required.",
                "Panel id (e.g. 'Plot!abc').",
            ),
            ("Read v1.2 files\n\nMore. Text", "Read v1.2 files"),
            ("", ""),
        ] {
            assert_eq!(first_sentence(text), expected);
        }
    }
}
