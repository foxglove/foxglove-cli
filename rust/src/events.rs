//! Event commands.

use std::collections::{BTreeMap, HashMap};
use std::io::BufRead;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::encode_path_segment;
use crate::cli::{
    EventAddArgs, EventEditArgs, EventGetArgs, EventIdArgs, EventListArgs, EventTarget,
};
use crate::custom_properties::{check_property_edits, properties, remove_properties};
use crate::output::{render_json, Format};
use crate::records::{
    compact_json, fetch_list, format_output, format_record, null_to_default, parse_timestamp,
    DeviceSummary, ProjectFallback, Record, DEFAULT_LIST_LIMIT,
};
use crate::runtime::Runtime;
use crate::Outcome;

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ResourceSummary {
    id: String,
    key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[allow(clippy::struct_field_names)]
struct Event {
    #[serde(rename = "createdAt")]
    created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    device: Option<DeviceSummary>,
    #[serde(rename = "deviceId", skip_serializing_if = "Option::is_none")]
    device_id: Option<String>,
    #[serde(rename = "recordingId", skip_serializing_if = "Option::is_none")]
    recording_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recording: Option<ResourceSummary>,
    #[serde(rename = "sessionId", skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<ResourceSummary>,
    end: String,
    #[serde(rename = "eventTypeId")]
    #[serde(default, deserialize_with = "null_to_default")]
    event_type_id: String,
    id: String,
    #[serde(default)]
    metadata: Value,
    #[serde(default)]
    properties: Value,
    start: String,
    #[serde(rename = "updatedAt")]
    updated_at: String,
}

impl Record for Event {
    fn headers() -> &'static [&'static str] {
        &[
            "ID",
            "Device ID",
            "Device Name",
            "Start",
            "End",
            "Event Type ID",
            "Created At",
            "Updated At",
            "Metadata",
            "Properties",
            "Recording ID",
            "Recording Key",
            "Recording Path",
            "Session ID",
            "Session Key",
        ]
    }

    fn fields(&self) -> Vec<String> {
        vec![
            self.id.clone(),
            self.device_id
                .clone()
                .or_else(|| self.device.as_ref().map(|d| d.id.clone()))
                .unwrap_or_default(),
            self.device
                .as_ref()
                .map(|d| d.name.clone())
                .unwrap_or_default(),
            self.start.clone(),
            self.end.clone(),
            self.event_type_id.clone(),
            self.created_at.clone(),
            self.updated_at.clone(),
            compact_json(&self.metadata),
            if self.properties.is_null() {
                String::new()
            } else {
                compact_json(&self.properties)
            },
            self.recording_id
                .clone()
                .or_else(|| self.recording.as_ref().map(|r| r.id.clone()))
                .unwrap_or_default(),
            self.recording
                .as_ref()
                .and_then(|r| r.key.clone())
                .unwrap_or_default(),
            self.recording
                .as_ref()
                .and_then(|r| r.path.clone())
                .unwrap_or_default(),
            self.session_id
                .clone()
                .or_else(|| self.session.as_ref().map(|s| s.id.clone()))
                .unwrap_or_default(),
            self.session
                .as_ref()
                .and_then(|s| s.key.clone())
                .unwrap_or_default(),
        ]
    }
}

/// Normalizes an optional time flag the same way as other commands, keeping nanoseconds.
fn optional_time(raw: Option<&str>, label: &str) -> Result<String, String> {
    parse_timestamp(raw.unwrap_or_default(), label)
}

/// The `createdAfter`, `end`, `start`, and `updatedAfter` list filters.
fn list_times(args: &EventListArgs) -> Result<[String; 4], String> {
    Ok([
        optional_time(args.created_after.as_deref(), "created after")?,
        optional_time(args.end.as_deref(), "end")?,
        optional_time(args.start.as_deref(), "start")?,
        optional_time(args.updated_after.as_deref(), "updated after")?,
    ])
}

pub(crate) async fn list_events(
    runtime: &Runtime,
    args: &EventListArgs,
    format: Format,
) -> Outcome {
    for field in &args.query_field {
        if field != "metadata" && field != "properties" {
            return Outcome::failure(format!(
                "Invalid --query-field value \"{field}\": must be \"metadata\" or \"properties\"\n"
            ));
        }
    }
    let [created_after, end, start, updated_after] = match list_times(args) {
        Ok(times) => times,
        Err(error) => return Outcome::failure(format!("{error}\n")),
    };
    let limit = args.limit.unwrap_or(DEFAULT_LIST_LIMIT);
    let offset = args.offset.unwrap_or_default();
    let query: Vec<(String, String)> = [
        ("createdAfter", created_after),
        ("deviceId", args.device_id.clone().unwrap_or_default()),
        ("deviceName", args.device_name.clone().unwrap_or_default()),
        ("recordingId", args.recording_id.clone().unwrap_or_default()),
        ("sessionId", args.session_id.clone().unwrap_or_default()),
        (
            "resourceType",
            args.resource_type.clone().unwrap_or_default(),
        ),
        ("end", end),
        ("eventId", args.event_id.clone().unwrap_or_default()),
        (
            "eventTypeId",
            args.event_type_id.clone().unwrap_or_default(),
        ),
        ("limit", limit.to_string()),
        (
            "offset",
            if offset == 0 {
                String::new()
            } else {
                offset.to_string()
            },
        ),
        (
            "projectId",
            args.project_id.clone().or_project(&runtime.project_id),
        ),
        ("query", args.query.clone().unwrap_or_default()),
        ("queryFields", args.query_field.join(",")),
        ("sortBy", args.sort_by.clone().unwrap_or_default()),
        ("sortOrder", args.sort_order.clone().unwrap_or_default()),
        ("start", start),
        ("updatedAfter", updated_after),
    ]
    .into_iter()
    .filter(|(_, value)| !value.is_empty())
    .map(|(key, value)| (key.to_owned(), value))
    .collect();
    fetch_list::<Event, _>(
        runtime,
        format,
        "Failed to list events",
        "/v1/events",
        &query,
        Some(limit),
    )
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateEventRequest {
    #[serde(skip_serializing_if = "String::is_empty")]
    project_id: String,
    #[serde(flatten)]
    target: EventTarget,
    end: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    event_type_id: String,
    metadata: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    properties: Option<BTreeMap<String, Value>>,
    start: String,
}

#[derive(Deserialize)]
struct CreateEventResponse {
    id: String,
}

/// Parses `key:value` metadata pairs; the value may itself contain colons.
fn metadata(pairs: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut metadata = BTreeMap::new();
    for pair in pairs {
        match pair.split_once(':') {
            Some((key, value)) if !key.is_empty() => {
                metadata.insert(key.to_owned(), value.to_owned());
            }
            _ => return Err(format!("Invalid metadata key/value pair: {pair}")),
        }
    }
    Ok(metadata)
}

fn create_event_request(
    args: &EventAddArgs,
    project_id: String,
) -> Result<CreateEventRequest, String> {
    Ok(CreateEventRequest {
        project_id,
        target: args.target.clone(),
        end: parse_timestamp(&args.end, "end")?,
        event_type_id: args.event_type_id.clone().unwrap_or_default(),
        metadata: metadata(&args.metadata)?,
        properties: None,
        start: parse_timestamp(&args.start, "start")?,
    })
}

pub(crate) async fn add_event(runtime: &Runtime, args: &EventAddArgs) -> Outcome {
    let project_id = args.project_id.clone().or_project(&runtime.project_id);
    let mut request = match create_event_request(args, project_id) {
        Ok(request) => request,
        Err(error) => return Outcome::failure(format!("{error}\n")),
    };
    request.properties = match properties(runtime, "event", &args.property).await {
        Ok(properties) => properties,
        Err(error) => return Outcome::failure(format!("Failed to add event: {error}\n")),
    };
    match runtime
        .client
        .post::<_, CreateEventResponse>("/v1/events", &request)
        .await
    {
        Ok(response) => Outcome::notice(format!("Created event: {}\n", response.id)),
        Err(error) => Outcome::failure(format!("Failed to add event: {error}\n")),
    }
}

fn event_endpoint(id: &str) -> String {
    format!("/v1/events/{}", encode_path_segment(id))
}

const MAX_EVENT_BATCH_OPERATIONS: usize = 50;

fn parse_batch(raw: &[u8], default_project: &str) -> Result<Value, String> {
    let mut batch: Value = serde_json::from_slice(raw)
        .map_err(|error| format!("Invalid event batch JSON: {error}"))?;
    let project_id = batch
        .as_object_mut()
        .ok_or("An event batch must be a JSON object")?
        .entry("projectId")
        .or_insert_with(|| Value::from(default_project));
    if project_id.as_str().is_none_or(|id| id.trim().is_empty()) {
        return Err("An event batch requires a nonempty projectId".to_owned());
    }
    let mut count = 0;
    let mut ids = HashMap::new();
    for group in ["create", "update", "delete"] {
        let Some(items) = batch.get(group) else {
            continue;
        };
        let items = items
            .as_array()
            .ok_or_else(|| format!("{group} must be an array"))?;
        count += items.len();
        if count > MAX_EVENT_BATCH_OPERATIONS {
            return Err(format!(
                "An event batch can contain at most {MAX_EVENT_BATCH_OPERATIONS} operations"
            ));
        }
        if group == "create" {
            continue;
        }
        for (index, item) in items.iter().enumerate() {
            let position = index + 1;
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| format!("{group} item {position} needs a nonempty event ID"))?;
            if let Some((first_group, first_position)) = ids.insert(id, (group, position)) {
                return Err(format!(
                    "{first_group} item {first_position} and {group} item {position} have the same event ID"
                ));
            }
        }
    }
    if count == 0 {
        return Err("An event batch must contain at least one operation".to_owned());
    }
    Ok(batch)
}

#[derive(Serialize)]
struct EventBatchRow<'a> {
    operation: &'static str,
    event: &'a Value,
}

impl Record for EventBatchRow<'_> {
    fn headers() -> &'static [&'static str] {
        &["Operation", "ID", "Resource", "Resource ID"]
    }

    fn fields(&self) -> Vec<String> {
        let (resource, resource_id) = [
            ("device", "deviceId"),
            ("recording", "recordingId"),
            ("session", "sessionId"),
        ]
        .into_iter()
        .find_map(|(name, field)| {
            self.event[field]
                .as_str()
                .or_else(|| self.event[name]["id"].as_str())
                .map(|id| (name, id))
        })
        .unwrap_or_default();
        vec![
            self.operation.to_owned(),
            self.event["id"].as_str().unwrap_or_default().to_owned(),
            resource.to_owned(),
            resource_id.to_owned(),
        ]
    }
}

pub(crate) async fn batch_events(
    runtime: &Runtime,
    file: &Path,
    stdin: &mut dyn BufRead,
    format: Format,
) -> Outcome {
    let raw = if file == Path::new("-") {
        let mut bytes = Vec::new();
        if let Err(error) = stdin.read_to_end(&mut bytes) {
            return Outcome::failure(format!("Failed to read standard input: {error}\n"));
        }
        bytes
    } else {
        match tokio::fs::read(file).await {
            Ok(bytes) => bytes,
            Err(error) => {
                return Outcome::failure(format!("Failed to read {}: {error}\n", file.display()))
            }
        }
    };
    let batch = match parse_batch(&raw, &runtime.project_id) {
        Ok(batch) => batch,
        Err(error) => return Outcome::failure(format!("{error}\n")),
    };
    match runtime
        .client
        .post::<_, Value>("/v1/events/batch", &batch)
        .await
    {
        Ok(result) if format == Format::Json => {
            let mut stdout = Vec::new();
            match render_json(&mut stdout, &result) {
                Ok(()) => Outcome::success(stdout),
                Err(error) => Outcome::failure(format!("Failed to render event batch: {error}\n")),
            }
        }
        Ok(result) => {
            let mut rows = Vec::new();
            for operation in ["deleted", "updated", "created"] {
                if let Some(events) = result[operation].as_array() {
                    for event in events {
                        rows.push(EventBatchRow { operation, event });
                    }
                }
            }
            format_output(&rows, format)
        }
        Err(error) => Outcome::failure(format!("Failed to apply event batch: {error}\n")),
    }
}

pub(crate) async fn get_event(runtime: &Runtime, args: &EventGetArgs, format: Format) -> Outcome {
    match runtime
        .client
        .get::<_, Event>(&event_endpoint(&args.event_id), &())
        .await
    {
        Ok(event) => format_record(&event, format),
        Err(error) if error.is_not_found_for("event") => {
            Outcome::failure(format!("Event not found: {}\n", args.event_id))
        }
        Err(error) => Outcome::failure(format!("Failed to get event: {error}\n")),
    }
}

pub(crate) async fn delete_event(runtime: &Runtime, args: &EventIdArgs) -> Outcome {
    match runtime.client.delete(&event_endpoint(&args.event_id)).await {
        Ok(()) => Outcome::notice(format!("Event deleted: {}\n", args.event_id)),
        Err(error) if error.is_not_found_for("event") => {
            Outcome::failure(format!("Event not found: {}\n", args.event_id))
        }
        Err(error) => Outcome::failure(format!("Failed to delete event: {error}\n")),
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct EventPatch {
    #[serde(flatten)]
    target: EventTarget,
    #[serde(skip_serializing_if = "Option::is_none")]
    start: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<String>,
    /// An empty string removes the event type.
    #[serde(skip_serializing_if = "Option::is_none")]
    event_type_id: Option<String>,
    /// Replaces all of the event's metadata; an empty map removes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata: Option<BTreeMap<String, String>>,
    /// Changes only the listed keys; a `null` value removes that property.
    #[serde(skip_serializing_if = "Option::is_none")]
    properties: Option<BTreeMap<String, Value>>,
}

fn event_patch(args: &EventEditArgs) -> Result<EventPatch, String> {
    if args.target == EventTarget::default()
        && args.start.is_none()
        && args.end.is_none()
        && args.event_type_id.is_none()
        && !args.remove_event_type
        && args.metadata.is_empty()
        && !args.clear_metadata
        && args.property.is_empty()
        && args.remove_property.is_empty()
    {
        return Err("Nothing to update".to_owned());
    }
    check_property_edits(&args.property, &args.remove_property)?;
    let metadata = if args.clear_metadata {
        Some(BTreeMap::new())
    } else if args.metadata.is_empty() {
        None
    } else {
        Some(metadata(&args.metadata)?)
    };
    Ok(EventPatch {
        target: args.target.clone(),
        start: args
            .start
            .as_deref()
            .map(|raw| parse_timestamp(raw, "start"))
            .transpose()?,
        end: args
            .end
            .as_deref()
            .map(|raw| parse_timestamp(raw, "end"))
            .transpose()?,
        event_type_id: if args.remove_event_type {
            Some(String::new())
        } else {
            args.event_type_id.clone()
        },
        metadata,
        properties: None,
    })
}

pub(crate) async fn edit_event(runtime: &Runtime, args: &EventEditArgs) -> Outcome {
    let mut patch = match event_patch(args) {
        Ok(patch) => patch,
        Err(error) => return Outcome::failure(format!("{error}\n")),
    };
    patch.properties = match properties(runtime, "event", &args.property).await {
        Ok(properties) => properties,
        Err(error) => return Outcome::failure(format!("Failed to edit event: {error}\n")),
    };
    remove_properties(&mut patch.properties, &args.remove_property);
    match runtime
        .client
        .patch::<_, _, Event>(&event_endpoint(&args.event_id), &(), &patch)
        .await
    {
        Ok(event) => Outcome::notice(format!("Event updated: {}\n", event.id)),
        Err(error) if error.is_not_found_for("event") => {
            Outcome::failure(format!("Event not found: {}\n", args.event_id))
        }
        Err(error) => Outcome::failure(format!("Failed to edit event: {error}\n")),
    }
}

#[cfg(test)]
mod tests {
    use super::{create_event_request, event_patch, parse_batch, Event};
    use crate::cli::{EventAddArgs, EventEditArgs, EventTarget};

    #[test]
    fn event_batch_checks_project_event_ids_and_combined_limit() {
        for invalid in [
            "{",
            r#"{"delete":[{"id":"evt_1"}]}"#,
            r#"{"projectId":"prj_1","create":[]}"#,
            r#"{"projectId":"prj_1","update":{}}"#,
            r#"{"projectId":"prj_1","update":[{}]}"#,
            r#"{"projectId":"prj_1","delete":[{"id":" "}]}"#,
            r#"{"projectId":"prj_1","update":[{"id":"evt_1"},{"id":"evt_1"}]}"#,
            r#"{"projectId":"prj_1","delete":[{"id":"evt_1"},{"id":"evt_1"}]}"#,
            r#"{"projectId":"prj_1","update":[{"id":"evt_1"}],"delete":[{"id":"evt_1"}]}"#,
        ] {
            assert!(parse_batch(invalid.as_bytes(), "").is_err());
        }
        let empty_project = br#"{"projectId":"","delete":[{"id":"evt_1"}]}"#;
        assert!(parse_batch(empty_project, "prj_default").is_err());
        let deletes: Vec<_> = (0..50)
            .map(|i| serde_json::json!({"id":format!("evt_{i}")}))
            .collect();
        let mut batch = serde_json::json!({"projectId":"prj_1","delete":deletes});
        assert_eq!(
            parse_batch(batch.to_string().as_bytes(), "prj_default").unwrap(),
            batch
        );
        batch["update"] = serde_json::json!([{"id":"evt_other", "deviceId":"dev_1"}]);
        assert!(parse_batch(batch.to_string().as_bytes(), "").is_err());
    }

    #[test]
    fn a_new_event_names_its_device_by_id_or_name() {
        let args = |device_id: Option<&str>, device_name: Option<&str>| EventAddArgs {
            project_id: None,
            target: EventTarget {
                device_id: device_id.map(str::to_owned),
                device_name: device_name.map(str::to_owned),
                ..Default::default()
            },
            end: "2024-01-02T03:04:06Z".to_owned(),
            event_type_id: None,
            metadata: Vec::new(),
            property: Vec::new(),
            start: "2024-01-02T03:04:05Z".to_owned(),
        };
        let body = |args: &EventAddArgs| {
            serde_json::to_value(create_event_request(args, String::new()).unwrap()).unwrap()
        };
        assert_eq!(
            body(&args(Some("dev_1"), None)),
            serde_json::json!({"deviceId": "dev_1", "start": "2024-01-02T03:04:05Z", "end": "2024-01-02T03:04:06Z", "metadata": {}})
        );
        assert_eq!(
            body(&args(None, Some("robot"))),
            serde_json::json!({"deviceName": "robot", "start": "2024-01-02T03:04:05Z", "end": "2024-01-02T03:04:06Z", "metadata": {}})
        );
    }

    #[test]
    fn event_times_are_normalized_with_nanosecond_precision() {
        let add = |start: &str, end: &str| EventAddArgs {
            project_id: None,
            target: EventTarget {
                device_id: Some("dev_1".to_owned()),
                ..Default::default()
            },
            end: end.to_owned(),
            event_type_id: None,
            metadata: Vec::new(),
            property: Vec::new(),
            start: start.to_owned(),
        };
        let request = create_event_request(
            &add("2024-01-02", "2024-01-02T03:04:05.123456789"),
            String::new(),
        )
        .unwrap();
        assert_eq!(request.start, "2024-01-02T00:00:00Z");
        assert_eq!(request.end, "2024-01-02T03:04:05.123456789Z");
        assert!(
            create_event_request(&add("2024-01-02", "not a date"), String::new())
                .err()
                .unwrap()
                .starts_with("failed to parse end time:")
        );

        let edit = |start: Option<&str>, end: Option<&str>| EventEditArgs {
            event_id: "evt_1".to_owned(),
            target: EventTarget::default(),
            start: start.map(str::to_owned),
            end: end.map(str::to_owned),
            event_type_id: None,
            remove_event_type: false,
            metadata: Vec::new(),
            clear_metadata: false,
            property: Vec::new(),
            remove_property: Vec::new(),
        };
        let patch = event_patch(&edit(Some("2024-01-02T03:04:05.000000001+0100"), None)).unwrap();
        assert_eq!(
            patch.start.as_deref(),
            Some("2024-01-02T03:04:05.000000001+01:00")
        );
        assert_eq!(patch.end, None);
        assert!(event_patch(&edit(None, Some("2024-02-30")))
            .unwrap_err()
            .starts_with("failed to parse end time:"));
    }

    #[test]
    fn missing_and_null_fields_render_explicit_defaults() {
        let original = serde_json::json!({"id":"evt_fixture","device":{"id":"dev_fixture","name":"Fixture"},"start":"2024-01-02T03:04:05Z","end":"2024-01-02T03:04:06Z","createdAt":"2024-01-02T03:04:05Z","updatedAt":"2024-01-02T03:04:06Z","metadata":{},"properties":{}});
        for (field, expected) in [("eventTypeId", serde_json::json!(""))] {
            let mut with_null = original.clone();
            with_null[field] = serde_json::Value::Null;
            for response in [original.clone(), with_null] {
                let record: Event = serde_json::from_value(response).unwrap();
                let output = serde_json::to_value(record).unwrap();
                assert_eq!(output[field], expected, "{field}");
            }
        }
    }
}
