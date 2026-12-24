//! Structured command parsing and offline command execution.

use std::ffi::OsString;
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;

use clap::builder::Resettable;
use clap::error::ErrorKind;
use clap::{
    ArgGroup, Args, Command, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum,
    ValueHint,
};
use clap_complete::{generate, Shell};
use serde_yaml_ng::Value;

use crate::config::Config;
use crate::output::Format;
use crate::records::MAX_LIST_LIMIT;
use crate::{
    app, attachments, auth, automations, coverage, custom_properties, datasets, device_tokens,
    devices, episodes, event_types, events, export, extensions, lake_files, layouts, org_members,
    pending_imports, projects, recordings, runtime, sessions, site_notification_tokens,
    site_tokens, sites, topics, upload,
};

const ROOT_COMMAND: &str = "foxglove";
const APP_COMMAND: &str = "app";
const PROJECT_ID_HELP: &str = "Project ID (defaults to FOXGLOVE_DEFAULT_PROJECT_ID, then saved default_project_id; --project-id= bypasses defaults)";
const REQUIRED_PROJECT_ID_HELP: &str = "Project ID (required; defaults to FOXGLOVE_DEFAULT_PROJECT_ID, then saved default_project_id; cannot be empty)";
const CUSTOM_PROPERTY_HELP: &str = "Custom property colon-separated key/value pair; repeat a multi-enum key to set its full list of values";
const REMOVE_PROPERTY_HELP: &str = "Remove a property assignment; repeat for more keys";
const INCLUDE_PROPERTIES_HELP: &str =
    "Include episode custom properties (requires API access to episode properties)";
const INCLUDE_CREATION_CONTEXT_HELP: &str =
    "Include each episode's creation context: the selection or search that produced it";
const PROPERTIES_QUERY_HELP: &str = "Filter by episode custom properties, for example 'weather:rain note:\"night run\"' (requires API access to episode properties)";

/// Parse conventional command-line boolean values. Explicit values require `=`
/// so a bare boolean flag never consumes the next positional argument.
fn parse_bool(value: &str) -> Result<bool, String> {
    match value {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Ok(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Ok(false),
        _ => Err(format!("invalid boolean value: {value:?}")),
    }
}

fn parse_list_limit(value: &str) -> Result<i64, String> {
    value
        .parse::<i64>()
        .ok()
        .filter(|limit| (1..=MAX_LIST_LIMIT).contains(limit))
        .ok_or_else(|| format!("must be an integer between 1 and {MAX_LIST_LIMIT}"))
}

/// Accept a finite, non-negative number of seconds, which may have a fractional part.
fn parse_non_negative_seconds(value: &str) -> Result<f64, String> {
    value
        .parse::<f64>()
        .ok()
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
        // Adding zero turns -0 into 0, so the value is never sent with a minus sign.
        .map(|seconds| seconds + 0.0)
        .ok_or_else(|| "must be a non-negative number of seconds".to_owned())
}

/// Reject blank selectors without changing exact keys, names, or paths.
fn parse_non_blank(value: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        return Err("cannot be empty".to_owned());
    }
    Ok(value.to_owned())
}

/// Accept an empty value, which clears a field, but reject other blank values.
fn parse_empty_or_non_blank(value: &str) -> Result<String, String> {
    if value.is_empty() {
        return Ok(String::new());
    }
    parse_non_blank(value)
}

/// Reject accidental surrounding whitespace when assigning a session key.
fn parse_new_key(value: &str) -> Result<String, String> {
    let key = parse_non_blank(value)?;
    if key.trim() != key {
        return Err(format!(
            "{key:?} cannot start or end with whitespace; remove the leading or trailing whitespace"
        ));
    }
    Ok(key)
}

/// Normalize machine-generated IDs while rejecting blank values.
fn parse_id(value: &str) -> Result<String, String> {
    parse_non_blank(value.trim())
}

/// Trim surrounding whitespace, keeping an empty value, such as `--project-id=`
/// to bypass the default project.
#[allow(clippy::unnecessary_wraps)]
fn parse_trimmed(value: &str) -> Result<String, String> {
    Ok(value.trim().to_owned())
}

/// Split a `name=value` tool input.
fn parse_field(value: &str) -> Result<(String, String), String> {
    value
        .split_once('=')
        .filter(|(name, _)| !name.is_empty())
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .ok_or_else(|| "must be NAME=VALUE".to_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DatasetVersionSelector {
    Number(i64),
    Draft,
}

fn parse_dataset_version(value: &str) -> Result<DatasetVersionSelector, String> {
    if value == "draft" {
        return Ok(DatasetVersionSelector::Draft);
    }
    value
        .parse()
        .map(DatasetVersionSelector::Number)
        .map_err(|_| format!("expected a version number or draft, got {value:?}"))
}

/// The complete command hierarchy. Parsing, help, dispatch metadata, and shell
/// completions are all generated from these types.
#[derive(Debug, Parser)]
#[command(
    name = ROOT_COMMAND,
    about = "Command line client for the Foxglove data platform",
    disable_version_flag = true,
    subcommand_precedence_over_arg = true,
    args_override_self = true
)]
struct Cli {
    #[arg(
        long,
        global = true,
        help = "Foxglove client ID",
        allow_hyphen_values = true
    )]
    client_id: Option<String>,
    #[arg(long, global = true, help = "Config file", value_hint = ValueHint::FilePath)]
    config: Option<PathBuf>,
    #[arg(
        long, global = true, help = "Print debug diagnostics, including HTTP requests, to stderr",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    debug: bool,
    #[command(subcommand)]
    command: Option<CliCommand>,
}

/// Build command metadata without loading configuration or executing commands. It always has the
/// `app` command, so that the generated reference does not depend on the installed programs.
pub(crate) fn command_definition() -> Command {
    root_command(true)
}

/// The command hierarchy. `app` is not part of [`CliCommand`], because help and completion show it
/// only when a desktop app is available, and shell completion also offers hidden commands.
fn root_command(with_app: bool) -> Command {
    let command = Cli::command();
    if !with_app {
        return command;
    }
    let app = Command::new(APP_COMMAND)
        .about("Control the Foxglove desktop app")
        .display_order(0)
        .subcommand_required(true)
        .arg_required_else_help(true);
    command.subcommand(AppCommand::augment_subcommands(app))
}

#[derive(Debug, Subcommand)]
enum CliCommand {
    #[command(about = "Query and modify data attachments", subcommand)]
    Attachments(AttachmentsCommand),
    #[command(about = "Manage authentication", subcommand)]
    Auth(AuthCommand),
    #[command(
        about = "List, manage, and run automations",
        long_about = AUTOMATIONS_HELP,
        subcommand
    )]
    Automations(AutomationsCommand),
    #[command(about = "Generate a shell completion script", subcommand)]
    Completion(CompletionCommand),
    #[command(about = "Manage CLI configuration values", subcommand)]
    Config(ConfigCommand),
    #[command(about = "Inspect data coverage", subcommand)]
    Coverage(CoverageCommand),
    #[command(
        name = "custom-properties",
        about = "List and manage custom properties",
        subcommand
    )]
    CustomProperties(CustomPropertiesCommand),
    #[command(about = "List and manage datasets", subcommand)]
    Datasets(DatasetsCommand),
    #[command(
        name = "device-tokens",
        about = "List and manage device tokens",
        subcommand
    )]
    DeviceTokens(DeviceTokensCommand),
    #[command(about = "List and manage devices", subcommand)]
    Devices(DevicesCommand),
    #[command(about = "List and manage episodes", subcommand)]
    Episodes(EpisodesCommand),
    #[command(
        name = "event-types",
        about = "List and manage event types",
        subcommand
    )]
    EventTypes(EventTypesCommand),
    #[command(about = "List and manage events", subcommand)]
    Events(EventsCommand),
    #[command(about = "Export data by recording, session, episode, or device and time range")]
    Export(ExportArgs),
    #[command(about = "List, inspect, and publish Studio extensions", subcommand)]
    Extensions(ExtensionsCommand),
    #[command(name = "import-errors", about = "List import errors", subcommand)]
    ImportErrors(ImportErrorsCommand),
    #[command(
        name = "lake-files",
        about = "List files in a self-managed Primary Site's lake bucket",
        subcommand
    )]
    LakeFiles(LakeFilesCommand),
    #[command(about = "List and manage layouts", subcommand)]
    Layouts(LayoutsCommand),
    #[command(name = "org-members", about = "List organization members", subcommand)]
    OrgMembers(OrgMembersCommand),
    #[command(name = "pending-imports", about = "List pending imports", subcommand)]
    PendingImports(PendingImportsCommand),
    #[command(about = "List and manage projects", subcommand)]
    Projects(ProjectsCommand),
    #[command(about = "Query recordings", subcommand)]
    Recordings(RecordingsCommand),
    #[command(about = "List and manage sessions", subcommand)]
    Sessions(SessionsCommand),
    #[command(
        name = "site-notification-tokens",
        about = "List and manage tokens that authenticate a Primary Site's bucket notifications",
        subcommand
    )]
    SiteNotificationTokens(SiteNotificationTokensCommand),
    #[command(
        name = "site-tokens",
        about = "List and manage site tokens",
        subcommand
    )]
    SiteTokens(SiteTokensCommand),
    #[command(about = "List and manage sites", subcommand)]
    Sites(SitesCommand),
    #[command(about = "List topics", subcommand)]
    Topics(TopicsCommand),
    #[command(
        about = "Upload a local data file to Foxglove",
        long_about = "Upload a local data file to Foxglove. On success, prints the upload request ID to stderr. The file is then imported in the background; see `pending-imports list`."
    )]
    Upload(UploadArgs),
    #[command(about = "Print Foxglove CLI version")]
    Version,
}

#[derive(Debug, Subcommand)]
pub(crate) enum AppCommand {
    #[command(
        about = "Start the desktop app, or open a file in it",
        long_about = "Start the desktop app, or open a file in it, and wait until the app is ready. Prints the ready app tabs and, when there is one answer, the ID of the tab to use."
    )]
    Open(AppOpenArgs),
    #[command(about = "Show the app's version, account, view, and tabs")]
    Status(AppStatusArgs),
    #[command(
        about = "List, describe, or call the app's tools",
        long_about = "List, describe, or call the app's tools. Without NAME, lists the tools that the running app offers. With NAME and --help, describes that tool. Prints the result as JSON.",
        disable_help_flag = true
    )]
    Tool(AppToolArgs),
}

#[derive(Debug, Args)]
pub(crate) struct AppOpenArgs {
    #[arg(value_name = "FILE", value_hint = ValueHint::FilePath, help = "Recording or extension file to open")]
    pub(crate) file: Option<PathBuf>,
    #[arg(long, value_name = "SECONDS", help = "How long to wait until the app is ready (1-3600)", default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..=3600))]
    pub(crate) timeout: u64,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum AppStatusFormat {
    Table,
    Json,
}

#[derive(Debug, Args)]
pub(crate) struct AppStatusArgs {
    #[arg(
        long,
        help = "Render output in table or JSON format",
        value_enum,
        default_value = "table"
    )]
    pub(crate) format: AppStatusFormat,
}

#[derive(Debug, Args)]
pub(crate) struct AppToolArgs {
    #[arg(value_name = "NAME", help = "Tool name")]
    pub(crate) name: Option<String>,
    #[arg(
        long,
        help = "Render the tool list in table, JSON, or CSV format",
        value_enum,
        default_value = "table",
        conflicts_with = "name"
    )]
    pub(crate) format: Format,
    #[arg(
        long,
        value_name = "JSON",
        help = "Tool inputs as a JSON object, @file to read a file, or - to read standard input",
        allow_hyphen_values = true,
        requires = "name"
    )]
    pub(crate) input: Option<String>,
    #[arg(long, value_name = "NAME=VALUE", help = "One tool input; repeat for more. Takes precedence over --input. Use NAME=@file to read the value from a file, and @@ for a value that starts with @", allow_hyphen_values = true, requires = "name", value_parser = parse_field)]
    pub(crate) field: Vec<(String, String)>,
    #[arg(long, value_name = "TAB_ID", help = "App tab to use, from `foxglove app status`; required when several tabs are open", allow_hyphen_values = true, requires = "name", value_parser = parse_id)]
    pub(crate) tab: Option<String>,
    #[arg(long, short = 'o', value_name = "FILE", help = "Save the result to a new file, such as the image of capture_view or the video of record_video", value_hint = ValueHint::FilePath, allow_hyphen_values = true, requires = "name")]
    pub(crate) output: Option<PathBuf>,
    #[arg(
        long,
        short = 'h',
        help = "Print help, or the description and inputs of NAME"
    )]
    pub(crate) help: bool,
    #[arg(long, help = "With NAME and --help, print the full input schema as JSON", requires_all = ["name", "help"])]
    pub(crate) json: bool,
}

#[derive(Debug, Subcommand)]
enum AttachmentsCommand {
    #[command(about = "Download an MCAP attachment by ID to stdout")]
    Download(AttachmentDownloadArgs),
    #[command(about = "Get an MCAP attachment's details by ID")]
    Get(AttachmentGetArgs),
    #[command(about = "List MCAP attachments")]
    List(AttachmentListArgs),
}

#[derive(Debug, Args)]
pub(crate) struct AttachmentDownloadArgs {
    #[arg(value_name = "ATTACHMENT_ID")]
    pub(crate) attachment_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct AttachmentGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "ATTACHMENT_ID")]
    pub(crate) attachment_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct AttachmentListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(long, help = "Device ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) device_id: Option<String>,
    #[arg(long, help = "Device name", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) device_name: Option<String>,
    #[arg(
        long,
        help = "Maximum number of items to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(
        long,
        help = "Number of items to skip before returning the results",
        allow_hyphen_values = true
    )]
    pub(crate) offset: Option<i64>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(long, help = "Recording ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) recording_id: Option<String>,
    #[arg(long, help = "Primary site ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) site_id: Option<String>,
    #[arg(
        long,
        help = "Field to sort attachments by: logTime",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_by: Option<String>,
    #[arg(
        long,
        help = "Sort order for the --sort-by field: asc or desc",
        allow_hyphen_values = true,
        requires = "sort_by",
        value_parser = parse_non_blank
    )]
    pub(crate) sort_order: Option<String>,
}

#[derive(Debug, Subcommand)]
enum AuthCommand {
    #[command(about = "Configure an API key")]
    ConfigureApiKey(ConfigureApiKeyArgs),
    #[command(about = "Display information about the currently authenticated user")]
    Info,
    #[command(about = "Log in to Foxglove Data Platform")]
    Login(LoginArgs),
}

#[derive(Debug, Args)]
struct ConfigureApiKeyArgs {
    #[arg(
        long,
        help = "API key for non-interactive use",
        allow_hyphen_values = true
    )]
    api_key: Option<String>,
    #[arg(
        long,
        help = "API server (default: https://api.foxglove.dev)",
        allow_hyphen_values = true
    )]
    base_url: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct LoginArgs {
    #[arg(
        long,
        help = "API server (default: https://api.foxglove.dev)",
        allow_hyphen_values = true
    )]
    pub(crate) base_url: Option<String>,
}

const AUTOMATIONS_HELP: &str = "Automations run an AI agent on your data on a schedule, when an event occurs, or on demand. Each automation acts as its owner, with the owner's access to data in the automation's project.

Signed-in members and personal access tokens can create automations. Who can edit, delete, or run an automation depends on its permissions, which `automations get` shows: the owner and organization admins can delete it and enable or disable its trigger. Organization API keys can list automations and their runs, and start runs that use only the automation's saved instructions, but can't edit or delete automations.";
const AUTOMATION_LIMIT_HELP: &str = "Maximum number of items to return (1-2000, default: 50)";
const AUTOMATION_OFFSET_HELP: &str = "Number of items to skip before returning the results";
const AUTOMATION_MODEL_SELECTION_HELP: &str = "Model family for the automation's runs: auto (the recommended model), sonnet, or opus (the current version of that family); default: the organization's default model";
const AUTOMATION_NEW_MODEL_SELECTION_HELP: &str = "New model family for the automation's runs: auto (the recommended model), sonnet, or opus (the current version of that family)";

#[derive(Debug, Subcommand)]
enum AutomationsCommand {
    #[command(about = "Create an automation")]
    Add(AutomationAddArgs),
    #[command(
        about = "Delete an automation, its trigger, and its runs",
        long_about = "Delete an automation, its trigger, and its runs. Each run's chat is deleted with the run, including a run that is still in progress."
    )]
    Delete(AutomationIdArgs),
    #[command(
        about = "Edit an automation's name, instructions, or model",
        long_about = "Edit an automation's name, saved instructions, or model family. Runs already created keep the instructions they started with."
    )]
    Edit(AutomationEditArgs),
    #[command(about = "Get an automation")]
    Get(AutomationGetArgs),
    #[command(about = "List a project's automations, newest first, with their run counts")]
    List(AutomationListArgs),
    #[command(about = "Start, list, get, and delete automation runs", subcommand)]
    Runs(AutomationRunsCommand),
    #[command(
        about = "Get, set, or delete the trigger that starts an automation",
        subcommand
    )]
    Trigger(AutomationTriggerCommand),
}

#[derive(Debug, Args)]
pub(crate) struct AutomationIdArgs {
    #[arg(value_name = "AUTOMATION_ID", value_parser = parse_id)]
    pub(crate) automation_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct AutomationGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "AUTOMATION_ID", value_parser = parse_id)]
    pub(crate) automation_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct AutomationAddArgs {
    #[arg(long, help = "Instructions the agent follows on every run", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) action_prompt: String,
    #[arg(long, help = AUTOMATION_MODEL_SELECTION_HELP, allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) model_selection: Option<String>,
    #[arg(long, help = "Display name (at most 100 characters)", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) name: String,
    #[arg(long, help = REQUIRED_PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct AutomationEditArgs {
    #[arg(value_name = "AUTOMATION_ID", value_parser = parse_id)]
    pub(crate) automation_id: String,
    #[arg(long, help = "New instructions the agent follows on every run", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) action_prompt: Option<String>,
    #[arg(
        long,
        help = "Clear the saved model family, so runs use the organization's default model",
        conflicts_with = "model_selection"
    )]
    pub(crate) clear_model_selection: bool,
    #[arg(long, help = AUTOMATION_NEW_MODEL_SELECTION_HELP, allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) model_selection: Option<String>,
    #[arg(long, help = "New display name (at most 100 characters)", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) name: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct AutomationListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(long, help = AUTOMATION_LIMIT_HELP, allow_hyphen_values = true, value_parser = parse_list_limit)]
    pub(crate) limit: Option<i64>,
    #[arg(long, help = AUTOMATION_OFFSET_HELP, allow_hyphen_values = true, value_parser = clap::value_parser!(i64).range(0..))]
    pub(crate) offset: Option<i64>,
    #[arg(long, help = REQUIRED_PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
}

#[derive(Debug, Subcommand)]
enum AutomationTriggerCommand {
    #[command(about = "Delete an automation's trigger, so it runs only on demand")]
    Delete(AutomationIdArgs),
    #[command(about = "Get an automation's trigger")]
    Get(AutomationGetArgs),
    #[command(
        about = "Replace an automation's trigger",
        long_about = "Replace an automation's trigger with a new definition.\n\nA clock.updated trigger runs on a schedule and requires --schedule-cadence and --schedule-anchor; other event types do not accept a schedule. --event-type-id applies only to event.created and event.updated triggers."
    )]
    Set(AutomationTriggerSetArgs),
}

#[derive(Debug, Args)]
pub(crate) struct AutomationTriggerSetArgs {
    #[arg(value_name = "AUTOMATION_ID", value_parser = parse_id)]
    pub(crate) automation_id: String,
    #[arg(
        long, help = "Enable or disable the trigger. When omitted, the trigger is enabled, even when it replaces a disabled trigger; pass --enabled=false to keep it disabled",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        value_parser = parse_bool
    )]
    pub(crate) enabled: Option<bool>,
    #[arg(
        long,
        help = "Event that starts a run: recording.created, recording.imported, session.created, event.created, event.updated, or clock.updated (a schedule)",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) event_type: String,
    #[arg(long, help = "Start runs only for events of this event type (event.created and event.updated only)", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) event_type_id: Option<String>,
    #[arg(
        long,
        help = "UTC time at a whole hour when the schedule starts (ISO 8601); its calendar fields set the recurrence, and monthly anchors use days 1-28",
        allow_hyphen_values = true,
        requires = "schedule_cadence",
        value_parser = parse_non_blank
    )]
    pub(crate) schedule_anchor: Option<String>,
    #[arg(
        long,
        help = "How often a clock.updated trigger runs: hourly, daily, weekly, or monthly",
        allow_hyphen_values = true,
        requires = "schedule_anchor",
        value_parser = parse_non_blank
    )]
    pub(crate) schedule_cadence: Option<String>,
}

#[derive(Debug, Subcommand)]
enum AutomationRunsCommand {
    #[command(
        about = "Start a run of an automation",
        long_about = "Start a run of an automation. The run is created pending and executes as the automation's owner, with the owner's data access and AI usage; follow it with `automations runs get`.\n\nSigned-in members and personal access tokens must give --run-prompt. Organization API keys must omit it; their runs use only the automation's saved instructions."
    )]
    Add(AutomationRunAddArgs),
    #[command(
        about = "Delete a run and its chat",
        long_about = "Delete one run and its chat. The run no longer appears in run lists. A run that is still in progress stops."
    )]
    Delete(AutomationRunIdArgs),
    #[command(about = "Get a run, including its prompts, result, and final answer")]
    Get(AutomationRunGetArgs),
    #[command(about = "List a project's automation runs, newest first by default")]
    List(Box<AutomationRunListArgs>),
}

#[derive(Debug, Args)]
pub(crate) struct AutomationRunAddArgs {
    #[arg(value_name = "AUTOMATION_ID", value_parser = parse_id)]
    pub(crate) automation_id: String,
    #[arg(
        long,
        help = "Instructions for this run, which may reference recordings or other resources (required for members and personal access tokens; omit with an organization API key)",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) run_prompt: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct AutomationRunIdArgs {
    #[arg(value_name = "RUN_ID", value_parser = parse_id)]
    pub(crate) run_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct AutomationRunGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "RUN_ID", value_parser = parse_id)]
    pub(crate) run_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct AutomationRunListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(long, help = "Filter to runs of these automations; comma-separated or repeated", allow_hyphen_values = true, value_delimiter = ',', value_parser = parse_id, num_args = 1)]
    pub(crate) automation_id: Vec<String>,
    #[arg(
        long,
        help = "Only include runs created at or after this time (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) created_after: Option<String>,
    #[arg(
        long,
        help = "Only include runs created at or before this time (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) created_before: Option<String>,
    #[arg(long, help = "Filter by execution: pending, running, finished, error, or blocked; comma-separated or repeated", value_delimiter = ',', value_parser = parse_non_blank, num_args = 1)]
    pub(crate) execution: Vec<String>,
    #[arg(long, help = AUTOMATION_LIMIT_HELP, allow_hyphen_values = true, value_parser = parse_list_limit)]
    pub(crate) limit: Option<i64>,
    #[arg(long, help = AUTOMATION_OFFSET_HELP, allow_hyphen_values = true, value_parser = clap::value_parser!(i64).range(0..))]
    pub(crate) offset: Option<i64>,
    #[arg(
        long,
        help = "Filter to runs of automations owned by this organization member; use me for your own (not available to organization API keys)",
        allow_hyphen_values = true,
        value_parser = parse_id
    )]
    pub(crate) owner_member_id: Option<String>,
    #[arg(long, help = REQUIRED_PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(long, help = "Use summary to count matching stored runs across pages; requires --created-after and --created-before at most 31 days apart", value_parser = ["summary"], requires_all = ["created_after", "created_before"])]
    pub(crate) response_mode: Option<String>,
    #[arg(long, help = "Filter by result: succeeded, needs_review, failed, no_result, or not_applicable; comma-separated or repeated", value_delimiter = ',', value_parser = parse_non_blank, num_args = 1)]
    pub(crate) result: Vec<String>,
    #[arg(
        long,
        help = "Field to sort runs by: createdAt (default: createdAt)",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_by: Option<String>,
    #[arg(
        long,
        help = "Sort order for the --sort-by field: asc or desc (default: desc)",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_order: Option<String>,
    #[arg(long, help = "Filter to runs with these statuses: pending, running, succeeded, or failed; comma-separated or repeated", allow_hyphen_values = true, value_delimiter = ',', value_parser = parse_non_blank, num_args = 1)]
    pub(crate) status: Vec<String>,
    #[arg(long, help = "Search saved run summaries for a case-insensitive literal substring (1–120 characters); requires --created-after and --created-before at most 31 days apart", value_parser = parse_non_blank, requires_all = ["created_after", "created_before"])]
    pub(crate) summary_search: Option<String>,
}

#[derive(Debug, Subcommand)]
enum CompletionCommand {
    #[command(about = "Generate completions for Bash")]
    Bash(CompletionArgs),
    #[command(about = "Generate completions for Fish")]
    Fish(CompletionArgs),
    #[command(about = "Generate completions for PowerShell")]
    Powershell(CompletionArgs),
    #[command(about = "Generate completions for Zsh")]
    Zsh(CompletionArgs),
}

#[derive(Debug, Args)]
struct CompletionArgs {
    #[arg(
        long, help = "Disable completion descriptions",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    no_descriptions: bool,
}

#[derive(Debug, Subcommand)]
enum ConfigCommand {
    #[command(
        about = "Get a configuration value",
        long_about = "Get a configuration value. FOXGLOVE_DEFAULT_PROJECT_ID, when set, takes precedence over project-id in the config file."
    )]
    Get(ConfigKeyArgs),
    #[command(about = "Set a configuration value")]
    Set(ConfigSetArgs),
    #[command(about = "Remove a configuration value")]
    Unset(ConfigKeyArgs),
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ConfigKey {
    ProjectId,
}

#[derive(Debug, Args)]
struct ConfigKeyArgs {
    #[arg(value_name = "KEY")]
    key: ConfigKey,
}

#[derive(Debug, Args)]
struct ConfigSetArgs {
    #[arg(value_name = "KEY")]
    key: ConfigKey,
    #[arg(
        value_name = "VALUE",
        help = "Value to save. Whitespace is trimmed and the value cannot be empty"
    )]
    value: String,
}

#[derive(Debug, Subcommand)]
enum CoverageCommand {
    #[command(about = "List coverage ranges")]
    List(CoverageListArgs),
}

#[derive(Debug, Args)]
pub(crate) struct CoverageListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(long, help = "Device ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) device_id: Option<String>,
    #[arg(long, help = "Device name", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) device_name: Option<String>,
    #[arg(
        long,
        help = "End of coverage time range (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) end: Option<String>,
    #[arg(
        long, help = "Include edge recordings",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_edge_recordings: bool,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(long, help = "Recording ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) recording_id: Option<String>,
    #[arg(long, help = "Recording key", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) recording_key: Option<String>,
    #[arg(long, help = "Session ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) session_id: Option<String>,
    #[arg(long, help = "Session key", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) session_key: Option<String>,
    #[arg(
        long,
        help = "Start of coverage time range (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) start: Option<String>,
    #[arg(
        long,
        help = "Minimum gap in seconds between separate coverage ranges; may be fractional",
        allow_hyphen_values = true,
        value_parser = parse_non_negative_seconds
    )]
    pub(crate) tolerance: Option<f64>,
}

#[derive(Debug, Subcommand)]
enum LakeFilesCommand {
    #[command(
        about = "List MCAP files in a self-managed Primary Site's lake bucket",
        long_about = "List the MCAP files that imports wrote to a self-managed Primary Site's lake bucket. Each imported recording produces one file per topic. Limit the query with --device-id, --device-name, --recording-id, or --recording-key. A device query also needs --session-id, --session-key, or --start and --end at most 24 hours apart. Only self-managed sites are supported."
    )]
    List(LakeFileListArgs),
}

// The lake files endpoint is scoped by `--site-id` and takes no project parameter, so this
// command has no `--project-id` and no entry in `command_project_scope`.
#[derive(Debug, Args)]
#[command(group(
    ArgGroup::new("selector")
        .args(["device_id", "device_name", "recording_id", "recording_key"])
        .multiple(true)
        .required(true)
))]
pub(crate) struct LakeFileListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(long, help = "Device ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) device_id: Option<String>,
    #[arg(long, help = "Device name", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) device_name: Option<String>,
    #[arg(
        long,
        help = "End of an imported recording's time range (ISO 8601); give with --start (required for a device query without a recording or session)",
        allow_hyphen_values = true
    )]
    pub(crate) end: Option<String>,
    #[arg(long, help = "Recording ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) recording_id: Option<String>,
    #[arg(long, help = "Recording key", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) recording_key: Option<String>,
    #[arg(long, help = "Only files for recordings in the session with this ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) session_id: Option<String>,
    #[arg(long, help = "Only files for recordings in the session with this key", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) session_key: Option<String>,
    #[arg(long, help = "Self-managed Primary Site ID (required)", required = true, allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) site_id: String,
    #[arg(
        long,
        help = "Start of an imported recording's time range (ISO 8601); give with --end (required for a device query without a recording or session)",
        allow_hyphen_values = true
    )]
    pub(crate) start: Option<String>,
    #[arg(long, help = "Only files for this topic", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) topic: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct ExportArgs {
    #[arg(
        long,
        help = "MCAP chunk compression: zstd, lz4, or \"\" for none (default: lz4)",
        allow_hyphen_values = true
    )]
    pub(crate) compression: Option<String>,
    #[arg(long, help = "Device ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) device_id: Option<String>,
    #[arg(long, help = "Device name", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) device_name: Option<String>,
    #[arg(
        long,
        help = "End time (ISO 8601); give with --start",
        allow_hyphen_values = true
    )]
    pub(crate) end: Option<String>,
    #[arg(long, help = "Episode ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) episode_id: Option<String>,
    #[arg(long, help = "Episode version to export; requires --episode-id (default: latest)", requires = "episode_id", value_parser = clap::value_parser!(i32).range(1..))]
    pub(crate) episode_version: Option<i32>,
    #[arg(
        long, help = "Include MCAP attachments",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_attachments: bool,
    #[arg(long, help = "Recording key", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) key: Option<String>,
    #[arg(long, short = 'o', help = "Output file", value_hint = ValueHint::FilePath, allow_hyphen_values = true)]
    pub(crate) output_file: Option<String>,
    #[arg(
        long,
        help = "Output format: mcap, bag1, or json (default: mcap); json supports only ros1msg and protobuf schemas",
        allow_hyphen_values = true
    )]
    pub(crate) output_format: Option<String>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(long, help = "Recording ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) recording_id: Option<String>,
    #[arg(
        long,
        help = "Maximum replay lookback in whole seconds (nonnegative)",
        allow_hyphen_values = true
    )]
    pub(crate) replay_lookback_seconds: Option<f64>,
    #[arg(long, help = "Replay policy", allow_hyphen_values = true)]
    pub(crate) replay_policy: Option<String>,
    #[arg(long, help = "Session ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) session_id: Option<String>,
    #[arg(long, help = "Session key", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) session_key: Option<String>,
    #[arg(
        long,
        help = "Start time (ISO 8601); give with --end",
        allow_hyphen_values = true
    )]
    pub(crate) start: Option<String>,
    #[arg(long, help = "Comma-separated topic list", allow_hyphen_values = true)]
    pub(crate) topics: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct UploadArgs {
    #[arg(long, help = "Device ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) device_id: Option<String>,
    #[arg(long, help = "Device name", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) device_name: Option<String>,
    #[arg(long, help = "Uploaded filename (default: local file basename)", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) filename: Option<String>,
    #[arg(long, help = "Recording key", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) key: Option<String>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(long, help = "Session ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) session_id: Option<String>,
    #[arg(
        long,
        help = "Session key (cannot be combined with --session-id)",
        allow_hyphen_values = true,
        value_parser = parse_non_blank,
        conflicts_with = "session_id"
    )]
    pub(crate) session_key: Option<String>,
    #[arg(value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub(crate) file: String,
}

#[derive(Debug, Subcommand)]
enum CustomPropertiesCommand {
    #[command(about = "Create a custom property")]
    Add(CustomPropertyAddArgs),
    #[command(
        about = "Delete a custom property",
        long_about = "Delete a custom property. Deleting a device custom property removes all of its values. An event custom property can only be deleted when no event has a value for it."
    )]
    Delete(CustomPropertyIdArgs),
    #[command(about = "Edit a custom property's label or enum values")]
    Edit(CustomPropertyEditArgs),
    #[command(about = "Get a custom property")]
    Get(CustomPropertyGetArgs),
    #[command(about = "List custom properties")]
    List(CustomPropertyListArgs),
}

#[derive(Debug, Args)]
pub(crate) struct CustomPropertyAddArgs {
    #[arg(
        long,
        help = "Allowed value for an enum or multi-enum property; repeat to add more, in display order",
        allow_hyphen_values = true,
        action = clap::ArgAction::Append,
        value_parser = parse_non_blank
    )]
    pub(crate) enum_value: Vec<String>,
    #[arg(
        long,
        help = "Key used to set and query the property, such as partNumber (letters, digits, - and _; cannot be changed later)",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) key: String,
    #[arg(
        long,
        help = "Display label",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) label: String,
    #[arg(
        long,
        help = "Resource type the property applies to: device, event, session, or episode",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) resource_type: String,
    #[arg(
        long,
        help = "Value type: string, multiline-string, number, boolean, enum, or multi-enum",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) value_type: String,
}

#[derive(Debug, Args)]
pub(crate) struct CustomPropertyIdArgs {
    #[arg(value_name = "CUSTOM_PROPERTY_ID")]
    pub(crate) custom_property_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct CustomPropertyEditArgs {
    #[arg(value_name = "CUSTOM_PROPERTY_ID")]
    pub(crate) custom_property_id: String,
    #[arg(
        long,
        help = "Complete list of allowed enum values, in display order; repeat for each value. It must include every existing value, so it can only reorder or add values",
        allow_hyphen_values = true,
        action = clap::ArgAction::Append,
        value_parser = parse_non_blank
    )]
    pub(crate) enum_value: Vec<String>,
    #[arg(
        long,
        help = "New display label",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) label: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct CustomPropertyGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "CUSTOM_PROPERTY_ID")]
    pub(crate) custom_property_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct CustomPropertyListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(
        long,
        help = "Only properties for this resource type: device, event, session, or episode",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) resource_type: Option<String>,
}

#[derive(Debug, Subcommand)]
enum DatasetsCommand {
    #[command(about = "Create a dataset")]
    Add(DatasetAddArgs),
    #[command(
        about = "Commit a dataset's pending changes as a new version",
        long_about = "Commit a dataset's pending changes as a new version. The summary reports added, removed, and changed episodes. A changed episode is present in the new dataset version and the previous committed dataset version, but uses a different episode version."
    )]
    Commit(DatasetCommitArgs),
    #[command(about = "Delete a dataset")]
    Delete(DatasetIdArgs),
    #[command(about = "Discard a dataset's pending changes")]
    Discard(DatasetIdArgs),
    #[command(about = "Download a dataset version")]
    Download(DatasetDownloadArgs),
    #[command(about = "Edit a dataset's name or description")]
    Edit(DatasetEditArgs),
    #[command(about = "List, add, or remove the episodes in a dataset", subcommand)]
    Episodes(DatasetEpisodesCommand),
    #[command(about = "Get a dataset")]
    Get(DatasetGetArgs),
    #[command(about = "List datasets")]
    List(DatasetListArgs),
    #[command(
        about = "List, compare, edit, restore, and clone dataset versions",
        subcommand
    )]
    Versions(DatasetVersionsCommand),
}

#[derive(Debug, Args)]
pub(crate) struct DatasetAddArgs {
    #[arg(
        long,
        help = "Optional display description",
        allow_hyphen_values = true
    )]
    pub(crate) description: Option<String>,
    #[arg(long, help = "Episode to add to the dataset; repeat to add more", allow_hyphen_values = true, action = clap::ArgAction::Append, value_parser = parse_id)]
    pub(crate) episode_id: Vec<String>,
    #[arg(
        long,
        help = "Display name, unique within the project",
        allow_hyphen_values = true
    )]
    pub(crate) name: String,
    #[arg(long, help = REQUIRED_PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DatasetIdArgs {
    #[arg(value_name = "DATASET_ID")]
    pub(crate) dataset_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct DatasetCommitArgs {
    #[arg(value_name = "DATASET_ID")]
    pub(crate) dataset_id: String,
    #[arg(
        long,
        help = "Description of the new version (default: the draft's description); pass an empty value to clear it",
        allow_hyphen_values = true,
        value_parser = parse_empty_or_non_blank
    )]
    pub(crate) description: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DatasetGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "DATASET_ID")]
    pub(crate) dataset_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct DatasetEditArgs {
    #[arg(value_name = "DATASET_ID")]
    pub(crate) dataset_id: String,
    #[arg(
        long,
        help = "New display description; pass an empty value to clear it",
        allow_hyphen_values = true
    )]
    pub(crate) description: Option<String>,
    #[arg(
        long,
        help = "New display name, unique within the project",
        allow_hyphen_values = true
    )]
    pub(crate) name: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DatasetDownloadArgs {
    #[arg(value_name = "DATASET_ID")]
    pub(crate) dataset_id: String,
    #[arg(
        long, help = "Include MCAP attachments",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "true",
        value_parser = parse_bool
    )]
    pub(crate) include_attachments: bool,
    #[arg(long, short = 'o', help = "Output directory (default: the dataset name and version)", value_hint = ValueHint::DirPath, allow_hyphen_values = true)]
    pub(crate) output: Option<String>,
    #[arg(
        long,
        help = "Comma-separated topic list (default: all topics)",
        allow_hyphen_values = true
    )]
    pub(crate) topics: Option<String>,
    #[arg(
        long,
        help = "Version number to download, including uncommitted drafts whose episodes can change (default: the newest committed version)",
        allow_hyphen_values = true
    )]
    pub(crate) version: Option<i64>,
    #[arg(
        long, help = INCLUDE_PROPERTIES_HELP,
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_properties: bool,
}

#[derive(Debug, Subcommand)]
enum DatasetEpisodesCommand {
    #[command(about = "Add episodes to a dataset as pending changes")]
    Add(DatasetEpisodePinArgs),
    #[command(
        about = "Add, update, and remove dataset episodes in one request",
        long_about = "Add, update, and remove episodes in one dataset draft edit. For --add and --update, ID sends a plain episode ID, ID=VERSION selects a specific version, and ID=latest requests the latest version explicitly. A plain --add ID leaves an existing member's version selected and restores the committed version of a pending removal. --add ID=latest requires the episode to be absent from the draft."
    )]
    Edit(DatasetEpisodeEditArgs),
    #[command(about = "Update episode versions selected in the dataset draft")]
    Update(DatasetEpisodePinArgs),
    #[command(about = "List the episodes in a dataset")]
    List(DatasetEpisodeListArgs),
    #[command(about = "Remove episodes from a dataset as pending changes")]
    Remove(DatasetEpisodeMutationArgs),
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("change").args(["add", "update", "remove"]).required(true).multiple(true)))]
pub(crate) struct DatasetEpisodeEditArgs {
    #[arg(value_name = "DATASET_ID", value_parser = parse_id)]
    pub(crate) dataset_id: String,
    #[arg(long, value_name = "ID[=VERSION]", help = "Episode to add; repeat for more", value_parser = parse_episode_reference)]
    pub(crate) add: Vec<datasets::EpisodeReference>,
    #[arg(long, value_name = "ID[=VERSION]", help = "Episode version to update; repeat for more", value_parser = parse_episode_reference)]
    pub(crate) update: Vec<datasets::EpisodeReference>,
    #[arg(long, value_name = "ID", help = "Episode ID to remove; repeat for more", value_parser = parse_id)]
    pub(crate) remove: Vec<String>,
}

fn parse_episode_reference(value: &str) -> Result<datasets::EpisodeReference, String> {
    let Some((id, version)) = value.split_once('=') else {
        return parse_id(value).map(datasets::EpisodeReference::Id);
    };
    let id = parse_id(id)?;
    let version = if version == "latest" {
        None
    } else {
        Some(
            version
                .parse::<i32>()
                .ok()
                .filter(|version| *version > 0)
                .ok_or_else(|| "episode version must be a positive integer or latest".to_owned())?,
        )
    };
    Ok(datasets::EpisodeReference::Object { id, version })
}

#[derive(Debug, Args)]
pub(crate) struct DatasetEpisodePinArgs {
    #[command(flatten)]
    pub(crate) episodes: DatasetEpisodeMutationArgs,
    #[arg(long, help = "Episode version to select for each ID (default: latest)", value_parser = clap::value_parser!(i32).range(1..))]
    pub(crate) episode_version: Option<i32>,
}

#[derive(Debug, Args)]
pub(crate) struct DatasetEpisodeMutationArgs {
    #[arg(value_name = "DATASET_ID")]
    pub(crate) dataset_id: String,
    #[arg(value_name = "EPISODE_ID", required = true)]
    pub(crate) episode_ids: Vec<String>,
}

#[derive(Debug, Subcommand)]
enum DatasetVersionsCommand {
    #[command(
        about = "Create a new dataset from a committed version",
        long_about = "Create a new dataset in the same project with the episodes and episode versions of a committed version. The new dataset is independent of the original. It has a single committed version, or with --include-history, copies of every version up to and including the cloned one."
    )]
    Clone(DatasetVersionCloneArgs),
    #[command(about = "List the episodes added, removed, or changed between two versions")]
    Compare(DatasetVersionCompareArgs),
    #[command(about = "Edit a dataset version's description")]
    Edit(DatasetVersionEditArgs),
    #[command(
        about = "Get a dataset version",
        long_about = "Get a dataset version. The Changed column counts episodes present in this dataset version and the previous dataset version that use a different episode version. For a draft, the comparison is against the newest committed dataset version."
    )]
    Get(DatasetVersionGetArgs),
    #[command(
        about = "List a dataset's versions",
        long_about = "List a dataset's versions. The Changed column counts episodes present in this dataset version and the previous dataset version that use a different episode version. For a draft, the comparison is against the newest committed dataset version."
    )]
    List(DatasetVersionListArgs),
    #[command(about = "Restore a committed version's episodes as pending changes")]
    Restore(DatasetVersionRestoreArgs),
}

#[derive(Debug, Args)]
pub(crate) struct DatasetVersionListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "DATASET_ID")]
    pub(crate) dataset_id: String,
    #[arg(
        long,
        help = "Maximum number of items to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(long, help = "Cursor from a previous page", allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) cursor: Option<String>,
    #[arg(
        long,
        help = "Sort order by version number: asc or desc (default: desc)",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_order: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DatasetVersionGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "DATASET_ID")]
    pub(crate) dataset_id: String,
    #[arg(value_name = "VERSION")]
    pub(crate) version: i64,
}

#[derive(Debug, Args)]
pub(crate) struct DatasetVersionEditArgs {
    #[arg(value_name = "DATASET_ID")]
    pub(crate) dataset_id: String,
    #[arg(value_name = "VERSION")]
    pub(crate) version: i64,
    #[arg(
        long,
        help = "New description; pass an empty value to clear it",
        allow_hyphen_values = true,
        required = true
    )]
    pub(crate) description: String,
}

#[derive(Debug, Args)]
pub(crate) struct DatasetVersionCloneArgs {
    #[arg(value_name = "DATASET_ID")]
    pub(crate) dataset_id: String,
    #[arg(value_name = "VERSION")]
    pub(crate) version: i64,
    #[arg(
        long,
        help = "Optional display description of the new dataset",
        allow_hyphen_values = true
    )]
    pub(crate) description: Option<String>,
    #[arg(
        long, help = "Copy the versions up to and including the cloned version",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_history: bool,
    #[arg(
        long,
        help = "Display name of the new dataset, unique within the project",
        allow_hyphen_values = true
    )]
    pub(crate) name: String,
}

#[derive(Debug, Args)]
pub(crate) struct DatasetVersionCompareArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "DATASET_ID")]
    pub(crate) dataset_id: String,
    #[arg(value_name = "BASE_VERSION", help = "Version to compare from")]
    pub(crate) base_version: i64,
    #[arg(value_name = "TARGET_VERSION", help = "Version to compare to")]
    pub(crate) target_version: i64,
    #[arg(
        long,
        help = "Cursor from a previous compare, to fetch the next page",
        allow_hyphen_values = true,
        value_parser = parse_trimmed
    )]
    pub(crate) cursor: Option<String>,
    #[arg(
        long, help = INCLUDE_CREATION_CONTEXT_HELP,
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_creation_context: bool,
    #[arg(
        long, help = "Include the member recordings of each episode",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_recordings: bool,
    #[arg(
        long,
        help = "Maximum number of changes to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(
        long, help = INCLUDE_PROPERTIES_HELP,
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_properties: bool,
}

#[derive(Debug, Args)]
pub(crate) struct DatasetVersionRestoreArgs {
    #[arg(value_name = "DATASET_ID")]
    pub(crate) dataset_id: String,
    #[arg(value_name = "VERSION")]
    pub(crate) version: i64,
    #[arg(
        long, help = "Discard the dataset's pending changes before restoring",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) force: bool,
}

#[derive(Debug, Args)]
pub(crate) struct DatasetListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(
        long,
        help = "Maximum number of items to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(long, help = "Cursor from a previous page", allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) cursor: Option<String>,
    #[arg(
        long,
        help = "Filter to datasets whose name contains this value, ignoring case",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) name: Option<String>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(
        long,
        help = "Field to sort datasets by: name, createdAt, updatedAt, or episodeCount (default: createdAt)",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_by: Option<String>,
    #[arg(
        long,
        help = "Sort order for the --sort-by field: asc or desc",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_order: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DatasetEpisodeListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "DATASET_ID")]
    pub(crate) dataset_id: String,
    #[arg(
        long,
        help = "End of a time range the episode's window must overlap (ISO 8601); give with --start",
        allow_hyphen_values = true
    )]
    pub(crate) end: Option<String>,
    #[arg(
        long, help = "Filter to episodes with, or without, recordings that are no longer available",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        value_parser = parse_bool
    )]
    pub(crate) has_missing_recordings: Option<bool>,
    #[arg(
        long, help = INCLUDE_CREATION_CONTEXT_HELP,
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_creation_context: bool,
    #[arg(
        long, help = "Include the member recordings of each episode",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_recordings: bool,
    #[arg(
        long,
        help = "Maximum number of items to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(long, help = "Cursor from a previous page", allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) cursor: Option<String>,
    #[arg(
        long,
        help = "Filter to episodes containing this recording display ID",
        allow_hyphen_values = true,
        value_parser = parse_id
    )]
    pub(crate) recording_id: Option<String>,
    #[arg(
        long,
        help = "Field to sort episodes by: addedAt (when the episode joined the dataset), createdAt, startTime, or endTime (default: addedAt)",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_by: Option<String>,
    #[arg(
        long,
        help = "Sort order for the --sort-by field: asc or desc",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_order: Option<String>,
    #[arg(
        long,
        help = "Start of a time range the episode's window must overlap (ISO 8601); give with --end",
        allow_hyphen_values = true
    )]
    pub(crate) start: Option<String>,
    #[arg(
        long,
        help = "Version number to list, or draft to list the draft with its pending changes (default: the newest committed version, or the draft before the first commit)",
        allow_hyphen_values = true,
        value_parser = parse_dataset_version
    )]
    pub(crate) version: Option<DatasetVersionSelector>,
    #[arg(
        long, help = INCLUDE_PROPERTIES_HELP,
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_properties: bool,
    #[arg(
        long,
        help = PROPERTIES_QUERY_HELP,
        allow_hyphen_values = true
    )]
    pub(crate) properties_query: Option<String>,
}

#[derive(Debug, Subcommand)]
enum DeviceTokensCommand {
    #[command(
        about = "Create a device token",
        long_about = "Create a device token. The token's secret is printed in the output and is not shown again."
    )]
    Add(DeviceTokenAddArgs),
    #[command(about = "Delete a device token")]
    Delete(DeviceTokenIdArgs),
    #[command(about = "Enable or disable a device token")]
    Edit(DeviceTokenEditArgs),
    #[command(about = "Get a device token")]
    Get(DeviceTokenGetArgs),
    #[command(about = "List device tokens")]
    List(DeviceTokenListArgs),
}

#[derive(Debug, Args)]
pub(crate) struct DeviceTokenAddArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(
        long,
        help = "Device the token is for; without it, the token can be used to create a device",
        allow_hyphen_values = true,
        value_parser = parse_id
    )]
    pub(crate) device_id: Option<String>,
    #[arg(
        long, help = "Create the token enabled or disabled",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        value_parser = parse_bool
    )]
    pub(crate) enabled: Option<bool>,
    #[arg(
        long, help = "Whether devices created with the token are preapproved",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        value_parser = parse_bool
    )]
    pub(crate) preapproved: Option<bool>,
    #[arg(
        long,
        help = "Project ID; with --device-id it must be the device's project and defaults to it, otherwise it defaults to FOXGLOVE_DEFAULT_PROJECT_ID, then saved default_project_id",
        allow_hyphen_values = true,
        value_parser = parse_trimmed
    )]
    pub(crate) project_id: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DeviceTokenEditArgs {
    #[arg(value_name = "DEVICE_TOKEN_ID", value_parser = parse_id)]
    pub(crate) id: String,
    #[arg(
        long, help = "Enable the token, or disable it with --enabled=false",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        required = true,
        value_parser = parse_bool
    )]
    pub(crate) enabled: bool,
}

#[derive(Debug, Args)]
pub(crate) struct DeviceTokenGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "DEVICE_TOKEN_ID", value_parser = parse_id)]
    pub(crate) id: String,
}

#[derive(Debug, Args)]
pub(crate) struct DeviceTokenIdArgs {
    #[arg(value_name = "DEVICE_TOKEN_ID", value_parser = parse_id)]
    pub(crate) id: String,
}

#[derive(Debug, Args)]
pub(crate) struct DeviceTokenListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(
        long,
        help = "Only list tokens for this device",
        allow_hyphen_values = true,
        value_parser = parse_id
    )]
    pub(crate) device_id: Option<String>,
}

#[derive(Debug, Subcommand)]
enum DevicesCommand {
    #[command(about = "Add a device for your organization")]
    Add(DeviceAddArgs),
    #[command(
        about = "Delete a device",
        long_about = "Delete a device. The API refuses to delete a device that still has associated data; delete that data first."
    )]
    Delete(DeviceDeleteArgs),
    #[command(about = "Edit a device")]
    Edit(DeviceEditArgs),
    #[command(about = "Get a device by name or ID")]
    Get(DeviceGetArgs),
    #[command(about = "List devices registered to your organization")]
    List(DeviceListArgs),
    #[command(
        about = "List, get, or update the values a device's custom properties held over time",
        subcommand
    )]
    PropertyIntervals(DevicePropertyIntervalsCommand),
}

#[derive(Debug, Subcommand)]
enum DevicePropertyIntervalsCommand {
    #[command(about = "Get one property time interval")]
    Get(DevicePropertyIntervalGetArgs),
    #[command(about = "List the values a device's custom properties held and when")]
    List(DevicePropertyIntervalListArgs),
    #[command(
        about = "Record the value a custom property held over a past time range",
        long_about = "Record the value a device custom property held over a past time range, or that it had no value.\n\nExisting intervals that overlap the range are split, trimmed, or removed. To change a property's current value, use `devices edit --property`."
    )]
    Update(DevicePropertyIntervalUpdateArgs),
}

#[derive(Debug, Args)]
pub(crate) struct DevicePropertyIntervalListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "DEVICE", help = "Device name or ID", value_parser = parse_non_blank)]
    pub(crate) device: String,
    #[arg(
        long,
        help = "Include intervals active before this time (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) end: Option<String>,
    #[arg(
        long,
        help = "Maximum number of items to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(
        long,
        help = "Number of items to skip before returning the results",
        allow_hyphen_values = true
    )]
    pub(crate) offset: Option<i64>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(
        long,
        help = "Filter by property key and value, for example 'location:sf model:*'",
        allow_hyphen_values = true
    )]
    pub(crate) query: Option<String>,
    #[arg(
        long,
        help = "Field to sort intervals by: id, key, start, or end",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_by: Option<String>,
    #[arg(
        long,
        help = "Sort order for the --sort-by field: asc or desc",
        allow_hyphen_values = true,
        requires = "sort_by",
        value_parser = parse_non_blank
    )]
    pub(crate) sort_order: Option<String>,
    #[arg(
        long,
        help = "Include intervals active on or after this time (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) start: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DevicePropertyIntervalGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "DEVICE", help = "Device name or ID", value_parser = parse_non_blank)]
    pub(crate) device: String,
    #[arg(value_name = "INTERVAL_ID", help = "Property time interval ID", value_parser = parse_id)]
    pub(crate) id: String,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DevicePropertyIntervalUpdateArgs {
    #[arg(value_name = "DEVICE", help = "Device name or ID", value_parser = parse_non_blank)]
    pub(crate) device: String,
    #[arg(
        long,
        help = "Exclusive end of the time range (ISO 8601, must be in the past)",
        allow_hyphen_values = true
    )]
    pub(crate) end: String,
    #[arg(
        long,
        help = "Device custom property key",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) key: String,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(
        long,
        help = "Inclusive start of the time range (ISO 8601, must be in the past)",
        allow_hyphen_values = true
    )]
    pub(crate) start: String,
    #[arg(
        long,
        help = "Record that the property had no value over the range",
        conflicts_with = "value",
        required_unless_present = "value"
    )]
    pub(crate) unset: bool,
    #[arg(
        long,
        help = "Value the property held over the range; repeat for each value of a multi-enum property",
        allow_hyphen_values = true,
        action = clap::ArgAction::Append
    )]
    pub(crate) value: Vec<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DeviceGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(value_name = "DEVICE_NAME_OR_ID", value_parser = parse_non_blank)]
    pub(crate) device: String,
}

#[derive(Debug, Args)]
pub(crate) struct DeviceDeleteArgs {
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(value_name = "DEVICE_NAME_OR_ID", value_parser = parse_non_blank)]
    pub(crate) device: String,
}

#[derive(Debug, Args)]
pub(crate) struct DeviceAddArgs {
    #[arg(
        long,
        help = "Name of the device (required)",
        allow_hyphen_values = true
    )]
    pub(crate) name: String,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(long, short = 'p', help = CUSTOM_PROPERTY_HELP, allow_hyphen_values = true, action = clap::ArgAction::Append)]
    pub(crate) property: Vec<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DeviceUpdateArgs {
    #[arg(long, help = "Name of the device", allow_hyphen_values = true)]
    pub(crate) name: Option<String>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(long, short = 'p', help = CUSTOM_PROPERTY_HELP, allow_hyphen_values = true, action = clap::ArgAction::Append)]
    pub(crate) property: Vec<String>,
    #[arg(long, help = REMOVE_PROPERTY_HELP, action = clap::ArgAction::Append, value_parser = parse_non_blank)]
    pub(crate) remove_property: Vec<String>,
    #[arg(
        long, help = "Enable or disable the device; a disabled device can't upload recordings",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        value_parser = parse_bool
    )]
    pub(crate) enabled: Option<bool>,
    #[arg(
        long, help = "Allow or block new remote access sessions to the device",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        value_parser = parse_bool
    )]
    pub(crate) remote_access_enabled: Option<bool>,
    #[arg(
        long,
        value_name = "SECONDS",
        help = "How long Foxlet on the device keeps the recordings it creates, in seconds; 0 keeps them indefinitely",
        value_parser = clap::value_parser!(u64)
    )]
    pub(crate) retain_recordings_seconds: Option<u64>,
    #[arg(
        long, help = "Have Foxlet on the device delete recordings once they are uploaded and accepted for import",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        value_parser = parse_bool
    )]
    pub(crate) auto_delete_after_import: Option<bool>,
}

#[derive(Debug, Args)]
pub(crate) struct DeviceEditArgs {
    #[command(flatten)]
    pub(crate) update: DeviceUpdateArgs,
    #[arg(value_name = "DEVICE_ID")]
    pub(crate) id: String,
}

#[derive(Debug, Args)]
pub(crate) struct DeviceListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(
        long,
        help = "Maximum number of items to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(
        long,
        help = "Number of items to skip before returning the results",
        allow_hyphen_values = true
    )]
    pub(crate) offset: Option<i64>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(
        long,
        help = "Filter by device custom properties, for example 'properties.location:sf properties.model:*'",
        allow_hyphen_values = true
    )]
    pub(crate) query: Option<String>,
    #[arg(
        long,
        help = "Field to sort devices by: id, name, or a custom property key prefixed with properties.",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_by: Option<String>,
    #[arg(
        long,
        help = "Sort order for the --sort-by field: asc or desc",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_order: Option<String>,
}

#[derive(Debug, Subcommand)]
enum EpisodesCommand {
    #[command(
        about = "Get or create one or more episodes",
        long_about = "Create episodes or return existing ones with matching windows, recordings, and properties. Supply an event or recording IDs for one episode, or use --file for a batch."
    )]
    Add(EpisodeAddArgs),
    #[command(about = "Delete an episode")]
    Delete(EpisodeIdArgs),
    #[command(about = "Edit an episode (requires API access to episode properties)")]
    Edit(EpisodeEditArgs),
    #[command(about = "Apply episode edits atomically from a JSON file")]
    EditBulk(EpisodeBulkEditArgs),
    #[command(about = "Get an episode")]
    Get(EpisodeGetArgs),
    #[command(about = "List episodes")]
    List(EpisodeListArgs),
    #[command(about = "Inspect episode version history", subcommand)]
    Versions(EpisodeVersionsCommand),
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("source").args(["event_id", "recording_id", "file"]).required(true)))]
pub(crate) struct EpisodeAddArgs {
    #[arg(
        long,
        help = "End of the episode window (ISO 8601); give with --start (default: the end of its recordings)",
        allow_hyphen_values = true
    )]
    pub(crate) end: Option<String>,
    #[arg(
        long,
        help = "Use the event's time range and its recording or the overlapping recordings from its session or device. At least one completed, accessible recording must overlap the event. Cannot be combined with --start or --end.",
        allow_hyphen_values = true,
        value_parser = parse_id,
        conflicts_with_all = ["start", "end"]
    )]
    pub(crate) event_id: Option<String>,
    #[arg(long, value_hint = ValueHint::FilePath, help = "JSON file with an episodes array of 1–2,000 entries", conflicts_with_all = ["start", "end", "property", "metadata"])]
    pub(crate) file: Option<std::path::PathBuf>,
    #[arg(
        long,
        value_enum,
        requires = "file",
        help = "Render file results in table (default), JSON, or CSV format"
    )]
    pub(crate) format: Option<Format>,
    #[arg(long, help = REQUIRED_PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(long, help = "Recording in the episode; repeat to add more", allow_hyphen_values = true, action = clap::ArgAction::Append, value_parser = parse_id)]
    pub(crate) recording_id: Vec<String>,
    #[arg(
        long,
        help = "Start of the episode window (ISO 8601); give with --end (default: the start of its recordings)",
        allow_hyphen_values = true
    )]
    pub(crate) start: Option<String>,
    #[arg(long, short = 'p', help = CUSTOM_PROPERTY_HELP, allow_hyphen_values = true, action = clap::ArgAction::Append)]
    pub(crate) property: Vec<String>,
    /// Accepted only to point scripts that still pass the removed flag at `--property`.
    #[arg(long, hide = true, allow_hyphen_values = true)]
    pub(crate) metadata: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct EpisodeBulkEditArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "FILE", value_hint = ValueHint::FilePath, help = "JSON file with an episodes array of edits (1-2000 unique IDs)")]
    pub(crate) file: std::path::PathBuf,
}

#[derive(Debug, Args)]
pub(crate) struct EpisodeEditArgs {
    #[arg(value_name = "EPISODE_ID", value_parser = parse_id)]
    pub(crate) episode_id: String,
    #[arg(long, short = 'p', help = CUSTOM_PROPERTY_HELP, allow_hyphen_values = true, action = clap::ArgAction::Append)]
    pub(crate) property: Vec<String>,
    #[arg(long, help = REMOVE_PROPERTY_HELP, action = clap::ArgAction::Append, value_parser = parse_non_blank)]
    pub(crate) remove_property: Vec<String>,
    #[arg(long, help = "Require this current episode version", value_parser = clap::value_parser!(i32).range(1..))]
    pub(crate) applies_to_version: Option<i32>,
    #[arg(long, help = "New start of the episode window (ISO 8601)", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) start: Option<String>,
    #[arg(long, help = "New end of the episode window (ISO 8601)", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) end: Option<String>,
    #[arg(long, help = "Add a recording; repeat for more IDs", action = clap::ArgAction::Append, value_parser = parse_id)]
    pub(crate) add_recording_id: Vec<String>,
    #[arg(long, help = "Remove a recording; repeat for more IDs", action = clap::ArgAction::Append, value_parser = parse_id)]
    pub(crate) remove_recording_id: Vec<String>,
}

#[derive(Debug, Subcommand)]
enum EpisodeVersionsCommand {
    #[command(about = "List episode versions, newest first")]
    List(EpisodeVersionListArgs),
}

#[derive(Debug, Args)]
pub(crate) struct EpisodeVersionListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "EPISODE_ID")]
    pub(crate) episode_id: String,
    #[arg(long, help = "Maximum number of items to return (1-2000, default: 50)", allow_hyphen_values = true, value_parser = parse_list_limit)]
    pub(crate) limit: Option<i64>,
    #[arg(long, help = "Cursor from a previous page", allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) cursor: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct EpisodeIdArgs {
    #[arg(value_name = "EPISODE_ID")]
    pub(crate) episode_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct EpisodeGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "EPISODE_ID")]
    pub(crate) episode_id: String,
    #[arg(
        long, help = "Include the member recordings of the episode",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_recordings: bool,
    #[arg(
        long, help = INCLUDE_PROPERTIES_HELP,
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_properties: bool,
    #[arg(long, help = "Episode version to read (default: latest)", value_parser = clap::value_parser!(i32).range(1..))]
    pub(crate) version: Option<i32>,
}

#[derive(Debug, Args)]
pub(crate) struct EpisodeListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(
        long,
        help = "End of a time range the episode's window must overlap (ISO 8601); give with --start",
        allow_hyphen_values = true
    )]
    pub(crate) end: Option<String>,
    #[arg(long, help = "Filter to episodes whose recordings are exactly these display IDs; comma-separated (maximum 50)", allow_hyphen_values = true, value_delimiter = ',', value_parser = parse_id, num_args = 1)]
    pub(crate) exact_recording_ids: Vec<String>,
    #[arg(
        long, help = "Filter to episodes with, or without, recordings that are no longer available",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        value_parser = parse_bool
    )]
    pub(crate) has_missing_recordings: Option<bool>,
    #[arg(
        long, help = INCLUDE_CREATION_CONTEXT_HELP,
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_creation_context: bool,
    #[arg(
        long, help = "Include the member recordings of each episode",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_recordings: bool,
    #[arg(
        long,
        help = "Maximum number of items to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(long, help = "Cursor from a previous page", allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) cursor: Option<String>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(
        long,
        help = "Filter to episodes containing this recording display ID",
        allow_hyphen_values = true,
        value_parser = parse_id
    )]
    pub(crate) recording_id: Option<String>,
    #[arg(
        long,
        help = "Field to sort episodes by: createdAt, startTime, or endTime (default: createdAt)",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_by: Option<String>,
    #[arg(
        long,
        help = "Sort order for the --sort-by field: asc or desc",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_order: Option<String>,
    #[arg(
        long,
        help = "Start of a time range the episode's window must overlap (ISO 8601); give with --end",
        allow_hyphen_values = true
    )]
    pub(crate) start: Option<String>,
    #[arg(
        long, help = INCLUDE_PROPERTIES_HELP,
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_properties: bool,
    #[arg(
        long,
        help = PROPERTIES_QUERY_HELP,
        allow_hyphen_values = true
    )]
    pub(crate) properties_query: Option<String>,
}

#[derive(Debug, Subcommand)]
enum EventTypesCommand {
    #[command(about = "Create an event type")]
    Add(EventTypeAddArgs),
    #[command(about = "Delete an event type that has no events")]
    Delete(EventTypeIdArgs),
    #[command(about = "Edit an event type's name, color, or custom properties")]
    Edit(EventTypeEditArgs),
    #[command(about = "Get an event type")]
    Get(EventTypeGetArgs),
    #[command(about = "List event types")]
    List(FormatArgs),
}

const EVENT_TYPE_CUSTOM_PROPERTY_HELP: &str = "Custom property ID to attach, with a :required suffix if events must set it; repeat in display order";

/// A custom property attached to an event type, written as `ID` or
/// `ID:required`.
#[derive(Clone, Debug)]
pub(crate) struct EventTypeCustomPropertyArg {
    pub(crate) id: String,
    pub(crate) required: bool,
}

fn parse_event_type_custom_property(value: &str) -> Result<EventTypeCustomPropertyArg, String> {
    let (id, required) = match value.strip_suffix(":required") {
        Some(id) => (id, true),
        None => (value, false),
    };
    Ok(EventTypeCustomPropertyArg {
        id: parse_id(id)?,
        required,
    })
}

#[derive(Debug, Args)]
pub(crate) struct EventTypeAddArgs {
    #[arg(long, help = "Color name, such as red", value_parser = parse_non_blank)]
    pub(crate) color: Option<String>,
    #[arg(long, help = EVENT_TYPE_CUSTOM_PROPERTY_HELP, value_name = "ID[:required]", action = clap::ArgAction::Append, value_parser = parse_event_type_custom_property)]
    pub(crate) custom_property: Vec<EventTypeCustomPropertyArg>,
    #[arg(long, help = "Event type name, unique within your organization", value_parser = parse_non_blank)]
    pub(crate) name: String,
}

#[derive(Debug, Args)]
pub(crate) struct EventTypeIdArgs {
    #[arg(value_name = "EVENT_TYPE_ID", value_parser = parse_id)]
    pub(crate) event_type_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct EventTypeGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "EVENT_TYPE_ID", value_parser = parse_id)]
    pub(crate) event_type_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct EventTypeEditArgs {
    #[arg(value_name = "EVENT_TYPE_ID", value_parser = parse_id)]
    pub(crate) event_type_id: String,
    #[arg(
        long,
        help = "Remove every custom property from the event type",
        conflicts_with = "custom_property"
    )]
    pub(crate) clear_custom_properties: bool,
    #[arg(long, help = "New color name, such as red", value_parser = parse_non_blank)]
    pub(crate) color: Option<String>,
    #[arg(long, help = "Custom property ID, with a :required suffix if events must set it; replaces the existing list, so repeat for each property in display order", value_name = "ID[:required]", action = clap::ArgAction::Append, value_parser = parse_event_type_custom_property)]
    pub(crate) custom_property: Vec<EventTypeCustomPropertyArg>,
    #[arg(long, help = "New name, unique within your organization", value_parser = parse_non_blank)]
    pub(crate) name: Option<String>,
}

#[derive(Debug, Subcommand)]
enum EventsCommand {
    #[command(
        about = "Add an event to a device, recording, or session",
        after_help = "Example: foxglove events add --project-id prj_123 --session-key run-42 --start 2026-01-01T00:00:00Z --end 2026-01-01T00:00:01Z"
    )]
    Add(EventAddArgs),
    #[command(
        about = "Create, update, move, or delete events in one request",
        long_about = "Create, update, or delete up to 50 events in one project. The JSON file must contain at least one change in the create, update, or delete arrays. If you omit projectId, the CLI uses your default project. To move an event, include its id and the new device, recording, or session in the update.\n\nIf any change fails, the API rolls back the batch. Use --format json to print the full API response.",
        after_help = "Example: foxglove events batch changes.json\n\nFor the request fields, see https://docs.foxglove.dev/api/events/batch-mutate-events"
    )]
    Batch {
        #[command(flatten)]
        format: FormatArgs,
        #[arg(value_name = "FILE", value_hint = ValueHint::FilePath, help = "JSON request file, or - to read from standard input")]
        file: PathBuf,
    },
    #[command(about = "Delete an event")]
    Delete(EventIdArgs),
    #[command(
        about = "Move an event or edit its time range, event type, metadata, or properties",
        after_help = "Example: foxglove events edit evt_1 --recording-id rec_1"
    )]
    Edit(EventEditArgs),
    #[command(about = "Get an event")]
    Get(EventGetArgs),
    #[command(
        about = "List events",
        after_help = "Example: foxglove events list --session-id rs_123 --resource-type session"
    )]
    List(Box<EventListArgs>),
}

#[derive(Debug, Args)]
pub(crate) struct EventIdArgs {
    #[arg(value_name = "EVENT_ID", value_parser = parse_id)]
    pub(crate) event_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct EventGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "EVENT_ID", value_parser = parse_id)]
    pub(crate) event_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Args, serde::Serialize)]
#[group(multiple = false)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EventTarget {
    #[arg(long, help = "Device ID", allow_hyphen_values = true, value_parser = parse_id)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) device_id: Option<String>,
    #[arg(long, help = "Device name in the event's project", allow_hyphen_values = true, value_parser = parse_non_blank)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) device_name: Option<String>,
    #[arg(long, help = "Recording ID", allow_hyphen_values = true, value_parser = parse_id)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) recording_id: Option<String>,
    #[arg(long, help = "Recording key in the event's project", allow_hyphen_values = true, value_parser = parse_non_blank)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) recording_key: Option<String>,
    #[arg(long, help = "Session ID", allow_hyphen_values = true, value_parser = parse_id)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) session_id: Option<String>,
    #[arg(long, help = "Session key in the event's project", allow_hyphen_values = true, value_parser = parse_non_blank)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) session_key: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct EventEditArgs {
    #[command(flatten)]
    pub(crate) target: EventTarget,
    #[arg(value_name = "EVENT_ID", value_parser = parse_id)]
    pub(crate) event_id: String,
    #[arg(long, help = "New start of the event (inclusive, ISO 8601)", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) start: Option<String>,
    #[arg(long, help = "New end of the event (inclusive, ISO 8601)", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) end: Option<String>,
    #[arg(long, help = "Event type ID; the event must conform to the event type's schema", allow_hyphen_values = true, value_parser = parse_id, conflicts_with = "remove_event_type")]
    pub(crate) event_type_id: Option<String>,
    #[arg(long, help = "Remove the event's event type")]
    pub(crate) remove_event_type: bool,
    #[arg(long, short = 'm', help = "Metadata colon-separated key/value pair; replaces all of the event's metadata, repeat for more pairs", allow_hyphen_values = true, action = clap::ArgAction::Append, conflicts_with = "clear_metadata")]
    pub(crate) metadata: Vec<String>,
    #[arg(long, help = "Remove all of the event's metadata")]
    pub(crate) clear_metadata: bool,
    #[arg(long, short = 'p', help = CUSTOM_PROPERTY_HELP, allow_hyphen_values = true, action = clap::ArgAction::Append)]
    pub(crate) property: Vec<String>,
    #[arg(long, help = REMOVE_PROPERTY_HELP, action = clap::ArgAction::Append, value_parser = parse_non_blank)]
    pub(crate) remove_property: Vec<String>,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("resource").args(["device_id", "device_name", "recording_id", "recording_key", "session_id", "session_key"]).required(true)))]
pub(crate) struct EventAddArgs {
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[command(flatten)]
    pub(crate) target: EventTarget,
    #[arg(
        long,
        help = "End of event (inclusive, ISO 8601) (required)",
        allow_hyphen_values = true
    )]
    pub(crate) end: String,
    #[arg(long, help = "Associated event type ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) event_type_id: Option<String>,
    #[arg(long, short = 'm', help = "Metadata colon-separated key/value pair", allow_hyphen_values = true, action = clap::ArgAction::Append)]
    pub(crate) metadata: Vec<String>,
    #[arg(long, short = 'p', help = CUSTOM_PROPERTY_HELP, allow_hyphen_values = true, action = clap::ArgAction::Append)]
    pub(crate) property: Vec<String>,
    #[arg(
        long,
        help = "Start of event (ISO 8601) (required)",
        allow_hyphen_values = true
    )]
    pub(crate) start: String,
}

#[derive(Debug, Args)]
pub(crate) struct EventListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(
        long,
        help = "Only events created after this time (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) created_after: Option<String>,
    #[arg(long, help = "Device ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) device_id: Option<String>,
    #[arg(long, help = "Device name", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) device_name: Option<String>,
    #[arg(long, help = "Events on this recording and overlapping device events", value_parser = parse_id, conflicts_with_all = ["session_id", "device_id", "device_name"])]
    pub(crate) recording_id: Option<String>,
    #[arg(long, help = "Events on this session and its recordings, plus device events that overlap those recordings", value_parser = parse_id, conflicts_with_all = ["device_id", "device_name"])]
    pub(crate) session_id: Option<String>,
    #[arg(long, help = "Only events attached to a resource of this type", value_parser = ["device", "recording", "session"])]
    pub(crate) resource_type: Option<String>,
    #[arg(
        long,
        help = "Exclude events after this time (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) end: Option<String>,
    #[arg(long, help = "Only the event with this ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) event_id: Option<String>,
    #[arg(long, help = "Event type ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) event_type_id: Option<String>,
    #[arg(
        long,
        help = "Maximum number of items to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(long, help = "Result offset", allow_hyphen_values = true)]
    pub(crate) offset: Option<i64>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(long, help = "Property or metadata query", allow_hyphen_values = true)]
    pub(crate) query: Option<String>,
    #[arg(long, help = "Fields to query by", allow_hyphen_values = true, action = clap::ArgAction::Append)]
    pub(crate) query_field: Vec<String>,
    #[arg(
        long,
        help = "Sort column",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_by: Option<String>,
    #[arg(
        long,
        help = "Sort order for the --sort-by field: asc or desc",
        allow_hyphen_values = true,
        requires = "sort_by",
        value_parser = parse_non_blank
    )]
    pub(crate) sort_order: Option<String>,
    #[arg(
        long,
        help = "Exclude events before this time (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) start: Option<String>,
    #[arg(
        long,
        help = "Only events updated after this time (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) updated_after: Option<String>,
}

#[derive(Debug, Subcommand)]
enum ExtensionsCommand {
    #[command(about = "Show a Studio extension and a signed link to download it")]
    Get(ExtensionGetArgs),
    #[command(about = "List Studio extensions created for your organization")]
    List(FormatArgs),
    #[command(about = "Publish a Studio extension (.foxe) to your organization")]
    Publish(FileArgs),
    #[command(about = "Delete and unpublish a Studio extension from your organization")]
    Unpublish(ExtensionIdArgs),
}

#[derive(Debug, Args)]
pub(crate) struct FileArgs {
    #[arg(value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub(crate) file: String,
}

#[derive(Debug, Args)]
pub(crate) struct ExtensionGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "EXTENSION_ID")]
    pub(crate) extension_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct ExtensionIdArgs {
    #[arg(value_name = "EXTENSION_ID")]
    pub(crate) extension_id: String,
}

#[derive(Debug, Subcommand)]
enum ImportErrorsCommand {
    #[command(about = "List uploaded recordings whose import failed during processing")]
    List(ImportErrorListArgs),
}

#[derive(Debug, Args)]
pub(crate) struct ImportErrorListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(
        long,
        help = "Maximum number of items to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(
        long,
        help = "Number of items to skip before returning the results",
        allow_hyphen_values = true
    )]
    pub(crate) offset: Option<i64>,
    #[arg(long, help = "Device name", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) device_name: Option<String>,
    #[arg(
        long,
        help = "Pattern to match against the filename",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) filename_matches: Option<String>,
    #[arg(
        long,
        help = "Only import errors whose error message matches this text",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) error: Option<String>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(long, help = "Only import errors from imports enqueued by this site backfill job", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) site_backfill_job_id: Option<String>,
    #[arg(
        long,
        help = "Field to sort import errors by: createdAt, deviceName, error, requestId, or updatedAt",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_by: Option<String>,
    #[arg(
        long,
        help = "Sort order for the --sort-by field: asc or desc (default: asc)",
        allow_hyphen_values = true,
        requires = "sort_by",
        value_parser = parse_non_blank
    )]
    pub(crate) sort_order: Option<String>,
}

#[derive(Debug, Subcommand)]
enum SiteNotificationTokensCommand {
    #[command(about = "Create a bucket notification token for a Primary Site and print it once")]
    Add(SiteNotificationTokenAddArgs),
    #[command(about = "Delete a site notification token")]
    Delete(SiteNotificationTokenIdArgs),
    #[command(about = "List site notification tokens")]
    List(SiteNotificationTokenListArgs),
}

#[derive(Debug, Args)]
pub(crate) struct SiteNotificationTokenAddArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(long, help = "Primary Site ID (required)", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) site_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct SiteNotificationTokenIdArgs {
    #[arg(value_name = "TOKEN_ID")]
    pub(crate) token_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct SiteNotificationTokenListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(long, help = "Only tokens for this site ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) site_id: Option<String>,
}

#[derive(Debug, Subcommand)]
enum SiteTokensCommand {
    #[command(about = "Create a token for a site controller and print it once")]
    Add(SiteTokenAddArgs),
    #[command(about = "Delete a site token")]
    Delete(SiteTokenIdArgs),
    #[command(about = "List site tokens")]
    List(SiteTokenListArgs),
}

#[derive(Debug, Args)]
pub(crate) struct SiteTokenAddArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(long, help = "Site ID (required)", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) site_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct SiteTokenIdArgs {
    #[arg(value_name = "SITE_TOKEN_ID")]
    pub(crate) site_token_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct SiteTokenListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(long, help = "Only tokens for this site ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) site_id: Option<String>,
}

#[derive(Debug, Subcommand)]
enum LayoutsCommand {
    #[command(about = "Create a layout from a JSON file of layout data")]
    Add(LayoutAddArgs),
    #[command(about = "Delete a layout; restore brings it back")]
    Delete(LayoutIdArgs),
    #[command(about = "Update a layout's name, folder, permission, or data")]
    Edit(LayoutEditArgs),
    #[command(about = "Get a layout")]
    Get(LayoutGetArgs),
    #[command(
        about = "List layouts shared with your organization, plus your personal layouts when signed in with `foxglove auth login`"
    )]
    List(LayoutListArgs),
    #[command(about = "Restore a deleted layout")]
    Restore(LayoutIdArgs),
}

const LAYOUT_PERMISSION_HELP: &str =
    "Who can view and edit the layout: ORG_READ, ORG_WRITE, or CREATOR_WRITE (API keys can only use ORG_READ or ORG_WRITE)";
const LAYOUT_FOLDER_HELP: &str =
    "Folder that organizes the layout in the app; cannot contain a forward slash";

#[derive(Debug, Args)]
pub(crate) struct LayoutListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(
        long, help = "Include each layout's data in JSON output",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_data: bool,
    #[arg(
        long,
        help = "Only layouts updated since this time (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) updated_since: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct LayoutGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "LAYOUT_ID", value_parser = parse_id)]
    pub(crate) layout_id: String,
    #[arg(
        long, help = "Include the layout data in JSON output",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_data: bool,
}

#[derive(Debug, Args)]
pub(crate) struct LayoutIdArgs {
    #[arg(value_name = "LAYOUT_ID", value_parser = parse_id)]
    pub(crate) layout_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct LayoutAddArgs {
    #[arg(long, value_name = "FILE", value_hint = ValueHint::FilePath, help = "JSON file containing the layout data object")]
    pub(crate) data: PathBuf,
    #[arg(long, help = LAYOUT_FOLDER_HELP, allow_hyphen_values = true)]
    pub(crate) folder_name: Option<String>,
    #[arg(long, help = "ID for the new layout (at most 36 characters; defaults to a server-generated ID)", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) id: Option<String>,
    #[arg(long, help = "Display name", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) name: String,
    #[arg(long, help = LAYOUT_PERMISSION_HELP, allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) permission: String,
    #[arg(
        long,
        help = "When the layout was last saved locally (ISO 8601)",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) saved_at: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct LayoutEditArgs {
    #[arg(value_name = "LAYOUT_ID", value_parser = parse_id)]
    pub(crate) layout_id: String,
    #[arg(long, value_name = "FILE", value_hint = ValueHint::FilePath, help = "JSON file containing the new layout data object")]
    pub(crate) data: Option<PathBuf>,
    #[arg(
        long,
        help = "New folder for the layout; pass an empty value to remove it from its folder",
        allow_hyphen_values = true
    )]
    pub(crate) folder_name: Option<String>,
    #[arg(long, help = "New display name", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) name: Option<String>,
    #[arg(long, help = LAYOUT_PERMISSION_HELP, allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) permission: Option<String>,
    #[arg(
        long,
        help = "When this change was saved locally (ISO 8601); the API rejects a time older than the layout's last save. Defaults to now when signed in with `foxglove auth login`; omitted for API keys",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) saved_at: Option<String>,
}

#[derive(Debug, Subcommand)]
enum PendingImportsCommand {
    #[command(about = "List pending and errored import jobs for uploaded recordings")]
    List(PendingImportListArgs),
}

#[derive(Debug, Args)]
pub(crate) struct PendingImportListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(
        long,
        help = "Maximum number of items to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(
        long,
        help = "Number of items to skip before returning the results",
        allow_hyphen_values = true
    )]
    pub(crate) offset: Option<i64>,
    #[arg(long, help = "Device ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) device_id: Option<String>,
    #[arg(long, help = "Device name", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) device_name: Option<String>,
    #[arg(long, help = "Exact filename to match", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) filename: Option<String>,
    #[arg(long, help = "Key", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) key: Option<String>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(long, help = "Request ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) request_id: Option<String>,
    #[arg(
        long, help = "Show completed requests",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) show_completed: bool,
    #[arg(
        long, help = "Show quarantined requests",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) show_quarantined: bool,
    #[arg(long, help = "Site ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) site_id: Option<String>,
    #[arg(long, help = "Only imports enqueued by this site backfill job", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) site_backfill_job_id: Option<String>,
    #[arg(
        long,
        help = "Field to sort imports by: createdAt, updatedAt, deviceId, deviceName, importId, requestId, or error",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_by: Option<String>,
    #[arg(
        long,
        help = "Sort order for the --sort-by field: asc or desc (default: asc)",
        allow_hyphen_values = true,
        requires = "sort_by",
        value_parser = parse_non_blank
    )]
    pub(crate) sort_order: Option<String>,
    #[arg(
        long,
        help = "Only imports updated since this time",
        allow_hyphen_values = true
    )]
    pub(crate) updated_since: Option<String>,
    #[arg(
        long, help = "Only imports without a project",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) without_project: bool,
}

#[derive(Debug, Subcommand)]
enum OrgMembersCommand {
    #[command(
        about = "List organization members",
        long_about = "List the members of your organization. Requires an API key with the orgMembers.list capability that is not limited to specific projects."
    )]
    List(OrgMemberListArgs),
}

#[derive(Debug, Args)]
pub(crate) struct OrgMemberListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(
        long,
        help = "Maximum number of items to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(
        long,
        help = "Number of items to skip before returning the results",
        allow_hyphen_values = true
    )]
    pub(crate) offset: Option<i64>,
    #[arg(
        long,
        help = "Filter by project ID; the default project does not apply",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) project_id: Option<String>,
    #[arg(
        long,
        help = "Filter by name or email",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) search: Option<String>,
    #[arg(
        long,
        help = "Filter by role: admin or user",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) role: Option<String>,
    #[arg(
        long,
        help = "Filter by status: active, invited, pending-approval, or denied-approval",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) status: Option<String>,
    #[arg(
        long,
        help = "Field to sort members by: displayName, email, role, lastSeenAt, createdAt, status, or projectCount",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_by: Option<String>,
    #[arg(
        long,
        help = "Sort order for the --sort-by field: asc or desc",
        allow_hyphen_values = true,
        requires = "sort_by",
        value_parser = parse_non_blank
    )]
    pub(crate) sort_order: Option<String>,
}

#[derive(Debug, Subcommand)]
enum ProjectsCommand {
    #[command(about = "List projects")]
    List(FormatArgs),
    #[command(about = "Add or remove project members", subcommand)]
    Members(ProjectMembersCommand),
}

#[derive(Debug, Subcommand)]
enum ProjectMembersCommand {
    #[command(
        about = "Give organization members access to a project",
        long_about = "Give organization members access to a project. Members with the user role need this access to use an invite-only project. Organization admins can access every project, and members can access a project that is not invite-only without being added.\n\nEvery ID must belong to a member of the organization; if one is unknown, no members are added. Members who already have access are left unchanged. Requires an organization admin, or an API key with the projectMembers.update capability for the project."
    )]
    Add(ProjectMemberMutationArgs),
    #[command(
        about = "Remove organization members' access to a project",
        long_about = "Remove organization members' access to a project. Unknown IDs and members without access are left unchanged. Requires an organization admin, or an API key with the projectMembers.update capability for the project."
    )]
    Remove(ProjectMemberMutationArgs),
}

#[derive(Debug, Args)]
pub(crate) struct ProjectMemberMutationArgs {
    #[arg(value_name = "PROJECT_ID", value_parser = parse_id)]
    pub(crate) project_id: String,
    #[arg(
        value_name = "MEMBER_ID",
        help = "Organization member IDs (at most 50)",
        required = true,
        value_parser = parse_id
    )]
    pub(crate) member_ids: Vec<String>,
}

#[derive(Debug, Subcommand)]
enum RecordingsCommand {
    #[command(
        about = "Delete a recording from your organization",
        long_about = "Delete a recording and its data. For recordings imported from an Edge Site, only the imported data is removed: the edge copy and session membership remain. Use `recordings transfer RECORDING_ID` to restore its data."
    )]
    Delete(RecordingDeleteArgs),
    #[command(about = "Get a recording by ID or key")]
    Get(RecordingGetArgs),
    #[command(about = "List recordings")]
    List(Box<RecordingListArgs>),
    #[command(
        about = "Request transfer of a recording from its Edge Site to its configured Primary Site"
    )]
    Transfer(RecordingTransferArgs),
}

#[derive(Debug, Args)]
pub(crate) struct RecordingTransferArgs {
    #[arg(value_name = "RECORDING_ID")]
    pub(crate) id: String,
}

#[derive(Debug, Args)]
pub(crate) struct RecordingDeleteArgs {
    #[arg(value_name = "RECORDING_ID")]
    pub(crate) id: String,
}

#[derive(Debug, Args)]
pub(crate) struct RecordingGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "RECORDING_ID_OR_KEY", value_parser = parse_non_blank)]
    pub(crate) id: String,
}

#[derive(Debug, Args)]
pub(crate) struct RecordingListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(long, help = "Device ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) device_id: Option<String>,
    #[arg(long, help = "Device name", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) device_name: Option<String>,
    #[arg(long, help = "Edge site ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) edge_site_id: Option<String>,
    #[arg(
        long,
        help = "End of data range (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) end: Option<String>,
    #[arg(long, help = "Import status", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) import_status: Option<String>,
    #[arg(
        long,
        help = "Maximum number of items to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(
        long,
        help = "Only recordings whose metadata matches this query, e.g. key:value",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) metadata_query: Option<String>,
    #[arg(
        long, help = "Include MCAP metadata in the results",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_metadata: bool,
    #[arg(
        long,
        help = "Number of recordings to skip",
        allow_hyphen_values = true
    )]
    pub(crate) offset: Option<i64>,
    #[arg(long, help = "Recording file path", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) path: Option<String>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(long, help = "Session ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) session_id: Option<String>,
    #[arg(long, help = "Session key", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) session_key: Option<String>,
    #[arg(long, help = "Primary site ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) site_id: Option<String>,
    #[arg(long, help = "Sort field", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) sort_by: Option<String>,
    #[arg(long, help = "Sort order: asc or desc", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) sort_order: Option<String>,
    #[arg(
        long,
        help = "Start of data range (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) start: Option<String>,
    #[arg(long, help = "Only recordings containing this topic", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) topic: Option<String>,
    #[arg(
        long, help = "Only recordings without a device",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool,
        conflicts_with_all = ["device_id", "device_name"]
    )]
    pub(crate) without_device: bool,
    #[arg(
        long, help = "Only recordings without a session",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool,
        conflicts_with_all = ["session_id", "session_key"]
    )]
    pub(crate) without_session: bool,
}

#[derive(Debug, Subcommand)]
enum SessionsCommand {
    #[command(about = "Create a session")]
    Add(SessionAddArgs),
    #[command(about = "Delete a session")]
    Delete(SessionLookupArgs),
    #[command(about = "Change a session's key, custom properties, or recordings")]
    Edit(SessionEditArgs),
    #[command(about = "Get a session by ID or key")]
    Get(SessionLookupArgs),
    #[command(about = "List sessions in your organization")]
    List(SessionListArgs),
    #[command(about = "Manage the expected recordings for a session", subcommand)]
    Manifest(SessionManifestCommand),
    #[command(about = "List, add, or remove recordings in a session", subcommand)]
    Recordings(SessionRecordingsCommand),
}

const SESSION_MANIFEST_FILE_HELP: &str = r#"JSON file with expected recordings, e.g. {"items":[{"filename":"drive.mcap"},{"recordingKey":"front-camera"}]}"#;

#[derive(Debug, Args)]
pub(crate) struct SessionAddArgs {
    #[arg(long, help = "Device ID (omit, with no --recording-id, for a session without a device)", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) device_id: Option<String>,
    #[arg(long, help = "Recording to add to the session; repeat for more. All must belong to one device, or all have no device. The session takes their device when --device-id is omitted", allow_hyphen_values = true, action = clap::ArgAction::Append, value_parser = parse_id)]
    pub(crate) recording_id: Vec<String>,
    #[arg(long, value_name = "FILE", value_hint = ValueHint::FilePath, help = SESSION_MANIFEST_FILE_HELP)]
    pub(crate) manifest: Option<std::path::PathBuf>,
    #[arg(
        long,
        help = "Session key, unique within the project (cannot start or end with whitespace)",
        value_parser = parse_new_key,
        allow_hyphen_values = true
    )]
    pub(crate) key: Option<String>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(long, short = 'p', help = CUSTOM_PROPERTY_HELP, allow_hyphen_values = true, action = clap::ArgAction::Append)]
    pub(crate) property: Vec<String>,
}

#[derive(Debug, Args)]
pub(crate) struct SessionLookupArgs {
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(value_name = "SESSION_ID_OR_KEY", value_parser = parse_non_blank)]
    pub(crate) session: String,
}

#[derive(Debug, Subcommand)]
enum SessionManifestCommand {
    #[command(about = "Get the manifest revision and recording statuses as JSON")]
    Get(SessionLookupArgs),
    #[command(about = "Create or replace a manifest and print the saved manifest as JSON")]
    Set(SessionManifestSetArgs),
    #[command(about = "Delete a manifest while keeping the session's recordings")]
    Delete(SessionManifestDeleteArgs),
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("precondition").args(["previous_revision", "if_missing"])))]
pub(crate) struct SessionManifestSetArgs {
    #[command(flatten)]
    pub(crate) lookup: SessionLookupArgs,
    #[arg(value_name = "FILE", value_hint = ValueHint::FilePath, help = "JSON from manifest get, or a JSON file with filename or recordingKey selectors in an items array. Files without a revision require --previous-revision or --if-missing")]
    pub(crate) file: std::path::PathBuf,
    #[arg(long, value_name = "REVISION", value_parser = parse_id, help = "Replace the manifest only if its current revision matches")]
    pub(crate) previous_revision: Option<String>,
    #[arg(long, help = "Create only if the session has no manifest")]
    pub(crate) if_missing: bool,
}

#[derive(Debug, Args)]
pub(crate) struct SessionManifestDeleteArgs {
    #[command(flatten)]
    pub(crate) lookup: SessionLookupArgs,
    #[arg(long, value_name = "REVISION", value_parser = parse_id, help = "Delete the manifest only if its current revision matches")]
    pub(crate) previous_revision: String,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("change").args(["key", "remove_key", "property", "remove_property", "add_recording_id", "remove_recording_id"]).required(true).multiple(true)))]
pub(crate) struct SessionEditArgs {
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(value_name = "SESSION_ID_OR_KEY", value_parser = parse_non_blank)]
    pub(crate) session: String,
    #[arg(
        long,
        help = "New session key, unique within the project (cannot start or end with whitespace)",
        value_parser = parse_new_key,
        allow_hyphen_values = true,
        conflicts_with = "remove_key"
    )]
    pub(crate) key: Option<String>,
    #[arg(long, help = "Remove the existing session key")]
    pub(crate) remove_key: bool,
    #[arg(long, short = 'p', help = CUSTOM_PROPERTY_HELP, allow_hyphen_values = true, action = clap::ArgAction::Append)]
    pub(crate) property: Vec<String>,
    #[arg(long, help = REMOVE_PROPERTY_HELP, action = clap::ArgAction::Append, value_parser = parse_non_blank)]
    pub(crate) remove_property: Vec<String>,
    #[arg(long, value_name = "ID", help = "Recording ID to add to the session; repeat for more", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) add_recording_id: Vec<String>,
    #[arg(long, value_name = "ID", help = "Recording ID to remove from the session; repeat for more", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) remove_recording_id: Vec<String>,
}

#[derive(Debug, Args)]
pub(crate) struct SessionListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(
        long,
        help = "Maximum number of items to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(
        long,
        help = "Number of items to skip before returning the results",
        allow_hyphen_values = true
    )]
    pub(crate) offset: Option<i64>,
    #[arg(
        long,
        help = "Only include sessions created at or after this time (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) created_after: Option<String>,
    #[arg(
        long,
        help = "Only include sessions created at or before this time (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) created_before: Option<String>,
    #[arg(long, help = "Filter by device ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) device_id: Option<String>,
    #[arg(long, help = "Filter by device name", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) device_name: Option<String>,
    #[arg(
        long,
        help = "End of a time range the session's recordings must overlap (ISO 8601); give with --start",
        allow_hyphen_values = true
    )]
    pub(crate) end: Option<String>,
    #[arg(
        long, help = "Only include sessions with recordings. Use --has-recordings=false for empty sessions",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        value_parser = parse_bool
    )]
    pub(crate) has_recordings: Option<bool>,
    #[arg(
        long,
        help = "Filter by a case-insensitive partial match on the session key",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) key_matches: Option<String>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(
        long,
        help = "Filter by session custom properties, for example 'vehicle:car note:\"night run\"'",
        allow_hyphen_values = true
    )]
    pub(crate) query: Option<String>,
    #[arg(
        long,
        help = "Field to sort sessions by: id, createdAt, or updatedAt (default: createdAt, newest first)",
        allow_hyphen_values = true,
        value_parser = parse_non_blank
    )]
    pub(crate) sort_by: Option<String>,
    #[arg(
        long,
        help = "Sort order for the --sort-by field: asc or desc (default: desc)",
        allow_hyphen_values = true,
        requires = "sort_by",
        value_parser = parse_non_blank
    )]
    pub(crate) sort_order: Option<String>,
    #[arg(
        long,
        help = "Start of a time range the session's recordings must overlap (ISO 8601); give with --end",
        allow_hyphen_values = true
    )]
    pub(crate) start: Option<String>,
    #[arg(
        long, help = "Only sessions without a device",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool,
        conflicts_with_all = ["device_id", "device_name"]
    )]
    pub(crate) without_device: bool,
}

#[derive(Debug, Subcommand)]
enum SessionRecordingsCommand {
    #[command(about = "Assign a recording to a session")]
    Add(SessionRecordingMutationArgs),
    #[command(about = "List recording IDs in a session")]
    List(SessionLookupArgs),
    #[command(about = "Remove a recording from a session")]
    Remove(SessionRecordingMutationArgs),
}

#[derive(Debug, Args)]
pub(crate) struct SessionRecordingMutationArgs {
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(value_name = "SESSION", value_parser = parse_non_blank)]
    pub(crate) session: String,
    #[arg(value_name = "RECORDING", value_parser = parse_non_blank)]
    pub(crate) recording: String,
}

#[derive(Debug, Subcommand)]
enum SitesCommand {
    #[command(about = "Create a site")]
    Add(SiteAddArgs),
    #[command(
        about = "Delete a site",
        long_about = "Delete a site. Deletion is permanent: recordings stored at the site are no longer available through Foxglove. Shut down the site's deployment before deleting it. Files in the site's own storage are not removed."
    )]
    Delete(SiteIdArgs),
    #[command(about = "Edit a site's name, retention period, or URL")]
    Edit(SiteEditArgs),
    #[command(about = "Get a site")]
    Get(SiteGetArgs),
    #[command(
        name = "ingest-path-policy",
        about = "Get or save a site's ingest path policy",
        subcommand
    )]
    IngestPathPolicy(SitePolicyCommand),
    #[command(about = "List sites")]
    List(FormatArgs),
    #[command(
        name = "notify-bucket",
        about = "Notify a Primary Site that an object in its bucket was created or removed",
        long_about = "Notify a Primary Site that an object in its bucket was created or removed. Most users should have their storage provider send these notifications automatically instead. This request authenticates with a Site Bucket Notification Token (fox_snt_...), not your login: pass it with --token or FOXGLOVE_SITE_NOTIFICATION_TOKEN."
    )]
    NotifyBucket(SiteBucketNotificationArgs),
}

#[derive(Debug, Subcommand)]
enum SitePolicyCommand {
    #[command(
        about = "Print a site's latest ingest path policy revision as JSON",
        long_about = "Print a site's latest ingest path policy revision as JSON. A saved policy with an empty rules list ignores every path; a site with no saved policy prints nothing on stdout."
    )]
    Get(SiteIdArgs),
    #[command(
        about = "Save a site's ingest path policy from a JSON file",
        long_about = "Save a site's ingest path policy from a JSON file holding schemaVersion and a rules array; the first matching rule wins, and an empty rules list ignores every path. A new revision is recorded only when the policy changes. Only Bring Your Own Storage sites accept a policy."
    )]
    Set(SitePolicySetArgs),
}

#[derive(Debug, Args)]
pub(crate) struct SiteAddArgs {
    #[arg(long, help = "Name of the site", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) name: String,
    #[arg(
        long = "type",
        value_name = "TYPE",
        help = "Type of site to create",
        value_parser = ["self-hosted", "edge"]
    )]
    pub(crate) site_type: String,
    #[arg(
        long,
        value_name = "SECONDS",
        help = "How long an Edge Site keeps the recordings it creates, in seconds; 0 keeps them indefinitely",
        value_parser = clap::value_parser!(u64)
    )]
    pub(crate) retain_recordings_seconds: Option<u64>,
}

#[derive(Debug, Args)]
pub(crate) struct SiteBucketNotificationArgs {
    #[arg(long, help = "Unique message ID; object-created notifications are deduplicated on it", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) message_id: String,
    #[arg(long, help = "Name of the object in the bucket", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) file_name: String,
    #[arg(long, help = "Bucket name", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) bucket_name: String,
    #[arg(
        long,
        help = "Storage provider of the bucket; must match the site's inbox or indexed bucket",
        value_parser = ["google_cloud", "aws", "azure", "s3_compatible"]
    )]
    pub(crate) storage_provider: String,
    #[arg(long, help = "Azure storage account that contains the container; only valid with --storage-provider azure, and required there for bring-your-own-storage sites", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) azure_storage_account_name: Option<String>,
    #[arg(
        long,
        help = "Kind of object event (default: object_created)",
        value_parser = ["object_created", "object_removed"]
    )]
    pub(crate) notification_type: Option<String>,
    #[arg(long, help = "Device to associate with the recording (object_created only)", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) device_id: Option<String>,
    #[arg(long, help = "Name of the device to associate with the recording; created if it does not exist (object_created only)", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) device_name: Option<String>,
    #[arg(long, help = "Project to associate with the recording (object_created only)", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) project_id: Option<String>,
    #[arg(long, help = "Existing session to associate with the recording (object_created only)", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) session_id: Option<String>,
    #[arg(long, help = "Key of a session to associate with the recording; ignored with --session-id (object_created only)", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) session_key: Option<String>,
    #[arg(long, value_name = "TOKEN", help = "Site Bucket Notification Token (default: FOXGLOVE_SITE_NOTIFICATION_TOKEN)", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) token: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct SiteIdArgs {
    #[arg(value_name = "SITE_ID", value_parser = parse_id)]
    pub(crate) site_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct SiteGetArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(value_name = "SITE_ID", value_parser = parse_id)]
    pub(crate) site_id: String,
}

#[derive(Debug, Args)]
pub(crate) struct SiteEditArgs {
    #[arg(value_name = "SITE_ID", value_parser = parse_id)]
    pub(crate) site_id: String,
    #[arg(long, help = "New name of the site", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) name: Option<String>,
    #[arg(
        long,
        value_name = "SECONDS",
        help = "How long an Edge Site keeps the recordings it creates, in seconds; 0 keeps them indefinitely",
        value_parser = clap::value_parser!(u64)
    )]
    pub(crate) retain_recordings_seconds: Option<u64>,
    #[arg(
        long,
        help = "URL a self-hosted Primary Site exposes for accessing its data",
        value_parser = parse_non_blank
    )]
    pub(crate) url: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct SitePolicySetArgs {
    #[arg(value_name = "SITE_ID", value_parser = parse_id)]
    pub(crate) site_id: String,
    #[arg(value_name = "FILE", value_hint = ValueHint::FilePath, help = "JSON file with the policy's schemaVersion and rules, or the output of `ingest-path-policy get`")]
    pub(crate) file: std::path::PathBuf,
    #[arg(
        long,
        value_name = "REVISION",
        help = "Revision the policy was edited from (default: the revision in a saved `get` output); the save fails if another revision has replaced it (0 when the site has no saved policy)",
        value_parser = clap::value_parser!(u64)
    )]
    pub(crate) previous_revision: Option<u64>,
}

#[derive(Debug, Subcommand)]
enum TopicsCommand {
    #[command(about = "List topics")]
    List(TopicListArgs),
}

#[derive(Debug, Args)]
pub(crate) struct TopicListArgs {
    #[command(flatten)]
    format: FormatArgs,
    #[arg(long, help = "Device ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) device_id: Option<String>,
    #[arg(long, help = "Device name", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) device_name: Option<String>,
    #[arg(
        long,
        help = "End of topic time range (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) end: Option<String>,
    #[arg(long, help = "Episode ID", allow_hyphen_values = true, value_parser = parse_id, conflicts_with_all = ["device_id", "device_name", "recording_id", "recording_key", "session_id", "session_key"])]
    pub(crate) episode_id: Option<String>,
    #[arg(long, help = "Episode version to list topics for; requires --episode-id (default: the newest episode version)", requires = "episode_id", value_parser = clap::value_parser!(i32).range(1..))]
    pub(crate) episode_version: Option<i32>,
    #[arg(
        long, help = "Include full topic schemas",
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value = "false",
        value_parser = parse_bool
    )]
    pub(crate) include_schemas: bool,
    #[arg(
        long,
        help = "Maximum number of items to return (1-2000, default: 50)",
        allow_hyphen_values = true,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: Option<i64>,
    #[arg(long, help = "Number of topics to skip", allow_hyphen_values = true)]
    pub(crate) offset: Option<i64>,
    #[arg(long, help = PROJECT_ID_HELP, allow_hyphen_values = true, value_parser = parse_trimmed)]
    pub(crate) project_id: Option<String>,
    #[arg(long, help = "Recording ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) recording_id: Option<String>,
    #[arg(long, help = "Recording key", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) recording_key: Option<String>,
    #[arg(long, help = "Session ID", allow_hyphen_values = true, value_parser = parse_id)]
    pub(crate) session_id: Option<String>,
    #[arg(long, help = "Session key", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) session_key: Option<String>,
    #[arg(long, help = "Sort by topic or version", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) sort_by: Option<String>,
    #[arg(long, help = "Sort order: asc or desc", allow_hyphen_values = true, value_parser = parse_non_blank)]
    pub(crate) sort_order: Option<String>,
    #[arg(
        long,
        help = "Start of topic time range (ISO 8601)",
        allow_hyphen_values = true
    )]
    pub(crate) start: Option<String>,
}

#[derive(Debug, Args)]
struct FormatArgs {
    #[arg(
        long,
        help = "Render output in table, JSON, or CSV format",
        value_enum,
        default_value = "table"
    )]
    format: Format,
}

/// Captured process output and status for one invocation.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Outcome {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: u8,
}

impl Outcome {
    pub(crate) fn success(stdout: impl Into<Vec<u8>>) -> Self {
        Self {
            stdout: stdout.into(),
            ..Self::default()
        }
    }

    pub(crate) fn failure(stderr: impl Into<Vec<u8>>) -> Self {
        Self {
            stderr: stderr.into(),
            exit_code: 1,
            ..Self::default()
        }
    }

    pub(crate) fn notice(stderr: impl Into<Vec<u8>>) -> Self {
        Self {
            stderr: stderr.into(),
            ..Self::default()
        }
    }
}

pub async fn run_async(
    cli_args: &[OsString],
    stdin: &mut dyn BufRead,
    prompt_writer: &mut dyn std::io::Write,
) -> Outcome {
    let mut argv = Vec::with_capacity(cli_args.len() + 1);
    argv.push(OsString::from(ROOT_COMMAND));
    // Clap's generated `help` subcommand accepts a target path, but treats a
    // following `--help` as a target name. Convert `<path> help --help` to the
    // equivalent `<path> --help`, preserving global flags in either position.
    for (index, argument) in cli_args.iter().enumerate() {
        if argument == "help" && cli_args.get(index + 1).is_some_and(|next| next == "--help") {
            continue;
        }
        argv.push(argument.clone());
    }
    let app_available = app::is_available();
    match parse(root_command(app_available), &argv) {
        Ok(Invocation::Cli(cli)) => dispatch(*cli, stdin, prompt_writer).await,
        Ok(Invocation::App(AppCommand::Tool(tool))) if tool.help && tool.name.is_none() => {
            app_tool_help()
        }
        Ok(Invocation::App(command)) => app::run(command, stdin).await,
        Err(error) if error.kind() == ErrorKind::DisplayHelp => Outcome::success(error.to_string()),
        Err(_) if !app_available && names_app(argv) => app::unavailable_outcome(),
        Err(error) => Outcome::failure(error.to_string()),
    }
}

enum Invocation {
    Cli(Box<Cli>),
    App(AppCommand),
}

fn parse(mut command: Command, argv: &[OsString]) -> Result<Invocation, clap::Error> {
    let mut matches = command.try_get_matches_from_mut(argv)?;
    if let Some((APP_COMMAND, app)) = matches.subcommand() {
        AppCommand::from_arg_matches(app).map(Invocation::App)
    } else {
        Cli::from_arg_matches_mut(&mut matches).map(|cli| Invocation::Cli(Box::new(cli)))
    }
    .map_err(|error| error.format(&mut command))
}

/// Whether arguments that failed to parse without the `app` command are for that command.
fn names_app(argv: Vec<OsString>) -> bool {
    let accept_any = |name| {
        Command::new(name).disable_help_flag(true).arg(
            clap::Arg::new("arguments")
                .num_args(0..)
                .trailing_var_arg(true)
                .allow_hyphen_values(true),
        )
    };
    let app = accept_any(APP_COMMAND).subcommands(["open", "status", "tool"].map(accept_any));
    match Cli::command().subcommand(app).try_get_matches_from(argv) {
        Ok(_) => true,
        Err(error) => error.kind() == ErrorKind::DisplayHelp,
    }
}

fn app_tool_help() -> Outcome {
    let mut command = root_command(true);
    command.build();
    let help = command
        .find_subcommand_mut(APP_COMMAND)
        .and_then(|app| app.find_subcommand_mut("tool"))
        .map(|tool| tool.render_long_help().to_string())
        .unwrap_or_default();
    Outcome::success(help)
}

async fn dispatch(cli: Cli, stdin: &mut dyn BufRead, writer: &mut dyn Write) -> Outcome {
    let Cli {
        client_id,
        config,
        debug,
        command,
    } = cli;
    let Some(command) = command else {
        return root_help_outcome();
    };
    match command {
        CliCommand::Version => Outcome::success(format!("{}\n", runtime::version())),
        CliCommand::Config(ConfigCommand::Get(args)) => run_config_get(args.key, config.as_deref()),
        CliCommand::Config(ConfigCommand::Set(args)) => run_config_set(&args, config.as_deref()),
        CliCommand::Config(ConfigCommand::Unset(args)) => {
            run_config_unset(args.key, config.as_deref())
        }
        CliCommand::Auth(AuthCommand::ConfigureApiKey(args)) => {
            configure_api_key(&args, config.as_deref(), stdin, writer)
        }
        CliCommand::Auth(AuthCommand::Login(args)) => {
            auth::login(
                &args,
                config.as_deref(),
                client_id.as_deref(),
                debug,
                writer,
            )
            .await
        }
        CliCommand::Completion(shell) => {
            let (shell, no_descriptions) = match shell {
                CompletionCommand::Bash(args) => ("bash", args.no_descriptions),
                CompletionCommand::Fish(args) => ("fish", args.no_descriptions),
                CompletionCommand::Powershell(args) => ("powershell", args.no_descriptions),
                CompletionCommand::Zsh(args) => ("zsh", args.no_descriptions),
            };
            completion_script(shell, no_descriptions)
        }
        other => {
            dispatch_api_command(
                other,
                config.as_deref(),
                client_id.as_deref(),
                debug,
                stdin,
                writer,
            )
            .await
        }
    }
}

/// Keep this selector map in sync with handlers that call `or_project`.
fn command_project_scope(
    command: &CliCommand,
    runtime: &runtime::Runtime,
) -> Option<runtime::ProjectScope> {
    let flag = match command {
        CliCommand::Attachments(AttachmentsCommand::List(args)) => &args.project_id,
        CliCommand::Automations(
            AutomationsCommand::Add(AutomationAddArgs { project_id, .. })
            | AutomationsCommand::List(AutomationListArgs { project_id, .. }),
        ) => project_id,
        CliCommand::Automations(AutomationsCommand::Runs(AutomationRunsCommand::List(args))) => {
            &args.project_id
        }
        CliCommand::Coverage(CoverageCommand::List(args)) => &args.project_id,
        CliCommand::Export(args) => &args.project_id,
        CliCommand::Upload(args) => &args.project_id,
        CliCommand::Datasets(DatasetsCommand::Add(args)) => &args.project_id,
        CliCommand::Datasets(DatasetsCommand::List(args)) => &args.project_id,
        CliCommand::DeviceTokens(DeviceTokensCommand::Add(args)) => {
            if args.device_id.is_some() && args.project_id.is_none() {
                return None;
            }
            &args.project_id
        }
        CliCommand::Devices(DevicesCommand::Add(args)) => &args.project_id,
        CliCommand::Devices(DevicesCommand::Delete(args)) => &args.project_id,
        CliCommand::Devices(DevicesCommand::Edit(args)) => &args.update.project_id,
        CliCommand::Devices(DevicesCommand::Get(args)) => &args.project_id,
        CliCommand::Devices(DevicesCommand::List(args)) => &args.project_id,
        CliCommand::Devices(DevicesCommand::PropertyIntervals(command)) => match command {
            DevicePropertyIntervalsCommand::Get(args) => &args.project_id,
            DevicePropertyIntervalsCommand::List(args) => &args.project_id,
            DevicePropertyIntervalsCommand::Update(args) => &args.project_id,
        },
        CliCommand::Episodes(EpisodesCommand::Add(args)) => &args.project_id,
        CliCommand::Episodes(EpisodesCommand::List(args)) => &args.project_id,
        CliCommand::Events(EventsCommand::Add(args)) => &args.project_id,
        CliCommand::Events(EventsCommand::List(args)) => &args.project_id,
        CliCommand::ImportErrors(ImportErrorsCommand::List(args)) => &args.project_id,
        CliCommand::PendingImports(PendingImportsCommand::List(args)) => {
            if args.without_project {
                return Some(runtime::ProjectScope {
                    id: String::new(),
                    source: "--without-project",
                });
            }
            &args.project_id
        }
        CliCommand::Recordings(RecordingsCommand::List(args)) => &args.project_id,
        CliCommand::Sessions(SessionsCommand::Add(args)) => &args.project_id,
        CliCommand::Sessions(SessionsCommand::Edit(args)) => &args.project_id,
        CliCommand::Sessions(SessionsCommand::List(args)) => &args.project_id,
        CliCommand::Sessions(
            SessionsCommand::Get(args)
            | SessionsCommand::Delete(args)
            | SessionsCommand::Manifest(SessionManifestCommand::Get(args))
            | SessionsCommand::Recordings(SessionRecordingsCommand::List(args)),
        ) => &args.project_id,
        CliCommand::Sessions(SessionsCommand::Manifest(SessionManifestCommand::Set(args))) => {
            &args.lookup.project_id
        }
        CliCommand::Sessions(SessionsCommand::Manifest(SessionManifestCommand::Delete(args))) => {
            &args.lookup.project_id
        }
        CliCommand::Sessions(SessionsCommand::Recordings(
            SessionRecordingsCommand::Add(args) | SessionRecordingsCommand::Remove(args),
        )) => &args.project_id,
        CliCommand::Topics(TopicsCommand::List(args)) => &args.project_id,
        _ => return None,
    };
    Some(runtime.project_scope(flag.as_deref()))
}

fn log_project_scope(command: &CliCommand, runtime: &runtime::Runtime) {
    if let Some(scope) = command_project_scope(command, runtime) {
        let id = if scope.id.is_empty() {
            "unscoped"
        } else {
            &scope.id
        };
        let _ = writeln!(
            std::io::stderr(),
            "[DEBUG] Project scope: {id} (source: {})",
            scope.source
        );
    }
}

async fn dispatch_api_command(
    command: CliCommand,
    config_path: Option<&std::path::Path>,
    client_id: Option<&str>,
    debug: bool,
    stdin: &mut dyn BufRead,
    writer: &mut dyn Write,
) -> Outcome {
    let runtime = match runtime::load(config_path, client_id, debug) {
        Ok(runtime) => runtime,
        Err(error) => return Outcome::failure(error),
    };
    if debug {
        log_project_scope(&command, &runtime);
    }
    match command {
        CliCommand::Attachments(command) => {
            dispatch_attachment_command(&runtime, command, writer).await
        }
        CliCommand::Auth(AuthCommand::Info) => auth::info(&runtime).await,
        CliCommand::Automations(command) => dispatch_automation_command(&runtime, command).await,
        CliCommand::Coverage(CoverageCommand::List(args)) => {
            let format = args.format.format;
            coverage::list(&runtime, &args, format).await
        }
        CliCommand::LakeFiles(LakeFilesCommand::List(args)) => {
            let format = args.format.format;
            lake_files::list(&runtime, &args, format).await
        }
        CliCommand::Export(args) => {
            let diagnostic = debug
                .then(|| export::export_debug_request(&runtime, &args))
                .flatten();
            if let Some(diagnostic) = diagnostic {
                let _ = std::io::stderr().write_all(diagnostic.as_bytes());
            }
            export::export_data(&runtime, &args, writer).await
        }
        CliCommand::Upload(args) => upload::upload_file(&runtime, &args).await,
        CliCommand::CustomProperties(command) => dispatch_property_command(&runtime, command).await,
        CliCommand::Datasets(command) => dispatch_dataset_command(&runtime, command).await,
        CliCommand::DeviceTokens(command) => dispatch_device_token_command(&runtime, command).await,
        CliCommand::Devices(command) => dispatch_device_command(&runtime, command).await,
        CliCommand::Episodes(command) => dispatch_episode_command(&runtime, command).await,
        CliCommand::EventTypes(command) => dispatch_event_type_command(&runtime, command).await,
        CliCommand::Events(command) => dispatch_event_command(&runtime, command, stdin).await,
        CliCommand::Extensions(command) => dispatch_extension_command(&runtime, command).await,
        CliCommand::ImportErrors(ImportErrorsCommand::List(args)) => {
            let format = args.format.format;
            pending_imports::list_import_errors(&runtime, &args, format).await
        }
        CliCommand::Layouts(command) => dispatch_layout_command(&runtime, command).await,
        CliCommand::OrgMembers(OrgMembersCommand::List(args)) => {
            let format = args.format.format;
            org_members::list_org_members(&runtime, &args, format).await
        }
        CliCommand::PendingImports(PendingImportsCommand::List(args)) => {
            let format = args.format.format;
            pending_imports::list_pending_imports(&runtime, &args, format).await
        }
        CliCommand::Projects(ProjectsCommand::List(args)) => {
            projects::list_projects(&runtime, args.format).await
        }
        CliCommand::Projects(ProjectsCommand::Members(ProjectMembersCommand::Add(args))) => {
            projects::change_project_members(&runtime, &args, projects::MemberChange::Add).await
        }
        CliCommand::Projects(ProjectsCommand::Members(ProjectMembersCommand::Remove(args))) => {
            projects::change_project_members(&runtime, &args, projects::MemberChange::Remove).await
        }
        CliCommand::Recordings(command) => dispatch_recording_command(&runtime, command).await,
        CliCommand::Sessions(command) => dispatch_session_command(&runtime, command).await,
        CliCommand::SiteNotificationTokens(command) => {
            dispatch_site_notification_token_command(&runtime, command).await
        }
        CliCommand::SiteTokens(command) => dispatch_site_token_command(&runtime, command).await,
        CliCommand::Sites(command) => dispatch_site_command(&runtime, command).await,
        CliCommand::Topics(TopicsCommand::List(args)) => {
            let format = args.format.format;
            topics::list_topics(&runtime, &args, format).await
        }
        CliCommand::Auth(AuthCommand::ConfigureApiKey(_) | AuthCommand::Login(_))
        | CliCommand::Completion(_)
        | CliCommand::Config(_)
        | CliCommand::Version => unreachable!("handled before API dispatch"),
    }
}

async fn dispatch_automation_command(
    runtime: &runtime::Runtime,
    command: AutomationsCommand,
) -> Outcome {
    match command {
        AutomationsCommand::Add(args) => automations::add_automation(runtime, &args).await,
        AutomationsCommand::Delete(args) => automations::delete_automation(runtime, &args).await,
        AutomationsCommand::Edit(args) => automations::edit_automation(runtime, &args).await,
        AutomationsCommand::Get(args) => {
            let format = args.format.format;
            automations::get_automation(runtime, &args, format).await
        }
        AutomationsCommand::List(args) => {
            let format = args.format.format;
            automations::list_automations(runtime, &args, format).await
        }
        AutomationsCommand::Runs(AutomationRunsCommand::Add(args)) => {
            automations::add_run(runtime, &args).await
        }
        AutomationsCommand::Runs(AutomationRunsCommand::Delete(args)) => {
            automations::delete_run(runtime, &args).await
        }
        AutomationsCommand::Runs(AutomationRunsCommand::Get(args)) => {
            let format = args.format.format;
            automations::get_run(runtime, &args, format).await
        }
        AutomationsCommand::Runs(AutomationRunsCommand::List(args)) => {
            let format = args.format.format;
            automations::list_runs(runtime, &args, format).await
        }
        AutomationsCommand::Trigger(AutomationTriggerCommand::Delete(args)) => {
            automations::delete_trigger(runtime, &args).await
        }
        AutomationsCommand::Trigger(AutomationTriggerCommand::Get(args)) => {
            let format = args.format.format;
            automations::get_trigger(runtime, &args, format).await
        }
        AutomationsCommand::Trigger(AutomationTriggerCommand::Set(args)) => {
            automations::set_trigger(runtime, &args).await
        }
    }
}

async fn dispatch_property_command(
    runtime: &runtime::Runtime,
    command: CustomPropertiesCommand,
) -> Outcome {
    match command {
        CustomPropertiesCommand::Add(args) => {
            custom_properties::add_custom_property(runtime, &args).await
        }
        CustomPropertiesCommand::Delete(args) => {
            custom_properties::delete_custom_property(runtime, &args).await
        }
        CustomPropertiesCommand::Edit(args) => {
            custom_properties::edit_custom_property(runtime, &args).await
        }
        CustomPropertiesCommand::Get(args) => {
            let format = args.format.format;
            custom_properties::get_custom_property(runtime, &args, format).await
        }
        CustomPropertiesCommand::List(args) => {
            let format = args.format.format;
            custom_properties::list_custom_properties(runtime, &args, format).await
        }
    }
}

async fn dispatch_attachment_command(
    runtime: &runtime::Runtime,
    command: AttachmentsCommand,
    writer: &mut dyn Write,
) -> Outcome {
    match command {
        AttachmentsCommand::Download(args) => {
            let stdout_is_terminal = std::io::stdout().is_terminal();
            attachments::download_attachment(runtime, &args, writer, stdout_is_terminal).await
        }
        AttachmentsCommand::Get(args) => {
            let format = args.format.format;
            attachments::get_attachment(runtime, &args, format).await
        }
        AttachmentsCommand::List(args) => {
            let format = args.format.format;
            attachments::list_attachments(runtime, &args, format).await
        }
    }
}

async fn dispatch_device_token_command(
    runtime: &runtime::Runtime,
    command: DeviceTokensCommand,
) -> Outcome {
    match command {
        DeviceTokensCommand::Add(args) => {
            device_tokens::add_device_token(runtime, &args, args.format.format).await
        }
        DeviceTokensCommand::Delete(args) => {
            device_tokens::delete_device_token(runtime, &args).await
        }
        DeviceTokensCommand::Edit(args) => device_tokens::edit_device_token(runtime, &args).await,
        DeviceTokensCommand::Get(args) => {
            device_tokens::get_device_token(runtime, &args, args.format.format).await
        }
        DeviceTokensCommand::List(args) => {
            device_tokens::list_device_tokens(runtime, &args, args.format.format).await
        }
    }
}

async fn dispatch_extension_command(
    runtime: &runtime::Runtime,
    command: ExtensionsCommand,
) -> Outcome {
    match command {
        ExtensionsCommand::Get(args) => {
            let format = args.format.format;
            extensions::get_extension(runtime, &args, format).await
        }
        ExtensionsCommand::List(args) => extensions::list_extensions(runtime, args.format).await,
        ExtensionsCommand::Publish(args) => extensions::publish_extension(runtime, &args).await,
        ExtensionsCommand::Unpublish(args) => extensions::unpublish_extension(runtime, &args).await,
    }
}

async fn dispatch_layout_command(runtime: &runtime::Runtime, command: LayoutsCommand) -> Outcome {
    match command {
        LayoutsCommand::Add(args) => layouts::add_layout(runtime, &args).await,
        LayoutsCommand::Delete(args) => layouts::delete_layout(runtime, &args).await,
        LayoutsCommand::Edit(args) => layouts::edit_layout(runtime, &args).await,
        LayoutsCommand::Get(args) => {
            let format = args.format.format;
            layouts::get_layout(runtime, &args, format).await
        }
        LayoutsCommand::List(args) => {
            let format = args.format.format;
            layouts::list_layouts(runtime, &args, format).await
        }
        LayoutsCommand::Restore(args) => layouts::restore_layout(runtime, &args).await,
    }
}

async fn dispatch_dataset_command(runtime: &runtime::Runtime, command: DatasetsCommand) -> Outcome {
    match command {
        DatasetsCommand::Add(args) => datasets::add_dataset(runtime, &args).await,
        DatasetsCommand::Commit(args) => datasets::commit_dataset(runtime, &args).await,
        DatasetsCommand::Delete(args) => datasets::delete_dataset(runtime, &args).await,
        DatasetsCommand::Discard(args) => datasets::discard_dataset(runtime, &args).await,
        DatasetsCommand::Download(args) => datasets::download_dataset(runtime, &args).await,
        DatasetsCommand::Edit(args) => datasets::edit_dataset(runtime, &args).await,
        DatasetsCommand::Episodes(DatasetEpisodesCommand::Add(args)) => {
            datasets::patch_dataset_episodes(
                runtime,
                &args.episodes,
                datasets::EpisodeChange::Add,
                args.episode_version,
            )
            .await
        }
        DatasetsCommand::Episodes(DatasetEpisodesCommand::Edit(args)) => {
            datasets::edit_dataset_episodes(runtime, args).await
        }
        DatasetsCommand::Episodes(DatasetEpisodesCommand::Update(args)) => {
            datasets::patch_dataset_episodes(
                runtime,
                &args.episodes,
                datasets::EpisodeChange::Update,
                args.episode_version,
            )
            .await
        }
        DatasetsCommand::Episodes(DatasetEpisodesCommand::List(args)) => {
            let format = args.format.format;
            datasets::list_dataset_episodes(runtime, &args, format).await
        }
        DatasetsCommand::Episodes(DatasetEpisodesCommand::Remove(args)) => {
            datasets::patch_dataset_episodes(runtime, &args, datasets::EpisodeChange::Remove, None)
                .await
        }
        DatasetsCommand::Get(args) => {
            let format = args.format.format;
            datasets::get_dataset(runtime, &args, format).await
        }
        DatasetsCommand::List(args) => {
            let format = args.format.format;
            datasets::list_datasets(runtime, &args, format).await
        }
        DatasetsCommand::Versions(command) => {
            dispatch_dataset_version_command(runtime, command).await
        }
    }
}

async fn dispatch_device_command(runtime: &runtime::Runtime, command: DevicesCommand) -> Outcome {
    match command {
        DevicesCommand::Add(args) => devices::add_device(runtime, &args).await,
        DevicesCommand::Delete(args) => devices::delete_device(runtime, &args).await,
        DevicesCommand::Edit(args) => devices::edit_device(runtime, &args).await,
        DevicesCommand::Get(args) => {
            let format = args.format.format;
            devices::get_device(runtime, &args, format).await
        }
        DevicesCommand::List(args) => {
            let format = args.format.format;
            devices::list_devices(runtime, &args, format).await
        }
        DevicesCommand::PropertyIntervals(command) => match command {
            DevicePropertyIntervalsCommand::Get(args) => {
                let format = args.format.format;
                devices::get_property_interval(runtime, &args, format).await
            }
            DevicePropertyIntervalsCommand::List(args) => {
                let format = args.format.format;
                devices::list_property_intervals(runtime, &args, format).await
            }
            DevicePropertyIntervalsCommand::Update(args) => {
                devices::update_property_interval(runtime, &args).await
            }
        },
    }
}

async fn dispatch_dataset_version_command(
    runtime: &runtime::Runtime,
    command: DatasetVersionsCommand,
) -> Outcome {
    match command {
        DatasetVersionsCommand::Clone(args) => datasets::clone_version(runtime, &args).await,
        DatasetVersionsCommand::Compare(args) => {
            let format = args.format.format;
            datasets::compare_versions(runtime, &args, format).await
        }
        DatasetVersionsCommand::Edit(args) => datasets::edit_version(runtime, &args).await,
        DatasetVersionsCommand::Get(args) => {
            let format = args.format.format;
            datasets::get_version(runtime, &args, format).await
        }
        DatasetVersionsCommand::List(args) => {
            let format = args.format.format;
            datasets::list_versions(runtime, &args, format).await
        }
        DatasetVersionsCommand::Restore(args) => datasets::restore_version(runtime, &args).await,
    }
}

async fn dispatch_event_command(
    runtime: &runtime::Runtime,
    command: EventsCommand,
    stdin: &mut dyn BufRead,
) -> Outcome {
    match command {
        EventsCommand::Add(args) => events::add_event(runtime, &args).await,
        EventsCommand::Batch { file, format } => {
            events::batch_events(runtime, &file, stdin, format.format).await
        }
        EventsCommand::Delete(args) => events::delete_event(runtime, &args).await,
        EventsCommand::Edit(args) => events::edit_event(runtime, &args).await,
        EventsCommand::Get(args) => {
            let format = args.format.format;
            events::get_event(runtime, &args, format).await
        }
        EventsCommand::List(args) => {
            let format = args.format.format;
            events::list_events(runtime, &args, format).await
        }
    }
}

async fn dispatch_event_type_command(
    runtime: &runtime::Runtime,
    command: EventTypesCommand,
) -> Outcome {
    match command {
        EventTypesCommand::Add(args) => event_types::add_event_type(runtime, &args).await,
        EventTypesCommand::Delete(args) => event_types::delete_event_type(runtime, &args).await,
        EventTypesCommand::Edit(args) => event_types::edit_event_type(runtime, &args).await,
        EventTypesCommand::Get(args) => {
            event_types::get_event_type(runtime, &args, args.format.format).await
        }
        EventTypesCommand::List(args) => event_types::list_event_types(runtime, args.format).await,
    }
}

async fn dispatch_episode_command(runtime: &runtime::Runtime, command: EpisodesCommand) -> Outcome {
    match command {
        EpisodesCommand::Add(args) => episodes::add_episode(runtime, &args).await,
        EpisodesCommand::Delete(args) => episodes::delete_episode(runtime, &args).await,
        EpisodesCommand::Edit(args) => episodes::edit_episode(runtime, &args).await,
        EpisodesCommand::EditBulk(args) => {
            let format = args.format.format;
            episodes::edit_episodes(runtime, &args, format).await
        }
        EpisodesCommand::Get(args) => {
            let format = args.format.format;
            episodes::get_episode(runtime, &args, format).await
        }
        EpisodesCommand::List(args) => {
            let format = args.format.format;
            episodes::list_episodes(runtime, &args, format).await
        }
        EpisodesCommand::Versions(EpisodeVersionsCommand::List(args)) => {
            let format = args.format.format;
            episodes::list_versions(runtime, &args, format).await
        }
    }
}

async fn dispatch_recording_command(
    runtime: &runtime::Runtime,
    command: RecordingsCommand,
) -> Outcome {
    match command {
        RecordingsCommand::Delete(args) => recordings::delete_recording(runtime, &args).await,
        RecordingsCommand::Get(args) => {
            let format = args.format.format;
            recordings::get_recording(runtime, &args, format).await
        }
        RecordingsCommand::List(args) => {
            let format = args.format.format;
            recordings::list_recordings(runtime, &args, format).await
        }
        RecordingsCommand::Transfer(args) => recordings::transfer_recording(runtime, &args).await,
    }
}

async fn dispatch_site_notification_token_command(
    runtime: &runtime::Runtime,
    command: SiteNotificationTokensCommand,
) -> Outcome {
    match command {
        SiteNotificationTokensCommand::Add(args) => {
            let format = args.format.format;
            site_notification_tokens::add_site_notification_token(runtime, &args, format).await
        }
        SiteNotificationTokensCommand::Delete(args) => {
            site_notification_tokens::delete_site_notification_token(runtime, &args).await
        }
        SiteNotificationTokensCommand::List(args) => {
            let format = args.format.format;
            site_notification_tokens::list_site_notification_tokens(runtime, &args, format).await
        }
    }
}

async fn dispatch_site_token_command(
    runtime: &runtime::Runtime,
    command: SiteTokensCommand,
) -> Outcome {
    match command {
        SiteTokensCommand::Add(args) => {
            let format = args.format.format;
            site_tokens::add_site_token(runtime, &args, format).await
        }
        SiteTokensCommand::Delete(args) => site_tokens::delete_site_token(runtime, &args).await,
        SiteTokensCommand::List(args) => {
            let format = args.format.format;
            site_tokens::list_site_tokens(runtime, &args, format).await
        }
    }
}

async fn dispatch_site_command(runtime: &runtime::Runtime, command: SitesCommand) -> Outcome {
    match command {
        SitesCommand::Add(args) => sites::add_site(runtime, &args).await,
        SitesCommand::Delete(args) => sites::delete_site(runtime, &args).await,
        SitesCommand::Edit(args) => sites::edit_site(runtime, &args).await,
        SitesCommand::Get(args) => {
            let format = args.format.format;
            sites::get_site(runtime, &args, format).await
        }
        SitesCommand::IngestPathPolicy(SitePolicyCommand::Get(args)) => {
            sites::get_policy(runtime, &args).await
        }
        SitesCommand::IngestPathPolicy(SitePolicyCommand::Set(args)) => {
            sites::set_policy(runtime, &args).await
        }
        SitesCommand::List(args) => sites::list_sites(runtime, args.format).await,
        SitesCommand::NotifyBucket(args) => sites::notify_bucket(runtime, &args).await,
    }
}

async fn dispatch_session_command(runtime: &runtime::Runtime, command: SessionsCommand) -> Outcome {
    match command {
        SessionsCommand::Add(args) => sessions::add_session(runtime, &args).await,
        SessionsCommand::Delete(args) => sessions::delete_session(runtime, &args).await,
        SessionsCommand::Edit(args) => sessions::edit_session(runtime, &args).await,
        SessionsCommand::Get(args) => sessions::get_session(runtime, &args).await,
        SessionsCommand::List(args) => {
            let format = args.format.format;
            sessions::list_sessions(runtime, &args, format).await
        }
        SessionsCommand::Manifest(SessionManifestCommand::Get(args)) => {
            sessions::get_manifest(runtime, &args).await
        }
        SessionsCommand::Manifest(SessionManifestCommand::Set(args)) => {
            sessions::set_manifest(runtime, &args).await
        }
        SessionsCommand::Manifest(SessionManifestCommand::Delete(args)) => {
            sessions::delete_manifest(runtime, &args).await
        }
        SessionsCommand::Recordings(SessionRecordingsCommand::Add(args)) => {
            sessions::patch_session_recordings(runtime, &args, true).await
        }
        SessionsCommand::Recordings(SessionRecordingsCommand::List(args)) => {
            sessions::list_session_recordings(runtime, &args).await
        }
        SessionsCommand::Recordings(SessionRecordingsCommand::Remove(args)) => {
            sessions::patch_session_recordings(runtime, &args, false).await
        }
    }
}

fn root_help_outcome() -> Outcome {
    let mut command = root_command(app::is_available());
    let mut stdout = Vec::new();
    match command.write_long_help(&mut stdout) {
        Ok(()) => {
            stdout.push(b'\n');
            Outcome::success(stdout)
        }
        Err(error) => Outcome::failure(format!("failed to render help: {error}\n")),
    }
}

fn load_config(path: Option<&std::path::Path>) -> Result<Config, Outcome> {
    crate::config::warn_legacy_environment();
    Config::load_from_path(path).map_err(Outcome::failure)
}

fn config_key_name(key: ConfigKey) -> &'static str {
    match key {
        ConfigKey::ProjectId => "project-id",
    }
}

fn run_config_get(selected_key: ConfigKey, path: Option<&std::path::Path>) -> Outcome {
    let key = config_key_name(selected_key);
    let config = match load_config(path) {
        Ok(config) => config,
        Err(outcome) => return outcome,
    };
    match config.get_string(config_name(key)) {
        Some(value) => Outcome {
            stdout: format!("{value}\n").into_bytes(),
            stderr: environment_note(key).into_bytes(),
            ..Outcome::default()
        },
        None => Outcome::failure(format!("No value set for key '{key}'\n")),
    }
}

fn run_config_set(args: &ConfigSetArgs, path: Option<&std::path::Path>) -> Outcome {
    let key = config_key_name(args.key);
    let value = args.value.trim().to_owned();
    if value.is_empty() {
        return Outcome::failure(format!(
            "{key} cannot be empty; use `foxglove config unset {key}` to remove it\n"
        ));
    }
    let mut config = match load_config(path) {
        Ok(config) => config,
        Err(outcome) => return outcome,
    };
    config.set(config_name(key), Value::String(value.clone()));
    match config.save() {
        Ok(()) => Outcome::notice(format!(
            "Configuration updated: {key} = {value}\n{}",
            environment_note(key)
        )),
        Err(error) => Outcome::failure(error),
    }
}

fn run_config_unset(selected_key: ConfigKey, path: Option<&std::path::Path>) -> Outcome {
    let key = config_key_name(selected_key);
    let mut config = match load_config(path) {
        Ok(config) => config,
        Err(outcome) => return outcome,
    };
    if !config.remove(config_name(key)) {
        return Outcome::failure(format!(
            "No value set for key '{key}'\n{}",
            environment_note(key)
        ));
    }
    match config.save() {
        Ok(()) => Outcome::notice(format!(
            "Configuration removed: {key}\n{}",
            environment_note(key)
        )),
        Err(error) => Outcome::failure(error),
    }
}

fn environment_note(key: &str) -> String {
    let name = config_name(key);
    match crate::config::environment_name(name) {
        Some(variable) => format!(
            "{variable} is set in the environment and takes precedence over {key} in the config file\n"
        ),
        _ => String::new(),
    }
}

fn config_name(key: &str) -> &str {
    if key == "project-id" {
        "default_project_id"
    } else {
        key
    }
}

fn configure_api_key(
    args: &ConfigureApiKeyArgs,
    config_path: Option<&std::path::Path>,
    stdin: &mut dyn BufRead,
    prompt_writer: &mut dyn std::io::Write,
) -> Outcome {
    let mut config = match Config::load_from_path(config_path) {
        Ok(config) => config,
        Err(error) => return Outcome::failure(error),
    };
    let path = match config.path() {
        Ok(path) => path.to_owned(),
        Err(error) => return Outcome::failure(format!("Configuration failed: {error}")),
    };
    let base_url = args
        .base_url
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| runtime::DEFAULT_BASE_URL.to_owned());
    if let Err(error) = crate::api::parse_base_url(&base_url) {
        return Outcome::failure(format!("Configuration failed: {error}\n"));
    }
    let token = match args.api_key.clone() {
        Some(token) if !token.is_empty() => token,
        _ => {
            if let Err(error) = writeln!(
                prompt_writer,
                "Enter an API key (will be written to {}):",
                path.display()
            )
            .and_then(|()| prompt_writer.flush())
            {
                return Outcome::failure(format!("failed to write prompt: {error}\n"));
            }
            let mut input = String::new();
            let bytes_read = match stdin.read_line(&mut input) {
                Ok(bytes_read) => bytes_read,
                Err(error) => return Outcome::failure(format!("failed to read input: {error}\n")),
            };
            if bytes_read == 0 {
                return Outcome::failure("failed to read input: EOF\n");
            }
            let Some(token) = input.split_whitespace().next() else {
                return Outcome::failure("failed to read input: unexpected newline\n");
            };
            token.to_owned()
        }
    };
    config.set("auth_type", Value::Number(2.into()));
    config.set("base_url", Value::String(base_url));
    config.set("bearer_token", Value::String(token));
    match config.save() {
        Ok(()) => Outcome::default(),
        Err(error) => Outcome {
            stderr: format!("Configuration failed: {}\n", error.trim_end()).into_bytes(),
            exit_code: 1,
            ..Outcome::default()
        },
    }
}

fn completion_script(shell: &str, no_descriptions: bool) -> Outcome {
    let generator = match shell {
        "bash" => Shell::Bash,
        "fish" => Shell::Fish,
        "powershell" => Shell::PowerShell,
        "zsh" => Shell::Zsh,
        _ => return Outcome::failure(format!("unsupported completion shell: {shell}\n")),
    };
    let mut command = root_command(app::is_available());
    if no_descriptions {
        command = without_descriptions(command);
    }
    let mut output = Vec::new();
    generate(generator, &mut command, ROOT_COMMAND, &mut output);
    Outcome::success(output)
}

fn without_descriptions(mut command: Command) -> Command {
    let arguments = command
        .get_arguments()
        .map(|argument| argument.get_id().to_string())
        .collect::<Vec<_>>();
    for argument in arguments {
        command = command.mut_arg(argument, |argument| {
            argument
                .help(Resettable::Reset)
                .long_help(Resettable::Reset)
        });
    }
    let subcommands = command
        .get_subcommands()
        .map(|subcommand| subcommand.get_name().to_owned())
        .collect::<Vec<_>>();
    for subcommand in subcommands {
        command = command.mut_subcommand(subcommand, without_descriptions);
    }
    command
        .about(Resettable::Reset)
        .long_about(Resettable::Reset)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::io::Cursor;

    use clap::{error::ErrorKind, CommandFactory, Parser};

    use crate::output::Format;
    use crate::run;

    fn invoke(args: &[&str]) -> super::Outcome {
        let args = args.iter().map(OsString::from).collect::<Vec<_>>();
        run(&args, &mut Cursor::new(Vec::<u8>::new()))
    }

    const SELECTOR_CASES: &[(&[&str], &[&str])] = &[
        (
            &["attachments", "list"],
            &[
                "device-id",
                "device-name",
                "recording-id",
                "site-id",
                "sort-by",
            ],
        ),
        (
            &["devices", "property-intervals", "list", "dev_1"],
            &["sort-by"],
        ),
        (
            &["devices", "property-intervals", "update", "dev_1"],
            &["key"],
        ),
        (
            &["coverage", "list"],
            &[
                "device-id",
                "device-name",
                "recording-id",
                "recording-key",
                "session-id",
                "session-key",
            ],
        ),
        (
            &["export"],
            &[
                "device-id",
                "device-name",
                "recording-id",
                "episode-id",
                "session-id",
                "session-key",
                "key",
            ],
        ),
        (
            &["upload", "file.mcap"],
            &[
                "device-id",
                "device-name",
                "session-id",
                "session-key",
                "key",
            ],
        ),
        (&["datasets", "add", "--name", "data"], &["episode-id"]),
        (&["datasets", "list"], &["name", "sort-by", "sort-order"]),
        (&["datasets", "versions", "list", "ds_1"], &["sort-order"]),
        (
            &["datasets", "episodes", "list", "ds_1"],
            &["recording-id", "sort-by", "sort-order"],
        ),
        (&["device-tokens", "add"], &["device-id"]),
        (&["device-tokens", "list"], &["device-id"]),
        (&["episodes", "add"], &["recording-id"]),
        (&["sessions", "add"], &["device-id", "recording-id"]),
        (
            &["episodes", "list"],
            &["recording-id", "sort-by", "sort-order"],
        ),
        (
            &["lake-files", "list", "--site-id", "site_1"],
            &[
                "device-id",
                "device-name",
                "recording-id",
                "recording-key",
                "session-id",
                "session-key",
                "topic",
            ],
        ),
        (&["lake-files", "list"], &["site-id"]),
        (
            &[
                "events",
                "add",
                "--device-id",
                "dev_1",
                "--start",
                "2026-01-01T00:00:00Z",
                "--end",
                "2026-01-01T01:00:00Z",
            ],
            &["device-id", "device-name", "event-type-id"],
        ),
        (
            &["events", "list"],
            &["device-id", "device-name", "event-type-id", "sort-by"],
        ),
        (
            &["import-errors", "list"],
            &[
                "device-name",
                "filename-matches",
                "error",
                "site-backfill-job-id",
                "sort-by",
                "sort-order",
            ],
        ),
        (
            &["org-members", "list"],
            &["search", "role", "status", "sort-by", "sort-order"],
        ),
        (
            &["pending-imports", "list"],
            &[
                "device-id",
                "device-name",
                "key",
                "filename",
                "request-id",
                "site-id",
                "sort-by",
                "sort-order",
            ],
        ),
        (
            &["recordings", "list"],
            &[
                "device-id",
                "device-name",
                "edge-site-id",
                "session-id",
                "session-key",
                "site-id",
                "path",
                "import-status",
                "metadata-query",
                "sort-by",
                "sort-order",
                "topic",
            ],
        ),
        (&["sessions", "add"], &["device-id", "key"]),
        (&["sessions", "edit", "session"], &["key"]),
        (
            &["sessions", "list"],
            &[
                "device-id",
                "device-name",
                "key-matches",
                "sort-by",
                "sort-order",
            ],
        ),
        (
            &["topics", "list"],
            &[
                "episode-id",
                "device-id",
                "device-name",
                "recording-id",
                "recording-key",
                "session-id",
                "session-key",
                "sort-by",
                "sort-order",
            ],
        ),
    ];
    #[test]
    fn events_require_exactly_one_resource_selector() {
        let event = [
            "foxglove",
            "events",
            "add",
            "--start",
            "2026-01-01T00:00:00Z",
            "--end",
            "2026-01-01T01:00:00Z",
        ];
        for (extra, kind) in [
            (&[][..], Some(ErrorKind::MissingRequiredArgument)),
            (&["--device-id", "dev_1"][..], None),
            (&["--device-name", "robot"][..], None),
            (&["--session-key", "run"][..], None),
            (
                &["--session-id", "ses_1", "--recording-key", "run"][..],
                Some(ErrorKind::ArgumentConflict),
            ),
            (
                &["--device-id", "dev_1", "--device-name", "robot"][..],
                Some(ErrorKind::ArgumentConflict),
            ),
        ] {
            let result = super::Cli::try_parse_from(event.iter().chain(extra));
            assert_eq!(result.err().map(|error| error.kind()), kind, "{extra:?}");
        }
    }

    #[test]
    fn property_interval_updates_take_a_value_or_unset() {
        let update = [
            "foxglove",
            "devices",
            "property-intervals",
            "update",
            "dev_1",
            "--key",
            "mode",
            "--start",
            "2026-01-01",
            "--end",
            "2026-01-02",
        ];
        for (extra, kind) in [
            (&[][..], ErrorKind::MissingRequiredArgument),
            (
                &["--unset", "--value", "auto"][..],
                ErrorKind::ArgumentConflict,
            ),
        ] {
            let error = super::Cli::try_parse_from(update.iter().chain(extra)).unwrap_err();
            assert_eq!(error.kind(), kind, "{extra:?}");
        }
    }

    #[test]
    fn session_sort_order_requires_its_sort_field() {
        let error =
            super::Cli::try_parse_from(["foxglove", "sessions", "list", "--sort-order", "asc"])
                .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument);
    }

    #[test]
    fn session_adds_need_no_device_and_edits_require_a_change() {
        for (extra, kind) in [
            (&[][..], None),
            (&["--key", "drive"][..], None),
            (&["--device-id", "dev_1"][..], None),
            (
                &["--recording-id", "rec_1", "--recording-id", "rec_2"][..],
                None,
            ),
            (
                &["--device-id", "dev_1", "--recording-id", "rec_1"][..],
                None,
            ),
        ] {
            let result =
                super::Cli::try_parse_from(["foxglove", "sessions", "add"].iter().chain(extra));
            assert_eq!(result.err().map(|error| error.kind()), kind, "{extra:?}");
        }
        for (extra, kind) in [
            (&[][..], Some(ErrorKind::MissingRequiredArgument)),
            (&["--remove-key"][..], None),
            (&["-p", "mode:auto"][..], None),
            (&["--remove-property", "mode"][..], None),
            (&["--key", "drive", "-p", "mode:auto"][..], None),
            (
                &["--key", "drive", "--remove-key"][..],
                Some(ErrorKind::ArgumentConflict),
            ),
        ] {
            let result = super::Cli::try_parse_from(
                ["foxglove", "sessions", "edit", "ses_1"]
                    .iter()
                    .chain(extra),
            );
            assert_eq!(result.err().map(|error| error.kind()), kind, "{extra:?}");
        }
    }

    #[test]
    fn topic_episode_version_requires_an_exclusive_episode_selector() {
        for (args, kind) in [
            (
                vec!["foxglove", "topics", "list", "--episode-version", "2"],
                ErrorKind::MissingRequiredArgument,
            ),
            (
                vec![
                    "foxglove",
                    "topics",
                    "list",
                    "--episode-id",
                    "ep_1",
                    "--recording-id",
                    "rec_1",
                ],
                ErrorKind::ArgumentConflict,
            ),
            (
                vec![
                    "foxglove",
                    "topics",
                    "list",
                    "--episode-id",
                    "ep_1",
                    "--device-id",
                    "dev_1",
                ],
                ErrorKind::ArgumentConflict,
            ),
        ] {
            assert_eq!(super::Cli::try_parse_from(args).unwrap_err().kind(), kind);
        }
    }

    #[test]
    fn blank_selectors_are_rejected_on_every_affected_command() {
        for &(path, flags) in SELECTOR_CASES {
            for flag in flags {
                for blank in ["", " ", "\r\n\t"] {
                    let mut argv = vec!["foxglove".to_owned()];
                    argv.extend(path.iter().map(|part| (*part).to_owned()));
                    argv.push(format!("--{flag}={blank}"));
                    let error = super::Cli::command()
                        .try_get_matches_from(&argv)
                        .unwrap_err();
                    assert!(
                        error.to_string().contains("cannot be empty"),
                        "{argv:?}: {error}"
                    );
                    assert!(
                        error.to_string().contains(&format!("for '--{flag} <")),
                        "{argv:?}: {error}"
                    );
                }
            }
        }
        // A valid second selector must not hide an explicitly blank filter.
        let error = super::Cli::try_parse_from([
            "foxglove",
            "coverage",
            "list",
            "--device-id",
            "dev_1",
            "--recording-id=",
        ])
        .unwrap_err();
        assert!(error.to_string().contains("cannot be empty"));
    }

    #[test]
    fn keys_and_device_names_keep_their_exact_contents() {
        let cases: &[(&[&str], &[&str])] = &[
            (
                &["coverage", "list"],
                &["device-name", "recording-key", "session-key"],
            ),
            (&["export"], &["device-name", "key", "session-key"]),
            (
                &["upload", "file.mcap"],
                &["device-name", "key", "session-key"],
            ),
            (&["events", "list"], &["device-name"]),
            (
                &[
                    "events",
                    "add",
                    "--start",
                    "2026-01-01T00:00:00Z",
                    "--end",
                    "2026-01-01T01:00:00Z",
                ],
                &["device-name"],
            ),
            (
                &["import-errors", "list"],
                &["device-name", "filename-matches", "error"],
            ),
            (&["datasets", "list"], &["name"]),
            (
                &[
                    "lake-files",
                    "list",
                    "--site-id",
                    "site_1",
                    "--recording-id",
                    "rec_1",
                ],
                &["device-name", "recording-key", "session-key"],
            ),
            (
                &["pending-imports", "list"],
                &["device-name", "key", "filename"],
            ),
            (
                &["recordings", "list"],
                &["device-name", "session-key", "path", "metadata-query"],
            ),
            (&["sessions", "list"], &["device-name", "key-matches"]),
            (
                &["topics", "list"],
                &["device-name", "recording-key", "session-key"],
            ),
        ];
        for &(path, flags) in cases {
            for flag in flags {
                let mut argv = vec!["foxglove".to_owned()];
                argv.extend(path.iter().map(|part| (*part).to_owned()));
                argv.push(format!("--{flag}= batch \r"));
                let matches = super::Cli::command().try_get_matches_from(&argv).unwrap();
                let mut command = &matches;
                while let Some((_, subcommand)) = command.subcommand() {
                    command = subcommand;
                }
                assert_eq!(
                    command.get_one::<String>(&flag.replace('-', "_")).unwrap(),
                    " batch \r",
                    "{argv:?}"
                );
            }
        }
        assert_eq!(super::parse_id(" dev_1\r").unwrap(), "dev_1");
    }

    #[test]
    fn dataset_download_rejects_the_named_draft_selector() {
        use clap::Parser;

        let error = super::Cli::try_parse_from([
            "foxglove",
            "datasets",
            "download",
            "ds_one",
            "--version",
            "draft",
        ])
        .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
    }

    #[test]
    fn a_dataset_version_is_a_number_or_draft() {
        use super::{parse_dataset_version, DatasetVersionSelector};
        assert_eq!(
            parse_dataset_version("3"),
            Ok(DatasetVersionSelector::Number(3))
        );
        assert_eq!(
            parse_dataset_version("draft"),
            Ok(DatasetVersionSelector::Draft)
        );
        assert_eq!(
            parse_dataset_version("latest"),
            Err("expected a version number or draft, got \"latest\"".to_owned())
        );
    }

    #[test]
    fn boolean_flags_accept_standard_values_and_preserve_defaults() {
        let cases = [
            (vec![], "debug"),
            (vec!["completion", "bash"], "no-descriptions"),
            (vec!["coverage", "list"], "include-edge-recordings"),
            (vec!["export"], "include-attachments"),
            (vec!["pending-imports", "list"], "show-completed"),
            (vec!["pending-imports", "list"], "show-quarantined"),
            (vec!["pending-imports", "list"], "without-project"),
            (vec!["topics", "list"], "include-schemas"),
        ];
        let values = [
            (None, false),
            (Some(""), true),
            (Some("=1"), true),
            (Some("=t"), true),
            (Some("=T"), true),
            (Some("=TRUE"), true),
            (Some("=true"), true),
            (Some("=True"), true),
            (Some("=0"), false),
            (Some("=f"), false),
            (Some("=F"), false),
            (Some("=FALSE"), false),
            (Some("=false"), false),
            (Some("=False"), false),
        ];
        for (path, flag) in cases {
            let id = flag.replace('-', "_");
            for (suffix, expected) in values {
                let mut argv = vec!["foxglove".to_owned()];
                argv.extend(path.iter().map(|part| (*part).to_owned()));
                if let Some(suffix) = suffix {
                    argv.push(format!("--{flag}{suffix}"));
                }
                let matches = super::Cli::command().try_get_matches_from(&argv).unwrap();
                let mut command = &matches;
                for part in &path {
                    command = command.subcommand_matches(part).unwrap();
                }
                assert_eq!(command.get_one::<bool>(&id), Some(&expected), "{argv:?}");
            }
            for value in ["", "yes", "no", "TrUe", "2"] {
                let mut argv = vec!["foxglove".to_owned()];
                argv.extend(path.iter().map(|part| (*part).to_owned()));
                argv.push(format!("--{flag}={value}"));
                assert!(super::Cli::try_parse_from(&argv).is_err(), "{argv:?}");
            }
        }
    }

    #[test]
    fn bare_boolean_flags_do_not_consume_positionals() {
        let cli = super::Cli::try_parse_from([
            "foxglove",
            "--debug",
            "config",
            "set",
            "project-id",
            "false",
        ])
        .unwrap();
        assert!(cli.debug);
        let Some(super::CliCommand::Config(super::ConfigCommand::Set(args))) = cli.command else {
            panic!("expected config set command");
        };
        assert_eq!(args.value, "false");
        let cli = super::Cli::try_parse_from(["foxglove", "--debug", "--debug=false", "version"])
            .unwrap();
        assert!(!cli.debug);
    }

    #[test]
    fn global_flags_are_accepted_before_and_after_commands() {
        assert_eq!(
            invoke(&["--debug", "version"]).stdout,
            format!("{}\n", crate::runtime::version()).as_bytes()
        );
        assert_eq!(
            invoke(&["version", "--debug"]).stdout,
            format!("{}\n", crate::runtime::version()).as_bytes()
        );
    }

    #[test]
    fn list_format_is_parsed_as_a_typed_value() {
        for (argument, expected) in [(None, Format::Table), (Some("csv"), Format::Csv)] {
            let mut argv = vec!["foxglove", "devices", "list"];
            if let Some(argument) = argument {
                argv.extend(["--format", argument]);
            }
            let cli = super::Cli::try_parse_from(argv).unwrap();
            let Some(super::CliCommand::Devices(super::DevicesCommand::List(list_options))) =
                cli.command
            else {
                panic!("expected devices list command");
            };
            assert_eq!(list_options.format.format, expected);
        }

        let error = super::Cli::try_parse_from(["foxglove", "devices", "list", "--format", "xml"])
            .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::InvalidValue);
    }

    #[test]
    fn attachments_and_pending_imports_reject_session_filters() {
        for command in [["attachments", "list"], ["pending-imports", "list"]] {
            for flag in ["--session-id", "--session-key"] {
                let argv = ["foxglove"]
                    .into_iter()
                    .chain(command)
                    .chain([flag, "fixture"]);
                let error = super::Cli::try_parse_from(argv).unwrap_err();
                assert_eq!(
                    error.kind(),
                    clap::error::ErrorKind::UnknownArgument,
                    "{command:?} {flag}"
                );
            }
        }
    }

    #[test]
    fn help_command_routes_to_the_requested_command() {
        let outcome = invoke(&["help", "devices"]);
        assert_eq!(outcome.exit_code, 0);
        assert!(String::from_utf8(outcome.stdout)
            .unwrap()
            .starts_with("List and manage devices\n"));
    }

    #[test]
    fn trigger_set_help_explains_that_omitting_enabled_enables_the_trigger() {
        let outcome = invoke(&["automations", "trigger", "set", "--help"]);
        assert_eq!(outcome.exit_code, 0);
        let help = String::from_utf8(outcome.stdout).unwrap();
        assert!(help.contains("even when it replaces a disabled trigger"));
        assert!(help.contains("--enabled=false to keep it disabled"));
    }

    #[test]
    fn help_flag_on_generated_help_subcommand_is_normalized() {
        for args in [
            ["help", "--help"].as_slice(),
            ["--debug", "help", "--help"].as_slice(),
            ["devices", "help", "--help"].as_slice(),
        ] {
            let outcome = invoke(args);
            assert_eq!(outcome.exit_code, 0, "{args:?}");
            assert!(!outcome.stdout.is_empty(), "{args:?}");
        }
    }

    #[test]
    fn completion_scripts_are_generated_from_the_command_tree() {
        for shell in ["bash", "fish", "powershell", "zsh"] {
            let outcome = invoke(&["completion", shell]);
            assert_eq!(outcome.exit_code, 0);
            assert!(!outcome.stdout.is_empty());
            assert!(String::from_utf8_lossy(&outcome.stdout).contains("foxglove"));
        }
    }

    #[test]
    fn completion_descriptions_can_be_disabled() {
        let described = invoke(&["completion", "fish"]);
        let plain = invoke(&["completion", "fish", "--no-descriptions"]);
        assert_ne!(described.stdout, plain.stdout);
        assert!(!String::from_utf8_lossy(&plain.stdout)
            .contains("List devices registered to your organization"));
    }
}
