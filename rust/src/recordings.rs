//! Recording commands.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{encode_path_segment, ApiError};
use crate::cli::{RecordingDeleteArgs, RecordingGetArgs, RecordingListArgs, RecordingTransferArgs};
use crate::episodes::RecordingObjectLocation;
use crate::output::Format;
use crate::records::{
    compact_json, fetch_list, format_record, is_zero, null_to_default, parse_timestamp,
    DeviceSummary, ProjectFallback, Record, DEFAULT_LIST_LIMIT,
};
use crate::runtime::Runtime;
use crate::Outcome;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Site {
    name: String,
    id: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct MetadataRecord {
    name: String,
    metadata: Value,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Recording {
    id: String,
    path: String,
    size: i64,
    #[serde(rename = "createdAt")]
    created_at: String,
    #[serde(rename = "importedAt")]
    #[serde(default, deserialize_with = "null_to_default")]
    imported_at: String,
    start: String,
    end: String,
    #[serde(rename = "importStatus")]
    import_status: String,
    #[serde(default, deserialize_with = "null_to_default")]
    site: Site,
    #[serde(rename = "edgeSite")]
    #[serde(default, deserialize_with = "null_to_default")]
    edge_site: Site,
    #[serde(default, deserialize_with = "null_to_default")]
    device: DeviceSummary,
    #[serde(default)]
    metadata: Option<Vec<MetadataRecord>>,
    #[serde(default, deserialize_with = "null_to_default")]
    key: String,
    #[serde(rename = "sessionId")]
    #[serde(default, deserialize_with = "null_to_default")]
    session_id: String,
    #[serde(rename = "projectId")]
    project_id: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    location: Option<RecordingObjectLocation>,
}

impl Record for Recording {
    fn headers() -> &'static [&'static str] {
        &[
            "Recording ID",
            "Path",
            "Size",
            "Created At",
            "Imported At",
            "Start",
            "End",
            "Import Status",
            "Site ID",
            "Site Name",
            "Edge Site ID",
            "Edge Site Name",
            "Device ID",
            "Device Name",
            "Metadata",
            "Key",
            "Session ID",
            "Project ID",
        ]
    }

    fn fields(&self) -> Vec<String> {
        vec![
            self.id.clone(),
            self.path.clone(),
            format!("{} B", self.size),
            self.created_at.clone(),
            self.imported_at.clone(),
            self.start.clone(),
            self.end.clone(),
            self.import_status.clone(),
            self.site.id.clone(),
            self.site.name.clone(),
            self.edge_site.id.clone(),
            self.edge_site.name.clone(),
            self.device.id.clone(),
            self.device.name.clone(),
            compact_json(&serde_json::to_value(&self.metadata).unwrap_or(Value::Null)),
            self.key.clone(),
            self.session_id.clone(),
            self.project_id.clone(),
        ]
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordingListQuery {
    // The API reads an empty device or session ID as recordings without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    device_id: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    device_name: String,
    #[serde(rename = "edgeSite.id", skip_serializing_if = "String::is_empty")]
    edge_site_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    end: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    import_status: String,
    include_metadata: bool,
    limit: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    metadata_query: String,
    #[serde(skip_serializing_if = "is_zero")]
    offset: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    project_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    session_key: String,
    #[serde(rename = "site.id", skip_serializing_if = "String::is_empty")]
    site_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    sort_by: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    sort_order: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    start: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    topic: String,
}

pub(crate) async fn list_recordings(
    runtime: &Runtime,
    args: &RecordingListArgs,
    format: Format,
) -> Outcome {
    let project_id = args.project_id.clone().or_project(&runtime.project_id);
    let session_key = args.session_key.clone().unwrap_or_default();
    if !session_key.is_empty() && project_id.is_empty() {
        return Outcome::failure("--project-id is required when using --session-key\n");
    }
    let start = match parse_timestamp(args.start.as_deref().unwrap_or_default(), "start") {
        Ok(value) => value,
        Err(error) => return Outcome::failure(format!("{error}\n")),
    };
    let end = match parse_timestamp(args.end.as_deref().unwrap_or_default(), "end") {
        Ok(value) => value,
        Err(error) => return Outcome::failure(format!("{error}\n")),
    };
    let limit = args.limit.unwrap_or(DEFAULT_LIST_LIMIT);
    let offset = args.offset.unwrap_or_default();
    let query = RecordingListQuery {
        device_id: if args.without_device {
            Some(String::new())
        } else {
            args.device_id.clone()
        },
        device_name: args.device_name.clone().unwrap_or_default(),
        edge_site_id: args.edge_site_id.clone().unwrap_or_default(),
        end,
        import_status: args.import_status.clone().unwrap_or_default(),
        include_metadata: args.include_metadata,
        limit,
        metadata_query: args.metadata_query.clone().unwrap_or_default(),
        offset,
        path: args.path.clone().unwrap_or_default(),
        project_id,
        session_id: if args.without_session {
            Some(String::new())
        } else {
            args.session_id.clone()
        },
        session_key,
        site_id: args.site_id.clone().unwrap_or_default(),
        sort_by: args.sort_by.clone().unwrap_or_default(),
        sort_order: args.sort_order.clone().unwrap_or_default(),
        start,
        topic: args.topic.clone().unwrap_or_default(),
    };
    fetch_list::<Recording, _>(
        runtime,
        format,
        "Failed to list recordings",
        "/v1/recordings",
        &query,
        Some(limit),
    )
    .await
}

pub(crate) async fn get_recording(
    runtime: &Runtime,
    args: &RecordingGetArgs,
    format: Format,
) -> Outcome {
    match runtime
        .client
        .get::<_, Recording>(
            &format!("/v1/recordings/{}", encode_path_segment(&args.id)),
            &(),
        )
        .await
    {
        Ok(recording) => format_record(&recording, format),
        Err(error) if error.is_not_found_for("recording") => {
            Outcome::failure(format!("Recording not found: {}\n", args.id))
        }
        Err(error) => Outcome::failure(format!("Failed to get recording: {error}\n")),
    }
}

pub(crate) async fn delete_recording(runtime: &Runtime, args: &RecordingDeleteArgs) -> Outcome {
    match runtime
        .client
        .delete(&format!("/v1/recordings/{}", encode_path_segment(&args.id)))
        .await
    {
        Ok(()) => Outcome::notice(format!("Recording deleted: {}\n", args.id)),
        Err(error) if error.is_not_found_for("recording") => {
            Outcome::failure(format!("Recording not found: {}\n", args.id))
        }
        Err(error) => Outcome::failure(format!("Failed to delete recording: {error}\n")),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferResponse {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    import_status: Option<String>,
}

pub(crate) async fn transfer_recording(runtime: &Runtime, args: &RecordingTransferArgs) -> Outcome {
    let result = runtime
        .client
        .post::<_, TransferResponse>(
            &format!("/v1/recordings/{}/import", encode_path_segment(&args.id)),
            &serde_json::json!({}),
        )
        .await;
    transfer_outcome(&args.id, result)
}

fn transfer_outcome(id: &str, result: Result<TransferResponse, ApiError>) -> Outcome {
    match result {
        Ok(response) => {
            // This command initiates an asynchronous request: HTTP success determines
            // its exit status, while importStatus reports processing state, not the
            // outcome of waiting for completion. Preserve even unfamiliar statuses.
            let response_id = response.id.as_deref().unwrap_or(id);
            let stderr = match response.import_status.as_deref() {
                Some(status) => {
                    let message = match status {
                        "complete" => "Recording already available at its Primary Site",
                        "pending" | "importing" => "Transfer request accepted",
                        _ => "Recording transfer status",
                    };
                    format!("{message}: {response_id} (importStatus: {status})\n")
                }
                None => format!("Transfer request accepted: {response_id}\n"),
            };
            Outcome {
                stderr: stderr.into_bytes(),
                ..Outcome::default()
            }
        }
        Err(error) if error.is_not_found_for("recording") => {
            Outcome::failure(format!("Recording not found: {id}\n"))
        }
        Err(error) => Outcome::failure(format!("Failed to transfer edge recording: {error}\n")),
    }
}

#[cfg(test)]
mod tests {
    use super::{transfer_outcome, ApiError, Recording, TransferResponse};

    #[test]
    fn transfer_reports_processing_status_and_request_errors() {
        for (status, message) in [
            (
                "complete",
                "Recording already available at its Primary Site",
            ),
            ("pending", "Transfer request accepted"),
            ("failed", "Recording transfer status"),
        ] {
            let outcome = transfer_outcome(
                "rec_example",
                Ok(TransferResponse {
                    id: Some("rec_example".into()),
                    import_status: Some(status.into()),
                }),
            );
            assert_eq!(outcome.exit_code, 0);
            assert!(outcome.stdout.is_empty());
            assert_eq!(
                outcome.stderr,
                format!("{message}: rec_example (importStatus: {status})\n").as_bytes()
            );
        }
        let response: TransferResponse = serde_json::from_value(serde_json::json!({})).unwrap();
        let outcome = transfer_outcome("rec_example", Ok(response));
        assert_eq!(outcome.exit_code, 0);
        assert_eq!(outcome.stderr, b"Transfer request accepted: rec_example\n");
        let outcome = transfer_outcome(
            "rec_missing",
            Err(ApiError::NotFound {
                code: None,
                message: String::new(),
            }),
        );
        assert_eq!(outcome.exit_code, 1);
        assert!(outcome.stdout.is_empty());
        assert_eq!(outcome.stderr, b"Recording not found: rec_missing\n");
    }

    #[test]
    fn missing_and_null_fields_render_explicit_defaults() {
        let original = serde_json::json!({"id":"rec_fixture","path":"fixture.mcap","size":128,"createdAt":"2024-01-02T03:04:05Z","start":"2024-01-02T03:04:05Z","end":"2024-01-02T03:04:06Z","importStatus":"none","projectId":"prj_default"});
        for (field, expected) in [
            ("importedAt", serde_json::json!("")),
            ("site", serde_json::json!({"id": "", "name": ""})),
            ("edgeSite", serde_json::json!({"id": "", "name": ""})),
            ("device", serde_json::json!({"id": "", "name": ""})),
            ("key", serde_json::json!("")),
            ("sessionId", serde_json::json!("")),
        ] {
            let mut with_null = original.clone();
            with_null[field] = serde_json::Value::Null;
            for response in [original.clone(), with_null] {
                let record: Recording = serde_json::from_value(response).unwrap();
                let output = serde_json::to_value(record).unwrap();
                assert_eq!(output[field], expected, "{field}");
            }
        }
    }

    #[test]
    fn a_recording_location_is_kept_in_json_output() {
        let mut response = serde_json::json!({"id":"rec_fixture","path":"fixture.mcap","size":128,"createdAt":"2024-01-02T03:04:05Z","start":"2024-01-02T03:04:05Z","end":"2024-01-02T03:04:06Z","importStatus":"complete","projectId":"prj_default"});
        let record: Recording = serde_json::from_value(response.clone()).unwrap();
        assert!(serde_json::to_value(record)
            .unwrap()
            .get("location")
            .is_none());
        response["location"] =
            serde_json::json!({"scheme": "s3", "bucket": "robot-logs", "path": "fleet/one.mcap"});
        let record: Recording = serde_json::from_value(response).unwrap();
        assert_eq!(
            serde_json::to_value(record).unwrap()["location"],
            serde_json::json!({"scheme": "s3", "bucket": "robot-logs", "path": "fleet/one.mcap"})
        );
    }
}
