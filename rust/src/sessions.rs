//! Session commands.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use crate::api::{encode_path_segment, ApiError};
use crate::cli::{
    SessionAddArgs, SessionEditArgs, SessionListArgs, SessionLookupArgs, SessionManifestDeleteArgs,
    SessionManifestSetArgs, SessionRecordingMutationArgs,
};
use crate::custom_properties::{check_property_edits, properties, remove_properties};
use crate::episodes::parse_time_range;
use crate::output::{escape_terminal_text, render_json, Format};
use crate::records::{
    fetch_list, format_output, is_zero, null_to_default, parse_timestamp, DeviceSummary,
    ProjectFallback, Record, DEFAULT_LIST_LIMIT,
};
use crate::runtime::Runtime;
use crate::Outcome;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct SessionRecording {
    id: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    path: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    start: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    end: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Session {
    id: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    key: String,
    #[serde(
        rename = "projectId",
        skip_serializing_if = "String::is_empty",
        default
    )]
    project_id: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    device: Option<DeviceSummary>,
    #[serde(rename = "createdAt")]
    created_at: String,
    #[serde(rename = "updatedAt")]
    updated_at: String,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    recordings: Vec<SessionRecording>,
    #[serde(
        rename = "recordingCount",
        skip_serializing_if = "Option::is_none",
        default
    )]
    recording_count: Option<u64>,
    #[serde(
        rename = "recordingStart",
        skip_serializing_if = "String::is_empty",
        default,
        deserialize_with = "null_to_default"
    )]
    recording_start: String,
    #[serde(
        rename = "recordingEnd",
        skip_serializing_if = "String::is_empty",
        default,
        deserialize_with = "null_to_default"
    )]
    recording_end: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    properties: Option<BTreeMap<String, Value>>,
}

impl Record for SessionRecording {
    fn headers() -> &'static [&'static str] {
        &["ID", "Start", "End", "Path"]
    }

    fn fields(&self) -> Vec<String> {
        vec![
            self.id.clone(),
            self.start.clone(),
            self.end.clone(),
            self.path.clone(),
        ]
    }
}

impl Record for Session {
    fn headers() -> &'static [&'static str] {
        &[
            "ID",
            "Key",
            "Project ID",
            "Device",
            "Created At",
            "Updated At",
            "Recordings",
            "Recording Start",
            "Recording End",
            "Custom Properties",
        ]
    }

    fn fields(&self) -> Vec<String> {
        let device = self.device.as_ref().map_or_else(
            || "-".to_owned(),
            |device| {
                if device.id.is_empty() {
                    device.name.clone()
                } else {
                    format!("{} ({})", device.name, device.id)
                }
            },
        );
        vec![
            self.id.clone(),
            self.key.clone(),
            self.project_id.clone(),
            device,
            self.created_at.clone(),
            self.updated_at.clone(),
            self.recording_count
                .map(|count| count.to_string())
                .unwrap_or_default(),
            self.recording_start.clone(),
            self.recording_end.clone(),
            self.properties
                .as_ref()
                .map_or_else(String::new, |properties| {
                    serde_json::to_string(properties).expect("property values are JSON")
                }),
        ]
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionListQuery {
    #[serde(skip_serializing_if = "String::is_empty")]
    created_after: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    created_before: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    has_recordings: Option<bool>,
    // The API reads an empty device ID as sessions without a device.
    #[serde(skip_serializing_if = "Option::is_none")]
    device_id: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    device_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    end: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    key_matches: String,
    limit: i64,
    #[serde(skip_serializing_if = "is_zero")]
    offset: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    project_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    query: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    sort_by: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    sort_order: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    start: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectQuery {
    #[serde(skip_serializing_if = "String::is_empty")]
    project_id: String,
}

fn session_list_query(
    args: &SessionListArgs,
    project_id: &str,
) -> Result<SessionListQuery, String> {
    let (start, end) = parse_time_range(args.start.as_deref(), args.end.as_deref())?;
    Ok(SessionListQuery {
        created_after: parse_timestamp(
            args.created_after.as_deref().unwrap_or_default(),
            "created-after",
        )?,
        created_before: parse_timestamp(
            args.created_before.as_deref().unwrap_or_default(),
            "created-before",
        )?,
        has_recordings: args.has_recordings,
        device_id: if args.without_device {
            Some(String::new())
        } else {
            args.device_id.clone()
        },
        device_name: args.device_name.clone().unwrap_or_default(),
        end,
        key_matches: args.key_matches.clone().unwrap_or_default(),
        limit: args.limit.unwrap_or(DEFAULT_LIST_LIMIT),
        offset: args.offset.unwrap_or_default(),
        project_id: args.project_id.clone().or_project(project_id),
        query: args.query.clone(),
        sort_by: args.sort_by.clone().unwrap_or_default(),
        sort_order: args.sort_order.clone().unwrap_or_default(),
        start,
    })
}

pub(crate) async fn list_sessions(
    runtime: &Runtime,
    args: &SessionListArgs,
    format: Format,
) -> Outcome {
    let query = match session_list_query(args, &runtime.project_id) {
        Ok(query) => query,
        Err(error) => return Outcome::failure(format!("{error}\n")),
    };
    fetch_list::<Session, _>(
        runtime,
        format,
        "Failed to list sessions",
        "/v1/sessions",
        &query,
        Some(query.limit),
    )
    .await
}

pub(crate) async fn get_session(runtime: &Runtime, args: &SessionLookupArgs) -> Outcome {
    let query = ProjectQuery {
        project_id: args.project_id.clone().or_project(&runtime.project_id),
    };
    let result = runtime
        .client
        .get::<_, Session>(
            &format!("/v1/sessions/{}", encode_path_segment(&args.session)),
            &query,
        )
        .await;
    match result {
        Ok(session) => session_outcome(&session),
        Err(error) if error.is_not_found_for("session") => {
            Outcome::failure(format!("Session not found: {}\n", args.session))
        }
        Err(error) => Outcome::failure(format!("Failed to get session: {error}\n")),
    }
}

fn session_outcome(session: &Session) -> Outcome {
    let device = session
        .device
        .as_ref()
        .map(|device| {
            format!(
                "Device:     {} ({})\n",
                escape_terminal_text(&device.name),
                device.id
            )
        })
        .unwrap_or_default();
    let recordings = if session.recordings.is_empty() {
        "(none)".to_owned()
    } else {
        session
            .recordings
            .iter()
            .map(|recording| recording.id.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let properties = session
        .properties
        .as_ref()
        .map(|properties| {
            format!(
                "Properties: {}\n",
                escape_terminal_text(
                    &serde_json::to_string(properties).expect("property values are JSON")
                )
            )
        })
        .unwrap_or_default();
    Outcome::success(format!(
        "ID:         {}\nKey:        {}\nProject ID: {}\n{}Created At: {}\nUpdated At: {}\nRecordings: {}\n{}",
        session.id,
        escape_terminal_text(&session.key),
        session.project_id,
        device,
        session.created_at,
        session.updated_at,
        recordings,
        properties
    ))
}

pub(crate) async fn list_session_recordings(
    runtime: &Runtime,
    args: &SessionLookupArgs,
) -> Outcome {
    let query = ProjectQuery {
        project_id: args.project_id.clone().or_project(&runtime.project_id),
    };
    let result = runtime
        .client
        .get::<_, Session>(
            &format!("/v1/sessions/{}", encode_path_segment(&args.session)),
            &query,
        )
        .await;
    match result {
        Ok(session) if session.recordings.is_empty() => {
            Outcome::success("No recordings in this session.\n")
        }
        Ok(session) => format_output(&session.recordings, Format::Table),
        Err(error) if error.is_not_found_for("session") => {
            Outcome::failure(format!("Session not found: {}\n", args.session))
        }
        Err(error) => Outcome::failure(format!("Failed to list session recordings: {error}\n")),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateSessionRequest {
    /// Omitted when the API should infer the device from the recordings.
    #[serde(skip_serializing_if = "Option::is_none")]
    device_id: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    project_id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    recording_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    properties: Option<BTreeMap<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    manifest: Option<ManifestInput>,
}

#[derive(Serialize)]
struct ManifestInput {
    items: Vec<ManifestSelector>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum ManifestSelector {
    Filename {
        filename: String,
    },
    RecordingKey {
        #[serde(rename = "recordingKey")]
        recording_key: String,
    },
}

#[derive(Deserialize)]
struct ManifestFile {
    items: Vec<Value>,
    #[serde(default, deserialize_with = "deserialize_manifest_revision")]
    revision: Option<String>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

fn deserialize_manifest_revision<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

impl ManifestFile {
    fn into_create_input(self) -> Result<ManifestInput, String> {
        if self.revision.is_some() {
            return Err("A session creation manifest must contain only expected recordings; remove the saved revision and read-only item fields".to_owned());
        }
        Ok(ManifestInput {
            items: self.into_selectors()?,
        })
    }

    fn into_set_request(
        self,
        previous_revision: Option<&str>,
        if_missing: bool,
    ) -> Result<SetManifestRequest, String> {
        let previous_revision = match &self.revision {
            Some(revision) => {
                if previous_revision.is_some() || if_missing {
                    return Err(
                        "A saved manifest revision cannot be combined with --previous-revision or --if-missing"
                            .to_owned(),
                    );
                }
                if revision.trim().is_empty() {
                    return Err("The saved manifest revision cannot be empty".to_owned());
                }
                Some(revision.clone())
            }
            None if previous_revision.is_some() || if_missing => {
                previous_revision.map(str::to_owned)
            }
            None => {
                return Err("Specify --previous-revision or --if-missing when the manifest file has no revision".to_owned());
            }
        };
        Ok(SetManifestRequest {
            items: self.into_selectors()?,
            previous_revision,
        })
    }

    fn into_selectors(self) -> Result<Vec<ManifestSelector>, String> {
        let saved = self.revision.is_some();
        if !saved {
            if let Some(field) = self.extra.keys().next() {
                return Err(format!("Unknown manifest field {field:?}"));
            }
        }
        self.items
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                manifest_selector(item, saved)
                    .map_err(|error| format!("Invalid manifest item {}: {error}", index + 1))
            })
            .collect()
    }
}

fn manifest_selector(item: Value, saved: bool) -> Result<ManifestSelector, String> {
    let Value::Object(mut item) = item else {
        return Err("expected an object with a filename or recordingKey".to_owned());
    };
    if saved {
        item.remove("status");
        item.remove("recordingId");
    }
    let filename = item.remove("filename");
    let recording_key = item.remove("recordingKey");
    if let Some(extra) = item.keys().next() {
        return Err(format!("unknown field {extra:?}"));
    }
    match (filename, recording_key) {
        (Some(Value::String(filename)), None) => Ok(ManifestSelector::Filename { filename }),
        (None, Some(Value::String(recording_key))) => {
            Ok(ManifestSelector::RecordingKey { recording_key })
        }
        (Some(_), None) => Err("filename must be a string".to_owned()),
        (None, Some(_)) => Err("recordingKey must be a string".to_owned()),
        _ => Err("expected exactly one of filename or recordingKey".to_owned()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SetManifestRequest {
    items: Vec<ManifestSelector>,
    previous_revision: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeleteManifestQuery<'a> {
    #[serde(skip_serializing_if = "String::is_empty")]
    project_id: String,
    previous_revision: &'a str,
}

async fn read_manifest(path: &Path) -> Result<ManifestFile, String> {
    let raw = tokio::fs::read(path)
        .await
        .map_err(|error| format!("Failed to read manifest {}: {error}", path.display()))?;
    serde_json::from_slice(&raw)
        .map_err(|error| format!("Invalid manifest JSON in {}: {error}", path.display()))
}

#[derive(Deserialize)]
struct CreateSessionResponse {
    id: String,
    #[serde(default)]
    key: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PatchSessionRequest {
    /// Omitted keeps the key; `Value::Null` removes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<Value>,
    /// Changes only the listed keys; a `null` value removes that property.
    #[serde(skip_serializing_if = "Option::is_none")]
    properties: Option<BTreeMap<String, Value>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    add_recording_ids: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    remove_recording_ids: Vec<String>,
}

pub(crate) async fn add_session(runtime: &Runtime, args: &SessionAddArgs) -> Outcome {
    let project_id = args.project_id.clone().or_project(&runtime.project_id);
    if args.device_id.is_none() && args.recording_id.is_empty() && project_id.is_empty() {
        return Outcome::failure(
            "--project-id is required when creating a session without a device or recordings\n",
        );
    }
    let manifest = if let Some(file) = &args.manifest {
        match read_manifest(file)
            .await
            .and_then(ManifestFile::into_create_input)
        {
            Ok(manifest) => Some(manifest),
            Err(error) => return Outcome::failure(format!("{error}\n")),
        }
    } else {
        None
    };
    let properties = match properties(runtime, "session", &args.property).await {
        Ok(properties) => properties,
        Err(error) => return Outcome::failure(format!("Failed to create session: {error}\n")),
    };
    let request = CreateSessionRequest {
        device_id: args.device_id.clone(),
        key: args.key.clone().unwrap_or_default(),
        project_id,
        recording_ids: args.recording_id.clone(),
        properties,
        manifest,
    };
    match runtime
        .client
        .post::<_, CreateSessionResponse>("/v1/sessions", &request)
        .await
    {
        Ok(response) => {
            let mut stderr = format!("Session created: {}\n", response.id);
            if !response.key.is_empty() {
                let _ = writeln!(stderr, "Session key: {}", response.key);
            }
            Outcome::notice(stderr)
        }
        Err(error) => Outcome::failure(format!("Failed to create session: {error}\n")),
    }
}

fn manifest_endpoint(session: &str) -> String {
    format!("/v1/sessions/{}/manifest", encode_path_segment(session))
}

fn manifest_json(manifest: &Value) -> Outcome {
    let mut stdout = Vec::new();
    match render_json(&mut stdout, manifest) {
        Ok(()) => Outcome::success(stdout),
        Err(error) => Outcome::failure(format!("Failed to render manifest: {error}\n")),
    }
}

fn manifest_error(action: &str, error: &ApiError) -> Outcome {
    let hint = if matches!(error, ApiError::Response { status: 409, .. }) {
        "\nRun `foxglove sessions manifest get` to check the current revision."
    } else {
        ""
    };
    Outcome::failure(format!(
        "Failed to {action} session manifest: {error}{hint}\n"
    ))
}

pub(crate) async fn get_manifest(runtime: &Runtime, args: &SessionLookupArgs) -> Outcome {
    let query = ProjectQuery {
        project_id: args.project_id.clone().or_project(&runtime.project_id),
    };
    match runtime
        .client
        .get::<_, Value>(&manifest_endpoint(&args.session), &query)
        .await
    {
        Ok(manifest) => manifest_json(&manifest),
        Err(error) => manifest_error("get", &error),
    }
}

pub(crate) async fn set_manifest(runtime: &Runtime, args: &SessionManifestSetArgs) -> Outcome {
    let request = match read_manifest(&args.file).await.and_then(|manifest| {
        manifest.into_set_request(args.previous_revision.as_deref(), args.if_missing)
    }) {
        Ok(request) => request,
        Err(error) => return Outcome::failure(format!("{error}\n")),
    };
    let query = ProjectQuery {
        project_id: args
            .lookup
            .project_id
            .clone()
            .or_project(&runtime.project_id),
    };
    match runtime
        .client
        .put::<_, _, Value>(&manifest_endpoint(&args.lookup.session), &query, &request)
        .await
    {
        Ok(manifest) => manifest_json(&manifest),
        Err(error) => manifest_error("set", &error),
    }
}

pub(crate) async fn delete_manifest(
    runtime: &Runtime,
    args: &SessionManifestDeleteArgs,
) -> Outcome {
    let query = DeleteManifestQuery {
        project_id: args
            .lookup
            .project_id
            .clone()
            .or_project(&runtime.project_id),
        previous_revision: &args.previous_revision,
    };
    match runtime
        .client
        .delete_with_query(&manifest_endpoint(&args.lookup.session), &query)
        .await
    {
        Ok(()) => Outcome::notice("Session manifest deleted\n"),
        Err(error) => manifest_error("delete", &error),
    }
}

pub(crate) async fn delete_session(runtime: &Runtime, args: &SessionLookupArgs) -> Outcome {
    let query = ProjectQuery {
        project_id: args.project_id.clone().or_project(&runtime.project_id),
    };
    match runtime
        .client
        .delete_with_query(
            &format!("/v1/sessions/{}", encode_path_segment(&args.session)),
            &query,
        )
        .await
    {
        Ok(()) => Outcome::notice(format!("Session deleted: {}\n", args.session)),
        Err(error) if error.is_not_found_for("session") => {
            Outcome::failure(format!("Session not found: {}\n", args.session))
        }
        Err(error) => Outcome::failure(format!("Failed to delete session: {error}\n")),
    }
}

fn session_patch(args: &SessionEditArgs) -> Result<PatchSessionRequest, String> {
    check_property_edits(&args.property, &args.remove_property)?;
    if let Some(id) = args
        .add_recording_id
        .iter()
        .find(|id| args.remove_recording_id.contains(id))
    {
        return Err(format!(
            "cannot add and remove recording {id} in the same edit"
        ));
    }
    Ok(PatchSessionRequest {
        key: if args.remove_key {
            Some(Value::Null)
        } else {
            args.key.clone().map(Value::String)
        },
        properties: None,
        add_recording_ids: args.add_recording_id.clone(),
        remove_recording_ids: args.remove_recording_id.clone(),
    })
}

pub(crate) async fn edit_session(runtime: &Runtime, args: &SessionEditArgs) -> Outcome {
    let mut patch = match session_patch(args) {
        Ok(patch) => patch,
        Err(error) => return Outcome::failure(format!("{error}\n")),
    };
    patch.properties = match properties(runtime, "session", &args.property).await {
        Ok(properties) => properties,
        Err(error) => return Outcome::failure(format!("Failed to edit session: {error}\n")),
    };
    remove_properties(&mut patch.properties, &args.remove_property);
    let query = ProjectQuery {
        project_id: args.project_id.clone().or_project(&runtime.project_id),
    };
    match runtime
        .client
        .patch::<_, _, Session>(
            &format!("/v1/sessions/{}", encode_path_segment(&args.session)),
            &query,
            &patch,
        )
        .await
    {
        Ok(session) => {
            let mut stderr = format!("Session updated: {}\n", session.id);
            if args.remove_key {
                stderr.push_str("Session key removed\n");
            } else if let Some(key) = &args.key {
                let _ = writeln!(stderr, "Session key: {key}");
            }
            Outcome::notice(stderr)
        }
        Err(error) if error.is_not_found_for("session") => {
            Outcome::failure(format!("Session not found: {}\n", args.session))
        }
        Err(error) => Outcome::failure(format!("Failed to edit session: {error}\n")),
    }
}

pub(crate) async fn patch_session_recordings(
    runtime: &Runtime,
    args: &SessionRecordingMutationArgs,
    add: bool,
) -> Outcome {
    let query = ProjectQuery {
        project_id: args.project_id.clone().or_project(&runtime.project_id),
    };
    let request = PatchSessionRequest {
        key: None,
        properties: None,
        add_recording_ids: if add {
            vec![args.recording.clone()]
        } else {
            Vec::new()
        },
        remove_recording_ids: if add {
            Vec::new()
        } else {
            vec![args.recording.clone()]
        },
    };
    match runtime
        .client
        .patch::<_, _, serde_json::Value>(
            &format!("/v1/sessions/{}", encode_path_segment(&args.session)),
            &query,
            &request,
        )
        .await
    {
        Ok(_) => Outcome::notice(format!(
            "Recording {} {} session\n",
            args.recording,
            if add { "added to" } else { "removed from" }
        )),
        Err(error) => Outcome::failure(format!(
            "Failed to {} recording {} session: {error}\n",
            if add { "add" } else { "remove" },
            if add { "to" } else { "from" }
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{session_outcome, session_patch, CreateSessionRequest, ManifestFile, Session};
    use crate::cli::SessionEditArgs;
    use crate::records::Record;
    use serde_json::Value;

    #[test]
    fn invalid_manifest_items_identify_the_item_and_rule_in_each_input_mode() {
        use serde_json::json;

        for (item, expected) in [
            (
                json!({"filename": "two.mcap", "recordingKey": "two"}),
                "expected exactly one of filename or recordingKey",
            ),
            (
                json!({}),
                "expected exactly one of filename or recordingKey",
            ),
            (
                json!({"filename": "two.mcap", "extra": true}),
                "unknown field \"extra\"",
            ),
            (
                json!({"recordingKey": null}),
                "recordingKey must be a string",
            ),
            (
                json!("two.mcap"),
                "expected an object with a filename or recordingKey",
            ),
        ] {
            let mut raw = json!({"items": [{"filename": "one.mcap"}, item]});
            let expected = format!("Invalid manifest item 2: {expected}");
            let read = |raw: &Value| serde_json::from_value::<ManifestFile>(raw.clone()).unwrap();
            assert_eq!(read(&raw).into_create_input().err().unwrap(), expected);
            assert_eq!(
                read(&raw).into_set_request(None, true).err().unwrap(),
                expected
            );

            raw["revision"] = json!("b587a570-d9a5-40c2-87da-edba28b3005f");
            assert_eq!(
                read(&raw).into_set_request(None, false).err().unwrap(),
                expected
            );
        }
    }

    #[test]
    fn a_new_session_sends_only_the_device_and_recordings_given() {
        let request = |device_id: Option<&str>, recording_ids: &[&str]| CreateSessionRequest {
            device_id: device_id.map(str::to_owned),
            key: String::new(),
            project_id: String::new(),
            recording_ids: recording_ids.iter().map(|&id| id.to_owned()).collect(),
            properties: None,
            manifest: None,
        };
        assert_eq!(
            serde_json::to_value(request(Some("dev_1"), &[])).unwrap(),
            serde_json::json!({"deviceId": "dev_1"})
        );
        assert_eq!(
            serde_json::to_value(request(None, &["rec_1", "rec_2"])).unwrap(),
            serde_json::json!({"recordingIds": ["rec_1", "rec_2"]})
        );
        let mut without_device = request(None, &[]);
        without_device.project_id = "prj_1".to_owned();
        assert_eq!(
            serde_json::to_value(without_device).unwrap(),
            serde_json::json!({"projectId": "prj_1"})
        );
        let mut both = request(Some("dev_1"), &["rec_1"]);
        both.properties = Some([("mode".to_owned(), serde_json::json!("auto"))].into());
        assert_eq!(
            serde_json::to_value(both).unwrap(),
            serde_json::json!({"deviceId": "dev_1", "recordingIds": ["rec_1"], "properties": {"mode": "auto"}})
        );
    }

    #[test]
    fn a_session_edit_sends_only_the_changes_given() {
        let edit = |key: Option<&str>, remove_key: bool, property: &[&str], remove: &[&str]| {
            let args = SessionEditArgs {
                project_id: None,
                session: "ses_1".to_owned(),
                key: key.map(str::to_owned),
                remove_key,
                property: property.iter().map(|&pair| pair.to_owned()).collect(),
                remove_property: remove.iter().map(|&key| key.to_owned()).collect(),
                add_recording_id: Vec::new(),
                remove_recording_id: Vec::new(),
            };
            session_patch(&args).map(|patch| serde_json::to_value(patch).unwrap())
        };
        assert_eq!(
            edit(Some("drive"), false, &[], &[]),
            Ok(serde_json::json!({"key": "drive"}))
        );
        assert_eq!(
            edit(None, true, &[], &[]),
            Ok(serde_json::json!({"key": null}))
        );
        // Properties are typed and added after the custom property lookup.
        assert_eq!(
            edit(None, false, &["mode:auto"], &["note"]),
            Ok(serde_json::json!({}))
        );
        assert_eq!(
            edit(None, false, &["note:x"], &["note"]),
            Err("cannot set and remove property note in the same edit".to_owned())
        );
    }

    #[test]
    fn session_list_fields_tolerate_responses_without_recording_ranges() {
        let session: Session = serde_json::from_value(serde_json::json!({
            "id": "ses_1",
            "createdAt": "2024-01-02T03:04:05Z",
            "updatedAt": "2024-01-02T03:04:06Z",
        }))
        .unwrap();
        assert_eq!(session.fields()[6..], ["", "", "", ""]);
        let json = serde_json::to_value(&session).unwrap();
        assert!(json.get("recordingCount").is_none(), "{json}");
        assert!(json.get("recordingStart").is_none(), "{json}");
        assert!(json.get("properties").is_none(), "{json}");

        let session: Session = serde_json::from_value(serde_json::json!({
            "id": "ses_1",
            "createdAt": "2024-01-02T03:04:05Z",
            "updatedAt": "2024-01-02T03:04:06Z",
            "recordingCount": 0,
            "properties": {"mode": "auto", "tags": ["night"]},
        }))
        .unwrap();
        assert_eq!(
            session.fields()[6..],
            ["0", "", "", r#"{"mode":"auto","tags":["night"]}"#]
        );
        assert_eq!(
            serde_json::to_value(&session).unwrap()["properties"],
            serde_json::json!({"mode": "auto", "tags": ["night"]})
        );
        assert_eq!(serde_json::to_value(&session).unwrap()["recordingCount"], 0);

        let session: Session = serde_json::from_value(serde_json::json!({
            "id": "ses_1",
            "createdAt": "2024-01-02T03:04:05Z",
            "updatedAt": "2024-01-02T03:04:06Z",
            "recordingCount": null,
            "recordingStart": null,
            "recordingEnd": null,
            "properties": null,
        }))
        .unwrap();
        assert_eq!(session.fields()[6..], ["", "", "", ""]);
    }

    #[test]
    fn session_details_escape_key_and_device_name() {
        let session: Session = serde_json::from_value(serde_json::json!({
            "id": "ses_1",
            "key": "\u{1b}key",
            "device": {"id": "dev_1", "name": "\u{1b}name"},
            "createdAt": "",
            "updatedAt": "",
        }))
        .unwrap();
        let stdout = String::from_utf8(session_outcome(&session).stdout).unwrap();
        assert!(stdout.contains("Key:        \\u{1b}key\n"), "{stdout}");
        assert!(
            stdout.contains("Device:     \\u{1b}name (dev_1)\n"),
            "{stdout}"
        );
        assert!(!stdout.contains("Properties:"), "{stdout}");

        let session: Session = serde_json::from_value(serde_json::json!({
            "id": "ses_1",
            "createdAt": "",
            "updatedAt": "",
            "properties": {"mode": "auto", "note": "\u{1b}x"},
        }))
        .unwrap();
        let stdout = String::from_utf8(session_outcome(&session).stdout).unwrap();
        assert!(
            stdout.ends_with(
                "Recordings: (none)\nProperties: {\"mode\":\"auto\",\"note\":\"\\u001bx\"}\n"
            ),
            "{stdout}"
        );
    }
}
