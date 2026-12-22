//! Episode commands.

mod edit;

pub(crate) use edit::{edit_episode, edit_episodes};

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::encode_path_segment;
use crate::cli::{
    EpisodeAddArgs, EpisodeGetArgs, EpisodeIdArgs, EpisodeListArgs, EpisodeVersionListArgs,
};
use crate::custom_properties::properties;
use crate::output::Format;
use crate::records::{
    format_list_output, format_output, format_record, parse_timestamp, warn_if_has_next_cursor,
    NextCursor, ProjectFallback, Record, DEFAULT_LIST_LIMIT,
};
use crate::runtime::Runtime;
use crate::Outcome;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct RecordingObjectLocation {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub(crate) scheme: Option<String>,
    pub(crate) bucket: String,
    pub(crate) path: String,
    #[serde(
        rename = "azureStorageAccountName",
        skip_serializing_if = "Option::is_none",
        default
    )]
    pub(crate) azure_storage_account_name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct EpisodeRecording {
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) path: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub(crate) location: Option<RecordingObjectLocation>,
    #[serde(default)]
    pub(crate) start: String,
    #[serde(default)]
    pub(crate) end: String,
    #[serde(rename = "deviceId", skip_serializing_if = "String::is_empty", default)]
    pub(crate) device_id: String,
    #[serde(default)]
    pub(crate) available: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Episode {
    pub(crate) id: String,
    pub(crate) version: i32,
    #[serde(rename = "latestVersion")]
    pub(crate) latest_version: i32,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub(crate) properties: Option<BTreeMap<String, Value>>,
    #[serde(
        rename = "creationContext",
        skip_serializing_if = "Option::is_none",
        default
    )]
    pub(crate) creation_context: Option<Value>,
    #[serde(rename = "projectId")]
    pub(crate) project_id: String,
    #[serde(rename = "startTime")]
    pub(crate) start_time: String,
    #[serde(rename = "endTime")]
    pub(crate) end_time: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub(crate) recordings: Option<Vec<EpisodeRecording>>,
    #[serde(
        rename = "hasMissingRecordings",
        skip_serializing_if = "Option::is_none",
        default
    )]
    pub(crate) has_missing_recordings: Option<bool>,
    #[serde(rename = "createdAt")]
    pub(crate) created_at: String,
}

impl Episode {
    pub(crate) fn property_cell(&self) -> String {
        self.properties
            .as_ref()
            .map_or_else(String::new, |properties| {
                serde_json::to_string(properties).expect("property values are JSON")
            })
    }

    pub(crate) fn recording_ids(&self) -> String {
        self.recordings
            .as_ref()
            .map_or_else(String::new, |recordings| {
                recordings
                    .iter()
                    .map(|recording| recording.id.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            })
    }
}

impl Record for Episode {
    fn headers() -> &'static [&'static str] {
        &[
            "ID",
            "Project ID",
            "Start Time",
            "End Time",
            "Recordings",
            "Created At",
            "Version",
            "Latest Version",
            "Custom Properties",
            "Missing Recordings",
        ]
    }

    fn fields(&self) -> Vec<String> {
        vec![
            self.id.clone(),
            self.project_id.clone(),
            self.start_time.clone(),
            self.end_time.clone(),
            self.recording_ids(),
            self.created_at.clone(),
            self.version.to_string(),
            self.latest_version.to_string(),
            self.property_cell(),
            self.has_missing_recordings
                .map_or_else(String::new, |missing| missing.to_string()),
        ]
    }
}

#[derive(Deserialize)]
pub(crate) struct EpisodeListResponse {
    #[serde(default)]
    pub(crate) episodes: Vec<Episode>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EpisodeListQuery<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<&'a str>,
    #[serde(skip_serializing_if = "String::is_empty")]
    end: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    exact_recording_ids: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    has_missing_recordings: Option<bool>,
    #[serde(skip_serializing_if = "String::is_empty")]
    include: String,
    limit: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    project_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    properties_query: Option<&'a str>,
    #[serde(skip_serializing_if = "String::is_empty")]
    recording_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    sort_by: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    sort_order: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    start: String,
}

pub(crate) fn episode_include(
    recordings: bool,
    creation_context: bool,
    properties: bool,
) -> String {
    let mut includes = Vec::new();
    if recordings {
        includes.push("recordings");
    }
    if creation_context {
        includes.push("creationContext");
    }
    if properties {
        includes.push("properties");
    }
    includes.join(",")
}

pub(crate) fn parse_time_range(
    start: Option<&str>,
    end: Option<&str>,
) -> Result<(String, String), String> {
    let start = parse_timestamp(start.unwrap_or_default(), "start")?;
    let end = parse_timestamp(end.unwrap_or_default(), "end")?;
    if start.is_empty() != end.is_empty() {
        return Err("both --start and --end must be specified, or neither".to_owned());
    }
    Ok((start, end))
}

const MAX_EXACT_RECORDING_IDS: usize = 50;

pub(crate) async fn list_episodes(
    runtime: &Runtime,
    args: &EpisodeListArgs,
    format: Format,
) -> Outcome {
    let (start, end) = match parse_time_range(args.start.as_deref(), args.end.as_deref()) {
        Ok(range) => range,
        Err(error) => return Outcome::failure(format!("{error}\n")),
    };
    let limit = args.limit.unwrap_or(DEFAULT_LIST_LIMIT);
    if args.exact_recording_ids.len() > MAX_EXACT_RECORDING_IDS {
        return Outcome::failure(format!(
            "--exact-recording-ids accepts at most {MAX_EXACT_RECORDING_IDS} IDs\n"
        ));
    }
    let query = EpisodeListQuery {
        cursor: args.cursor.as_deref().filter(|cursor| !cursor.is_empty()),
        end,
        exact_recording_ids: args.exact_recording_ids.join(","),
        has_missing_recordings: args.has_missing_recordings,
        include: episode_include(
            args.include_recordings,
            args.include_creation_context,
            args.include_properties,
        ),
        limit,
        project_id: args.project_id.clone().or_project(&runtime.project_id),
        properties_query: args.properties_query.as_deref(),
        recording_id: args.recording_id.clone().unwrap_or_default(),
        sort_by: args.sort_by.clone().unwrap_or_default(),
        sort_order: args.sort_order.clone().unwrap_or_default(),
        start,
    };
    match runtime
        .client
        .get_page::<_, EpisodeListResponse>("/v1/episodes", &query)
        .await
    {
        Ok(page) => warn_if_has_next_cursor(
            format_list_output(
                &page.data.episodes,
                format,
                NextCursor::Page(page.next_cursor.as_deref()),
            ),
            page.next_cursor.as_deref(),
        ),
        Err(error) => Outcome::failure(format!("Failed to list episodes: {error}\n")),
    }
}

fn episode_endpoint(id: &str) -> String {
    format!("/v1/episodes/{}", encode_path_segment(id))
}

#[derive(Serialize)]
struct EpisodeGetQuery {
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<i32>,
    #[serde(skip_serializing_if = "String::is_empty")]
    include: String,
}

pub(crate) async fn get_episode(
    runtime: &Runtime,
    args: &EpisodeGetArgs,
    format: Format,
) -> Outcome {
    let query = EpisodeGetQuery {
        version: args.version,
        // Fetching one episode always returns its creation context.
        include: episode_include(args.include_recordings, false, args.include_properties),
    };
    match runtime
        .client
        .get::<_, Episode>(&episode_endpoint(&args.episode_id), &query)
        .await
    {
        Ok(episode) => format_record(&episode, format),
        Err(error) if error.is_not_found_for("episode") => {
            Outcome::failure(format!("Episode not found: {}\n", args.episode_id))
        }
        Err(error) => Outcome::failure(format!("Failed to get episode: {error}\n")),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateEpisodesRequest {
    project_id: String,
    episodes: Vec<EpisodeInput>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EpisodeInput {
    #[serde(skip_serializing_if = "Option::is_none")]
    event_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recordings: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    properties: Option<BTreeMap<String, Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EpisodeInputFile {
    episodes: Vec<EpisodeInput>,
}

const MAX_EPISODES_PER_REQUEST: usize = 2_000;

#[derive(Deserialize)]
struct CreateEpisodesResponse {
    #[serde(default)]
    episodes: Vec<CreatedEpisode>,
}

#[derive(Deserialize, Serialize)]
struct CreatedEpisode {
    id: String,
    created: bool,
}

impl Record for CreatedEpisode {
    fn headers() -> &'static [&'static str] {
        &["ID", "Created"]
    }

    fn fields(&self) -> Vec<String> {
        vec![self.id.clone(), self.created.to_string()]
    }
}

fn episode_input(args: &EpisodeAddArgs) -> Result<EpisodeInput, String> {
    let (start_time, end_time) = parse_time_range(args.start.as_deref(), args.end.as_deref())?;
    Ok(EpisodeInput {
        event_id: args.event_id.clone(),
        recordings: (!args.recording_id.is_empty()).then(|| args.recording_id.clone()),
        start_time: (!start_time.is_empty()).then_some(start_time),
        end_time: (!end_time.is_empty()).then_some(end_time),
        properties: None,
    })
}

fn parse_episode_file(raw: &[u8]) -> Result<Vec<EpisodeInput>, String> {
    let file: EpisodeInputFile =
        serde_json::from_slice(raw).map_err(|error| format!("Invalid episode JSON: {error}"))?;
    if !(1..=MAX_EPISODES_PER_REQUEST).contains(&file.episodes.len()) {
        return Err(format!(
            "The file contains {} episodes; it must contain 1-{MAX_EPISODES_PER_REQUEST}",
            file.episodes.len()
        ));
    }
    for (index, episode) in file.episodes.iter().enumerate() {
        let number = index + 1;
        match (&episode.event_id, &episode.recordings) {
            (Some(id), None) if !id.trim().is_empty() => {
                if episode.start_time.is_some() || episode.end_time.is_some() {
                    return Err(format!(
                        "Episode {number} uses eventId and cannot set time bounds"
                    ));
                }
            }
            (None, Some(ids)) if !ids.is_empty() && ids.iter().all(|id| !id.trim().is_empty()) => {
                if episode.start_time.is_some() != episode.end_time.is_some() {
                    return Err(format!(
                        "Episode {number} must provide both startTime and endTime, or neither"
                    ));
                }
            }
            _ => {
                return Err(format!(
                    "Episode {number} must provide either a nonempty eventId or a list of recording IDs"
                ));
            }
        }
    }
    Ok(file.episodes)
}

async fn episode_inputs(args: &EpisodeAddArgs) -> Result<Vec<EpisodeInput>, String> {
    if let Some(file) = &args.file {
        let raw = tokio::fs::read(file)
            .await
            .map_err(|error| format!("Failed to read {}: {error}", file.display()))?;
        return parse_episode_file(&raw);
    }
    episode_input(args).map(|episode| vec![episode])
}

pub(crate) async fn add_episode(runtime: &Runtime, args: &EpisodeAddArgs) -> Outcome {
    if args.metadata.is_some() {
        return Outcome::failure(
            "--metadata is no longer supported; set episode custom properties with --property\n",
        );
    }
    let mut episodes = match episode_inputs(args).await {
        Ok(episodes) => episodes,
        Err(error) => return Outcome::failure(format!("{error}\n")),
    };
    let project_id = args.project_id.clone().or_project(&runtime.project_id);
    if project_id.is_empty() {
        return Outcome::failure("--project-id is required when creating an episode\n");
    }
    if let Some(episode) = episodes.first_mut().filter(|_| args.file.is_none()) {
        episode.properties = match properties(runtime, "episode", &args.property).await {
            Ok(properties) => properties,
            Err(error) => return Outcome::failure(format!("Failed to create episode: {error}\n")),
        };
    }
    let request = CreateEpisodesRequest {
        project_id,
        episodes,
    };
    match runtime
        .client
        .post::<_, CreateEpisodesResponse>("/v1/episodes", &request)
        .await
    {
        Ok(response) if args.file.is_some() => {
            if response.episodes.len() != request.episodes.len() {
                return Outcome::failure(format!(
                    "Failed to create episodes: the API returned {} results for {} inputs\n",
                    response.episodes.len(),
                    request.episodes.len()
                ));
            }
            format_output(&response.episodes, args.format.unwrap_or(Format::Table))
        }
        Ok(response) => match response.episodes.first() {
            Some(episode) if episode.created => {
                Outcome::notice(format!("Episode created: {}\n", episode.id))
            }
            Some(episode) => Outcome::notice(format!("Episode already exists: {}\n", episode.id)),
            None => Outcome::failure("Failed to create episode: the API returned no episode\n"),
        },
        Err(error) if error.is_not_found_for("project") => {
            Outcome::failure(format!("Project not found: {}\n", request.project_id))
        }
        Err(error @ crate::api::ApiError::Response { status: 402, .. })
            if error.code() == Some("CreditsExhausted") =>
        {
            Outcome::failure(format!("Episode creation blocked: {error}\n"))
        }
        Err(error @ crate::api::ApiError::Response { status: 503, .. }) => Outcome::failure(
            format!("Episode creation unavailable (retryable): {error}\n"),
        ),
        Err(error) => Outcome::failure(format!("Failed to create episode: {error}\n")),
    }
}

pub(crate) async fn delete_episode(runtime: &Runtime, args: &EpisodeIdArgs) -> Outcome {
    match runtime
        .client
        .delete(&episode_endpoint(&args.episode_id))
        .await
    {
        Ok(()) => Outcome::notice(format!("Episode deleted: {}\n", args.episode_id)),
        Err(error) if error.is_not_found_for("episode") => {
            Outcome::failure(format!("Episode not found: {}\n", args.episode_id))
        }
        Err(error) => Outcome::failure(format!("Failed to delete episode: {error}\n")),
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct EpisodeVersion {
    version: i32,
    created_at: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    creator_org_member_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    creator_api_key_id: Option<String>,
    changed_fields: Vec<String>,
}

impl Record for EpisodeVersion {
    fn headers() -> &'static [&'static str] {
        &[
            "Version",
            "Created At",
            "Creator Member ID",
            "Creator API Key ID",
            "Changed Fields",
        ]
    }
    fn fields(&self) -> Vec<String> {
        vec![
            self.version.to_string(),
            self.created_at.clone(),
            self.creator_org_member_id.clone().unwrap_or_default(),
            self.creator_api_key_id.clone().unwrap_or_default(),
            self.changed_fields.join(","),
        ]
    }
}

#[derive(Deserialize)]
struct EpisodeVersionsResponse {
    versions: Vec<EpisodeVersion>,
}

pub(crate) async fn list_versions(
    runtime: &Runtime,
    args: &EpisodeVersionListArgs,
    format: Format,
) -> Outcome {
    #[derive(Serialize)]
    struct Query<'a> {
        limit: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        cursor: Option<&'a str>,
    }
    let query = Query {
        limit: args.limit.unwrap_or(DEFAULT_LIST_LIMIT),
        cursor: args.cursor.as_deref().filter(|cursor| !cursor.is_empty()),
    };
    match runtime
        .client
        .get_page::<_, EpisodeVersionsResponse>(
            &format!("{}/versions", episode_endpoint(&args.episode_id)),
            &query,
        )
        .await
    {
        Ok(page) => warn_if_has_next_cursor(
            format_list_output(
                &page.data.versions,
                format,
                NextCursor::Page(page.next_cursor.as_deref()),
            ),
            page.next_cursor.as_deref(),
        ),
        Err(error) if error.is_not_found_for("episode") => {
            Outcome::failure(format!("Episode not found: {}\n", args.episode_id))
        }
        Err(error) => Outcome::failure(format!("Failed to list episode versions: {error}\n")),
    }
}

#[cfg(test)]
mod tests {
    use super::{episode_include, episode_input, parse_episode_file, parse_time_range, Episode};
    use crate::cli::EpisodeAddArgs;
    use crate::records::Record;

    #[test]
    fn added_episodes_send_times_at_nanosecond_precision() {
        let args = EpisodeAddArgs {
            end: Some("2024-01-02T03:04:05.000000001Z".to_owned()),
            event_id: None,
            file: None,
            format: None,
            project_id: None,
            recording_id: vec!["rec_one".to_owned()],
            start: Some("2024-01-02T03:04:05.000000001Z".to_owned()),
            property: Vec::new(),
            metadata: None,
        };
        let input = episode_input(&args).unwrap();
        assert_eq!(
            input.start_time.as_deref(),
            Some("2024-01-02T03:04:05.000000001Z")
        );
        assert_eq!(
            input.end_time.as_deref(),
            Some("2024-01-02T03:04:05.000000001Z")
        );
    }

    #[test]
    fn episode_files_enforce_the_batch_count_and_source() {
        let input = serde_json::json!({"eventId": "evt_one"});
        let valid = serde_json::json!({"episodes": vec![input.clone(); 2000]}).to_string();
        assert_eq!(parse_episode_file(valid.as_bytes()).unwrap().len(), 2000);
        let too_many = serde_json::json!({"episodes": vec![input; 2001]}).to_string();
        for (raw, expected) in [
            (too_many.as_str(), "it must contain 1-2000"),
            (r#"{"episodes":[]}"#, "it must contain 1-2000"),
            (
                r#"{"episodes":[{"eventId":"evt_one","recordings":[]}]}"#,
                "must provide either",
            ),
            (
                r#"{"episodes":[{"recordings":["rec_one"],"startTime":"2026-04-19T13:22:44Z"}]}"#,
                "must provide both",
            ),
            (
                r#"{"episodes":[{"eventId":"evt_one","endTime":"2026-04-19T13:22:44Z"}]}"#,
                "cannot set time bounds",
            ),
        ] {
            assert!(parse_episode_file(raw.as_bytes())
                .err()
                .unwrap()
                .contains(expected));
        }
    }

    #[test]
    fn an_absent_recordings_list_is_omitted_from_json_output() {
        let record: Episode = serde_json::from_value(serde_json::json!({
            "id": "ep_fixture",
            "version": 1,
            "latestVersion": 1,
            "projectId": "prj_default",
            "startTime": "2024-01-02T03:04:05Z",
            "endTime": "2024-01-02T03:04:06Z",
            "createdAt": "2024-01-02T03:04:07Z",
        }))
        .unwrap();
        let output = serde_json::to_value(&record).unwrap();
        assert!(output.get("recordings").is_none());
        assert!(output.get("creationContext").is_none());
        assert!(output.get("hasMissingRecordings").is_none());
        assert_eq!(record.recording_ids(), "");
        assert_eq!(record.fields().len(), Episode::headers().len());
        assert_eq!(record.fields().last().unwrap(), "");
    }

    #[test]
    fn a_metadata_object_in_the_response_is_ignored() {
        let record: Episode = serde_json::from_value(serde_json::json!({
            "id": "ep_fixture",
            "version": 1,
            "latestVersion": 1,
            "projectId": "prj_default",
            "startTime": "2024-01-02T03:04:05Z",
            "endTime": "2024-01-02T03:04:06Z",
            "metadata": {"run": 7},
            "createdAt": "2024-01-02T03:04:07Z",
        }))
        .unwrap();
        let output = serde_json::to_value(&record).unwrap();
        assert!(output.get("metadata").is_none());
        assert!(!record.fields().iter().any(|field| field.contains("run")));
    }

    #[test]
    fn included_recordings_render_as_a_comma_separated_cell() {
        let record: Episode = serde_json::from_value(serde_json::json!({
            "id": "ep_fixture",
            "version": 1,
            "latestVersion": 1,
            "projectId": "prj_default",
            "startTime": "2024-01-02T03:04:05Z",
            "endTime": "2024-01-02T03:04:06Z",
            "createdAt": "2024-01-02T03:04:07Z",
            "recordings": [
                {"id": "rec_one", "path": "one.mcap", "start": "", "end": "", "available": true},
                {"id": "rec_two", "path": "two.mcap", "start": "", "end": "", "available": false},
            ],
            "hasMissingRecordings": true,
        }))
        .unwrap();
        assert_eq!(record.recording_ids(), "rec_one,rec_two");
        assert_eq!(record.fields().last().unwrap(), "true");
    }

    #[test]
    fn a_recording_location_is_kept_in_json_output() {
        let record: Episode = serde_json::from_value(serde_json::json!({
            "id": "ep_fixture",
            "version": 1,
            "latestVersion": 1,
            "projectId": "prj_default",
            "startTime": "2024-01-02T03:04:05Z",
            "endTime": "2024-01-02T03:04:06Z",
            "creationContext": {"version": 1, "basis": {"kind": "recordings", "recordingIds": ["rec_s3"]}},
            "createdAt": "2024-01-02T03:04:07Z",
            "recordings": [
                {
                    "id": "rec_s3",
                    "path": "one.mcap",
                    "location": {"bucket": "robot-logs", "path": "fleet/one.mcap"},
                    "start": "",
                    "end": "",
                    "available": false,
                },
                {
                    "id": "rec_azure",
                    "path": "two.mcap",
                    "location": {
                        "scheme": "az",
                        "bucket": "robot-logs",
                        "path": "fleet/two.mcap",
                        "azureStorageAccountName": "fleetstorage",
                    },
                    "start": "",
                    "end": "",
                    "available": true,
                },
                {"id": "rec_imported", "path": "three.mcap", "start": "", "end": "", "available": true},
            ],
        }))
        .unwrap();
        let output = serde_json::to_value(&record).unwrap();
        let recordings = &output["recordings"];
        assert_eq!(
            recordings[0]["location"],
            serde_json::json!({"bucket": "robot-logs", "path": "fleet/one.mcap"})
        );
        assert_eq!(
            recordings[1]["location"],
            serde_json::json!({
                "scheme": "az",
                "bucket": "robot-logs",
                "path": "fleet/two.mcap",
                "azureStorageAccountName": "fleetstorage",
            })
        );
        assert!(recordings[2].get("location").is_none());
        assert_eq!(
            output["creationContext"],
            serde_json::json!({"version": 1, "basis": {"kind": "recordings", "recordingIds": ["rec_s3"]}})
        );
    }

    #[test]
    fn a_half_open_time_range_is_rejected_before_sending_a_request() {
        assert_eq!(
            parse_time_range(Some("2024-01-02"), None).unwrap_err(),
            "both --start and --end must be specified, or neither"
        );
        assert_eq!(
            parse_time_range(None, Some("2024-01-02")).unwrap_err(),
            "both --start and --end must be specified, or neither"
        );
        assert_eq!(
            parse_time_range(Some("2024-01-02"), Some("2024-01-03")).unwrap(),
            (
                "2024-01-02T00:00:00Z".to_owned(),
                "2024-01-03T00:00:00Z".to_owned()
            )
        );
        assert_eq!(
            parse_time_range(None, None).unwrap(),
            (String::new(), String::new())
        );
    }

    #[test]
    fn included_episode_data_is_a_comma_separated_list() {
        for (recordings, creation_context, properties, expected) in [
            (false, false, false, ""),
            (true, false, false, "recordings"),
            (false, true, false, "creationContext"),
            (false, false, true, "properties"),
            (true, true, true, "recordings,creationContext,properties"),
        ] {
            assert_eq!(
                episode_include(recordings, creation_context, properties),
                expected
            );
        }
    }
}
