#[path = "cli_integration/app.rs"]
mod app;
#[path = "cli_integration/automations.rs"]
mod automations;
#[path = "cli_integration/custom_properties.rs"]
mod custom_properties;
#[path = "cli_integration/episodes.rs"]
mod episodes;
#[path = "cli_integration/layouts.rs"]
mod layouts;
#[path = "cli_integration/site_notification_tokens.rs"]
mod site_notification_tokens;
#[path = "cli_integration/sites.rs"]
mod sites;

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::process::Output;

use foxglove_rust::format::{
    read_rosbag_recover, Channel, Error as FormatError, McapWriter, Message, RecordSink,
    RosbagConnection, RosbagMessage, RosbagSink, RosbagWriter, Schema,
};
use support::{assert_success, Process, Reply, Server, Workspace};

#[test]
#[ignore = "requires loopback sockets"]
fn explicit_empty_project_overrides_configured_default() {
    let workspace = Workspace::new();
    for (flags, expected) in [
        (vec![], Some("prj_default")),
        (vec!["--project-id="], None),
        (vec!["--project-id", ""], None),
        (vec!["--project-id", "prj_explicit"], Some("prj_explicit")),
    ] {
        let server = Server::new(vec![Reply::json("GET", "/v1/recordings", "[]")]);
        let output = Process::spawn(
            workspace
                .command(&server.url)
                .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_default")
                .args(["recordings", "list", "--format", "json"])
                .args(&flags),
        )
        .finish();
        assert_success(&output);
        let requests = server.finish();
        let target = requests[0].split_whitespace().nth(1).unwrap();
        let url = reqwest::Url::parse(&format!("http://localhost{target}")).unwrap();
        let project = url
            .query_pairs()
            .find(|(name, _)| name == "projectId")
            .map(|(_, value)| value.into_owned());
        assert_eq!(project.as_deref(), expected, "{flags:?}");
    }
}

#[test]
fn clearing_project_default_requires_project_for_session_key() {
    let workspace = Workspace::new();
    let output = Process::spawn(
        workspace
            .command("http://127.0.0.1:1")
            .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_default")
            .args([
                "recordings",
                "list",
                "--project-id=",
                "--session-key",
                "session_key",
            ]),
    )
    .finish();
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "--project-id is required when using --session-key\n",
    );
}

#[test]
fn config_set_trims_and_rejects_blank_project_id() {
    let workspace = Workspace::new();
    let config = workspace.0.join("config.yaml");
    fs::write(&config, "default_project_id: prj_saved\n").unwrap();
    let set = |value: &str| {
        Process::spawn(
            workspace
                .command("http://127.0.0.1:1")
                .args(["config", "set", "project-id", value, "--config"])
                .arg(&config),
        )
        .finish()
    };
    for value in ["", "   "] {
        let output = set(value);
        assert_eq!(output.status.code(), Some(1), "{value:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "project-id cannot be empty; use `foxglove config unset project-id` to remove it\n",
        );
    }
    let output = set(" prj_1 ");
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Configuration updated: project-id = prj_1\n"
    );
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        "default_project_id: prj_1\n"
    );
}

#[test]
fn config_get_warns_on_deprecated_project_environment() {
    let workspace = Workspace::new();
    let output = Process::spawn(
        workspace
            .command("http://127.0.0.1:1")
            .env("DEFAULT_PROJECT_ID", "prj_legacy")
            .args(["config", "get", "project-id"]),
    )
    .finish();
    assert_success(&output);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "prj_legacy\n");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "warning: DEFAULT_PROJECT_ID is deprecated; set FOXGLOVE_DEFAULT_PROJECT_ID instead\n\
         DEFAULT_PROJECT_ID is set in the environment and takes precedence over project-id in the \
         config file\n",
    );
}

fn message(channel_id: u16, time: u64, data: Vec<u8>) -> Message {
    Message {
        channel_id,
        sequence: 0,
        log_time: time,
        publish_time: time,
        data,
    }
}

fn recording(messages: &[Message]) -> Vec<u8> {
    let mut writer = McapWriter::new(Cursor::new(Vec::new())).unwrap();
    writer
        .schema(&Schema {
            id: 1,
            name: "example/Message".into(),
            encoding: "ros1msg".into(),
            data: b"uint8 value\n".to_vec(),
        })
        .unwrap();
    for (id, schema_id, topic, encoding) in [(1, 1, "/typed", "ros1"), (2, 0, "/untyped", "json")] {
        writer
            .channel(&Channel {
                id,
                schema_id,
                topic: topic.into(),
                message_encoding: encoding.into(),
                metadata: BTreeMap::new(),
            })
            .unwrap();
    }
    for message in messages {
        writer.message(message).unwrap();
    }
    writer.finish_into().unwrap().into_inner()
}

fn export_replies(body: Vec<u8>) -> Vec<Reply> {
    vec![
        Reply::json(
            "POST",
            "/v1/data/stream",
            r#"{"link":"{BASE_URL}/download"}"#,
        ),
        Reply {
            body,
            ..Reply::json("GET", "/download", "")
        },
    ]
}

#[test]
#[ignore = "requires loopback sockets"]
fn event_query_fields_reach_the_api_as_one_value() {
    let workspace = Workspace::new();
    for fields in [
        vec!["metadata"],
        vec!["properties"],
        vec!["metadata", "properties"],
    ] {
        let server = Server::new(vec![Reply::json("GET", "/v1/events", "[]")]);
        let mut command = workspace.command(&server.url);
        command.args([
            "events",
            "list",
            "--format",
            "json",
            "--query",
            "robot & camera",
            "--device-name",
            "Robot A",
            "--limit",
            "3",
            "--offset",
            "1",
        ]);
        for field in &fields {
            command.args(["--query-field", field]);
        }
        let output = Process::spawn(&mut command).finish();
        assert_success(&output);
        assert_eq!(output.stdout, b"{\"data\":[]}\n");
        let requests = server.finish();
        let joined = fields.join(",");
        assert_eq!(
            query_pairs(&requests[0]),
            expected_pairs(&[
                ("query", "robot & camera"),
                ("deviceName", "Robot A"),
                ("limit", "3"),
                ("offset", "1"),
                ("queryFields", &joined),
            ])
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn export_episode_id_reaches_the_api_and_downloads_mcap() {
    let workspace = Workspace::new();
    let payload = recording(&[message(1, 1, vec![9])]);
    let server = Server::new(export_replies(payload.clone()));
    let output = run(
        &workspace,
        &server,
        &[
            "export",
            "--episode-id",
            "ep_one",
            "--output-file",
            "episode.mcap",
        ],
    );
    assert_success(&output);
    assert!(output.stdout.is_empty());
    assert_eq!(fs::read(workspace.0.join("episode.mcap")).unwrap(), payload);
    let requests = server.finish();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        json_body(&requests[0]),
        serde_json::json!({"episodeId": "ep_one", "outputFormat": "mcap", "topics": []})
    );
}

/// A ROS bag as the API streams it: unindexed, with each chunk followed by its
/// index data records and no trailing index.
fn streamed_bag(messages: u64) -> Vec<u8> {
    let mut writer = RosbagWriter::new(Cursor::new(Vec::new())).unwrap();
    writer
        .connection(RosbagConnection {
            id: 1,
            topic: "/typed".into(),
            type_name: "example/Message".into(),
            md5sum: "abc".into(),
            message_definition: b"uint8 value\n".to_vec(),
            caller_id: None,
            latching: None,
        })
        .unwrap();
    for time in 0..messages {
        writer
            .message(&RosbagMessage {
                connection_id: 1,
                time,
                data: vec![0; 400 * 1024],
            })
            .unwrap();
    }
    let mut bytes = writer.finish_into().unwrap().into_inner();
    let u32_at = |bytes: &[u8], at: usize| {
        usize::try_from(u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())).unwrap()
    };
    let mut offset = b"#ROSBAG V2.0\n".len();
    while offset < bytes.len() {
        let header_len = u32_at(&bytes, offset);
        let header = &bytes[offset + 4..offset + 4 + header_len];
        if header.windows(4).any(|field| field == b"op=\x07") {
            break;
        }
        let data_at = offset + 4 + header_len;
        offset = data_at + 4 + u32_at(&bytes, data_at);
    }
    bytes.truncate(offset);
    for (name, len) in [("index_pos=", 8), ("conn_count=", 4), ("chunk_count=", 4)] {
        let at = bytes
            .windows(name.len())
            .position(|window| window == name.as_bytes())
            .unwrap()
            + name.len();
        bytes[at..at + len].fill(0);
    }
    bytes
}

#[derive(Default)]
struct BagMessageCount(usize);

impl RosbagSink for BagMessageCount {
    fn connection(&mut self, _: RosbagConnection) -> Result<(), FormatError> {
        Ok(())
    }
    fn message(&mut self, _: RosbagMessage) -> Result<(), FormatError> {
        self.0 += 1;
        Ok(())
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn bag_export_of_a_streamed_bag_finishes_in_one_request() {
    let workspace = Workspace::new();
    let server = Server::new(export_replies(streamed_bag(3)));
    let output = run(
        &workspace,
        &server,
        &[
            "export",
            "--recording-id",
            "rec_one",
            "--output-format",
            "bag1",
            "--output-file",
            "recording.bag",
        ],
    );
    assert_success(&output);
    assert_eq!(server.finish().len(), 2);
    let bag = fs::read(workspace.0.join("recording.bag")).unwrap();
    let mut count = BagMessageCount::default();
    assert!(read_rosbag_recover(&mut Cursor::new(bag), &mut count, false).unwrap());
    assert_eq!(count.0, 3);
}

#[test]
#[ignore = "requires loopback sockets"]
fn event_sort_order_is_sent_with_its_sort_field() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("GET", "/v1/events", "[]")]);
    let output = Process::spawn(workspace.command(&server.url).args([
        "events",
        "list",
        "--sort-by",
        "start",
        "--sort-order",
        "desc",
    ]))
    .finish();
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[("limit", "50"), ("sortBy", "start"), ("sortOrder", "desc")])
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn event_id_and_change_time_filters_are_sent() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("GET", "/v1/events", "[]")]);
    let output = Process::spawn(workspace.command(&server.url).args([
        "events",
        "list",
        "--event-id",
        "evt_one",
        "--created-after",
        "2024-01-02",
        "--updated-after",
        "2024-01-03T03:04:05.123456789",
        "--start",
        "2024-01-01T00:00+0530",
        "--end",
        "2024-01-04T03:04:05Z",
    ]))
    .finish();
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[
            ("createdAfter", "2024-01-02T00:00:00Z"),
            ("end", "2024-01-04T03:04:05Z"),
            ("eventId", "evt_one"),
            ("limit", "50"),
            ("start", "2024-01-01T00:00:00+05:30"),
            ("updatedAfter", "2024-01-03T03:04:05.123456789Z"),
        ])
    );

    let server = Server::new(vec![]);
    let output = Process::spawn(workspace.command(&server.url).args([
        "events",
        "list",
        "--updated-after",
        "yesterday",
    ]))
    .finish();
    server.finish();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).starts_with("failed to parse updated after time:")
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn events_without_properties_render_an_empty_cell() {
    const EVENTS: &str = r#"[{"id":"evt_one","device":{"id":"dev_one","name":"robot"},"start":"2024-01-02T03:04:05Z","end":"2024-01-02T03:04:06Z","metadata":{},"createdAt":"2024-01-02T03:04:07Z","updatedAt":"2024-01-02T03:04:08Z"}]"#;
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("GET", "/v1/events", EVENTS)]);
    let output = Process::spawn(
        workspace
            .command(&server.url)
            .args(["events", "list", "--format", "csv"]),
    )
    .finish();
    assert_success(&output);
    server.finish();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "ID,Device ID,Device Name,Start,End,Event Type ID,Created At,Updated At,Metadata,Properties,Recording ID,Recording Key,Recording Path,Session ID,Session Key\n\
         evt_one,dev_one,robot,2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,,2024-01-02T03:04:07Z,2024-01-02T03:04:08Z,{},,,,,,\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn event_batch_sends_one_request_per_invocation_and_formats_the_result() {
    let workspace = Workspace::new();
    let request = serde_json::json!({
        "projectId": "prj_1",
        "create": [{"deviceName": "robot", "start": "2024-01-02T03:04:05Z", "end": "2024-01-02T03:04:06Z"}],
        "update": [
            {"id": "evt_two", "sessionKey": "run-42", "properties": {"note": null}},
            {"id": "evt_three", "recordingId": "rec_1"}
        ],
        "delete": [{"id": "evt_z"}, {"id": "evt_missing"}, {"id": "evt_a"}]
    });
    let response = serde_json::json!({
        "deleted": [{"id": "evt_z"}, {"id": "evt_a"}],
        "updated": [
            {"id": "evt_two", "session": {"id": "ses_1", "key": "run-42"}},
            {"id": "evt_three", "recordingId": "rec_1"}
        ],
        "created": [serde_json::from_str::<serde_json::Value>(EVENT).unwrap()]
    });
    let server = Server::new(vec![
        Reply::json("POST", "/v1/events/batch", &response.to_string()),
        Reply::json("POST", "/v1/events/batch", &response.to_string()),
        Reply {
            status: 403,
            ..Reply::json("POST", "/v1/events/batch", r#"{"error":"Forbidden"}"#)
        },
    ]);
    fs::write(workspace.0.join("changes.json"), request.to_string()).unwrap();
    let batch = |format| {
        run(
            &workspace,
            &server,
            &["events", "batch", "changes.json", "--format", format],
        )
    };
    let output = batch("json");
    assert_success(&output);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(),
        response
    );
    let csv = batch("csv");
    assert_success(&csv);
    assert_eq!(
        String::from_utf8(csv.stdout).unwrap(),
        "Operation,ID,Resource,Resource ID\n\
         deleted,evt_z,,\n\
         deleted,evt_a,,\n\
         updated,evt_two,session,ses_1\n\
         updated,evt_three,recording,rec_1\n\
         created,evt_one,device,dev_one\n"
    );
    let denied = batch("csv");
    assert!(!denied.status.success());
    assert!(denied.stdout.is_empty());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("Forbidden"));
    let requests = server.finish();
    assert_eq!(requests.len(), 3);
    for sent in &requests {
        assert_eq!(json_body(sent), request);
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn event_batch_uses_the_default_project_and_preserves_a_sparse_response() {
    let workspace = Workspace::new();
    let response = r#"{"deleted":[{"id":"evt_1"}],"updated":null}"#;
    let server = Server::new(vec![
        Reply::json("POST", "/v1/events/batch", response),
        Reply::json("POST", "/v1/events/batch", response),
    ]);
    let mut request = serde_json::json!({"delete": [{"id": "evt_1"}]});
    let path = workspace.0.join("delete.json");
    fs::write(&path, request.to_string()).unwrap();
    let batch = |args: &[&str]| {
        Process::spawn(
            workspace
                .command(&server.url)
                .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_1")
                .args(["events", "batch", "-"])
                .args(args)
                .stdin(fs::File::open(&path).unwrap()),
        )
        .finish()
    };
    let table = batch(&[]);
    assert_success(&table);
    let stdout = String::from_utf8(table.stdout).unwrap();
    assert!(stdout.starts_with(" Operation "));
    assert!(stdout.contains("deleted"));
    assert!(stdout.contains("evt_1"));
    let output = batch(&["--format", "json"]);
    assert_success(&output);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(),
        serde_json::json!({"deleted":[{"id":"evt_1"}],"updated":null})
    );
    request["projectId"] = serde_json::json!("prj_1");
    assert_eq!(json_body(&server.finish()[0]), request);
}

const EVENT: &str = r#"{"id":"evt_one","device":{"id":"dev_one","name":"robot"},"start":"2024-01-02T03:04:05Z","end":"2024-01-02T03:04:06Z","eventTypeId":"evt_type","metadata":{},"properties":{"note":"slow"},"createdAt":"2024-01-02T03:04:07Z","updatedAt":"2024-01-02T03:04:08Z"}"#;

#[test]
#[ignore = "requires loopback sockets"]
fn events_can_move_between_a_session_and_a_recording_without_a_device() {
    const SESSION: &str = r#"{"id":"evt_one","sessionId":"ses_1","session":{"id":"ses_1","key":"run-42"},"start":"2026-01-01T00:00:00Z","end":"2026-01-01T00:00:00Z","createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:00:00Z"}"#;
    const RECORDING: &str = r#"{"id":"evt_one","recordingId":"rec_1","recording":{"id":"rec_1","key":null,"path":"front.mcap"},"start":"2026-01-01T00:00:00Z","end":"2026-01-01T00:00:00Z","createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:00:00Z"}"#;
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json("POST", "/v1/events", SESSION),
        Reply::json("GET", "/v1/events", &format!("[{SESSION}]")),
        Reply::json("PATCH", "/v1/events/evt_one", RECORDING),
        Reply::json("GET", "/v1/events/evt_one", RECORDING),
    ]);
    let invoke = |args: &[&str]| {
        let output = run(&workspace, &server, args);
        assert_success(&output);
        output.stdout
    };
    invoke(&[
        "events",
        "add",
        "--project-id",
        "prj_1",
        "--session-key",
        "run-42",
        "--start",
        "2026-01-01",
        "--end",
        "2026-01-01",
    ]);
    let list = invoke(&[
        "events",
        "list",
        "--session-id",
        "ses_1",
        "--resource-type",
        "session",
        "--format",
        "json",
    ]);
    let json: serde_json::Value = serde_json::from_slice(&list).unwrap();
    let event = &json["data"][0];
    assert_eq!(event["sessionId"], "ses_1");
    assert_eq!(event["session"]["key"], "run-42");
    assert!(event.get("device").is_none());
    invoke(&["events", "edit", "evt_one", "--recording-key", "front"]);
    let csv = invoke(&["events", "get", "evt_one", "--format", "csv"]);
    assert!(String::from_utf8_lossy(&csv).contains(",rec_1,,front.mcap,,"));
    let requests = server.finish();
    assert_eq!(json_body(&requests[0])["projectId"], "prj_1");
    assert_eq!(json_body(&requests[0])["sessionKey"], "run-42");
    assert_eq!(
        query_pairs(&requests[1]),
        expected_pairs(&[
            ("limit", "50"),
            ("sessionId", "ses_1"),
            ("resourceType", "session")
        ])
    );
    assert_eq!(
        json_body(&requests[2]),
        serde_json::json!({"recordingKey":"front"})
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn an_event_is_printed_and_a_missing_one_is_named() {
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json("GET", "/v1/events/evt_one", EVENT),
        Reply {
            status: 404,
            ..Reply::json("GET", "/v1/events/evt_missing", r#"{"error":"Not Found"}"#)
        },
    ]);
    let output = run(
        &workspace,
        &server,
        &["events", "get", "evt_one", "--format", "csv"],
    );
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "ID,Device ID,Device Name,Start,End,Event Type ID,Created At,Updated At,Metadata,Properties,Recording ID,Recording Key,Recording Path,Session ID,Session Key\n\
         evt_one,dev_one,robot,2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,evt_type,2024-01-02T03:04:07Z,2024-01-02T03:04:08Z,{},\"{\"\"note\"\":\"\"slow\"\"}\",,,,,\n"
    );
    let output = run(&workspace, &server, &["events", "get", "evt_missing"]);
    server.finish();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Event not found: evt_missing\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn event_edits_send_only_the_fields_given() {
    const EVENT_PROPERTIES: &str = r#"[{"id":"cp_speed","key":"speed","label":"Speed","resourceType":"event","valueType":"number","hasAssociatedData":false}]"#;
    let workspace = Workspace::new();
    for (flags, expected_body) in [
        (
            vec![
                "--start",
                "2024-01-02T03:04:05Z",
                "--end",
                "2024-01-02T03:04:06Z",
                "--event-type-id",
                "evt_type",
            ],
            serde_json::json!({
                "start": "2024-01-02T03:04:05Z",
                "end": "2024-01-02T03:04:06Z",
                "eventTypeId": "evt_type",
            }),
        ),
        (
            vec!["-m", "weather:rain", "-m", "note:at 10:30"],
            serde_json::json!({"metadata": {"weather": "rain", "note": "at 10:30"}}),
        ),
        (
            vec![
                "--remove-event-type",
                "--clear-metadata",
                "--remove-property",
                "note",
            ],
            serde_json::json!({"eventTypeId": "", "metadata": {}, "properties": {"note": null}}),
        ),
    ] {
        let server = Server::new(vec![Reply::json("PATCH", "/v1/events/evt_one", EVENT)]);
        let output = Process::spawn(
            workspace
                .command(&server.url)
                .args(["events", "edit", "evt_one"])
                .args(&flags),
        )
        .finish();
        assert_success(&output);
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "Event updated: evt_one\n",
            "{flags:?}"
        );
        let requests = server.finish();
        assert_eq!(requests.len(), 1, "{flags:?}");
        assert_eq!(json_body(&requests[0]), expected_body, "{flags:?}");
    }

    let server = Server::new(vec![
        Reply::json("GET", "/v1/custom-properties", EVENT_PROPERTIES),
        Reply::json("PATCH", "/v1/events/evt_one", EVENT),
    ]);
    let output = run(
        &workspace,
        &server,
        &[
            "events",
            "edit",
            "evt_one",
            "-p",
            "speed:3.5",
            "--remove-property",
            "note",
        ],
    );
    assert_success(&output);
    let requests = server.finish();
    assert_eq!(
        query_pairs(&requests[0]),
        expected_pairs(&[("resourceType", "event")])
    );
    assert_eq!(
        json_body(&requests[1]),
        serde_json::json!({"properties": {"speed": 3.5, "note": null}})
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn event_add_sends_a_device_name_and_typed_properties() {
    const EVENT_PROPERTIES: &str = r#"[{"id":"cp_speed","key":"speed","label":"Speed","resourceType":"event","valueType":"number","hasAssociatedData":false}]"#;
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json("GET", "/v1/custom-properties", EVENT_PROPERTIES),
        Reply::json("POST", "/v1/events", r#"{"id":"evt_one"}"#),
    ]);
    let output = run(
        &workspace,
        &server,
        &[
            "events",
            "add",
            "--device-name",
            "robot",
            "--start",
            "2024-01-02T03:04:05Z",
            "--end",
            "2024-01-02T03:04:06Z",
            "-p",
            "speed:3.5",
        ],
    );
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Created event: evt_one\n"
    );
    let requests = server.finish();
    assert_eq!(
        query_pairs(&requests[0]),
        expected_pairs(&[("resourceType", "event")])
    );
    assert_eq!(
        json_body(&requests[1]),
        serde_json::json!({
            "deviceName": "robot",
            "start": "2024-01-02T03:04:05Z",
            "end": "2024-01-02T03:04:06Z",
            "metadata": {},
            "properties": {"speed": 3.5},
        })
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn deleting_an_event_reports_it_or_names_a_missing_one() {
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json("DELETE", "/v1/events/evt_one", r#"{"id":"evt_one"}"#),
        Reply {
            status: 404,
            ..Reply::json(
                "DELETE",
                "/v1/events/evt_missing",
                r#"{"error":"Not Found"}"#,
            )
        },
    ]);
    let output = run(&workspace, &server, &["events", "delete", "evt_one"]);
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Event deleted: evt_one\n"
    );
    let output = run(&workspace, &server, &["events", "delete", "evt_missing"]);
    server.finish();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Event not found: evt_missing\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn large_mcap_export_preserves_server_bytes() {
    let workspace = Workspace::new();
    let mut data = vec![b' '; 64 * 1024 * 1024];
    data[..11].copy_from_slice(b"{\"value\":1}");
    let payload = recording(&[message(2, 1, data)]);
    let server = Server::new(export_replies(payload.clone()));
    fs::write(workspace.0.join("output.mcap"), b"existing destination").unwrap();
    let output = Process::spawn(workspace.command(&server.url).args([
        "export",
        "--recording-id",
        "rec",
        "--output-file",
        "output.mcap",
    ]))
    .finish();
    assert_success(&output);
    assert!(output.stdout.is_empty());
    assert_eq!(fs::read(workspace.0.join("output.mcap")).unwrap(), payload);
    let requests = server.finish();
    assert_eq!(requests.len(), 2);
    assert_eq!(json_body(&requests[0])["outputFormat"], "mcap");
}

#[test]
#[ignore = "requires loopback sockets"]
fn invalid_record_length_preserves_destination() {
    let workspace = Workspace::new();
    let mut payload = mcap::MAGIC.to_vec();
    payload.push(5);
    payload.extend_from_slice(&u64::MAX.to_le_bytes());
    let server = Server::new(export_replies(payload));
    fs::write(workspace.0.join("output.mcap"), b"existing destination").unwrap();
    let output = Process::spawn(workspace.command(&server.url).args([
        "export",
        "--recording-id",
        "rec",
        "--output-file",
        "output.mcap",
    ]))
    .finish();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        fs::read(workspace.0.join("output.mcap")).unwrap(),
        b"existing destination"
    );
    assert_eq!(
        fs::read_dir(&workspace.0).unwrap().count(),
        1,
        "staging was not cleaned"
    );
    assert_eq!(server.finish().len(), 2);
}

#[test]
#[ignore = "requires loopback sockets"]
fn explicit_export_formats_request_mcap() {
    let workspace = Workspace::new();
    for format in ["mcap", "json"] {
        let server = Server::new(export_replies(recording(&[])));
        let output = Process::spawn(
            workspace
                .command(&server.url)
                .args(["export", "--recording-id", "rec"])
                .args(["--output-format", format]),
        )
        .finish();
        assert_success(&output);
        let body = json_body(&server.finish()[0]);
        assert_eq!(body["outputFormat"], "mcap", "{format}");
    }
}

#[derive(Default)]
struct Records {
    channels: BTreeMap<u16, Channel>,
    schemas: BTreeMap<u16, Schema>,
    messages: Vec<Message>,
}

impl RecordSink for Records {
    fn schema(&mut self, schema: Schema) -> Result<(), foxglove_rust::format::Error> {
        self.schemas.insert(schema.id, schema);
        Ok(())
    }
    fn channel(&mut self, channel: Channel) -> Result<(), foxglove_rust::format::Error> {
        self.channels.insert(channel.id, channel);
        Ok(())
    }
    fn message(&mut self, message: Message) -> Result<(), foxglove_rust::format::Error> {
        self.messages.push(message);
        Ok(())
    }
    fn metadata(
        &mut self,
        _: String,
        _: BTreeMap<String, String>,
    ) -> Result<(), foxglove_rust::format::Error> {
        Ok(())
    }
    fn attachment(
        &mut self,
        _: foxglove_rust::format::Attachment,
    ) -> Result<(), foxglove_rust::format::Error> {
        Ok(())
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn recovery_preserves_messages_and_schemaless_channels() {
    let workspace = Workspace::new();
    let messages = vec![
        message(1, 1, vec![1]),
        message(2, 2, b"{}".to_vec()),
        message(1, 3, vec![2]),
        message(2, 4, b"{\"value\":2}".to_vec()),
    ];
    let mut partial = recording(&messages[..2]);
    partial.truncate(partial.len() - 4);
    let mut replies = export_replies(partial);
    replies.extend(export_replies(recording(&messages[1..])));
    let server = Server::new(replies);
    let output = Process::spawn(workspace.command(&server.url).args([
        "export",
        "--recording-id",
        "rec",
        "--output-file",
        "output.mcap",
    ]))
    .finish();
    assert_success(&output);
    let mut records = Records::default();
    foxglove_rust::format::read_mcap(
        &mut fs::File::open(workspace.0.join("output.mcap")).unwrap(),
        &mut records,
    )
    .unwrap();
    assert_eq!(records.messages.len(), messages.len());
    for (got, want) in records.messages.iter().zip(messages) {
        assert_eq!(
            (got.log_time, got.publish_time, &got.data),
            (want.log_time, want.publish_time, &want.data)
        );
        let channel = &records.channels[&got.channel_id];
        if want.channel_id == 2 {
            assert_eq!(channel.topic, "/untyped");
            assert_eq!(channel.schema_id, 0);
        } else {
            assert_eq!(channel.topic, "/typed");
            let schema = &records.schemas[&channel.schema_id];
            assert_eq!(schema.name, "example/Message");
            assert_eq!(schema.data, b"uint8 value\n");
        }
    }
    assert_eq!(server.finish().len(), 4);
}

#[test]
#[ignore = "requires loopback sockets"]
fn resumed_exports_do_not_request_the_replay_again() {
    const SECOND: u64 = 1_000_000_000;
    const JAN_1_2024: u64 = 1_704_067_200 * SECOND;
    let messages = [
        message(1, JAN_1_2024 + SECOND / 2, vec![0]),
        message(1, JAN_1_2024 + SECOND, vec![1]),
        message(1, JAN_1_2024 + 2 * SECOND, vec![2]),
        message(1, JAN_1_2024 + 3 * SECOND, vec![3]),
    ];
    let workspace = Workspace::new();
    let mut partial = recording(&messages[..3]);
    partial.truncate(partial.len() - 4);
    let mut replies = export_replies(partial);
    replies.extend(export_replies(recording(&messages[2..])));
    let server = Server::new(replies);
    let output = Process::spawn(workspace.command(&server.url).args([
        "export",
        "--recording-id",
        "rec",
        "--start",
        "2024-01-01T00:00:01Z",
        "--end",
        "2024-01-01T00:00:03Z",
        "--replay-policy",
        "lastPerChannel",
        "--replay-lookback-seconds",
        "5",
        "--output-file",
        "output.mcap",
    ]))
    .finish();
    assert_success(&output);
    let requests = server.finish();
    assert_eq!(requests.len(), 4);
    let resumed = json_body(&requests[2]);
    assert_eq!(resumed["start"], "2024-01-01T00:00:02Z");
    assert!(resumed.get("replayPolicy").is_none(), "{resumed}");
    assert!(resumed.get("replayLookbackSeconds").is_none(), "{resumed}");
    let mut records = Records::default();
    foxglove_rust::format::read_mcap(
        &mut fs::File::open(workspace.0.join("output.mcap")).unwrap(),
        &mut records,
    )
    .unwrap();
    assert_eq!(
        records
            .messages
            .iter()
            .map(|message| (message.log_time, message.data.clone()))
            .collect::<Vec<_>>(),
        messages
            .iter()
            .map(|message| (message.log_time, message.data.clone()))
            .collect::<Vec<_>>()
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn fractional_replay_lookback_fails_before_export_side_effects() {
    let workspace = Workspace::new();
    let server = Server::new(vec![]);
    let destination = workspace.0.join("output.mcap");
    fs::write(&destination, b"existing file").unwrap();

    let output = Process::spawn(workspace.command(&server.url).args([
        "export",
        "--recording-id",
        "rec",
        "--replay-lookback-seconds",
        "0.06",
        "--output-file",
        "output.mcap",
    ]))
    .finish();

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("replay-lookback-seconds must be a nonnegative whole number of seconds"));
    assert_eq!(fs::read(destination).unwrap(), b"existing file");
    assert!(server.finish().is_empty());
}

#[test]
#[ignore = "requires loopback sockets"]
fn stalled_resumes_fail_and_preserve_destination() {
    let truncated = |messages: &[Message]| {
        let mut partial = recording(messages);
        partial.truncate(partial.len() - 4);
        partial
    };
    let progress = truncated(&[message(1, 1, vec![1]), message(1, 2, vec![2])]);
    let empty = truncated(&[]);
    for responses in [
        [progress.clone(), progress.clone(), progress.clone()],
        [progress.clone(), empty.clone(), empty.clone()],
    ] {
        let workspace = Workspace::new();
        let server = Server::new(responses.into_iter().flat_map(export_replies).collect());
        fs::write(workspace.0.join("output.mcap"), b"existing destination").unwrap();
        let output = Process::spawn(workspace.command(&server.url).args([
            "export",
            "--recording-id",
            "rec",
            "--output-file",
            "output.mcap",
        ]))
        .finish();
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("stopped making progress"));
        assert_eq!(
            fs::read(workspace.0.join("output.mcap")).unwrap(),
            b"existing destination"
        );
        assert_eq!(
            fs::read_dir(&workspace.0).unwrap().count(),
            1,
            "staging was not cleaned"
        );
        assert_eq!(server.finish().len(), 6);
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn resumed_episode_exports_preserve_the_server_default_end() {
    const SECOND: u64 = 1_000_000_000;
    const JAN_1_2024: u64 = 1_704_067_200 * SECOND;
    let messages = [
        message(1, JAN_1_2024, vec![0]),
        message(1, JAN_1_2024 + SECOND, vec![1]),
        message(1, JAN_1_2024 + 2 * SECOND, vec![2]),
    ];
    let workspace = Workspace::new();
    let mut partial = recording(&messages[..2]);
    partial.truncate(partial.len() - 4);
    let mut replies = export_replies(partial);
    replies.extend(export_replies(recording(&messages[1..])));
    let server = Server::new(replies);
    let output = run(
        &workspace,
        &server,
        &[
            "export",
            "--episode-id",
            "ep_one",
            "--episode-version",
            "2",
            "--output-file",
            "episode.mcap",
        ],
    );
    assert_success(&output);
    let requests = server.finish();
    assert_eq!(requests.len(), 4);
    assert_eq!(json_body(&requests[0])["episodeVersion"], 2);
    let resumed = json_body(&requests[2]);
    assert_eq!(resumed["episodeId"], "ep_one");
    assert_eq!(resumed["episodeVersion"], 2);
    assert_eq!(resumed["start"], "2024-01-01T00:00:01Z");
    assert!(resumed.get("end").is_none(), "{resumed}");
    let mut records = Records::default();
    foxglove_rust::format::read_mcap(
        &mut fs::File::open(workspace.0.join("episode.mcap")).unwrap(),
        &mut records,
    )
    .unwrap();
    assert_eq!(
        records
            .messages
            .iter()
            .map(|message| (message.log_time, message.data.clone()))
            .collect::<Vec<_>>(),
        messages
            .iter()
            .map(|message| (message.log_time, message.data.clone()))
            .collect::<Vec<_>>()
    );
}

#[cfg(all(unix, feature = "test-support"))]
#[test]
#[ignore = "requires loopback sockets and Unix signal delivery"]
fn ctrl_c_preserves_credentials_and_exports_during_response_bodies() {
    use std::time::Duration;
    for (endpoint, login) in [("/v1/data/stream", false), ("/v1/signin", true)] {
        let workspace = Workspace::new();
        let mut replies = Vec::new();
        if login {
            replies.push(Reply::json("POST", "/v1/auth/device-code", r#"{"deviceCode":"fixture","userCode":"1234","verificationUriComplete":"https://example.invalid","expiresIn":900,"interval":1}"#));
            replies.push(Reply::json(
                "POST",
                "/v1/auth/token",
                r#"{"idToken":"fixture"}"#,
            ));
        }
        replies.push(Reply {
            stall: true,
            ..Reply::json("POST", endpoint, "{")
        });
        let count = replies.len();
        let server = Server::new(replies);
        let config = b"bearer_token: original-fixture-token\n";
        fs::write(workspace.0.join(".foxgloverc"), config).unwrap();
        fs::write(workspace.0.join("output.mcap"), b"original destination").unwrap();
        let mut command = workspace.command(&server.url);
        if login {
            command.args(["auth", "login", "--base-url", &server.url]);
        } else {
            command.args([
                "export",
                "--recording-id",
                "rec",
                "--output-file",
                "output.mcap",
            ]);
        }
        let child = Process::spawn(&mut command);
        for _ in 0..count {
            server
                .requests
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
        }
        child.interrupt();
        let output = child.finish();
        assert_eq!(
            output.status.code(),
            Some(130),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(fs::read(workspace.0.join(".foxgloverc")).unwrap(), config);
        assert_eq!(
            fs::read(workspace.0.join("output.mcap")).unwrap(),
            b"original destination"
        );
        assert_eq!(
            fs::read_dir(&workspace.0).unwrap().count(),
            2,
            "staging was not cleaned"
        );
        server.finish();
    }
}

#[cfg(feature = "test-support")]
fn pending_token_reply() -> Reply {
    Reply {
        status: 403,
        ..Reply::json("POST", "/v1/auth/token", "{}")
    }
}

#[cfg(feature = "test-support")]
#[test]
#[ignore = "requires loopback sockets"]
fn login_polls_at_device_code_interval() {
    use std::time::{Duration, Instant};
    for interval in [0, 1] {
        let workspace = Workspace::new();
        let server = Server::new(vec![
            Reply::json(
                "POST",
                "/v1/auth/device-code",
                &format!(
                    r#"{{"deviceCode":"dc_id","userCode":"1234","verificationUriComplete":"https://example.invalid","expiresIn":900,"interval":{interval}}}"#
                ),
            ),
            pending_token_reply(),
            Reply::json("POST", "/v1/auth/token", r#"{"idToken":"id-token"}"#),
            Reply::json("POST", "/v1/signin", r#"{"bearerToken":"session-token"}"#),
        ]);
        let started = Instant::now();
        let output = Process::spawn(workspace.command(&server.url).args([
            "auth",
            "login",
            "--base-url",
            &server.url,
        ]))
        .finish();
        assert_success(&output);
        assert!(started.elapsed() >= Duration::from_secs(1));
        let requests = server.finish();
        for request in &requests[1..3] {
            assert!(request.contains(r#""deviceCode":"dc_id""#), "{request}");
        }
        let config = fs::read_to_string(workspace.0.join(".foxgloverc")).unwrap();
        assert!(config.contains("bearer_token: session-token"), "{config}");
    }
}

#[cfg(feature = "test-support")]
#[test]
#[ignore = "requires loopback sockets"]
fn login_keeps_polling_through_transient_errors_and_slow_down() {
    use std::time::{Duration, Instant};
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json(
            "POST",
            "/v1/auth/device-code",
            r#"{"deviceCode":"dc_id","userCode":"1234","verificationUriComplete":"https://example.invalid","expiresIn":900,"interval":1}"#,
        ),
        Reply {
            status: 502,
            ..Reply::json("POST", "/v1/auth/token", "")
        },
        Reply {
            status: 400,
            ..Reply::json("POST", "/v1/auth/token", r#"{"error":"slow_down"}"#)
        },
        Reply::json("POST", "/v1/auth/token", r#"{"idToken":"id-token"}"#),
        Reply::json("POST", "/v1/signin", r#"{"bearerToken":"session-token"}"#),
    ]);
    let started = Instant::now();
    let output = Process::spawn(workspace.command(&server.url).args([
        "auth",
        "login",
        "--base-url",
        &server.url,
    ]))
    .finish();
    assert_success(&output);
    // 1 s after the 502, then 1 s + 5 s after slow_down.
    assert!(started.elapsed() >= Duration::from_secs(7));
    server.finish();
}

#[cfg(feature = "test-support")]
#[test]
#[ignore = "requires loopback sockets"]
fn login_expiry_reports_the_last_transient_error() {
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json(
            "POST",
            "/v1/auth/device-code",
            r#"{"deviceCode":"dc_id","userCode":"1234","verificationUriComplete":"https://example.invalid","expiresIn":1,"interval":5}"#,
        ),
        Reply {
            status: 502,
            ..Reply::json("POST", "/v1/auth/token", "")
        },
    ]);
    let output = Process::spawn(workspace.command(&server.url).args([
        "auth",
        "login",
        "--base-url",
        &server.url,
    ]))
    .finish();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("expired before it was authorized; run `foxglove auth login` again (last error: unexpected status 502)"),
        "{stderr}"
    );
    server.finish();
}

#[cfg(feature = "test-support")]
#[test]
#[ignore = "requires loopback sockets"]
fn login_requires_device_code_interval_and_expiry() {
    for missing_field in ["interval", "expiresIn"] {
        let workspace = Workspace::new();
        let mut response = serde_json::json!({
            "deviceCode": "dc_id",
            "userCode": "1234",
            "verificationUriComplete": "https://example.invalid",
            "expiresIn": 900,
            "interval": 1,
        });
        response.as_object_mut().unwrap().remove(missing_field);
        let server = Server::new(vec![Reply::json(
            "POST",
            "/v1/auth/device-code",
            &response.to_string(),
        )]);
        let output = Process::spawn(workspace.command(&server.url).args([
            "auth",
            "login",
            "--base-url",
            &server.url,
        ]))
        .finish();
        assert_eq!(output.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.starts_with("Login failed: failed to fetch device code:"),
            "{stderr}"
        );
        assert_eq!(server.finish().len(), 1);
        assert!(!workspace.0.join(".foxgloverc").exists());
    }
}

#[cfg(feature = "test-support")]
#[test]
#[ignore = "requires loopback sockets"]
fn login_stops_polling_when_device_code_expires() {
    use std::time::Instant;
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json(
            "POST",
            "/v1/auth/device-code",
            r#"{"deviceCode":"dc_id","userCode":"1234","verificationUriComplete":"https://example.invalid","expiresIn":1,"interval":60}"#,
        ),
        pending_token_reply(),
    ]);
    let started = Instant::now();
    let output = Process::spawn(workspace.command(&server.url).args([
        "auth",
        "login",
        "--base-url",
        &server.url,
    ]))
    .finish();
    assert_login_expired(&output, &workspace);
    assert!(
        started.elapsed() < LOGIN_EXPIRY_BOUND,
        "{:?}",
        started.elapsed()
    );
    assert_eq!(server.finish().len(), 2);
}

/// Upper bound for a login whose device code expires after one second. It sits far below the
/// 60-second poll interval and the 60 seconds a stalled test response stays open, so finishing
/// within it still proves that expiry ends the wait, while leaving room for slow CI runners.
#[cfg(feature = "test-support")]
const LOGIN_EXPIRY_BOUND: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(feature = "test-support")]
fn assert_login_expired(output: &Output, workspace: &Workspace) {
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Login failed: the login request expired before it was authorized; run `foxglove auth login` again\n"
    );
    assert!(!workspace.0.join(".foxgloverc").exists());
}

#[cfg(feature = "test-support")]
#[test]
#[ignore = "requires loopback sockets"]
fn login_expiry_aborts_stalled_token_response() {
    use std::time::Instant;
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json(
            "POST",
            "/v1/auth/device-code",
            r#"{"deviceCode":"dc_id","userCode":"1234","verificationUriComplete":"https://example.invalid","expiresIn":1,"interval":5}"#,
        ),
        Reply {
            stall: true,
            ..Reply::json("POST", "/v1/auth/token", r#"{"idToken":"id-token"}"#)
        },
    ]);
    let started = Instant::now();
    let output = Process::spawn(workspace.command(&server.url).args([
        "auth",
        "login",
        "--base-url",
        &server.url,
    ]))
    .finish();
    assert_login_expired(&output, &workspace);
    assert!(
        started.elapsed() < LOGIN_EXPIRY_BOUND,
        "{:?}",
        started.elapsed()
    );
    assert_eq!(server.finish().len(), 2);
}

#[cfg(feature = "test-support")]
#[test]
#[ignore = "requires loopback sockets"]
fn login_does_not_poll_an_already_expired_device_code() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "POST",
        "/v1/auth/device-code",
        r#"{"deviceCode":"dc_id","userCode":"1234","verificationUriComplete":"https://example.invalid","expiresIn":0,"interval":5}"#,
    )]);
    let output = Process::spawn(workspace.command(&server.url).args([
        "auth",
        "login",
        "--base-url",
        &server.url,
    ]))
    .finish();
    assert_login_expired(&output, &workspace);
    assert_eq!(server.finish().len(), 1);
}

#[cfg(all(unix, feature = "test-support"))]
#[test]
#[ignore = "requires loopback sockets and Unix signal delivery"]
fn ctrl_c_interrupts_login_polling_and_preserves_credentials() {
    use std::time::Duration;
    for stall in [false, true] {
        let workspace = Workspace::new();
        let server = Server::new(vec![
            Reply::json(
                "POST",
                "/v1/auth/device-code",
                r#"{"deviceCode":"dc_id","userCode":"1234","verificationUriComplete":"https://example.invalid","expiresIn":900,"interval":900}"#,
            ),
            if stall {
                Reply {
                    stall: true,
                    ..Reply::json("POST", "/v1/auth/token", r#"{"idToken":"id-token"}"#)
                }
            } else {
                pending_token_reply()
            },
        ]);
        let config = b"bearer_token: original-fixture-token\n";
        fs::write(workspace.0.join(".foxgloverc"), config).unwrap();
        let child = Process::spawn(workspace.command(&server.url).args([
            "auth",
            "login",
            "--base-url",
            &server.url,
        ]));
        for _ in 0..2 {
            server
                .requests
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
        }
        child.interrupt();
        let output = child.finish();
        assert_eq!(output.status.code(), Some(130));
        assert!(output.stderr.is_empty());
        assert_eq!(fs::read(workspace.0.join(".foxgloverc")).unwrap(), config);
        server.finish();
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn session_key_lookups_preserve_surrounding_whitespace() {
    const KEY: &str = " batch ";
    const PATH: &str = "/v1/sessions/%20batch%20";
    const SESSION: &str = r#"{"id":"session","createdAt":"","updatedAt":""}"#;
    assert_each_request_reaches(&[
        (&["sessions", "get", KEY], "GET", PATH, SESSION),
        (&["sessions", "delete", KEY], "DELETE", PATH, "{}"),
        (
            &["sessions", "edit", KEY, "--key", "renamed"],
            "PATCH",
            PATH,
            SESSION,
        ),
        (
            &["sessions", "recordings", "list", KEY],
            "GET",
            PATH,
            SESSION,
        ),
        (
            &["sessions", "recordings", "add", KEY, "rec"],
            "PATCH",
            PATH,
            "{}",
        ),
        (
            &["sessions", "recordings", "remove", KEY, "rec"],
            "PATCH",
            PATH,
            "{}",
        ),
    ]);
}

type RequestCase<'a> = (&'a [&'a str], &'static str, &'static str, &'static str);

fn assert_each_request_reaches(cases: &[RequestCase<'_>]) {
    let workspace = Workspace::new();
    for &(args, method, path, body) in cases {
        let server = Server::new(vec![Reply::json(method, path, body)]);
        let output = Process::spawn(workspace.command(&server.url).args(args)).finish();
        assert_success(&output);
        assert_eq!(server.finish().len(), 1, "{args:?}");
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn session_and_device_identifier_paths_are_escaped() {
    const KEY: &str = "drive#1?/\\% snow☃";
    const SESSION_PATH: &str = "/v1/sessions/drive%231%3F%2F%5C%25%20snow%E2%98%83";
    const SESSION: &str = r#"{"id":"session","createdAt":"","updatedAt":""}"#;
    let cases: &[(&[&str], &str, &str, &str)] = &[
        (&["sessions", "get", KEY], "GET", SESSION_PATH, SESSION),
        (
            &["sessions", "recordings", "list", KEY],
            "GET",
            SESSION_PATH,
            SESSION,
        ),
        (&["sessions", "delete", KEY], "DELETE", SESSION_PATH, "{}"),
        (
            &["sessions", "edit", KEY, "--key", "renamed"],
            "PATCH",
            SESSION_PATH,
            SESSION,
        ),
        (
            &["sessions", "recordings", "add", KEY, "rec"],
            "PATCH",
            SESSION_PATH,
            "{}",
        ),
        (
            &["sessions", "recordings", "remove", KEY, "rec"],
            "PATCH",
            SESSION_PATH,
            "{}",
        ),
        (
            &["devices", "edit", KEY, "--name", "renamed"],
            "PATCH",
            "/v1/devices/drive%231%3F%2F%5C%25%20snow%E2%98%83",
            r#"{"id":"device","name":"renamed"}"#,
        ),
        (
            &["devices", "get", KEY],
            "GET",
            "/v1/devices/drive%231%3F%2F%5C%25%20snow%E2%98%83",
            r#"{"id":"device","name":"renamed","createdAt":"","updatedAt":"","projectId":""}"#,
        ),
        (
            &["devices", "delete", KEY],
            "DELETE",
            "/v1/devices/drive%231%3F%2F%5C%25%20snow%E2%98%83",
            r#"{"id":"device"}"#,
        ),
    ];
    assert_each_request_reaches(cases);
}

#[test]
#[ignore = "requires loopback sockets"]
fn other_identifier_paths_are_escaped() {
    const KEY: &str = "drive#1?/\\% snow☃";
    let cases: &[(&[&str], &str, &str, &str)] = &[
        (
            &["extensions", "get", KEY],
            "GET",
            "/v1/extensions/drive%231%3F%2F%5C%25%20snow%E2%98%83",
            r#"{"id":"ext","name":"n","publisher":"p","displayName":"d","description":null,"activeVersion":null,"sha256Sum":null,"foxe":"https://example.invalid/ext.foxe"}"#,
        ),
        (
            &["extensions", "unpublish", KEY],
            "DELETE",
            "/v1/extensions/drive%231%3F%2F%5C%25%20snow%E2%98%83",
            "{}",
        ),
        (
            &["event-types", "get", KEY, "--format", "json"],
            "GET",
            "/v1/event-types/drive%231%3F%2F%5C%25%20snow%E2%98%83",
            r#"{"id":"evtt","name":"Stop","createdAt":"","updatedAt":""}"#,
        ),
        (
            &["event-types", "edit", KEY, "--name", "renamed"],
            "PATCH",
            "/v1/event-types/drive%231%3F%2F%5C%25%20snow%E2%98%83",
            r#"{"id":"evtt"}"#,
        ),
        (
            &["event-types", "delete", KEY],
            "DELETE",
            "/v1/event-types/drive%231%3F%2F%5C%25%20snow%E2%98%83",
            r#"{"id":"evtt"}"#,
        ),
        (
            &["attachments", "download", KEY],
            "GET",
            "/v1/recording-attachments/drive%231%3F%2F%5C%25%20snow%E2%98%83/download",
            "attachment",
        ),
        (
            &["datasets", "episodes", "list", KEY],
            "GET",
            "/v1/datasets/drive%231%3F%2F%5C%25%20snow%E2%98%83/episodes",
            r#"{"episodes":[]}"#,
        ),
    ];
    assert_each_request_reaches(cases);
}

#[test]
#[ignore = "requires loopback sockets"]
fn attachment_identifier_paths_are_escaped() {
    const KEY: &str = "drive#1?/\\% snow☃";
    let cases: &[(&[&str], &str, &str, &str)] = &[(
        &["attachments", "get", KEY],
        "GET",
        "/v1/recording-attachments/drive%231%3F%2F%5C%25%20snow%E2%98%83",
        r#"{"id":"att","recordingId":"","siteId":"","name":"","mediaType":"","logTime":"","createTime":"","crc":0,"size":0,"fingerprint":""}"#,
    )];
    assert_each_request_reaches(cases);
}

#[test]
#[ignore = "requires loopback sockets"]
fn recording_identifier_paths_are_escaped() {
    const KEY: &str = "drive#1?/\\% snow☃";
    let cases: &[(&[&str], &str, &str, &str)] = &[
        (
            &["recordings", "get", KEY],
            "GET",
            "/v1/recordings/drive%231%3F%2F%5C%25%20snow%E2%98%83",
            r#"{"id":"recording","projectId":"","path":"","size":0,"start":"","end":"","createdAt":"","importStatus":"none"}"#,
        ),
        (
            &["recordings", "delete", KEY],
            "DELETE",
            "/v1/recordings/drive%231%3F%2F%5C%25%20snow%E2%98%83",
            "{}",
        ),
        (
            &["recordings", "transfer", KEY],
            "POST",
            "/v1/recordings/drive%231%3F%2F%5C%25%20snow%E2%98%83/import",
            r#"{"id":"recording","importStatus":"pending"}"#,
        ),
    ];
    assert_each_request_reaches(cases);
}

#[test]
#[ignore = "requires loopback sockets"]
fn site_token_identifier_paths_are_escaped() {
    const KEY: &str = "drive#1?/\\% snow☃";
    let cases: &[(&[&str], &str, &str, &str)] = &[(
        &["site-tokens", "delete", KEY],
        "DELETE",
        "/v1/site-tokens/drive%231%3F%2F%5C%25%20snow%E2%98%83",
        "{}",
    )];
    assert_each_request_reaches(cases);
}

#[test]
#[ignore = "requires loopback sockets"]
fn event_identifier_paths_are_escaped() {
    const KEY: &str = "drive#1?/\\% snow☃";
    const EVENT_PATH: &str = "/v1/events/drive%231%3F%2F%5C%25%20snow%E2%98%83";
    let cases: &[(&[&str], &str, &str, &str)] = &[
        (&["events", "get", KEY], "GET", EVENT_PATH, EVENT),
        (
            &["events", "edit", KEY, "--start", "2024-01-02T03:04:05Z"],
            "PATCH",
            EVENT_PATH,
            EVENT,
        ),
        (&["events", "delete", KEY], "DELETE", EVENT_PATH, "{}"),
    ];
    assert_each_request_reaches(cases);
}

#[test]
#[ignore = "requires loopback sockets"]
fn dataset_and_episode_identifier_paths_are_escaped() {
    const KEY: &str = "drive#1?/\\% snow☃";
    const DATASET_PATH: &str = "/v1/datasets/drive%231%3F%2F%5C%25%20snow%E2%98%83";
    const EPISODE_PATH: &str = "/v1/episodes/drive%231%3F%2F%5C%25%20snow%E2%98%83";
    let cases: &[RequestCase] = &[
        (
            &["datasets", "get", KEY],
            "GET",
            DATASET_PATH,
            r#"{"id":"ds","projectId":"","name":"","createdAt":"","updatedAt":""}"#,
        ),
        (
            &["datasets", "edit", KEY, "--name", "renamed"],
            "PATCH",
            DATASET_PATH,
            "{}",
        ),
        (&["datasets", "delete", KEY], "DELETE", DATASET_PATH, "{}"),
        (
            &["datasets", "commit", KEY],
            "POST",
            "/v1/datasets/drive%231%3F%2F%5C%25%20snow%E2%98%83/commit",
            r#"{"committed":{"versionNumber":1}}"#,
        ),
        (
            &["datasets", "discard", KEY],
            "POST",
            "/v1/datasets/drive%231%3F%2F%5C%25%20snow%E2%98%83/discard",
            "{}",
        ),
        (
            &["datasets", "episodes", "add", KEY, "ep"],
            "PATCH",
            "/v1/datasets/drive%231%3F%2F%5C%25%20snow%E2%98%83/episodes",
            "{}",
        ),
        (
            &["datasets", "episodes", "remove", KEY, "ep"],
            "PATCH",
            "/v1/datasets/drive%231%3F%2F%5C%25%20snow%E2%98%83/episodes",
            "{}",
        ),
        (
            &["datasets", "episodes", "list", KEY, "--version", "2"],
            "GET",
            "/v1/datasets/drive%231%3F%2F%5C%25%20snow%E2%98%83/versions/2/episodes",
            r#"{"episodes":[]}"#,
        ),
        (
            &["datasets", "versions", "list", KEY],
            "GET",
            "/v1/datasets/drive%231%3F%2F%5C%25%20snow%E2%98%83/versions",
            r#"{"versions":[]}"#,
        ),
        (
            &["datasets", "versions", "get", KEY, "2"],
            "GET",
            "/v1/datasets/drive%231%3F%2F%5C%25%20snow%E2%98%83/versions/2",
            r#"{"versionNumber":2}"#,
        ),
        (
            &[
                "datasets",
                "versions",
                "edit",
                KEY,
                "2",
                "--description",
                "Night",
            ],
            "PATCH",
            "/v1/datasets/drive%231%3F%2F%5C%25%20snow%E2%98%83/versions/2",
            r#"{"versionNumber":2}"#,
        ),
        (
            &["datasets", "versions", "compare", KEY, "1", "2"],
            "GET",
            "/v1/datasets/drive%231%3F%2F%5C%25%20snow%E2%98%83/versions/2/compare",
            r#"{"changes":[],"addedCount":0,"removedCount":0,"changedCount":0,"nextCursor":null}"#,
        ),
        (
            &["datasets", "versions", "restore", KEY, "1"],
            "POST",
            "/v1/datasets/drive%231%3F%2F%5C%25%20snow%E2%98%83/versions/1/restore",
            "{}",
        ),
        (
            &["datasets", "versions", "clone", KEY, "1", "--name", "Copy"],
            "POST",
            "/v1/datasets/drive%231%3F%2F%5C%25%20snow%E2%98%83/versions/1/clone",
            r#"{"id":"ds_copy"}"#,
        ),
        (
            &["episodes", "get", KEY],
            "GET",
            EPISODE_PATH,
            r#"{"id":"ep","version":1,"latestVersion":1,"projectId":"","startTime":"","endTime":"","createdAt":""}"#,
        ),
        (&["episodes", "delete", KEY], "DELETE", EPISODE_PATH, "{}"),
    ];
    assert_each_request_reaches(cases);
}

#[test]
fn assigning_session_keys_rejects_surrounding_whitespace() {
    let workspace = Workspace::new();
    for command in [
        &["sessions", "add", "--device-id", "dev_one"][..],
        &["sessions", "edit", "old-key"],
    ] {
        for key in [" batch", "batch ", "batch\r", "\tbatch", "batch\u{a0}"] {
            let output = Process::spawn(
                workspace
                    .command("http://127.0.0.1:1")
                    .args(command)
                    .args(["--key", key]),
            )
            .finish();
            assert!(!output.status.success(), "{command:?}: {key:?}");
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(error.contains("for '--key <KEY>'"), "{error}");
            assert!(
                error.contains("cannot start or end with whitespace"),
                "{error}"
            );
        }
    }
}

#[test]
fn empty_export_topics_fail_before_requesting_or_replacing_output() {
    let workspace = Workspace::new();
    let destination = workspace.0.join("existing.mcap");
    fs::write(&destination, b"existing export").unwrap();
    for topics in ["", ",", ",,"] {
        let output = Process::spawn(workspace.command("http://127.0.0.1:1").args([
            "export",
            "--recording-id",
            "rec_one",
            "--topics",
            topics,
            "--output-file",
            "existing.mcap",
        ]))
        .finish();
        assert!(!output.status.success(), "{topics:?}");
        assert_eq!(String::from_utf8_lossy(&output.stderr),
            "Failed to build request: --topics must name at least one topic; omit --topics to export all topics\n");
        assert_eq!(fs::read(&destination).unwrap(), b"existing export");
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn session_list_sends_filters_and_renders_recording_ranges() {
    const SESSIONS: &str = r#"[{"id":"ses_one","key":"drive-41","projectId":"prj_one","device":{"id":"dev_one","name":"robot"},"createdAt":"2024-01-02T03:04:05Z","updatedAt":"2024-01-02T03:04:06Z","recordings":[],"recordingCount":2,"recordingStart":"2024-01-02T00:00:00Z","recordingEnd":"2024-01-02T01:00:00Z","properties":{"vehicle":"car"}},{"id":"ses_two","projectId":"prj_one","device":{"id":"dev_one","name":"robot"},"createdAt":"2024-01-03T03:04:05Z","updatedAt":"2024-01-03T03:04:06Z","recordings":[]}]"#;
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("GET", "/v1/sessions", SESSIONS)]);
    let output = run(
        &workspace,
        &server,
        &[
            "sessions",
            "list",
            "--created-after",
            "2024-01-01",
            "--created-before",
            "2024-01-04T00:00:00.123Z",
            "--key-matches",
            "drive",
            "--query",
            "vehicle:car",
            "--start",
            "2024-01-02T00:00:00Z",
            "--end",
            "2024-01-03T00:00:00Z",
            "--sort-by",
            "updatedAt",
            "--sort-order",
            "asc",
            "--format",
            "csv",
        ],
    );
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[
            ("createdAfter", "2024-01-01T00:00:00Z"),
            ("createdBefore", "2024-01-04T00:00:00.123Z"),
            ("end", "2024-01-03T00:00:00Z"),
            ("keyMatches", "drive"),
            ("limit", "50"),
            ("query", "vehicle:car"),
            ("sortBy", "updatedAt"),
            ("sortOrder", "asc"),
            ("start", "2024-01-02T00:00:00Z"),
        ])
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "ID,Key,Project ID,Device,Created At,Updated At,Recordings,Recording Start,Recording End,Custom Properties\n\
         ses_one,drive-41,prj_one,robot (dev_one),2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,2,2024-01-02T00:00:00Z,2024-01-02T01:00:00Z,\"{\"\"vehicle\"\":\"\"car\"\"}\"\n\
         ses_two,,prj_one,robot (dev_one),2024-01-03T03:04:05Z,2024-01-03T03:04:06Z,,,,\n"
    );

    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/sessions",
        r#"[{"id":"ses_sim","projectId":"prj_one","device":null,"createdAt":"2024-01-04T03:04:05Z","updatedAt":"2024-01-04T03:04:06Z","recordings":[]}]"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "sessions",
            "list",
            "--without-device",
            "--has-recordings=false",
            "--format",
            "csv",
        ],
    );
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[
            ("deviceId", ""),
            ("hasRecordings", "false"),
            ("limit", "50")
        ])
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "ID,Key,Project ID,Device,Created At,Updated At,Recordings,Recording Start,Recording End,Custom Properties\n\
         ses_sim,,prj_one,-,2024-01-04T03:04:05Z,2024-01-04T03:04:06Z,,,,\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn session_add_sends_key_and_optional_manifest() {
    let workspace = Workspace::new();
    std::fs::write(workspace.0.join("manifest.json"), SESSION_MANIFEST_INPUT).unwrap();
    let server = Server::new(vec![Reply::json(
        "POST",
        "/v1/sessions",
        r#"{"id":"ses_one","key":"drive-41"}"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "sessions",
            "add",
            "--device-id",
            "dev_one",
            "--key",
            "drive-41",
            "--manifest",
            "manifest.json",
        ],
    );
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Session created: ses_one\nSession key: drive-41\n"
    );
    let requests = server.finish();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        json_body(&requests[0]),
        serde_json::json!({
            "deviceId": "dev_one",
            "key": "drive-41",
            "manifest": serde_json::from_str::<serde_json::Value>(SESSION_MANIFEST_INPUT).unwrap(),
        })
    );

    let server = Server::new(vec![
        Reply::json("GET", "/v1/custom-properties", SESSION_PROPERTIES),
        Reply::json("POST", "/v1/sessions", r#"{"id":"ses_two"}"#),
    ]);
    let output = run(
        &workspace,
        &server,
        &[
            "sessions",
            "add",
            "--recording-id",
            "rec_one",
            "--recording-id",
            "rec_two",
            "-p",
            "laps:3",
        ],
    );
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Session created: ses_two\n"
    );
    let requests = server.finish();
    assert_eq!(
        query_pairs(&requests[0]),
        expected_pairs(&[("resourceType", "session")])
    );
    assert_eq!(
        json_body(&requests[1]),
        serde_json::json!({"recordingIds": ["rec_one", "rec_two"], "properties": {"laps": 3}})
    );
}

const SESSION_PROPERTIES: &str = r#"[{"id":"cp_laps","key":"laps","label":"Laps","resourceType":"session","valueType":"number","hasAssociatedData":false}]"#;
const SESSION_MANIFEST_INPUT: &str =
    r#"{"items":[{"filename":"drive.mcap"},{"recordingKey":"front-camera"}]}"#;

#[test]
#[ignore = "requires loopback sockets"]
fn session_manifest_commands_use_the_revision_precondition() {
    const PATH: &str = "/v1/sessions/drive%2F41/manifest";
    const REVISION: &str = "b587a570-d9a5-40c2-87da-edba28b3005f";
    let workspace = Workspace::new();
    std::fs::write(workspace.0.join("manifest.json"), SESSION_MANIFEST_INPUT).unwrap();
    let manifest = serde_json::json!({
        "revision": REVISION,
        "items": [
            {"filename": "drive.mcap", "status": "awaiting"},
            {"recordingKey": "front-camera", "status": "complete", "recordingId": "rec_one"},
        ]
    });
    let response = manifest.to_string();
    let server = Server::new(vec![
        Reply::json("GET", PATH, &response),
        Reply::json("PUT", PATH, &response),
        Reply::json("PUT", PATH, &response),
        Reply {
            status: 409,
            ..Reply::json("DELETE", PATH, r#"{"error":"Manifest revision mismatch"}"#)
        },
        Reply {
            status: 204,
            ..Reply::json("DELETE", PATH, "")
        },
    ]);
    let run = |args: &[&str]| {
        Process::spawn(
            workspace
                .command(&server.url)
                .env("FOXGLOVE_DEFAULT_PROJECT_ID", "default-project")
                .args(["sessions", "manifest"])
                .args(args),
        )
        .finish()
    };
    for args in [
        &["get", "drive/41"][..],
        &["set", "drive/41", "manifest.json", "--if-missing"],
        &[
            "set",
            "drive/41",
            "manifest.json",
            "--previous-revision",
            REVISION,
            "--project-id",
            "explicit-project",
        ],
    ] {
        let output = run(args);
        assert_success(&output);
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(json, manifest);
    }

    let output = run(&[
        "delete",
        "drive/41",
        "--previous-revision",
        "11111111-1111-4111-8111-111111111111",
    ]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Manifest revision mismatch"), "{stderr}");
    assert!(
        stderr.contains("foxglove sessions manifest get"),
        "{stderr}"
    );

    let output = run(&["delete", "drive/41", "--previous-revision", REVISION]);
    assert_success(&output);
    assert!(output.stdout.is_empty());

    let requests = server.finish();
    assert_eq!(
        query_pairs(&requests[0]),
        expected_pairs(&[("projectId", "default-project")])
    );
    let mut expected: serde_json::Value = serde_json::from_str(SESSION_MANIFEST_INPUT).unwrap();
    expected["previousRevision"] = serde_json::Value::Null;
    assert_eq!(json_body(&requests[1]), expected);
    expected["previousRevision"] = serde_json::json!(REVISION);
    assert_eq!(json_body(&requests[2]), expected);
    assert_eq!(
        query_pairs(&requests[2]),
        expected_pairs(&[("projectId", "explicit-project")])
    );
    assert_eq!(
        query_pairs(&requests[4]),
        expected_pairs(&[
            ("projectId", "default-project"),
            ("previousRevision", REVISION),
        ])
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn saved_session_manifest_sets_selectors_at_the_saved_revision() {
    const PATH: &str = "/v1/sessions/ses_one/manifest";
    const REVISION: &str = "b587a570-d9a5-40c2-87da-edba28b3005f";
    let workspace = Workspace::new();
    let snapshot = serde_json::json!({
        "revision": REVISION,
        "updatedAt": "2024-01-02T03:04:05Z",
        "items": [
            {"filename": "drive.mcap", "status": "awaiting"},
            {"recordingKey": "front\u{0085}camera", "status": "complete", "recordingId": "rec_one"},
        ],
    });
    let server = Server::new(vec![
        Reply::json("GET", PATH, &snapshot.to_string()),
        Reply::json("PUT", PATH, &snapshot.to_string()),
    ]);
    let output = run(
        &workspace,
        &server,
        &["sessions", "manifest", "get", "ses_one"],
    );
    assert_success(&output);
    assert!(std::str::from_utf8(&output.stdout)
        .unwrap()
        .contains(r"front\u0085camera"));
    let mut saved: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    saved["items"][0]["filename"] = serde_json::json!("edited.mcap");
    fs::write(workspace.0.join("saved.json"), saved.to_string()).unwrap();
    fs::write(workspace.0.join("manifest.json"), SESSION_MANIFEST_INPUT).unwrap();

    for (file, flags, message) in [
        ("saved.json", &["--if-missing"][..], "cannot be combined"),
        (
            "saved.json",
            &["--previous-revision", REVISION],
            "cannot be combined",
        ),
        (
            "manifest.json",
            &[],
            "when the manifest file has no revision",
        ),
    ] {
        let mut args = vec!["sessions", "manifest", "set", "ses_one", file];
        args.extend_from_slice(flags);
        let output = run(&workspace, &server, &args);
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(message), "{stderr}");
    }

    let output = run(
        &workspace,
        &server,
        &["sessions", "manifest", "set", "ses_one", "saved.json"],
    );
    assert_success(&output);
    let requests = server.finish();
    assert_eq!(
        json_body(&requests[1]),
        serde_json::json!({
            "previousRevision": REVISION,
            "items": [{"filename": "edited.mcap"}, {"recordingKey": "front\u{0085}camera"}],
        }),
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn session_edit_sends_only_requested_changes() {
    let workspace = Workspace::new();
    for (flags, expected_body, expected_stderr) in [
        (
            vec!["--key", "new-key"],
            serde_json::json!({"key": "new-key"}),
            "Session updated: ses_one\nSession key: new-key\n",
        ),
        (
            vec!["--key", "new key"],
            serde_json::json!({"key": "new key"}),
            "Session updated: ses_one\nSession key: new key\n",
        ),
        (
            vec!["--remove-key"],
            serde_json::json!({"key": null}),
            "Session updated: ses_one\nSession key removed\n",
        ),
    ] {
        let server = Server::new(vec![Reply::json(
            "PATCH",
            "/v1/sessions/old-key",
            r#"{"id":"ses_one","createdAt":"","updatedAt":""}"#,
        )]);
        let output = Process::spawn(
            workspace
                .command(&server.url)
                .env("FOXGLOVE_DEFAULT_PROJECT_ID", "default-project")
                .args(["sessions", "edit", "old-key"])
                .args(&flags),
        )
        .finish();
        assert_success(&output);
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            expected_stderr,
            "{flags:?}"
        );
        let requests = server.finish();
        assert_eq!(requests.len(), 1);
        assert_eq!(query_pairs(&requests[0])["projectId"], "default-project");
        assert_eq!(json_body(&requests[0]), expected_body, "{flags:?}");
    }

    let server = Server::new(vec![
        Reply::json("GET", "/v1/custom-properties", SESSION_PROPERTIES),
        Reply::json(
            "PATCH",
            "/v1/sessions/old-key",
            r#"{"id":"ses_one","createdAt":"","updatedAt":""}"#,
        ),
    ]);
    let output = run(
        &workspace,
        &server,
        &[
            "sessions",
            "edit",
            "old-key",
            "--key",
            "new-key",
            "-p",
            "laps:4",
            "--remove-property",
            "driver",
            "--add-recording-id",
            "rec_one",
            "--add-recording-id",
            "rec_two",
            "--remove-recording-id",
            "rec_three",
        ],
    );
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Session updated: ses_one\nSession key: new-key\n"
    );
    let requests = server.finish();
    assert_eq!(
        query_pairs(&requests[0]),
        expected_pairs(&[("resourceType", "session")])
    );
    assert_eq!(
        json_body(&requests[1]),
        serde_json::json!({
            "key": "new-key",
            "properties": {"laps": 4, "driver": null},
            "addRecordingIds": ["rec_one", "rec_two"],
            "removeRecordingIds": ["rec_three"]
        })
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn session_key_edit_reports_api_errors() {
    let workspace = Workspace::new();
    for (status, body, expected) in [
        (
            400,
            r#"{"error":"A session with this key already exists in this project"}"#,
            "Failed to edit session: A session with this key already exists in this project\n",
        ),
        (
            403,
            r#"{"error":"This operation requires the `sessions.update` capability.","code":"MissingApiKeyCapability"}"#,
            "Failed to edit session: This operation requires the `sessions.update` capability.\n",
        ),
        (
            404,
            r#"{"error":"Not Found"}"#,
            "Session not found: session-id\n",
        ),
    ] {
        let server = Server::new(vec![Reply {
            status,
            ..Reply::json("PATCH", "/v1/sessions/session-id", body)
        }]);
        let output = run(
            &workspace,
            &server,
            &["sessions", "edit", "session-id", "--key", "taken"],
        );
        assert_eq!(server.finish().len(), 1);
        assert!(!output.status.success(), "{status}");
        assert_eq!(String::from_utf8_lossy(&output.stderr), expected);
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn session_commands_report_the_api_reason_when_forbidden() {
    let workspace = Workspace::new();
    for (args, method, path, capability, failure) in [
        (
            vec!["sessions", "get", "ses_one"],
            "GET",
            "/v1/sessions/ses_one",
            "sessions.list",
            "Failed to get session",
        ),
        (
            vec!["sessions", "recordings", "list", "ses_one"],
            "GET",
            "/v1/sessions/ses_one",
            "sessions.list",
            "Failed to list session recordings",
        ),
        (
            vec!["sessions", "add", "--device-id", "dev_one"],
            "POST",
            "/v1/sessions",
            "sessions.create",
            "Failed to create session",
        ),
        (
            vec!["sessions", "delete", "ses_one"],
            "DELETE",
            "/v1/sessions/ses_one",
            "sessions.delete",
            "Failed to delete session",
        ),
        (
            vec!["sessions", "recordings", "add", "ses_one", "rec_one"],
            "PATCH",
            "/v1/sessions/ses_one",
            "sessions.update",
            "Failed to add recording to session",
        ),
        (
            vec!["sessions", "recordings", "remove", "ses_one", "rec_one"],
            "PATCH",
            "/v1/sessions/ses_one",
            "sessions.update",
            "Failed to remove recording from session",
        ),
    ] {
        let reason = format!("This operation requires the `{capability}` capability.");
        let body = serde_json::json!({"error": reason, "code": "MissingApiKeyCapability"});
        let server = Server::new(vec![Reply {
            status: 403,
            ..Reply::json(method, path, &body.to_string())
        }]);
        let output = run(&workspace, &server, &args);
        assert_eq!(server.finish().len(), 1, "{args:?}");
        assert!(!output.status.success(), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            format!("{failure}: {reason}\n"),
            "{args:?}"
        );
    }
}

#[test]
fn session_edit_requires_a_change_and_one_key_change() {
    let workspace = Workspace::new();
    for (flags, expected) in [
        (
            vec![],
            "error: the following required arguments were not provided:\n  <--key <KEY>|--remove-key|--property <PROPERTY>|--remove-property <REMOVE_PROPERTY>|--add-recording-id <ID>|--remove-recording-id <ID>>\n",
        ),
        (
            vec!["--key", ""],
            "error: invalid value '' for '--key <KEY>': cannot be empty\n",
        ),
        (
            vec!["--key", " "],
            "error: invalid value ' ' for '--key <KEY>': cannot be empty\n",
        ),
        (
            vec!["--key", "new-key", "--remove-key"],
            "error: the argument '--key <KEY>' cannot be used with '--remove-key'\n",
        ),
    ] {
        let output = Process::spawn(
            workspace
                .command("http://127.0.0.1:1")
                .args(["sessions", "edit", "session-id"])
                .args(&flags),
        )
        .finish();
        assert!(!output.status.success(), "{flags:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.starts_with(expected), "{flags:?}: {stderr}");
    }
}

#[test]
fn session_key_edit_reports_debug_project_scope() {
    let workspace = Workspace::new();
    let output = Process::spawn(
        workspace
            .command("http://127.0.0.1:1")
            .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_default")
            .args(["--debug", "sessions", "edit", "..", "--key", "new-key"]),
    )
    .finish();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.starts_with(
            "[DEBUG] Project scope: prj_default (source: FOXGLOVE_DEFAULT_PROJECT_ID)\n"
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains("IDs, keys and names must not be"),
        "{stderr}"
    );
}

#[test]
fn ambiguous_session_keys_are_rejected_before_sending_a_request() {
    let workspace = Workspace::new();
    for (key, error) in [
        ("", "cannot be empty"),
        (".", "IDs, keys and names must not be"),
        ("..", "IDs, keys and names must not be"),
    ] {
        let output = Process::spawn(
            workspace
                .command("http://127.0.0.1:1")
                .args(["sessions", "delete", key]),
        )
        .finish();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(error));
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn empty_environment_overrides_use_saved_configuration() {
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json("GET", "/v1/recordings", "[]"),
        Reply::json("GET", "/v1/recordings", "[]"),
        Reply::json("GET", "/v1/recordings", "[]"),
    ]);
    fs::write(
        workspace.0.join(".foxgloverc"),
        format!(
            "base_url: {}\nbearer_token: saved-token\ndefault_project_id: saved-project\n",
            server.url,
        ),
    )
    .unwrap();
    for project in ["", " ", "\r\n\t"] {
        let output = Process::spawn(
            workspace
                .command("")
                .env("FOXGLOVE_BEARER_TOKEN", "")
                .env("FOXGLOVE_DEFAULT_PROJECT_ID", project)
                .args(["--debug", "recordings", "list", "--format", "json"]),
        )
        .finish();
        assert_success(&output);
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("Project scope: saved-project (source: default_project_id)"),
            "{project:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let requests = server.finish();
    assert_eq!(requests.len(), 3);
    for request in requests {
        assert_eq!(query_pairs(&request)["projectId"], "saved-project");
        assert!(request.contains("authorization: Bearer saved-token\r\n"));
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn unprefixed_environment_does_not_override_saved_auth() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("GET", "/v1/recordings", "[]")]);
    fs::write(
        workspace.0.join(".foxgloverc"),
        format!("base_url: {}\nbearer_token: saved-token\n", server.url),
    )
    .unwrap();
    let output = Process::spawn(
        workspace
            .command("")
            .env("FOXGLOVE_BEARER_TOKEN", "")
            .env("BASE_URL", "http://127.0.0.1:1")
            .env("BEARER_TOKEN", "environment-token")
            .args(["recordings", "list", "--format", "json"]),
    )
    .finish();
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "warning: BASE_URL is ignored; set FOXGLOVE_BASE_URL instead\n\
         warning: BEARER_TOKEN is ignored; set FOXGLOVE_BEARER_TOKEN instead\n",
    );
    let requests = server.finish();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].contains("authorization: Bearer saved-token\r\n"));
}

#[test]
#[ignore = "requires loopback sockets"]
fn missing_home_uses_environment_credentials() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("GET", "/v1/recordings", "[]")]);
    let output = Process::spawn(
        workspace
            .command(&server.url)
            .env_remove("HOME")
            .env_remove("USERPROFILE")
            .args(["recordings", "list", "--format", "json"]),
    )
    .finish();
    assert_success(&output);
    let requests = server.finish();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].contains("authorization: Bearer fixture\r\n"));
}

#[test]
fn plain_http_base_url_is_refused_for_remote_hosts() {
    let workspace = Workspace::new();
    let output = Process::spawn(
        workspace
            .command("http://api.example.test")
            .args(["recordings", "list"]),
    )
    .finish();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "unsupported API base URL http://api.example.test; use https, or http for localhost \
         (change or unset FOXGLOVE_BASE_URL)\n",
    );

    fs::write(
        workspace.0.join(".foxgloverc"),
        "base_url: http://api.example.test\n",
    )
    .unwrap();
    let output = Process::spawn(workspace.command("").args(["recordings", "list"])).finish();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "unsupported API base URL http://api.example.test; use https, or http for localhost \
         (run `foxglove auth login --base-url https://...` or set FOXGLOVE_BASE_URL)\n",
    );
}

#[test]
fn configure_api_key_rejects_plain_http_before_prompting() {
    let workspace = Workspace::new();
    let output = Process::spawn(
        workspace
            .command("")
            .args([
                "auth",
                "configure-api-key",
                "--base-url",
                "http://api.example.test",
            ])
            .stdin(std::process::Stdio::null()),
    )
    .finish();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Configuration failed: unsupported API base URL http://api.example.test; use https, or http for localhost\n",
    );
    assert!(!workspace.0.join(".foxgloverc").exists());
}

#[test]
#[ignore = "requires loopback sockets"]
fn auth_info_reports_the_member_behind_session_tokens_and_personal_access_tokens() {
    const ME: &str = r#"{"email":"ada@example.com","emailVerified":true,"orgId":"org_1","orgSlug":"acme","admin":false}"#;
    const MEMBER_CREDENTIAL_REQUIRED: &str = r#"{"error":"This operation requires a member credential.","code":"MemberCredentialRequired"}"#;
    let forbidden = |body| Reply {
        status: 403,
        ..Reply::json("GET", "/v1/me", body)
    };
    let workspace = Workspace::new();
    for (token, reply, expected) in [
        (
            "fixture",
            Reply::json("GET", "/v1/me", ME),
            "Authenticated with session token\n",
        ),
        (
            "fox_sk_fixture",
            Reply::json("GET", "/v1/me", ME),
            "Authenticated with personal access token\n",
        ),
        (
            "fox_sk_fixture",
            forbidden(MEMBER_CREDENTIAL_REQUIRED),
            "Authenticated with API key\n",
        ),
    ] {
        let server = Server::new(vec![reply]);
        let output = Process::spawn(
            workspace
                .command(&server.url)
                .env("FOXGLOVE_BEARER_TOKEN", token)
                .args(["auth", "info"]),
        )
        .finish();
        assert_success(&output);
        assert_eq!(server.finish().len(), 1, "{token}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.starts_with(expected), "{token}: {stdout}");
        assert_eq!(
            stdout.contains("ada@example.com"),
            expected != "Authenticated with API key\n",
            "{stdout}"
        );
    }

    // A saved API key is recognized by its auth type, whatever its prefix.
    fs::write(
        workspace.0.join(".foxgloverc"),
        "auth_type: 2\nbearer_token: saved-key\n",
    )
    .unwrap();
    let server = Server::new(vec![forbidden(MEMBER_CREDENTIAL_REQUIRED)]);
    let output = Process::spawn(
        workspace
            .command(&server.url)
            .env_remove("FOXGLOVE_BEARER_TOKEN")
            .args(["auth", "info"]),
    )
    .finish();
    assert_success(&output);
    assert!(server.finish()[0].contains("Bearer saved-key"));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Authenticated with API key\n"
    );

    // Other refusals, and this code for a session token, are still failures.
    for (token, body) in [
        (
            "fox_sk_fixture",
            r#"{"error":"API key is disabled","code":"Disabled"}"#,
        ),
        ("fixture", MEMBER_CREDENTIAL_REQUIRED),
    ] {
        let server = Server::new(vec![forbidden(body)]);
        let output = Process::spawn(
            workspace
                .command(&server.url)
                .env("FOXGLOVE_BEARER_TOKEN", token)
                .args(["auth", "info"]),
        )
        .finish();
        server.finish();
        assert_eq!(output.status.code(), Some(1), "{token}");
        assert!(
            String::from_utf8_lossy(&output.stderr).starts_with("Info command failed: "),
            "{token}"
        );
    }
}

#[test]
fn missing_home_requires_explicit_config_for_writes() {
    let workspace = Workspace::new();
    for (args, prefix) in [
        (&["config", "set", "project-id", "prj_1"][..], ""),
        (
            &["auth", "login", "--base-url", "http://127.0.0.1:1"][..],
            "Login failed: ",
        ),
    ] {
        let output = Process::spawn(
            workspace
                .command("")
                .env_remove("HOME")
                .env_remove("USERPROFILE")
                .args(args),
        )
        .finish();
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            format!(
                "{prefix}cannot locate the config file because HOME (or USERPROFILE on Windows) \
                 is not set; pass --config\n"
            ),
        );
    }
    assert!(!workspace.0.join(".foxgloverc").exists());
}

fn query_pairs(request: &str) -> BTreeMap<String, String> {
    let target = request.split_whitespace().nth(1).unwrap();
    reqwest::Url::parse(&format!("http://localhost{target}"))
        .unwrap()
        .query_pairs()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

fn expected_pairs(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|&(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

#[test]
#[ignore = "requires loopback sockets"]
fn collection_list_requests_use_the_standard_limit_and_accept_an_override() {
    let workspace = Workspace::new();
    let cases: &[(&str, &str, &[&str])] = &[
        ("/v1/recording-attachments", "[]", &["attachments", "list"]),
        ("/v1/datasets", "[]", &["datasets", "list"]),
        (
            "/v1/datasets/ds_one/episodes",
            r#"{"episodes":[]}"#,
            &["datasets", "episodes", "list", "ds_one"],
        ),
        (
            "/v1/datasets/ds_one/versions",
            r#"{"versions":[]}"#,
            &["datasets", "versions", "list", "ds_one"],
        ),
        ("/v1/devices", "[]", &["devices", "list"]),
        ("/v1/episodes", r#"{"episodes":[]}"#, &["episodes", "list"]),
        ("/v1/events", "[]", &["events", "list"]),
        ("/v1/data/import-errors", "[]", &["import-errors", "list"]),
        ("/v1/org-members", "[]", &["org-members", "list"]),
        (
            "/v1/data/pending-imports",
            "[]",
            &["pending-imports", "list"],
        ),
        ("/v1/recordings", "[]", &["recordings", "list"]),
        ("/v1/sessions", "[]", &["sessions", "list"]),
        (
            "/v1/data/topics",
            "[]",
            &["topics", "list", "--device-id", "dev_one"],
        ),
    ];

    for (limit, expected) in [(None, "50"), (Some("7"), "7")] {
        for &(path, body, command) in cases {
            let server = Server::new(vec![Reply::json("GET", path, body)]);
            let mut args = command.to_vec();
            if let Some(limit) = limit {
                args.extend(["--limit", limit]);
            }
            let output = Process::spawn(workspace.command(&server.url).args(args)).finish();
            assert_success(&output);
            assert_eq!(
                query_pairs(&server.finish()[0])
                    .get("limit")
                    .map(String::as_str),
                Some(expected),
                "{command:?}"
            );
        }
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn org_member_filters_are_sent_and_members_are_listed() {
    const MEMBERS: &str = r#"[{"id":"om_one","createdAt":"2024-01-02T03:04:05.000Z","displayName":"Ada","email":"ada@example.com","orgId":"org_one","role":"admin","updatedAt":"2024-01-03T03:04:05.000Z","status":"active","projectIds":["prj_one","prj_two"]},{"id":"om_two","createdAt":"2024-01-04T03:04:05.000Z","email":"new@example.com","orgId":"org_one","role":"user","updatedAt":"2024-01-04T03:04:05.000Z","status":"invited"}]"#;
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("GET", "/v1/org-members", MEMBERS)]);
    let output = Process::spawn(
        workspace
            .command(&server.url)
            .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_default")
            .args([
                "org-members",
                "list",
                "--search",
                "ada lovelace",
                "--role",
                "admin",
                "--status",
                "pending-approval",
                "--sort-by",
                "lastSeenAt",
                "--sort-order",
                "desc",
                "--limit",
                "2",
                "--offset",
                "4",
                "--format",
                "csv",
            ]),
    )
    .finish();
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[
            ("limit", "2"),
            ("offset", "4"),
            ("role", "admin"),
            ("search", "ada lovelace"),
            ("sortBy", "lastSeenAt"),
            ("sortOrder", "desc"),
            ("status", "pending-approval"),
        ])
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "ID,Email,Display Name,Role,Status,Project IDs,Last Seen At,Created At,Updated At\n\
         om_one,ada@example.com,Ada,admin,active,\"prj_one,prj_two\",,2024-01-02T03:04:05.000Z,2024-01-03T03:04:05.000Z\n\
         om_two,new@example.com,,user,invited,,,2024-01-04T03:04:05.000Z,2024-01-04T03:04:05.000Z\n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("Showing the first 2 results"));

    let server = Server::new(vec![Reply::json("GET", "/v1/org-members", MEMBERS)]);
    let output = Process::spawn(
        workspace
            .command(&server.url)
            .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_default")
            .args([
                "org-members",
                "list",
                "--project-id",
                "prj_one",
                "--format",
                "json",
            ]),
    )
    .finish();
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[("limit", "50"), ("projectId", "prj_one")])
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        json["data"][0]["projectIds"],
        serde_json::json!(["prj_one", "prj_two"])
    );
    assert!(json["data"][1].get("projectIds").is_none());
}

#[test]
#[ignore = "requires loopback sockets"]
fn gets_are_retried_after_429_and_5xx_responses() {
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply {
            status: 503,
            ..Reply::json("GET", "/v1/devices", "")
        },
        Reply {
            status: 429,
            ..Reply::json("GET", "/v1/devices", "").with_header("Retry-After", "0")
        },
        Reply::json("GET", "/v1/devices", "[]"),
    ]);
    assert_success(&run(&workspace, &server, &["devices", "list"]));
    assert_eq!(server.finish().len(), 3);

    let server = Server::new(
        (0..3)
            .map(|_| Reply {
                status: 503,
                ..Reply::json("GET", "/v1/devices", "")
            })
            .collect(),
    );
    let output = run(&workspace, &server, &["devices", "list"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unexpected status 503"), "{stderr}");
    assert_eq!(server.finish().len(), 3);

    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let started = std::time::Instant::now();
    let output = Process::spawn(workspace.command(&url).args(["devices", "list"])).finish();
    assert_eq!(output.status.code(), Some(1));
    // Waits 1 s and then 2 s between the three connection attempts.
    assert!(started.elapsed() >= std::time::Duration::from_secs(3));

    let server = Server::new(vec![Reply {
        status: 503,
        ..Reply::json("POST", "/v1/devices", "")
    }]);
    let output = run(&workspace, &server, &["devices", "add", "--name", "robot"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unexpected status 503"), "{stderr}");
    assert_eq!(server.finish().len(), 1);
}

#[test]
#[ignore = "requires loopback sockets"]
fn offset_list_requests_send_the_offset_only_when_given() {
    let workspace = Workspace::new();
    let cases: &[(&str, &[&str])] = &[
        ("/v1/recording-attachments", &["attachments", "list"]),
        ("/v1/devices", &["devices", "list"]),
        ("/v1/data/import-errors", &["import-errors", "list"]),
        ("/v1/data/pending-imports", &["pending-imports", "list"]),
        ("/v1/sessions", &["sessions", "list"]),
    ];

    for (offset, expected) in [(None, None), (Some("5"), Some("5"))] {
        for &(path, command) in cases {
            let server = Server::new(vec![Reply::json("GET", path, "[]")]);
            let mut args = command.to_vec();
            if let Some(offset) = offset {
                args.extend(["--offset", offset]);
            }
            let output = Process::spawn(workspace.command(&server.url).args(args)).finish();
            assert_success(&output);
            assert_eq!(
                query_pairs(&server.finish()[0])
                    .get("offset")
                    .map(String::as_str),
                expected,
                "{command:?}"
            );
        }
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn list_requests_send_device_filters_as_device_id_and_name() {
    let workspace = Workspace::new();
    let cases: &[(&str, &[&str])] = &[
        ("/v1/data/coverage", &["coverage", "list"]),
        ("/v1/data/pending-imports", &["pending-imports", "list"]),
        ("/v1/recordings", &["recordings", "list"]),
    ];
    for &(path, command) in cases {
        let server = Server::new(vec![Reply::json("GET", path, "[]")]);
        let mut args = command.to_vec();
        args.extend(["--device-id", "dev_one", "--device-name", "Robot A"]);
        let output = Process::spawn(workspace.command(&server.url).args(args)).finish();
        assert_success(&output);
        let query = query_pairs(&server.finish()[0]);
        assert_eq!(query.get("deviceId").map(String::as_str), Some("dev_one"));
        assert_eq!(query.get("deviceName").map(String::as_str), Some("Robot A"));
        assert!(!query.contains_key("device.id"), "{command:?}");
        assert!(!query.contains_key("device.name"), "{command:?}");
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn coverage_tolerance_is_sent_as_given_without_a_trailing_fraction() {
    let workspace = Workspace::new();
    for (tolerance, expected) in [
        ("14", "14"),
        ("0.5", "0.5"),
        ("1e1", "10"),
        ("0", "0"),
        ("-0", "0"),
    ] {
        let server = Server::new(vec![Reply::json("GET", "/v1/data/coverage", "[]")]);
        let output = run(
            &workspace,
            &server,
            &["coverage", "list", "--tolerance", tolerance],
        );
        assert_success(&output);
        assert_eq!(
            query_pairs(&server.finish()[0])
                .get("tolerance")
                .map(String::as_str),
            Some(expected),
            "--tolerance {tolerance}"
        );
    }
}

#[test]
fn coverage_tolerance_must_be_a_non_negative_number() {
    for tolerance in ["-1", "NaN", "inf", "ten"] {
        let output = Process::spawn(Workspace::new().command("http://127.0.0.1:1").args([
            "coverage",
            "list",
            "--tolerance",
            tolerance,
        ]))
        .finish();
        assert!(!output.status.success(), "--tolerance {tolerance}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("must be a non-negative number of seconds"),
            "--tolerance {tolerance}"
        );
    }
}

#[test]
fn list_limits_must_be_between_one_and_two_thousand() {
    for limit in ["0", "2001", "-1", "not-a-number"] {
        let output = Process::spawn(Workspace::new().command("http://127.0.0.1:1").args([
            "recordings",
            "list",
            "--limit",
            limit,
        ]))
        .finish();
        assert!(!output.status.success(), "--limit {limit}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("must be an integer between 1 and 2000"),
            "--limit {limit}"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn recordings_without_a_device_or_session_send_empty_filters() {
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json("GET", "/v1/recordings", "[]"),
        Reply::json("GET", "/v1/recordings", "[]"),
    ]);
    for args in [
        &[
            "--include-metadata",
            "--without-device",
            "--session-key",
            " key\r",
        ][..],
        &[
            "--without-session",
            "--topic",
            "/camera/image",
            "--metadata-query",
            "robot:alpha",
        ],
    ] {
        let output = Process::spawn(
            workspace
                .command(&server.url)
                .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_default\r")
                .args(["recordings", "list"])
                .args(args),
        )
        .finish();
        assert_success(&output);
    }
    let requests = server.finish();
    assert_eq!(
        query_pairs(&requests[0]),
        expected_pairs(&[
            ("includeMetadata", "true"),
            ("deviceId", ""),
            ("limit", "50"),
            ("projectId", "prj_default"),
            ("sessionKey", " key\r"),
        ])
    );
    assert_eq!(
        query_pairs(&requests[1]),
        expected_pairs(&[
            ("includeMetadata", "false"),
            ("limit", "50"),
            ("metadataQuery", "robot:alpha"),
            ("projectId", "prj_default"),
            ("sessionId", ""),
            ("topic", "/camera/image"),
        ])
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn an_empty_cursor_requests_the_first_page() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("GET", "/v1/datasets", "[]")]);
    let output = Process::spawn(workspace.command(&server.url).args([
        "datasets",
        "list",
        "--project-id",
        " prj_explicit\r",
        "--cursor",
        " ",
    ]))
    .finish();
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[("limit", "50"), ("projectId", "prj_explicit")])
    );
}

#[test]
fn blank_and_conflicting_filters_are_rejected() {
    let workspace = Workspace::new();
    for args in [
        &["episodes", "list", "--recording-id="][..],
        &["episodes", "list", "--exact-recording-ids", "rec_1,"],
        &["recordings", "list", "--device-id="],
        &["sessions", "list", "--device-id", " "],
        &["events", "list", "--sort-by", "", "--sort-order", "desc"],
        &[
            "events",
            "add",
            "--device-id",
            "dev_1",
            "--device-name",
            "robot",
            "--start",
            "2024-01-01T00:00:00Z",
            "--end",
            "2024-01-01T00:00:01Z",
        ],
        &["upload", "--key", "", "data.mcap"],
        &["upload", "--session-key", " \r", "data.mcap"],
        &["pending-imports", "list", "--key", ""],
        &["sessions", "add", "--device-id", " "],
        &["sessions", "add", "--recording-id", " "],
        &[
            "sessions",
            "manifest",
            "delete",
            "ses_one",
            "--previous-revision",
            " ",
        ],
        &[
            "sessions",
            "manifest",
            "set",
            "ses_one",
            "manifest.json",
            "--previous-revision",
            "revision",
            "--if-missing",
        ],
        &[
            "recordings",
            "list",
            "--without-device",
            "--device-id",
            "dev_1",
        ],
        &[
            "sessions",
            "list",
            "--without-device",
            "--device-id",
            "dev_1",
        ],
        &[
            "recordings",
            "list",
            "--without-session",
            "--session-key",
            "key",
        ],
        &["datasets", "list", "--name", " "],
    ] {
        let output = Process::spawn(workspace.command("http://127.0.0.1:1").args(args)).finish();
        assert!(!output.status.success(), "{args:?}");
        // Matches both "cannot be empty" and "cannot be used with".
        assert!(String::from_utf8_lossy(&output.stderr).contains("cannot be"));
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn dataset_list_filters_reach_the_api() {
    const DATASETS: &str = r#"[{"id":"ds_one","projectId":"prj_explicit","name":"Highway","description":"Merges","episodeCount":2,"createdAt":"2024-01-02T03:04:05Z","updatedAt":"2024-01-02T03:04:06Z"}]"#;
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("GET", "/v1/datasets", DATASETS)]);
    let output = Process::spawn(workspace.command(&server.url).args([
        "datasets",
        "list",
        "--project-id",
        "prj_explicit",
        "--name",
        "high",
        "--limit",
        "10",
        "--cursor",
        "next_page",
        "--sort-by",
        "name",
        "--sort-order",
        "desc",
        "--format",
        "csv",
    ]))
    .finish();
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "ID,Name,Project ID,Description,Episode Count,Created At,Updated At\n\
         ds_one,Highway,prj_explicit,Merges,2,2024-01-02T03:04:05Z,2024-01-02T03:04:06Z\n"
    );
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[
            ("limit", "10"),
            ("cursor", "next_page"),
            ("name", "high"),
            ("projectId", "prj_explicit"),
            ("sortBy", "name"),
            ("sortOrder", "desc"),
        ])
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn attachment_list_filters_reach_the_api() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("GET", "/v1/recording-attachments", "[]")]);
    let output = Process::spawn(workspace.command(&server.url).args([
        "attachments",
        "list",
        "--project-id",
        "prj_explicit",
        "--device-id",
        "dev_one",
        "--device-name",
        "robot one",
        "--site-id",
        "site_one",
        "--sort-by",
        "logTime",
        "--sort-order",
        "asc",
    ]))
    .finish();
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[
            ("deviceId", "dev_one"),
            ("deviceName", "robot one"),
            ("limit", "50"),
            ("projectId", "prj_explicit"),
            ("siteId", "site_one"),
            ("sortBy", "logTime"),
            ("sortOrder", "asc"),
        ])
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn getting_an_attachment_renders_one_record() {
    const ATTACHMENT: &str = r#"{"id":"att_one","recordingId":"rec_one","siteId":"site_one","name":"calibration.yaml","mediaType":"application/yaml","logTime":"2024-01-02T03:04:05Z","createTime":"2024-01-02T03:04:06Z","crc":1234,"size":56,"fingerprint":"abc"}"#;
    let workspace = Workspace::new();
    for (format, expected) in [
        (
            "json",
            "{\"id\":\"att_one\",\"recordingId\":\"rec_one\",\"siteId\":\"site_one\",\"name\":\"calibration.yaml\",\"mediaType\":\"application/yaml\",\"logTime\":\"2024-01-02T03:04:05Z\",\"createTime\":\"2024-01-02T03:04:06Z\",\"crc\":1234,\"size\":56,\"fingerprint\":\"abc\"}\n",
        ),
        (
            "csv",
            "ID,Recording ID,Site ID,Name,Media Type,Log Time,Create Time,CRC,Size,Fingerprint,Data Offset,Lake Path\n\
             att_one,rec_one,site_one,calibration.yaml,application/yaml,2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,1234,56,abc,,\n",
        ),
    ] {
        let server = Server::new(vec![Reply::json(
            "GET",
            "/v1/recording-attachments/att_one",
            ATTACHMENT,
        )]);
        let output = run(
            &workspace,
            &server,
            &["attachments", "get", "att_one", "--format", format],
        );
        assert_success(&output);
        server.finish();
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "{format}");
    }

    let server = Server::new(vec![Reply {
        status: 404,
        ..Reply::json(
            "GET",
            "/v1/recording-attachments/att_gone",
            r#"{"error":"Not Found"}"#,
        )
    }]);
    let output = run(&workspace, &server, &["attachments", "get", "att_gone"]);
    server.finish();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Attachment not found: att_gone\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn recordings_are_listed_with_their_session() {
    const RECORDINGS: &str = r#"[{"id":"rec_one","projectId":"prj_default","path":"one.mcap","size":128,"start":"2024-01-02T03:04:05Z","end":"2024-01-02T03:04:06Z","createdAt":"2024-01-02T03:04:07Z","importStatus":"complete","sessionId":"ses_one"},{"id":"rec_two","projectId":"prj_default","path":"two.mcap","size":64,"start":"2024-01-02T03:04:05Z","end":"2024-01-02T03:04:06Z","createdAt":"2024-01-02T03:04:07Z","importStatus":"none"}]"#;
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json("GET", "/v1/recordings", RECORDINGS),
        Reply::json("GET", "/v1/recordings", RECORDINGS),
    ]);
    let output = run(
        &workspace,
        &server,
        &["recordings", "list", "--format", "csv"],
    );
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Recording ID,Path,Size,Created At,Imported At,Start,End,Import Status,Site ID,Site Name,Edge Site ID,Edge Site Name,Device ID,Device Name,Metadata,Key,Session ID,Project ID\n\
         rec_one,one.mcap,128 B,2024-01-02T03:04:07Z,,2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,complete,,,,,,,null,,ses_one,prj_default\n\
         rec_two,two.mcap,64 B,2024-01-02T03:04:07Z,,2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,none,,,,,,,null,,,prj_default\n"
    );
    let output = run(
        &workspace,
        &server,
        &["recordings", "list", "--format", "json"],
    );
    assert_success(&output);
    let recordings: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let recordings = recordings["data"].as_array().unwrap();
    assert_eq!(recordings[0]["sessionId"], "ses_one");
    assert_eq!(recordings[1]["sessionId"], "");
    server.finish();
}

#[test]
#[ignore = "requires loopback sockets"]
fn episode_filters_reach_the_api_and_the_response_envelope_is_unwrapped() {
    // The response keeps a `metadata` object so the test shows it is accepted and left out of the output.
    const EPISODES: &str = r#"{"episodes":[{"id":"ep_one","version":1,"latestVersion":1,"projectId":"prj_explicit","startTime":"2024-01-02T03:04:05Z","endTime":"2024-01-02T03:04:06Z","metadata":{"run":7},"recordings":[{"id":"rec_one","path":"one.mcap","start":"2024-01-02T03:04:05Z","end":"2024-01-02T03:04:06Z","available":false}],"hasMissingRecordings":true,"createdAt":"2024-01-02T03:04:07Z"}]}"#;
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("GET", "/v1/episodes", EPISODES)]);
    let output = Process::spawn(workspace.command(&server.url).args([
        "episodes",
        "list",
        "--project-id",
        "prj_explicit",
        "--start",
        "2024-01-02",
        "--end",
        "2024-01-03",
        "--recording-id",
        "rec_one",
        "--include-recordings",
        "--include-creation-context",
        "--limit",
        "10",
        "--cursor",
        "next_page",
        "--sort-by",
        "startTime",
        "--sort-order",
        "desc",
        "--format",
        "csv",
    ]))
    .finish();
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "ID,Project ID,Start Time,End Time,Recordings,Created At,Version,Latest Version,Custom Properties,Missing Recordings\n\
         ep_one,prj_explicit,2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,rec_one,2024-01-02T03:04:07Z,1,1,,true\n"
    );
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[
            ("end", "2024-01-03T00:00:00Z"),
            ("include", "recordings,creationContext"),
            ("limit", "10"),
            ("cursor", "next_page"),
            ("projectId", "prj_explicit"),
            ("recordingId", "rec_one"),
            ("sortBy", "startTime"),
            ("sortOrder", "desc"),
            ("start", "2024-01-02T00:00:00Z"),
        ])
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn dataset_episode_membership_is_rendered_alongside_the_episode() {
    const EPISODES: &str = r#"{"episodes":[{"addedAt":"2024-01-02T03:04:08Z","addedInVersion":3,"hasMissingRecordings":false,"episode":{"id":"ep_one","version":1,"latestVersion":1,"projectId":"prj_default","startTime":"2024-01-02T03:04:05Z","endTime":"2024-01-02T03:04:06Z","metadata":{},"createdAt":"2024-01-02T03:04:07Z"}}]}"#;
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/datasets/ds_one/episodes",
        EPISODES,
    )]);
    let output = Process::spawn(workspace.command(&server.url).args([
        "datasets",
        "episodes",
        "list",
        "ds_one",
        "--sort-by",
        "addedAt",
        "--format",
        "csv",
    ]))
    .finish();
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Episode ID,Project ID,Start Time,End Time,Recordings,Added At,Added In Version,Created At,Version,Latest Version,Custom Properties,Missing Recordings\n\
         ep_one,prj_default,2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,,2024-01-02T03:04:08Z,3,2024-01-02T03:04:07Z,1,1,,false\n"
    );
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[("limit", "50"), ("sortBy", "addedAt"),])
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn a_full_page_reports_that_more_results_may_exist() {
    fn page(count: usize) -> String {
        let episodes = (0..count)
            .map(|index| {
                format!(
                    r#"{{"id":"ep_{index}","version":1,"latestVersion":1,"projectId":"prj_default","startTime":"2024-01-02T03:04:05Z","endTime":"2024-01-02T03:04:06Z","metadata":{{}},"createdAt":"2024-01-02T03:04:07Z"}}"#
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(r#"{{"episodes":[{episodes}]}}"#)
    }

    let workspace = Workspace::new();
    for (returned, requested, expected) in [
        (
            3,
            "3",
            "More results exist; rerun with --cursor next_page to fetch the next page.\n",
        ),
        (2, "3", ""),
    ] {
        let body = page(returned);
        let mut reply = Reply::json("GET", "/v1/episodes", &body);
        if returned == 3 {
            reply = reply.with_header("fg-pagination-next-cursor", "next_page");
        }
        let server = Server::new(vec![reply]);
        let output = Process::spawn(
            workspace
                .command(&server.url)
                .args(["episodes", "list", "--limit", requested]),
        )
        .finish();
        assert_success(&output);
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            expected,
            "{returned} of {requested}"
        );
        assert_eq!(
            query_pairs(&server.finish()[0])
                .get("limit")
                .map(String::as_str),
            Some(requested)
        );
    }
}

const DOWNLOAD_DATASET: &str = r#"{"id":"ds_one","projectId":"prj_default","name":"Highway merges","createdAt":"","updatedAt":""}"#;

fn dataset_episode(id: &str, missing_recordings: bool) -> String {
    format!(
        r#"{{"addedAt":"2024-01-02T03:04:08Z","addedInVersion":4,"hasMissingRecordings":{missing_recordings},"episode":{{"id":"{id}","version":1,"latestVersion":1,"projectId":"prj_default","startTime":"2024-01-02T03:04:05Z","endTime":"2024-01-02T03:04:06Z","metadata":{{}},"createdAt":"2024-01-02T03:04:07Z"}}}}"#
    )
}

fn dataset_replies(episodes: &[String]) -> Vec<Reply> {
    vec![
        Reply::json("GET", "/v1/datasets/ds_one", DOWNLOAD_DATASET),
        Reply::json(
            "GET",
            "/v1/datasets/ds_one/versions",
            r#"{"versions":[{"versionNumber":5},{"versionNumber":4,"committedAt":"2024-01-02T00:00:00Z"},{"versionNumber":3,"committedAt":"2024-01-01T00:00:00Z"}]}"#,
        ),
        Reply::json(
            "GET",
            "/v1/datasets/ds_one/versions/4/episodes",
            &format!(r#"{{"episodes":[{}]}}"#, episodes.join(",")),
        ),
    ]
}

fn download_dataset(workspace: &Workspace, server: &Server, args: &[&str]) -> Output {
    Process::spawn(
        workspace
            .command(&server.url)
            .args(["datasets", "download", "ds_one"])
            .args(args),
    )
    .finish()
}

/// Records an earlier download of one episode as missing recordings, so a rerun refreshes it.
fn mark_missing_recordings(workspace: &Workspace, index: usize) {
    let mut manifest = download_manifest(workspace);
    manifest["episodes"][index]["episodeHasMissingRecordings"] = true.into();
    fs::write(
        workspace.0.join("Highway-merges-v4/manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
}

fn download_manifest(workspace: &Workspace) -> serde_json::Value {
    let path = workspace.0.join("Highway-merges-v4").join("manifest.json");
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn no_streamable_recordings() -> Reply {
    Reply {
        status: 404,
        ..Reply::json(
            "POST",
            "/v1/data/stream",
            r#"{"error":"Episode has no recordings available for streaming","code":"NoStreamableRecordings"}"#,
        )
    }
}

fn episode_mcap() -> Vec<u8> {
    static EPISODE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    EPISODE
        .get_or_init(|| recording(&[message(1, 1, vec![1])]))
        .clone()
}

#[test]
#[ignore = "requires loopback sockets"]
fn downloading_a_dataset_version_writes_episodes_and_a_manifest() {
    let workspace = Workspace::new();
    let mut replies = dataset_replies(&[
        dataset_episode("ep_one", false),
        dataset_episode("ep_two", false),
    ]);
    replies.extend(export_replies(episode_mcap()));
    replies.extend(export_replies(episode_mcap()));
    let server = Server::new(replies);
    let output = download_dataset(&workspace, &server, &["--topics", "/a, /b"]);
    assert_success(&output);
    let requests = server.finish();
    assert_eq!(
        query_pairs(&requests[1]),
        expected_pairs(&[("sortOrder", "desc")])
    );

    let root = workspace.0.join("Highway-merges-v4");
    for file in ["episode_0000_ep_one.mcap", "episode_0001_ep_two.mcap"] {
        assert_eq!(fs::read(root.join(file)).unwrap(), episode_mcap());
    }
    let manifest = download_manifest(&workspace);
    assert_eq!(
        manifest["version"],
        serde_json::json!({"versionNumber": 4, "committedAt": "2024-01-02T00:00:00Z"})
    );
    assert_eq!(
        manifest["selection"]["topics"],
        serde_json::json!(["/a", "/b"])
    );
    assert_eq!(
        manifest["episodes"][0]["file"],
        "Highway-merges-v4/episode_0000_ep_one.mcap"
    );
    assert_eq!(manifest["episodes"][0]["byteSize"], episode_mcap().len());
    assert!(manifest["episodes"][0]
        .get("episodeHasMissingRecordings")
        .is_none());

    let body = requests[3].split("\r\n\r\n").nth(1).unwrap();
    let stream: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(stream["episodeId"], "ep_one");
    assert_eq!(stream["episodeVersion"], 1);
    assert_eq!(manifest["episodes"][0]["version"], 1);
    assert_eq!(stream["topics"], serde_json::json!(["/a", "/b"]));
    assert_eq!(stream["start"], "2024-01-02T03:04:05Z");
    assert_eq!(stream["end"], "2024-01-02T03:04:06Z");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.ends_with("Downloaded 2 of 2 episodes to Highway-merges-v4 (0 failed)\n"),
        "{stderr}"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn a_version_with_missing_recordings_is_not_downloaded() {
    let workspace = Workspace::new();
    let server = Server::new(dataset_replies(&[
        dataset_episode("ep_one", false),
        dataset_episode("ep_two", true),
        dataset_episode("ep_three", true),
    ]));
    let output = download_dataset(&workspace, &server, &[]);
    assert_eq!(server.finish().len(), 3);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Version 4 can't be downloaded: 2 episodes have recordings that are no longer available.\n\
         Select another version with --version, or remove the affected episodes from the dataset and commit a new version.\n\
         List them with: foxglove datasets episodes list ds_one --version 4 --has-missing-recordings\n"
    );
    assert!(!workspace.0.join("Highway-merges-v4").exists());
}

#[test]
#[ignore = "requires loopback sockets"]
fn downloading_a_dataset_version_follows_the_next_cursor() {
    let workspace = Workspace::new();
    let mut replies = dataset_replies(&[dataset_episode("ep_one", false)]);
    replies[2] = Reply::json(
        "GET",
        "/v1/datasets/ds_one/versions/4/episodes",
        &format!(r#"{{"episodes":[{}]}}"#, dataset_episode("ep_one", false)),
    )
    .with_header("fg-pagination-next-cursor", "page_two");
    replies.push(Reply::json(
        "GET",
        "/v1/datasets/ds_one/versions/4/episodes",
        &format!(r#"{{"episodes":[{}]}}"#, dataset_episode("ep_two", false)),
    ));
    replies.extend(export_replies(episode_mcap()));
    replies.extend(export_replies(episode_mcap()));
    let server = Server::new(replies);

    assert_success(&download_dataset(&workspace, &server, &[]));
    let requests = server.finish();
    assert_eq!(
        query_pairs(&requests[2]),
        expected_pairs(&[
            ("limit", "2000"),
            ("sortBy", "startTime"),
            ("sortOrder", "asc"),
        ])
    );
    assert_eq!(
        query_pairs(&requests[3]),
        expected_pairs(&[
            ("cursor", "page_two"),
            ("limit", "2000"),
            ("sortBy", "startTime"),
            ("sortOrder", "asc"),
        ])
    );
    assert_eq!(
        download_manifest(&workspace)["episodes"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn episodes_that_cannot_be_downloaded_are_recorded_in_the_manifest() {
    let workspace = Workspace::new();
    let mut replies = dataset_replies(&[
        dataset_episode("ep_one", false),
        dataset_episode("ep_gone", false),
        dataset_episode("ep_truncated", false),
    ]);
    replies.extend(export_replies(episode_mcap()));
    replies.push(no_streamable_recordings());
    for _ in 0..2 {
        replies.extend(export_replies(b"partial".to_vec()));
    }
    let server = Server::new(replies);
    let output = download_dataset(&workspace, &server, &[]);
    assert!(!output.status.success());
    server.finish();

    let root = workspace.0.join("Highway-merges-v4");
    assert!(!root.join("episode_0002_ep_truncated.mcap").exists());
    let manifest = download_manifest(&workspace);
    let statuses: Vec<_> = manifest["episodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|episode| episode["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["downloaded", "failed", "failed"]);
    assert_eq!(
        manifest["episodes"][1]["reason"],
        "No Primary Site holds data for any recording in this episode. Import those recordings to include it."
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Downloaded 1 of 3 episodes to Highway-merges-v4 (2 failed)"),
        "{stderr}"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn a_rerun_reuses_the_episodes_an_earlier_run_downloaded() {
    let workspace = Workspace::new();
    let episodes = [
        dataset_episode("ep_one", false),
        dataset_episode("ep_two", false),
    ];
    let mut replies = dataset_replies(&episodes);
    replies.extend(export_replies(episode_mcap()));
    replies.extend(export_replies(episode_mcap()));
    let server = Server::new(replies);
    assert_success(&download_dataset(&workspace, &server, &[]));
    server.finish();
    // Earlier releases and the app record episodes downloaded with missing recordings.
    mark_missing_recordings(&workspace, 1);

    let mut replies = dataset_replies(&episodes);
    replies.push(no_streamable_recordings());
    let server = Server::new(replies);
    let output = download_dataset(&workspace, &server, &[]);
    assert!(!output.status.success());
    server.finish();
    let size = episode_mcap().len();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!("Episode 1 of 2: {size} bytes already downloaded")),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!(
            "Episode 2 of 2: {size} bytes kept from an earlier run (failed: No Primary Site holds data"
        )),
        "{stderr}"
    );
    let manifest = download_manifest(&workspace);
    for (index, status) in [(0, "downloaded"), (1, "failed")] {
        let episode = &manifest["episodes"][index];
        assert_eq!(episode["status"], status);
        assert_eq!(episode["byteSize"], size);
        assert!(episode.get("episodeHasMissingRecordings").is_none());
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn a_rerun_reads_skipped_episodes_from_earlier_manifests() {
    let workspace = Workspace::new();
    let episodes = [
        dataset_episode("ep_one", false),
        dataset_episode("ep_two", false),
    ];
    let mut replies = dataset_replies(&episodes);
    replies.extend(export_replies(episode_mcap()));
    replies.extend(export_replies(episode_mcap()));
    let server = Server::new(replies);
    assert_success(&download_dataset(&workspace, &server, &[]));
    server.finish();
    // Earlier releases wrote a skipped entry, without a file, for an episode with no data left.
    let mut manifest = download_manifest(&workspace);
    let skipped = manifest["episodes"][1].as_object_mut().unwrap();
    skipped.insert("status".to_owned(), "skipped".into());
    skipped.remove("file");
    skipped.remove("byteSize");
    fs::write(
        workspace.0.join("Highway-merges-v4/manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();

    let mut replies = dataset_replies(&episodes);
    replies.extend(export_replies(episode_mcap()));
    let server = Server::new(replies);
    let output = download_dataset(&workspace, &server, &[]);
    assert_success(&output);
    let requests = server.finish();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.starts_with("POST /v1/data/stream "))
            .count(),
        1
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Episode 1 of 2: ") && stderr.contains("bytes already downloaded"),
        "{stderr}"
    );
    let manifest = download_manifest(&workspace);
    for index in 0..2 {
        assert_eq!(manifest["episodes"][index]["status"], "downloaded");
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn a_failed_refresh_keeps_the_earlier_file_and_fails_the_run() {
    let workspace = Workspace::new();
    let mut replies = dataset_replies(&[dataset_episode("ep_one", false)]);
    replies.extend(export_replies(episode_mcap()));
    let server = Server::new(replies);
    assert_success(&download_dataset(&workspace, &server, &[]));
    server.finish();
    mark_missing_recordings(&workspace, 0);

    let mut replies = dataset_replies(&[dataset_episode("ep_one", false)]);
    replies.push(Reply {
        status: 403,
        ..Reply::json("POST", "/v1/data/stream", r#"{"error":"Forbidden"}"#)
    });
    let server = Server::new(replies);
    let output = download_dataset(&workspace, &server, &[]);
    server.finish();
    assert!(!output.status.success());
    let size = episode_mcap().len();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!(
            "Episode 1 of 1: {size} bytes kept from an earlier run (failed: "
        )) && stderr.contains("(1 failed)"),
        "{stderr}"
    );
    let root = workspace.0.join("Highway-merges-v4");
    assert_eq!(
        fs::read(root.join("episode_0000_ep_one.mcap")).unwrap(),
        episode_mcap()
    );
    let episode = &download_manifest(&workspace)["episodes"][0];
    assert_eq!(episode["status"], "failed");
    assert!(episode["reason"].is_string(), "{episode}");
    assert_eq!(episode["byteSize"], size);
    assert_eq!(
        episode["file"],
        "Highway-merges-v4/episode_0000_ep_one.mcap"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn a_killed_run_has_recorded_the_episodes_it_finished() {
    let workspace = Workspace::new();
    let mut replies = dataset_replies(&[
        dataset_episode("ep_one", false),
        dataset_episode("ep_two", false),
    ]);
    replies.extend(export_replies(episode_mcap()));
    replies.extend(export_replies(episode_mcap()));
    replies.last_mut().unwrap().stall = true;
    let requests_before_kill = replies.len();
    let server = Server::new(replies);
    let process = Process::spawn(
        workspace
            .command(&server.url)
            .args(["datasets", "download", "ds_one"]),
    );
    for _ in 0..requests_before_kill {
        server
            .requests
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
    }
    drop(process);
    server.finish();

    let manifest = download_manifest(&workspace);
    let episodes = manifest["episodes"].as_array().unwrap();
    assert_eq!(episodes.len(), 1, "{manifest}");
    assert_eq!(episodes[0]["id"], "ep_one");
    assert_eq!(episodes[0]["status"], "downloaded");

    let mut replies = dataset_replies(&[
        dataset_episode("ep_one", false),
        dataset_episode("ep_two", false),
    ]);
    replies.extend(export_replies(episode_mcap()));
    let server = Server::new(replies);
    let output = download_dataset(&workspace, &server, &[]);
    assert_success(&output);
    assert_eq!(server.finish().len(), 5);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Episode 1 of 2: ") && stderr.contains("bytes already downloaded"),
        "{stderr}"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn the_draft_downloads_by_number() {
    let workspace = Workspace::new();
    let mut replies = vec![Reply::json("GET", "/v1/datasets/ds_one", DOWNLOAD_DATASET)];
    replies.extend([
        Reply::json(
            "GET",
            "/v1/datasets/ds_one/versions/5",
            r#"{"versionNumber":5}"#,
        ),
        Reply::json(
            "GET",
            "/v1/datasets/ds_one/versions/5/episodes",
            &format!(r#"{{"episodes":[{}]}}"#, dataset_episode("ep_one", false)),
        ),
    ]);
    replies.extend(export_replies(episode_mcap()));
    let server = Server::new(replies);
    let output = download_dataset(&workspace, &server, &["--version", "5"]);
    assert_success(&output);
    server.finish();

    let root = workspace.0.join("Highway-merges-v5");
    assert_eq!(
        fs::read(root.join("episode_0000_ep_one.mcap")).unwrap(),
        episode_mcap()
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(
        manifest["version"],
        serde_json::json!({"versionNumber": 5, "uncommitted": true})
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.starts_with(
            "Version 5 is an uncommitted draft; its episodes can change until it is committed\n"
        ),
        "{stderr}"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn a_dataset_without_a_committed_version_points_to_the_draft() {
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json("GET", "/v1/datasets/ds_one", DOWNLOAD_DATASET),
        Reply::json(
            "GET",
            "/v1/datasets/ds_one/versions",
            r#"{"versions":[{"versionNumber":1}]}"#,
        ),
    ]);
    let output = download_dataset(&workspace, &server, &[]);
    assert_eq!(server.finish().len(), 2);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "This dataset has no committed version to download; pass --version <draft number> to download its draft\n"
    );
}

#[test]
fn half_open_episode_time_ranges_are_rejected_before_sending_a_request() {
    let workspace = Workspace::new();
    for args in [
        vec!["episodes", "list", "--start", "2024-01-02"],
        vec!["episodes", "list", "--end", "2024-01-03"],
        vec!["sessions", "list", "--start", "2024-01-02"],
        vec!["sessions", "list", "--end", "2024-01-03"],
        vec![
            "datasets",
            "episodes",
            "list",
            "ds_one",
            "--start",
            "2024-01-02",
        ],
    ] {
        let output = Process::spawn(workspace.command("http://127.0.0.1:1").args(&args)).finish();
        assert!(!output.status.success(), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "both --start and --end must be specified, or neither\n",
            "{args:?}"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn fractional_timestamp_query_parameters_are_preserved() {
    let workspace = Workspace::new();
    let timestamp = "2024-01-02T03:04:05.123456789+05:45";
    for (args, endpoint, response, flags) in [
        (
            vec!["recordings", "list"],
            "/v1/recordings",
            "[]",
            vec![("--start", "start"), ("--end", "end")],
        ),
        (
            vec!["coverage", "list"],
            "/v1/data/coverage",
            "[]",
            vec![("--start", "start"), ("--end", "end")],
        ),
        (
            vec!["topics", "list", "--recording-id", "rec_one"],
            "/v1/data/topics",
            "[]",
            vec![("--start", "start"), ("--end", "end")],
        ),
        (
            vec!["episodes", "list"],
            "/v1/episodes",
            r#"{"episodes":[]}"#,
            vec![("--start", "start"), ("--end", "end")],
        ),
        (
            vec!["sessions", "list"],
            "/v1/sessions",
            "[]",
            vec![("--start", "start"), ("--end", "end")],
        ),
        (
            vec!["pending-imports", "list"],
            "/v1/data/pending-imports",
            "[]",
            vec![("--updated-since", "updatedSince")],
        ),
        (
            vec!["layouts", "list"],
            "/v1/layouts",
            "[]",
            vec![("--updated-since", "updatedSince")],
        ),
    ] {
        let server = Server::new(vec![Reply::json("GET", endpoint, response)]);
        let mut command = workspace.command(&server.url);
        command.args(&args).args(["--format", "json"]);
        for (flag, _) in &flags {
            command.args([flag, timestamp]);
        }
        let output = Process::spawn(&mut command).finish();
        assert_success(&output);
        let query = query_pairs(&server.finish()[0]);
        for (_, parameter) in &flags {
            assert_eq!(
                query.get(*parameter).map(String::as_str),
                Some(timestamp),
                "{args:?}: {parameter}"
            );
        }
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn event_types_are_listed_with_their_custom_properties() {
    const EVENT_TYPES: &str = r#"[{"id":"evtt_one","name":"Stop","colorName":"red","createdAt":"2024-01-02T03:04:05Z","updatedAt":"2024-01-02T03:04:06Z","customProperties":[{"id":"cp_one","required":true},{"id":"cp_two","required":false}]}]"#;
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json("GET", "/v1/event-types", EVENT_TYPES),
        Reply::json(
            "GET",
            "/v1/custom-properties",
            r#"[{"id":"cp_one","key":"stop_reason"},{"id":"cp_two","key":"operator"}]"#,
        ),
        Reply::json("GET", "/v1/event-types", EVENT_TYPES),
        Reply {
            status: 403,
            ..Reply::json("GET", "/v1/custom-properties", r#"{"error":"Forbidden"}"#)
        },
        Reply::json("GET", "/v1/event-types", EVENT_TYPES),
    ]);
    let list_csv = |properties: &str| {
        let output = run(
            &workspace,
            &server,
            &["event-types", "list", "--format", "csv"],
        );
        assert_success(&output);
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            format!(
                "ID,Name,Color,Custom Properties,Created At,Updated At\n\
                 evtt_one,Stop,red,\"{properties}\",2024-01-02T03:04:05Z,2024-01-02T03:04:06Z\n"
            )
        );
        output
    };
    list_csv("stop_reason (required), operator");
    let output = list_csv("cp_one (required), cp_two");
    assert!(String::from_utf8_lossy(&output.stderr)
        .starts_with("Showing custom property IDs; failed to load their keys: "));
    let output = run(
        &workspace,
        &server,
        &["event-types", "list", "--format", "json"],
    );
    assert_success(&output);
    let event_types: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        event_types["data"][0]["customProperties"],
        serde_json::json!([{"id": "cp_one", "required": true}, {"id": "cp_two", "required": false}])
    );
    assert_eq!(
        query_pairs(&server.finish()[1]),
        expected_pairs(&[("resourceType", "event")])
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn creating_an_event_type_sends_its_custom_properties_in_order() {
    let workspace = Workspace::new();
    for (flags, expected) in [
        (
            vec!["--name", "Stop"],
            serde_json::json!({"name": "Stop", "customProperties": []}),
        ),
        (
            vec![
                "--name",
                "Stop",
                "--color",
                "red",
                "--custom-property",
                "cp_two:required",
                "--custom-property",
                "cp_one",
            ],
            serde_json::json!({
                "name": "Stop",
                "colorName": "red",
                "customProperties": [
                    {"id": "cp_two", "required": true},
                    {"id": "cp_one", "required": false},
                ],
            }),
        ),
    ] {
        let server = Server::new(vec![Reply::json(
            "POST",
            "/v1/event-types",
            r#"{"id":"evtt_new","name":"Stop","createdAt":"","updatedAt":""}"#,
        )]);
        let mut args = vec!["event-types", "add"];
        args.extend(&flags);
        let output = run(&workspace, &server, &args);
        assert_success(&output);
        assert_eq!(json_body(&server.finish()[0]), expected, "{flags:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "Event type created: evtt_new\n"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn editing_an_event_type_sends_only_the_fields_given() {
    let workspace = Workspace::new();
    for (flags, expected) in [
        (
            vec!["--name", "Halt", "--color", "blue"],
            serde_json::json!({"name": "Halt", "colorName": "blue"}),
        ),
        (
            vec!["--custom-property", "cp_one:required"],
            serde_json::json!({"customProperties": [{"id": "cp_one", "required": true}]}),
        ),
        (
            vec!["--clear-custom-properties"],
            serde_json::json!({"customProperties": []}),
        ),
    ] {
        let server = Server::new(vec![Reply::json(
            "PATCH",
            "/v1/event-types/evtt_one",
            r#"{"id":"evtt_one","name":"Halt","createdAt":"","updatedAt":""}"#,
        )]);
        let mut args = vec!["event-types", "edit", "evtt_one"];
        args.extend(&flags);
        let output = run(&workspace, &server, &args);
        assert_success(&output);
        assert_eq!(json_body(&server.finish()[0]), expected, "{flags:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "Event type updated: evtt_one\n"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn getting_an_event_type_renders_one_record_with_custom_property_keys() {
    const EVENT_TYPE: &str = r#"{"id":"evtt_one","name":"Stop","colorName":"red","createdAt":"2024-01-02T03:04:05Z","updatedAt":"2024-01-02T03:04:06Z","customProperties":[{"id":"cp_one","required":true}]}"#;
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json("GET", "/v1/event-types/evtt_one", EVENT_TYPE),
        Reply::json(
            "GET",
            "/v1/custom-properties",
            r#"[{"id":"cp_one","key":"stop_reason"}]"#,
        ),
        Reply::json("GET", "/v1/event-types/evtt_one", EVENT_TYPE),
    ]);
    let output = run(
        &workspace,
        &server,
        &["event-types", "get", "evtt_one", "--format", "csv"],
    );
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "ID,Name,Color,Custom Properties,Created At,Updated At\n\
         evtt_one,Stop,red,stop_reason (required),2024-01-02T03:04:05Z,2024-01-02T03:04:06Z\n"
    );
    let output = run(
        &workspace,
        &server,
        &["event-types", "get", "evtt_one", "--format", "json"],
    );
    assert_success(&output);
    server.finish();
    let event_type: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        event_type["customProperties"],
        serde_json::json!([{"id": "cp_one", "required": true}])
    );
}

fn json_body(request: &str) -> serde_json::Value {
    serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap()
}

fn run(workspace: &Workspace, server: &Server, args: &[&str]) -> Output {
    Process::spawn(workspace.command(&server.url).args(args)).finish()
}

#[test]
#[ignore = "requires loopback sockets"]
fn creating_a_dataset_sends_its_episodes_and_says_how_to_commit_them() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "POST",
        "/v1/datasets",
        r#"{"id":"ds_new","projectId":"prj_explicit","name":"Highway","createdAt":"","updatedAt":"","added":1,"removed":0,"alreadyPresent":1}"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "datasets",
            "add",
            "--name",
            "Highway",
            "--description",
            "Merges",
            "--project-id",
            "prj_explicit",
            "--episode-id",
            "ep_one",
            "--episode-id",
            "ep_two",
        ],
    );
    assert_success(&output);
    assert_eq!(
        json_body(&server.finish()[0]),
        serde_json::json!({
            "projectId": "prj_explicit",
            "name": "Highway",
            "description": "Merges",
            "episodeIds": ["ep_one", "ep_two"],
        })
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Dataset created: ds_new\n\
         Added 1 episode (1 already present)\n\
         Run foxglove datasets commit ds_new to commit the draft as a new version.\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn creating_an_empty_dataset_sends_only_its_name_and_project() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "POST",
        "/v1/datasets",
        r#"{"id":"ds_new","projectId":"prj_default","name":"Highway","createdAt":"","updatedAt":"","added":0,"removed":0,"alreadyPresent":0}"#,
    )]);
    let output = Process::spawn(
        workspace
            .command(&server.url)
            .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_default")
            .args(["datasets", "add", "--name", "Highway", "--description", ""]),
    )
    .finish();
    assert_success(&output);
    assert_eq!(
        json_body(&server.finish()[0]),
        serde_json::json!({"projectId": "prj_default", "name": "Highway"})
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Dataset created: ds_new\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn creating_in_an_unknown_project_names_the_project() {
    let workspace = Workspace::new();
    for (mut args, path) in [
        (vec!["datasets", "add", "--name", "Highway"], "/v1/datasets"),
        (
            vec!["episodes", "add", "--recording-id", "rec_one"],
            "/v1/episodes",
        ),
    ] {
        let server = Server::new(vec![Reply {
            status: 404,
            ..Reply::json("POST", path, r#"{"error":"Project not found"}"#)
        }]);
        args.extend(["--project-id", "prj_gone"]);
        let output = run(&workspace, &server, &args);
        server.finish();
        assert!(!output.status.success(), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "Project not found: prj_gone\n",
            "{args:?}"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn a_device_token_names_the_project_only_when_no_device_is_given() {
    let workspace = Workspace::new();
    for (args, expected) in [
        (
            vec!["--project-id", "prj_gone"],
            "Project not found: prj_gone\n",
        ),
        (
            vec!["--device-id", "dev_missing"],
            "Failed to create device token: Not Found\n",
        ),
    ] {
        let server = Server::new(vec![Reply {
            status: 404,
            ..Reply::json("POST", "/v1/device-tokens", r#"{"error":"Not Found"}"#)
        }]);
        let mut command = vec!["device-tokens", "add"];
        command.extend(&args);
        let output = run(&workspace, &server, &command);
        server.finish();
        assert!(!output.status.success(), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            expected,
            "{args:?}"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn editing_a_dataset_sends_only_the_fields_given_and_an_empty_description_clears_it() {
    let workspace = Workspace::new();
    for (flags, expected) in [
        (
            vec!["--name", "Renamed"],
            serde_json::json!({"name": "Renamed"}),
        ),
        (
            vec!["--description", ""],
            serde_json::json!({"description": null}),
        ),
    ] {
        let server = Server::new(vec![Reply::json("PATCH", "/v1/datasets/ds_one", "{}")]);
        let mut args = vec!["datasets", "edit", "ds_one"];
        args.extend(&flags);
        let output = run(&workspace, &server, &args);
        assert_success(&output);
        assert_eq!(json_body(&server.finish()[0]), expected, "{flags:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "Dataset updated: ds_one\n"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn editing_a_dataset_version_sets_its_description_and_an_empty_one_clears_it() {
    let workspace = Workspace::new();
    for (description, expected) in [
        (
            "Night drives",
            serde_json::json!({"description": "Night drives"}),
        ),
        ("", serde_json::json!({"description": null})),
    ] {
        let server = Server::new(vec![Reply::json(
            "PATCH",
            "/v1/datasets/ds_one/versions/3",
            r#"{"versionNumber":3}"#,
        )]);
        let output = run(
            &workspace,
            &server,
            &[
                "datasets",
                "versions",
                "edit",
                "ds_one",
                "3",
                "--description",
                description,
            ],
        );
        assert_success(&output);
        assert_eq!(json_body(&server.finish()[0]), expected, "{description:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "Version 3 of dataset ds_one updated\n"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn getting_a_dataset_renders_one_record() {
    const DATASET: &str = r#"{"id":"ds_one","projectId":"prj_default","name":"Highway","description":"Merges","episodeCount":2,"createdAt":"2024-01-02T03:04:05Z","updatedAt":"2024-01-02T03:04:06Z"}"#;
    let workspace = Workspace::new();
    for (format, expected) in [
        (
            "json",
            "{\"id\":\"ds_one\",\"projectId\":\"prj_default\",\"name\":\"Highway\",\"description\":\"Merges\",\"episodeCount\":2,\"createdAt\":\"2024-01-02T03:04:05Z\",\"updatedAt\":\"2024-01-02T03:04:06Z\"}\n",
        ),
        (
            "csv",
            "ID,Name,Project ID,Description,Episode Count,Created At,Updated At\n\
             ds_one,Highway,prj_default,Merges,2,2024-01-02T03:04:05Z,2024-01-02T03:04:06Z\n",
        ),
    ] {
        let server = Server::new(vec![Reply::json("GET", "/v1/datasets/ds_one", DATASET)]);
        let output = run(
            &workspace,
            &server,
            &["datasets", "get", "ds_one", "--format", format],
        );
        assert_success(&output);
        server.finish();
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "{format}");
    }
}

const DEVICE_TOKEN: &str = r#"{"id":"dt_one","deviceId":"dev_one","projectId":"prj_one","enabled":true,"preapproved":true,"createdAt":"2024-01-02T03:04:05Z"}"#;

#[test]
#[ignore = "requires loopback sockets"]
fn creating_a_device_token_prints_its_secret_once() {
    let workspace = Workspace::new();
    for (flags, expected_body, created) in [
        (
            vec!["--device-id", "dev_one", "--enabled=false"],
            serde_json::json!({"deviceId": "dev_one", "enabled": false}),
            r#"{"id":"dt_new","deviceId":"dev_one","projectId":"prj_one","enabled":false,"preapproved":true,"createdAt":"2024-01-02T03:04:05Z","token":"fake-device-token"}"#,
        ),
        (
            vec!["--preapproved=false"],
            serde_json::json!({"projectId": "prj_default", "preapproved": false}),
            r#"{"id":"dt_new","deviceId":null,"projectId":"prj_default","enabled":true,"preapproved":false,"createdAt":"2024-01-02T03:04:05Z","token":"fake-device-token"}"#,
        ),
    ] {
        let server = Server::new(vec![Reply::json("POST", "/v1/device-tokens", created)]);
        let mut args = vec!["device-tokens", "add", "--format", "json"];
        args.extend(&flags);
        let output = Process::spawn(
            workspace
                .command(&server.url)
                .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_default")
                .args(&args),
        )
        .finish();
        assert_success(&output);
        assert_eq!(json_body(&server.finish()[0]), expected_body, "{flags:?}");
        let stdout: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(stdout["token"], "fake-device-token", "{flags:?}");
        assert_eq!(stdout["id"], "dt_new", "{flags:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "Device token created: dt_new\nStore the token now; it is not shown again.\n"
        );
    }

    let server = Server::new(vec![Reply::json("POST", "/v1/device-tokens", DEVICE_TOKEN)]);
    let output = run(
        &workspace,
        &server,
        &[
            "device-tokens",
            "add",
            "--device-id",
            "dev_one",
            "--format",
            "json",
        ],
    );
    server.finish();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Device token created: dt_one, but the API returned no token. Delete it and create a new one.\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn device_tokens_are_listed_fetched_edited_and_deleted() {
    const ID: &str = "dt#1/one";
    const PATH: &str = "/v1/device-tokens/dt%231%2Fone";
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/device-tokens",
        &format!("[{DEVICE_TOKEN}]"),
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "device-tokens",
            "list",
            "--device-id",
            "dev_one",
            "--format",
            "csv",
        ],
    );
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[("deviceId", "dev_one")])
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "ID,Device ID,Project ID,Enabled,Preapproved,Created At\n\
         dt_one,dev_one,prj_one,true,true,2024-01-02T03:04:05Z\n"
    );

    let server = Server::new(vec![Reply::json("GET", PATH, DEVICE_TOKEN)]);
    let output = run(
        &workspace,
        &server,
        &["device-tokens", "get", ID, "--format", "json"],
    );
    assert_success(&output);
    server.finish();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(),
        serde_json::from_str::<serde_json::Value>(DEVICE_TOKEN).unwrap()
    );

    let server = Server::new(vec![Reply::json(
        "PATCH",
        PATH,
        &DEVICE_TOKEN.replace(r#""enabled":true"#, r#""enabled":false"#),
    )]);
    let output = run(
        &workspace,
        &server,
        &["device-tokens", "edit", ID, "--enabled=false"],
    );
    assert_success(&output);
    assert_eq!(
        json_body(&server.finish()[0]),
        serde_json::json!({"enabled": false})
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Device token disabled: dt_one\n"
    );

    let server = Server::new(vec![Reply::json("DELETE", PATH, r#"{"id":"dt_one"}"#)]);
    let output = run(&workspace, &server, &["device-tokens", "delete", ID]);
    assert_success(&output);
    server.finish();
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Device token deleted: dt#1/one\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn missing_device_tokens_are_named_in_the_error() {
    let workspace = Workspace::new();
    for (args, method) in [
        (vec!["device-tokens", "get", "dt_gone"], "GET"),
        (
            vec!["device-tokens", "edit", "dt_gone", "--enabled"],
            "PATCH",
        ),
        (vec!["device-tokens", "delete", "dt_gone"], "DELETE"),
    ] {
        let server = Server::new(vec![Reply {
            status: 404,
            ..Reply::json(
                method,
                "/v1/device-tokens/dt_gone",
                r#"{"error":"Not Found"}"#,
            )
        }]);
        let output = run(&workspace, &server, &args);
        server.finish();
        assert!(!output.status.success(), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "Device token not found: dt_gone\n",
            "{args:?}"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn getting_an_extension_renders_one_record_with_its_download_link() {
    const EXTENSION: &str = r#"{"id":"ext_one","name":"my_panel","publisher":"acme","displayName":"My Panel","description":null,"activeVersion":"1.0.0","sha256Sum":"abc123","foxe":"https://example.invalid/ext_one.foxe?sig=1"}"#;
    let workspace = Workspace::new();
    for (format, expected) in [
        (
            "json",
            "{\"id\":\"ext_one\",\"name\":\"my_panel\",\"publisher\":\"acme\",\"displayName\":\"My Panel\",\"description\":null,\"activeVersion\":\"1.0.0\",\"sha256Sum\":\"abc123\",\"foxe\":\"https://example.invalid/ext_one.foxe?sig=1\"}\n",
        ),
        (
            "csv",
            "ID,Name,Publisher,Display Name,Description,Active Version,SHA-256 Sum,Download Link\n\
             ext_one,my_panel,acme,My Panel,,1.0.0,abc123,https://example.invalid/ext_one.foxe?sig=1\n",
        ),
    ] {
        let server = Server::new(vec![Reply::json("GET", "/v1/extensions/ext_one", EXTENSION)]);
        let output = run(
            &workspace,
            &server,
            &["extensions", "get", "ext_one", "--format", format],
        );
        assert_success(&output);
        server.finish();
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "{format}");
    }

    let server = Server::new(vec![Reply {
        status: 404,
        ..Reply::json("GET", "/v1/extensions/ext_gone", r#"{"error":"Not Found"}"#)
    }]);
    let output = run(&workspace, &server, &["extensions", "get", "ext_gone"]);
    server.finish();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Extension not found: ext_gone\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn session_recordings_report_a_missing_session() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply {
        status: 404,
        ..Reply::json("GET", "/v1/sessions/one", r#"{"error":"Not Found"}"#)
    }]);
    let output = run(
        &workspace,
        &server,
        &["sessions", "recordings", "list", "one"],
    );
    server.finish();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Session not found: one\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn deleting_what_is_not_found_fails() {
    let workspace = Workspace::new();
    let cases: &[(&[&str], &str, &str, &str)] = &[
        (
            &["datasets", "delete", "one"],
            "/v1/datasets/one",
            r#"{"error":"Not Found"}"#,
            "Dataset not found: one\n",
        ),
        (
            &["episodes", "delete", "one"],
            "/v1/episodes/one",
            r#"{"error":"Not Found"}"#,
            "Episode not found: one\n",
        ),
        (
            &["sessions", "delete", "one"],
            "/v1/sessions/one",
            r#"{"error":"Not Found"}"#,
            "Session not found: one\n",
        ),
        (
            &["recordings", "delete", "one"],
            "/v1/recordings/one",
            r#"{"error":"Not Found"}"#,
            "Recording not found: one\n",
        ),
        (
            &["devices", "delete", "one"],
            "/v1/devices/one",
            r#"{"error":"Not Found"}"#,
            "Device not found: one\n",
        ),
        (
            &["extensions", "unpublish", "one"],
            "/v1/extensions/one",
            r#"{"error":"Not Found"}"#,
            "Extension not found: one\n",
        ),
        (
            &["site-tokens", "delete", "one"],
            "/v1/site-tokens/one",
            r#"{"error":"Not Found"}"#,
            "Site token not found: one\n",
        ),
        (
            &["event-types", "delete", "one"],
            "/v1/event-types/one",
            r#"{"error":"Not Found"}"#,
            "Event type not found: one\n",
        ),
        (
            &["sessions", "delete", "one", "--project-id", "prj_gone"],
            "/v1/sessions/one",
            r#"{"error":"Project not found"}"#,
            "Failed to delete session: Project not found\n",
        ),
    ];
    for &(args, path, body, expected) in cases {
        let server = Server::new(vec![Reply {
            status: 404,
            ..Reply::json("DELETE", path, body)
        }]);
        let output = run(&workspace, &server, args);
        server.finish();
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            expected,
            "{args:?}"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn getting_a_recording_by_key_renders_it_or_names_it_when_missing() {
    const RECORDING: &str = r#"{"id":"rec_one","projectId":"prj_default","path":"one.mcap","size":128,"start":"2024-01-02T03:04:05Z","end":"2024-01-02T03:04:06Z","createdAt":"2024-01-02T03:04:07Z","importStatus":"complete","key":"drive-1","sessionId":"ses_one"}"#;
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json("GET", "/v1/recordings/drive-1", RECORDING),
        Reply::json("GET", "/v1/recordings/drive-1", RECORDING),
        Reply {
            status: 404,
            ..Reply::json("GET", "/v1/recordings/gone", r#"{"error":"Not Found"}"#)
        },
    ]);
    let output = run(
        &workspace,
        &server,
        &["recordings", "get", "drive-1", "--format", "csv"],
    );
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Recording ID,Path,Size,Created At,Imported At,Start,End,Import Status,Site ID,Site Name,Edge Site ID,Edge Site Name,Device ID,Device Name,Metadata,Key,Session ID,Project ID\n\
         rec_one,one.mcap,128 B,2024-01-02T03:04:07Z,,2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,complete,,,,,,,null,drive-1,ses_one,prj_default\n"
    );
    let output = run(
        &workspace,
        &server,
        &["recordings", "get", "drive-1", "--format", "json"],
    );
    assert_success(&output);
    let recording: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(recording["id"], "rec_one");
    assert_eq!(recording["key"], "drive-1");
    let output = run(&workspace, &server, &["recordings", "get", "gone"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Recording not found: gone\n"
    );
    for request in server.finish() {
        assert!(query_pairs(&request).is_empty(), "{request}");
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn deleting_a_recording_confirms_it() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("DELETE", "/v1/recordings/rec_1", "{}")]);
    let output = run(&workspace, &server, &["recordings", "delete", "rec_1"]);
    assert_success(&output);
    server.finish();
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Recording deleted: rec_1\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn api_error_messages_reach_the_user() {
    const ADMINS: &str = r#"{"error":"Only admins can perform this task"}"#;
    const PROJECT: &str = r#"{"error":"Project not found"}"#;
    let workspace = Workspace::new();
    for (args, method, path, status, body, expected) in [
        (
            vec!["sessions", "get", "ses_1"],
            "GET",
            "/v1/sessions/ses_1",
            403,
            ADMINS,
            "Failed to get session: Only admins can perform this task\n",
        ),
        (
            vec!["devices", "list"],
            "GET",
            "/v1/devices",
            403,
            r#"{"error":"This operation requires the `devices.list` capability.","code":"MissingApiKeyCapability"}"#,
            "Failed to list devices: This operation requires the `devices.list` capability.\n",
        ),
        (
            vec!["sessions", "get", "ses_1"],
            "GET",
            "/v1/sessions/ses_1",
            401,
            r#"{"error":"Unauthorized"}"#,
            "Failed to get session: forbidden: have you signed in with `foxglove auth login`?\n",
        ),
        (
            vec!["sessions", "get", "ses_1"],
            "GET",
            "/v1/sessions/ses_1",
            404,
            r#"{"error":"Not Found"}"#,
            "Session not found: ses_1\n",
        ),
        (
            vec!["sessions", "get", "ses_1", "--project-id", "prj_gone"],
            "GET",
            "/v1/sessions/ses_1",
            404,
            PROJECT,
            "Failed to get session: Project not found\n",
        ),
        (
            vec!["devices", "list", "--project-id", "prj_gone"],
            "GET",
            "/v1/devices",
            404,
            PROJECT,
            "Failed to list devices: Project not found\n",
        ),
        (
            vec!["datasets", "episodes", "list", "ds_1", "--version", "9"],
            "GET",
            "/v1/datasets/ds_1/versions/9/episodes",
            404,
            r#"{"error":"Dataset not found"}"#,
            "Dataset not found: ds_1\n",
        ),
    ] {
        let server = Server::new(vec![Reply {
            status,
            ..Reply::json(method, path, body)
        }]);
        let output = run(&workspace, &server, &args);
        server.finish();
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            expected,
            "{args:?}"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn publishing_an_extension_reports_its_id() {
    let workspace = Workspace::new();
    fs::write(workspace.0.join("panel.foxe"), "package").unwrap();
    let server = Server::new(vec![Reply::json(
        "POST",
        "/v1/extension-upload",
        r#"{"id":"ext_1"}"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &["extensions", "publish", "panel.foxe"],
    );
    assert_success(&output);
    server.finish();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.ends_with("\nExtension published: ext_1\n"),
        "{stderr}"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn missing_datasets_episodes_and_versions_are_named_in_the_error() {
    let workspace = Workspace::new();
    let cases: &[(&[&str], &str, &str, &str, &str)] = &[
        (
            &["datasets", "get", "ds_one"],
            "GET",
            "/v1/datasets/ds_one",
            r#"{"error":"Not Found"}"#,
            "Dataset not found: ds_one\n",
        ),
        (
            &["datasets", "commit", "ds_one"],
            "POST",
            "/v1/datasets/ds_one/commit",
            r#"{"error":"Not Found"}"#,
            "Dataset not found: ds_one\n",
        ),
        (
            &["episodes", "get", "ep_one"],
            "GET",
            "/v1/episodes/ep_one",
            r#"{"error":"Not Found"}"#,
            "Episode not found: ep_one\n",
        ),
        (
            &["datasets", "versions", "get", "ds_one", "9"],
            "GET",
            "/v1/datasets/ds_one/versions/9",
            r#"{"error":"Not Found"}"#,
            "Dataset ds_one not found, or it has no version 9\n",
        ),
        (
            &["datasets", "episodes", "list", "ds_one", "--version", "9"],
            "GET",
            "/v1/datasets/ds_one/versions/9/episodes",
            r#"{"error":"Not Found"}"#,
            "Dataset ds_one not found, or it has no version 9\n",
        ),
        (
            &["datasets", "versions", "compare", "ds_one", "2", "9"],
            "GET",
            "/v1/datasets/ds_one/versions/9/compare",
            r#"{"error":"Not Found"}"#,
            "Dataset ds_one not found, or it has no version 2 or 9\n",
        ),
        (
            &["datasets", "versions", "restore", "ds_one", "9"],
            "POST",
            "/v1/datasets/ds_one/versions/9/restore",
            r#"{"error":"Not Found"}"#,
            "Dataset ds_one not found, or it has no committed version 9\n",
        ),
        (
            &["datasets", "versions", "get", "ds_one", "9"],
            "GET",
            "/v1/datasets/ds_one/versions/9",
            r#"{"error":"Dataset not found"}"#,
            "Dataset not found: ds_one\n",
        ),
        (
            &["datasets", "versions", "compare", "ds_one", "2", "9"],
            "GET",
            "/v1/datasets/ds_one/versions/9/compare",
            r#"{"error":"Dataset not found"}"#,
            "Dataset not found: ds_one\n",
        ),
        (
            &["datasets", "versions", "restore", "ds_one", "9"],
            "POST",
            "/v1/datasets/ds_one/versions/9/restore",
            r#"{"error":"Dataset not found"}"#,
            "Dataset not found: ds_one\n",
        ),
    ];
    for &(args, method, path, response, expected) in cases {
        let server = Server::new(vec![Reply {
            status: 404,
            ..Reply::json(method, path, response)
        }]);
        let output = run(&workspace, &server, args);
        server.finish();
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            expected,
            "{args:?}"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn episode_changes_report_what_the_api_applied() {
    let workspace = Workspace::new();
    for (args, response, body, stderr) in [
        (
            vec!["add", "ds_one", "ep_one", "ep_two", "ep_two"],
            r#"{"added":1,"removed":0,"alreadyPresent":2}"#,
            serde_json::json!({"add": ["ep_one", "ep_two", "ep_two"]}),
            "Added 1 episode (2 already present)\n\
             Run foxglove datasets commit ds_one to commit the draft as a new version.\n",
        ),
        (
            vec!["remove", "ds_one", "ep_one", "ep_gone", "ep_one"],
            r#"{"added":0,"removed":1,"alreadyPresent":0}"#,
            serde_json::json!({"remove": ["ep_one", "ep_gone", "ep_one"]}),
            "Removed 1 episode (1 not in the draft)\n\
             Run foxglove datasets commit ds_one to commit the draft as a new version.\n",
        ),
        (
            vec!["remove", "ds_one", "ep_gone"],
            r#"{"added":0,"removed":0,"alreadyPresent":0}"#,
            serde_json::json!({"remove": ["ep_gone"]}),
            "Removed 0 episodes (1 not in the draft)\n",
        ),
        (
            vec![
                "edit",
                "ds_one",
                "--add",
                "ep_bare",
                "--add",
                "ep_pinned=2",
                "--add",
                "ep_latest=latest",
                "--update",
                "ep_existing=4",
                "--update",
                "ep_unpin=latest",
                "--remove",
                "ep_gone",
            ],
            r#"{"added":3,"updated":2,"removed":1,"alreadyPresent":0}"#,
            serde_json::json!({
                "add": ["ep_bare", {"id":"ep_pinned","version":2}, {"id":"ep_latest"}],
                "update": [{"id":"ep_existing","version":4}, {"id":"ep_unpin"}],
                "remove": ["ep_gone"]
            }),
            "Added 3 episodes\nUpdated 2 episodes\nRemoved 1 episode\n\
             Run foxglove datasets commit ds_one to commit the draft as a new version.\n",
        ),
    ] {
        let server = Server::new(vec![Reply::json(
            "PATCH",
            "/v1/datasets/ds_one/episodes",
            response,
        )]);
        let mut command = vec!["datasets", "episodes"];
        command.extend(&args);
        let output = run(&workspace, &server, &command);
        assert_success(&output);
        assert_eq!(json_body(&server.finish()[0]), body, "{args:?}");
        assert_eq!(String::from_utf8_lossy(&output.stderr), stderr, "{args:?}");
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn a_version_and_the_missing_recordings_filter_reach_the_dataset_episode_list() {
    let workspace = Workspace::new();
    for (flag, value) in [
        ("--has-missing-recordings", "true"),
        ("--has-missing-recordings=false", "false"),
    ] {
        let server = Server::new(vec![Reply::json(
            "GET",
            "/v1/datasets/ds_one/versions/3/episodes",
            &format!(
                r#"{{"episodes":[{}]}}"#,
                dataset_episode("ep_one", value == "true")
            ),
        )]);
        let output = run(
            &workspace,
            &server,
            &[
                "datasets",
                "episodes",
                "list",
                "ds_one",
                "--version",
                "3",
                flag,
                "--include-creation-context",
                "--format",
                "json",
            ],
        );
        assert_success(&output);
        assert_eq!(
            query_pairs(&server.finish()[0]),
            expected_pairs(&[
                ("hasMissingRecordings", value),
                ("include", "creationContext"),
                ("limit", "50"),
            ])
        );
        let episodes: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(episodes["nextCursor"].is_null(), "{flag}");
        assert_eq!(
            episodes["data"][0]["hasMissingRecordings"],
            value == "true",
            "{flag}"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn the_draft_version_is_looked_up_before_listing_its_episodes() {
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json(
            "GET",
            "/v1/datasets/ds_one/versions",
            r#"{"versions":[{"versionNumber":5,"createdAt":"2024-01-03T00:00:00Z"}]}"#,
        ),
        Reply::json(
            "GET",
            "/v1/datasets/ds_one/versions/5/episodes",
            &format!(r#"{{"episodes":[{}]}}"#, dataset_episode("ep_one", false)),
        ),
    ]);
    let output = run(
        &workspace,
        &server,
        &[
            "datasets",
            "episodes",
            "list",
            "ds_one",
            "--version",
            "draft",
            "--format",
            "json",
        ],
    );
    assert_success(&output);
    let requests = server.finish();
    assert_eq!(
        query_pairs(&requests[0]),
        expected_pairs(&[("limit", "1"), ("sortOrder", "desc")])
    );
    let episodes: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(episodes["data"][0]["episode"]["id"], "ep_one");
}

#[test]
#[ignore = "requires loopback sockets"]
fn a_dataset_without_a_draft_says_so() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/datasets/ds_one/versions",
        r#"{"versions":[{"versionNumber":4,"committedAt":"2024-01-02T00:00:00Z"}]}"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "datasets",
            "episodes",
            "list",
            "ds_one",
            "--version",
            "draft",
        ],
    );
    assert_eq!(server.finish().len(), 1);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Dataset ds_one has no draft\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn a_missing_version_is_named_in_the_error() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply {
        status: 404,
        ..Reply::json(
            "GET",
            "/v1/datasets/ds_one/versions/9/episodes",
            r#"{"error":"Version not found"}"#,
        )
    }]);
    let output = run(
        &workspace,
        &server,
        &["datasets", "episodes", "list", "ds_one", "--version", "9"],
    );
    server.finish();
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Version 9 of dataset ds_one not found\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn the_episode_list_sends_the_missing_recordings_filter_and_passes_the_field_through() {
    fn episodes(missing_recordings: &str) -> String {
        format!(
            r#"{{"episodes":[{{"id":"ep_one","version":1,"latestVersion":1,"projectId":"prj_default","startTime":"2024-01-02T03:04:05Z","endTime":"2024-01-02T03:04:06Z","metadata":{{}},{missing_recordings}"createdAt":"2024-01-02T03:04:07Z"}}]}}"#
        )
    }
    let workspace = Workspace::new();
    for (flags, supplied, query, expected) in [
        (
            vec!["--has-missing-recordings"],
            "",
            Some("true"),
            serde_json::Value::Null,
        ),
        (
            vec!["--has-missing-recordings=false"],
            "",
            Some("false"),
            serde_json::Value::Null,
        ),
        (
            vec!["--include-recordings"],
            r#""hasMissingRecordings":true,"#,
            None,
            serde_json::json!(true),
        ),
        (vec![], "", None, serde_json::Value::Null),
    ] {
        let server = Server::new(vec![Reply::json(
            "GET",
            "/v1/episodes",
            &episodes(supplied),
        )]);
        let mut args = vec!["episodes", "list", "--format", "json"];
        args.extend(&flags);
        let output = run(&workspace, &server, &args);
        assert_success(&output);
        assert_eq!(
            query_pairs(&server.finish()[0])
                .get("hasMissingRecordings")
                .map(String::as_str),
            query,
            "{flags:?}"
        );
        let episodes: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            episodes["data"][0]["hasMissingRecordings"], expected,
            "{flags:?}"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn versions_are_listed_with_the_draft_marked() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/datasets/ds_one/versions",
        r#"{"versions":[{"versionNumber":1,"committedAt":"2024-01-02T00:00:00Z","createdAt":"2024-01-01T00:00:00Z","episodeCount":2,"addedEpisodeCount":2,"removedEpisodeCount":0},{"versionNumber":2,"createdAt":"2024-01-02T00:00:00Z","episodeCount":3,"addedEpisodeCount":1,"removedEpisodeCount":0}]}"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "datasets",
            "versions",
            "list",
            "ds_one",
            "--sort-order",
            "asc",
            "--limit",
            "2",
            "--cursor",
            "next_page",
            "--format",
            "csv",
        ],
    );
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[
            ("cursor", "next_page"),
            ("limit", "2"),
            ("sortOrder", "asc")
        ])
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Version,Status,Committed At,Episode Count,Added,Removed,Changed,Created At,Description,Committed By Member,Committed By API Key\n\
         1,committed,2024-01-02T00:00:00Z,2,2,0,,2024-01-01T00:00:00Z,,,\n\
         2,draft,,3,1,0,,2024-01-02T00:00:00Z,,,\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn versions_are_listed_with_the_standard_default_limit() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/datasets/ds_one/versions",
        r#"{"versions":[]}"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &["datasets", "versions", "list", "ds_one"],
    );
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[("limit", "50")])
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn a_version_reports_whether_its_recordings_are_missing() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/datasets/ds_one/versions/1",
        r#"{"versionNumber":1,"committedAt":"2024-01-02T00:00:00Z","createdAt":"2024-01-01T00:00:00Z","episodeCount":2,"addedEpisodeCount":2,"removedEpisodeCount":0,"description":"Night drives","committedByOrgMemberId":"mem_one","hasMissingRecordings":true}"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "datasets", "versions", "get", "ds_one", "1", "--format", "csv",
        ],
    );
    assert_success(&output);
    server.finish();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Version,Status,Committed At,Episode Count,Added,Removed,Changed,Created At,Description,Committed By Member,Committed By API Key,Missing Recordings\n\
         1,committed,2024-01-02T00:00:00Z,2,2,0,,2024-01-01T00:00:00Z,Night drives,mem_one,,true\n"
    );
}

fn change(side: &str, id: &str) -> String {
    format!(
        r#"{{"change":"{side}","addedAt":"2024-01-02T03:04:08Z","addedInVersion":1,"episode":{{"id":"{id}","version":1,"latestVersion":1,"projectId":"prj_default","startTime":"2024-01-02T03:04:05Z","endTime":"2024-01-02T03:04:06Z","metadata":{{}},"createdAt":"2024-01-02T03:04:07Z"}}}}"#
    )
}

#[test]
#[ignore = "requires loopback sockets"]
fn comparing_versions_fetches_one_page_and_says_how_to_get_the_next() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/datasets/ds_one/versions/3/compare",
        &format!(
            r#"{{"changes":[{},{}],"addedCount":2,"removedCount":1,"changedCount":0,"nextCursor":"page2"}}"#,
            change("added", "ep_one"),
            change("removed", "ep_two")
        ),
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "datasets",
            "versions",
            "compare",
            "ds_one",
            "1",
            "3",
            "--include-recordings",
            "--include-creation-context",
            "--format",
            "csv",
        ],
    );
    assert_success(&output);
    let requests = server.finish();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        query_pairs(&requests[0]),
        expected_pairs(&[
            ("include", "recordings,creationContext"),
            ("limit", "50"),
            ("version", "1"),
        ])
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let changes: Vec<_> = stdout
        .lines()
        .map(|line| line.split(',').take(2).collect::<Vec<_>>().join(","))
        .collect();
    assert_eq!(
        changes,
        ["Change,Episode ID", "added,ep_one", "removed,ep_two"]
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "2 episodes added, 1 removed, 0 changed\n\
         More changes exist; rerun with --cursor page2 to fetch the next page.\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn comparing_versions_sends_the_given_cursor_and_limit() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/datasets/ds_one/versions/3/compare",
        &format!(
            r#"{{"changes":[{}],"addedCount":2,"removedCount":1,"changedCount":0,"nextCursor":null}}"#,
            change("added", "ep_three")
        ),
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "datasets", "versions", "compare", "ds_one", "1", "3", "--cursor", "page2", "--limit",
            "2",
        ],
    );
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[("cursor", "page2"), ("limit", "2"), ("version", "1")])
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "2 episodes added, 1 removed, 0 changed\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn an_empty_compare_page_offers_no_next_page() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/datasets/ds_one/versions/2/compare",
        r#"{"changes":[],"addedCount":0,"removedCount":0,"changedCount":0,"nextCursor":"again"}"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &["datasets", "versions", "compare", "ds_one", "1", "2"],
    );
    assert_success(&output);
    server.finish();
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "0 episodes added, 0 removed, 0 changed\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn restoring_a_version_reports_the_changes_it_staged() {
    let workspace = Workspace::new();
    for (flags, query, response, stderr) in [
        (
            vec!["--force"],
            vec![("force", "true")],
            r#"{"added":2,"removed":1,"discardedAdds":1,"discardedRemoves":0}"#,
            "Discarded 1 pending addition\n\
             Restored version 3 into the draft: 2 episodes added, 1 removed\n\
             Run foxglove datasets commit ds_one to commit the draft as a new version.\n",
        ),
        (
            vec![],
            vec![],
            r#"{"added":0,"removed":0,"discardedAdds":0,"discardedRemoves":0}"#,
            "The draft matches version 3\n",
        ),
        (
            vec!["--force"],
            vec![("force", "true")],
            r#"{"added":0,"removed":0,"discardedAdds":2,"discardedRemoves":0}"#,
            "Discarded 2 pending additions\nThe draft matches version 3\n",
        ),
        (
            vec![], vec![],
            r#"{"added":0,"removed":0,"updated":2}"#,
            "Restored version 3 into the draft: 0 episodes added, 0 removed, 2 changed\nRun foxglove datasets commit ds_one to commit the draft as a new version.\n",
        ),
        (
            vec!["--force"], vec![("force", "true")],
            r#"{"added":0,"removed":0,"updated":2,"discardedAdds":1,"discardedRemoves":0,"discardedUpdates":1}"#,
            "Discarded 1 pending addition and 1 pending episode version update\nRestored version 3 into the draft: 0 episodes added, 0 removed, 2 changed\nRun foxglove datasets commit ds_one to commit the draft as a new version.\n",
        ),
    ] {
        let server = Server::new(vec![Reply::json(
            "POST",
            "/v1/datasets/ds_one/versions/3/restore",
            response,
        )]);
        let mut args = vec!["datasets", "versions", "restore", "ds_one", "3"];
        args.extend(&flags);
        let output = run(&workspace, &server, &args);
        assert_success(&output);
        let request = &server.finish()[0];
        assert_eq!(query_pairs(request), expected_pairs(&query), "{flags:?}");
        assert_eq!(json_body(request), serde_json::json!({}));
        assert_eq!(String::from_utf8_lossy(&output.stderr), stderr, "{flags:?}");
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn a_restore_over_pending_changes_fails_without_force() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply {
        status: 409,
        ..Reply::json(
            "POST",
            "/v1/datasets/ds_one/versions/3/restore",
            r#"{"error":"Editable version has staged changes; pass force to overwrite"}"#,
        )
    }]);
    let output = run(
        &workspace,
        &server,
        &["datasets", "versions", "restore", "ds_one", "3"],
    );
    server.finish();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Dataset ds_one has pending changes. Commit them first, or pass --force to discard them.\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn committing_and_discarding_report_the_counts() {
    let workspace = Workspace::new();
    for (command, path, response, stderr) in [
        (
            "commit",
            "/v1/datasets/ds_one/commit",
            r#"{"committed":{"versionNumber":4,"committedAt":"2024-01-02T00:00:00Z","createdAt":"2024-01-01T00:00:00Z","episodeCount":12,"addedEpisodeCount":3,"removedEpisodeCount":1},"editableVersionNumber":5}"#,
            "Committed version 4 with 12 episodes (3 added, 1 removed); version 5 is now the draft\n",
        ),
        (
            "discard",
            "/v1/datasets/ds_one/discard",
            r#"{"discardedAdds":2,"discardedRemoves":1}"#,
            "Discarded 2 pending additions and 1 pending removal\n",
        ),
        (
            "discard",
            "/v1/datasets/ds_one/discard",
            r#"{"discardedAdds":0,"discardedRemoves":3}"#,
            "Discarded 3 pending removals\n",
        ),
        (
            "discard",
            "/v1/datasets/ds_one/discard",
            r#"{"discardedAdds":0,"discardedRemoves":0}"#,
            "No pending changes to discard\n",
        ),
        (
            "commit",
            "/v1/datasets/ds_one/commit",
            r#"{"committed":{"versionNumber":2,"episodeCount":3,"addedEpisodeCount":0,"removedEpisodeCount":0,"changedEpisodeCount":2}}"#,
            "Committed version 2 with 3 episodes (0 added, 0 removed, 2 changed)\n",
        ),
        (
            "discard",
            "/v1/datasets/ds_one/discard",
            r#"{"discardedAdds":0,"discardedRemoves":0,"discardedUpdates":2}"#,
            "Discarded 2 pending episode version updates\n",
        ),
        (
            "discard",
            "/v1/datasets/ds_one/discard",
            r#"{"discardedAdds":2,"discardedRemoves":1,"discardedUpdates":1}"#,
            "Discarded 2 pending additions, 1 pending removal and 1 pending episode version update\n",
        ),
    ] {
        let server = Server::new(vec![Reply::json("POST", path, response)]);
        let output = run(&workspace, &server, &["datasets", command, "ds_one"]);
        assert_success(&output);
        assert_eq!(json_body(&server.finish()[0]), serde_json::json!({}));
        assert_eq!(String::from_utf8_lossy(&output.stderr), stderr, "{command}");
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn committing_with_a_description_sends_or_clears_it() {
    let workspace = Workspace::new();
    for (description, expected) in [
        (
            "Night drives",
            serde_json::json!({"description": "Night drives"}),
        ),
        ("", serde_json::json!({"description": null})),
    ] {
        let server = Server::new(vec![Reply::json(
            "POST",
            "/v1/datasets/ds_one/commit",
            r#"{"committed":{"versionNumber":4,"episodeCount":12,"addedEpisodeCount":3,"removedEpisodeCount":1},"editableVersionNumber":5}"#,
        )]);
        let output = run(
            &workspace,
            &server,
            &["datasets", "commit", "ds_one", "--description", description],
        );
        assert_success(&output);
        assert_eq!(json_body(&server.finish()[0]), expected, "{description:?}");
    }
}

#[test]
fn committing_rejects_a_blank_description() {
    let workspace = Workspace::new();
    let output = Process::spawn(workspace.command("http://127.0.0.1:1").args([
        "datasets",
        "commit",
        "ds_one",
        "--description",
        " ",
    ]))
    .finish();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("for '--description <DESCRIPTION>'"),
        "{error}"
    );
    assert!(error.contains("cannot be empty"), "{error}");
}

#[test]
#[ignore = "requires loopback sockets"]
fn cloning_a_version_creates_a_dataset() {
    let workspace = Workspace::new();
    for (extra, expected) in [
        (&[][..], serde_json::json!({"name": "Night copy"})),
        (
            &["--description", "Merges", "--include-history"][..],
            serde_json::json!({"name": "Night copy", "description": "Merges", "includeHistory": true}),
        ),
    ] {
        let server = Server::new(vec![Reply::json(
            "POST",
            "/v1/datasets/ds_one/versions/3/clone",
            r#"{"id":"ds_copy","projectId":"prj_one","name":"Night copy","createdAt":"","updatedAt":""}"#,
        )]);
        let mut args = vec![
            "datasets",
            "versions",
            "clone",
            "ds_one",
            "3",
            "--name",
            "Night copy",
        ];
        args.extend_from_slice(extra);
        let output = run(&workspace, &server, &args);
        assert_success(&output);
        assert_eq!(json_body(&server.finish()[0]), expected);
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "Dataset created: ds_copy\nCloned from version 3 of dataset ds_one\n"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn cloning_into_a_taken_name_names_the_conflict() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply {
        status: 409,
        ..Reply::json(
            "POST",
            "/v1/datasets/ds_one/versions/3/clone",
            r#"{"error":"A dataset with that name already exists"}"#,
        )
    }]);
    let output = run(
        &workspace,
        &server,
        &[
            "datasets", "versions", "clone", "ds_one", "3", "--name", "Night",
        ],
    );
    server.finish();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "A dataset named \"Night\" already exists in this project\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn creating_an_episode_keeps_its_window_at_full_precision() {
    let workspace = Workspace::new();
    for (created, stderr) in [
        (true, "Episode created: ep_new\n"),
        (false, "Episode already exists: ep_new\n"),
    ] {
        let server = Server::new(vec![Reply::json(
            "POST",
            "/v1/episodes",
            &format!(r#"{{"episodes":[{{"id":"ep_new","created":{created}}}]}}"#),
        )]);
        let output = run(
            &workspace,
            &server,
            &[
                "episodes",
                "add",
                "--project-id",
                "prj_explicit",
                "--recording-id",
                "rec_one",
                "--recording-id",
                "rec_two",
                "--start",
                "2024-01-02T03:04:05.250Z",
                "--end",
                "2024-01-02T03:04:06.1239Z",
            ],
        );
        assert_success(&output);
        assert_eq!(
            json_body(&server.finish()[0]),
            serde_json::json!({
                "projectId": "prj_explicit",
                "episodes": [{
                    "recordings": ["rec_one", "rec_two"],
                    "startTime": "2024-01-02T03:04:05.25Z",
                    "endTime": "2024-01-02T03:04:06.1239Z",
                }],
            })
        );
        assert_eq!(String::from_utf8_lossy(&output.stderr), stderr);
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn an_episode_window_left_out_is_inferred_by_the_api() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "POST",
        "/v1/episodes",
        r#"{"episodes":[{"id":"ep_new","created":true}]}"#,
    )]);
    let output = Process::spawn(
        workspace
            .command(&server.url)
            .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_default")
            .args(["episodes", "add", "--recording-id", "rec_one"]),
    )
    .finish();
    assert_success(&output);
    assert_eq!(
        json_body(&server.finish()[0]),
        serde_json::json!({"projectId": "prj_default", "episodes": [{"recordings": ["rec_one"]}]})
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn an_event_episode_sends_only_the_event_id() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "POST",
        "/v1/episodes",
        r#"{"episodes":[{"id":"ep_event","created":true}]}"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "episodes",
            "add",
            "--project-id",
            "prj_explicit",
            "--event-id",
            "evt_one",
        ],
    );
    assert_success(&output);
    assert_eq!(
        json_body(&server.finish()[0]),
        serde_json::json!({
            "projectId": "prj_explicit",
            "episodes": [{"eventId": "evt_one"}],
        })
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Episode created: ep_event\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn event_episode_errors_from_the_api_are_shown_in_full() {
    let workspace = Workspace::new();
    for (status, body) in [
        (
            404,
            serde_json::json!({"error": "Events not found: evt_gone"}),
        ),
        (
            400,
            serde_json::json!({"error": "No completed recordings were found for event evt_gone"}),
        ),
        (
            400,
            serde_json::json!({
                "error": "Event inputs may resolve at most 10,000 recording memberships per request. Split the events into smaller requests.",
                "code": "EventRecordingMembershipLimitExceeded",
            }),
        ),
    ] {
        let server = Server::new(vec![Reply {
            status,
            ..Reply::json("POST", "/v1/episodes", &body.to_string())
        }]);
        let output = run(
            &workspace,
            &server,
            &[
                "episodes",
                "add",
                "--project-id",
                "prj_explicit",
                "--event-id",
                "evt_gone",
            ],
        );
        server.finish();
        assert!(!output.status.success(), "{body}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            format!(
                "Failed to create episode: {}\n",
                body["error"].as_str().unwrap()
            ),
        );
    }
}

#[test]
fn episode_add_accepts_one_source() {
    let workspace = Workspace::new();
    for (flags, expected) in [
        (
            vec![],
            "error: the following required arguments were not provided:\n  <--event-id <EVENT_ID>|--recording-id <RECORDING_ID>|--file <FILE>>\n",
        ),
        (
            vec!["--event-id", "evt_one", "--recording-id", "rec_one"],
            "error: the argument '--event-id <EVENT_ID>' cannot be used with '--recording-id <RECORDING_ID>'\n",
        ),
        (
            vec!["--event-id", "evt_one", "--start", "2024-01-02"],
            "error: the argument '--event-id <EVENT_ID>' cannot be used with '--start <START>'\n",
        ),
        (
            vec!["--event-id", "evt_one", "--end", "2024-01-03"],
            "error: the argument '--event-id <EVENT_ID>' cannot be used with '--end <END>'\n",
        ),
        (
            vec!["--file", "episodes.json", "--event-id", "evt_one"],
            "error: the argument '--file <FILE>' cannot be used with '--event-id <EVENT_ID>'\n",
        ),
        (
            vec!["--file", "episodes.json", "--property", "note:x"],
            "error: the argument '--file <FILE>' cannot be used with '--property <PROPERTY>'\n",
        ),
        (
            vec!["--recording-id", "rec_one", "--metadata", "{}"],
            "--metadata is no longer supported; set episode custom properties with --property\n",
        ),
    ] {
        let output = Process::spawn(
            workspace
                .command("http://127.0.0.1:1")
                .args(["episodes", "add", "--project-id", "prj"])
                .args(&flags),
        )
        .finish();
        assert!(!output.status.success(), "{flags:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.starts_with(expected), "{flags:?}: {stderr}");
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn getting_an_episode_can_include_its_recordings() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/episodes/ep_one",
        r#"{"id":"ep_one","version":1,"latestVersion":1,"projectId":"prj_default","startTime":"2024-01-02T03:04:05Z","endTime":"2024-01-02T03:04:06Z","metadata":{},"recordings":[{"id":"rec_one","path":"one.mcap","start":"2024-01-02T03:04:05Z","end":"2024-01-02T03:04:06Z","available":false},{"id":"rec_two","path":"two.mcap","location":{"bucket":"robot-logs","path":"fleet/two.mcap"},"start":"2024-01-02T03:04:05Z","end":"2024-01-02T03:04:06Z","available":true}],"hasMissingRecordings":true,"createdAt":"2024-01-02T03:04:07Z"}"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "episodes",
            "get",
            "ep_one",
            "--include-recordings",
            "--format",
            "json",
        ],
    );
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[("include", "recordings")])
    );
    let episode: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(episode["id"], "ep_one");
    assert_eq!(episode["recordings"][0]["available"], false);
    assert!(episode["recordings"][0].get("location").is_none());
    assert_eq!(
        episode["recordings"][1]["location"],
        serde_json::json!({"bucket": "robot-logs", "path": "fleet/two.mcap"})
    );
    assert_eq!(episode["hasMissingRecordings"], true);
}

#[test]
#[ignore = "requires loopback sockets"]
fn coverage_without_a_device_summary_shows_its_device_id() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/data/coverage",
        r#"[{"deviceId":"dev_one","start":"2024-01-02T03:04:05Z","end":"2024-01-02T03:04:06Z","status":"imported"}]"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &["coverage", "list", "--format", "csv"],
    );
    assert_success(&output);
    server.finish();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Device ID,Device Name,Start,End,Status,Coverage Update Requested At,Import Status\n\
         dev_one,,2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,imported,,\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn coverage_is_filtered_by_recording_key_and_shows_pending_coverage_updates() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/data/coverage",
        r#"[{"deviceId":"dev_one","device":{"id":"dev_one","name":"Robot A","pendingCoverageUpdate":{"nextInvalidationRequestedAt":"2024-01-02T03:04:07Z"}},"start":"2024-01-02T03:04:05Z","end":"2024-01-02T03:04:06Z","status":"imported","importStatus":"complete"}]"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "coverage",
            "list",
            "--recording-key",
            " drive-1\r",
            "--tolerance",
            "14.25",
            "--format",
            "csv",
        ],
    );
    assert_success(&output);
    let query = query_pairs(&server.finish()[0]);
    assert_eq!(
        query.get("recordingKey").map(String::as_str),
        Some(" drive-1\r")
    );
    assert_eq!(query.get("tolerance").map(String::as_str), Some("14.25"));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Device ID,Device Name,Start,End,Status,Coverage Update Requested At,Import Status\n\
         dev_one,Robot A,2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,imported,2024-01-02T03:04:07Z,complete\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn lake_files_are_listed_by_device_and_time_range_or_by_recording_or_session() {
    let workspace = Workspace::new();
    for (args, expected) in [
        (
            vec![
                "--device-name",
                "Robot A",
                "--start",
                "2024-01-02",
                "--end",
                "2024-01-02T23:59:59Z",
                "--session-key",
                "drive-1",
                "--topic",
                "/camera",
            ],
            expected_pairs(&[
                ("siteId", "site_one"),
                ("deviceName", "Robot A"),
                ("start", "2024-01-02T00:00:00Z"),
                ("end", "2024-01-02T23:59:59Z"),
                ("sessionKey", "drive-1"),
                ("topic", "/camera"),
            ]),
        ),
        (
            vec!["--recording-id", "rec_one"],
            expected_pairs(&[("siteId", "site_one"), ("recordingId", "rec_one")]),
        ),
        (
            vec!["--device-id", "dev_one", "--session-id", "ses_one"],
            expected_pairs(&[
                ("siteId", "site_one"),
                ("deviceId", "dev_one"),
                ("sessionId", "ses_one"),
            ]),
        ),
    ] {
        let server = Server::new(vec![Reply::json(
            "GET",
            "/v1/lake-files",
            r#"[{"path":"lake/rec_one/camera.mcap","topics":["/camera","/camera/info"]},{"path":"lake/rec_one/imu.mcap","topics":["/imu"]}]"#,
        )]);
        let mut command = vec![
            "lake-files",
            "list",
            "--site-id",
            "site_one",
            "--format",
            "csv",
        ];
        command.extend(&args);
        let output = run(&workspace, &server, &command);
        assert_success(&output);
        assert_eq!(query_pairs(&server.finish()[0]), expected, "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "Path,Topics\n\
             lake/rec_one/camera.mcap,\"/camera, /camera/info\"\n\
             lake/rec_one/imu.mcap,/imu\n"
        );
    }
}

#[test]
fn lake_file_queries_are_limited_before_sending_a_request() {
    let workspace = Workspace::new();
    for args in [vec![], vec!["--session-id", "ses_one"]] {
        let mut command = vec!["lake-files", "list", "--site-id", "site_one"];
        command.extend(&args);
        let output =
            Process::spawn(workspace.command("http://127.0.0.1:1").args(&command)).finish();
        assert!(!output.status.success(), "{args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.starts_with(
                "error: the following required arguments were not provided:\n  <--device-id <DEVICE_ID>|--device-name <DEVICE_NAME>|--recording-id <RECORDING_ID>|--recording-key <RECORDING_KEY>>\n"
            ),
            "{args:?}: {stderr}"
        );
    }
    for (args, expected) in [
        (
            vec!["--device-id", "dev_one"],
            "--start and --end are required when listing by device without a recording or session\n",
        ),
        (
            vec!["--recording-id", "rec_one", "--start", "2024-01-02"],
            "both --start and --end must be specified, or neither\n",
        ),
        (
            vec![
                "--device-id",
                "dev_one",
                "--start",
                "2024-01-02",
                "--end",
                "2024-01-03T00:00:01Z",
            ],
            "--start and --end must be at most 24 hours apart\n",
        ),
    ] {
        let mut command = vec!["lake-files", "list", "--site-id", "site_one"];
        command.extend(&args);
        let output =
            Process::spawn(workspace.command("http://127.0.0.1:1").args(&command)).finish();
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            expected,
            "{args:?}"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn an_episode_in_a_dataset_is_not_deleted() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply {
        status: 409,
        ..Reply::json(
            "DELETE",
            "/v1/episodes/ep_one",
            r#"{"error":"Cannot delete an episode that belongs to a dataset"}"#,
        )
    }]);
    let output = run(&workspace, &server, &["episodes", "delete", "ep_one"]);
    server.finish();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Failed to delete episode: Cannot delete an episode that belongs to a dataset\n"
    );
}

#[test]
fn command_arguments_are_validated_before_sending_a_request() {
    let workspace = Workspace::new();
    for (args, expected) in [
        (
            vec!["export", "--recording-id", "rec", "--start", "2024-01-02T00:00:00Z"],
            "Failed to build request: both --start and --end must be specified, or neither\n",
        ),
        (
            vec!["export", "--recording-id", "rec", "--end", "2024-01-03T00:00:00Z"],
            "Failed to build request: both --start and --end must be specified, or neither\n",
        ),
        (
            vec!["export"],
            "Failed to build request: either recording-id/key, session-id/session-key, episode-id, or device-id/device-name with start/end are required\n",
        ),
        (
            vec!["export", "--recording-id", "rec", "--output-format", "mcap0"],
            "Export failed: invalid format: supply mcap, bag1, or json\n",
        ),
        (
            vec!["datasets", "add", "--name", "Highway"],
            "--project-id is required when creating a dataset\n",
        ),
        (
            vec!["datasets", "add", "--name", " ", "--project-id", "prj"],
            "--name cannot be empty\n",
        ),
        (vec!["datasets", "edit", "ds_one"], "Nothing to update\n"),
        (vec!["events", "edit", "evt_one"], "Nothing to update\n"),
        (
            vec!["events", "edit", "evt_one", "-p", "note:x", "--remove-property", "note"],
            "cannot set and remove property note in the same edit\n",
        ),
        (
            vec!["devices", "edit", "dev_one", "-p", "note:x", "--remove-property", "note"],
            "cannot set and remove property note in the same edit\n",
        ),
        (
            vec!["sessions", "edit", "ses_one", "-p", "note:x", "--remove-property", "note"],
            "cannot set and remove property note in the same edit\n",
        ),
        (
            vec!["events", "edit", "evt_one", "--metadata", "no-colon"],
            "Invalid metadata key/value pair: no-colon\n",
        ),
        (vec!["event-types", "edit", "evtt_one"], "Nothing to update\n"),
        (
            vec!["datasets", "edit", "ds_one", "--name", ""],
            "--name cannot be empty\n",
        ),
        (
            vec!["episodes", "add", "--recording-id", "rec_one"],
            "--project-id is required when creating an episode\n",
        ),
        (
            vec!["sessions", "add", "--key", "sim-1"],
            "--project-id is required when creating a session without a device or recordings\n",
        ),
        (
            vec![
                "episodes",
                "add",
                "--recording-id",
                "rec_one",
                "--start",
                "2024-01-02",
            ],
            "both --start and --end must be specified, or neither\n",
        ),
    ] {
        let output = Process::spawn(workspace.command("http://127.0.0.1:1").args(&args)).finish();
        assert!(!output.status.success(), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            expected,
            "{args:?}"
        );
    }
}

const DEVICE_PROPERTIES: &str = r#"[{"id":"cp_note","key":"note","label":"Note","resourceType":"device","valueType":"multiline-string","hasAssociatedData":false},{"id":"cp_tags","key":"tags","label":"Tags","resourceType":"device","valueType":"multi-enum","enumValues":["red","blue"],"hasAssociatedData":false},{"id":"cp_mode","key":"mode","label":"Mode","resourceType":"device","valueType":"enum","enumValues":["auto"],"hasAssociatedData":false}]"#;

#[test]
#[ignore = "requires loopback sockets"]
fn device_properties_are_looked_up_for_devices_and_sent_by_type() {
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json("GET", "/v1/custom-properties", DEVICE_PROPERTIES),
        Reply::json("POST", "/v1/devices", r#"{"id":"dev_new","name":"robot"}"#),
    ]);
    let output = run(
        &workspace,
        &server,
        &[
            "devices",
            "add",
            "--name",
            "robot",
            "-p",
            "note:line one\nline two",
            "-p",
            "tags:red",
            "-p",
            "tags:blue",
            "-p",
            "tags:red",
            "-p",
            "mode:auto",
        ],
    );
    assert_success(&output);
    let requests = server.finish();
    assert_eq!(
        query_pairs(&requests[0]),
        expected_pairs(&[("resourceType", "device")])
    );
    assert_eq!(
        json_body(&requests[1]),
        serde_json::json!({
            "name": "robot",
            "properties": {"note": "line one\nline two", "tags": ["red", "blue"], "mode": "auto"},
        })
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Device created: dev_new\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn editing_a_device_sends_only_the_fields_given() {
    let workspace = Workspace::new();
    for (flags, expected) in [
        (
            vec!["-p", "mode:auto"],
            serde_json::json!({"properties": {"mode": "auto"}}),
        ),
        (
            vec!["-p", "mode:auto", "--remove-property", "note"],
            serde_json::json!({"properties": {"mode": "auto", "note": null}}),
        ),
        (
            vec!["--remove-property", "note"],
            serde_json::json!({"properties": {"note": null}}),
        ),
        (
            vec!["--name", "renamed"],
            serde_json::json!({"name": "renamed"}),
        ),
        (
            vec![
                "--enabled=false",
                "--remote-access-enabled",
                "--retain-recordings-seconds",
                "0",
                "--auto-delete-after-import=true",
            ],
            serde_json::json!({
                "enabled": false,
                "remoteAccessEnabled": true,
                "retainRecordingsSeconds": 0,
                "autoDeleteAfterImport": true,
            }),
        ),
    ] {
        let mut replies = Vec::new();
        if flags[0] == "-p" {
            replies.push(Reply::json(
                "GET",
                "/v1/custom-properties",
                DEVICE_PROPERTIES,
            ));
        }
        replies.push(Reply::json(
            "PATCH",
            "/v1/devices/dev_one",
            r#"{"id":"dev_one","name":"robot"}"#,
        ));
        let server = Server::new(replies);
        let mut args = vec!["devices", "edit", "dev_one"];
        args.extend(&flags);
        let output = run(&workspace, &server, &args);
        assert_success(&output);
        assert_eq!(
            json_body(server.finish().last().unwrap()),
            expected,
            "{flags:?}"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn device_multi_enum_values_must_be_allowed() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/custom-properties",
        DEVICE_PROPERTIES,
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "devices",
            "edit",
            "dev_one",
            "-p",
            "tags:red",
            "-p",
            "tags:green",
        ],
    );
    assert_eq!(server.finish().len(), 1);
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Failed to edit device: invalid enum value: green\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn devices_list_sends_filters_and_renders_device_settings() {
    const DEVICES: &str = r#"[{"id":"dev_one","name":"robot","createdAt":"2024-01-02T03:04:05Z","updatedAt":"2024-01-02T03:04:06Z","projectId":"prj_one"},{"id":"dev_two","name":"rover","properties":{"model":"x1"},"createdAt":"2024-01-02T03:04:05Z","updatedAt":"2024-01-02T03:04:06Z","projectId":"prj_one","enabled":false,"remoteAccessEnabled":true,"retainRecordingsSeconds":3600,"autoDeleteAfterImport":false}]"#;
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("GET", "/v1/devices", DEVICES)]);
    let output = run(
        &workspace,
        &server,
        &[
            "devices",
            "list",
            "--format",
            "csv",
            "--query",
            "properties.model:x1",
            "--sort-by",
            "properties.model",
            "--sort-order",
            "desc",
        ],
    );
    assert_success(&output);
    let query = query_pairs(&server.finish()[0]);
    assert_eq!(
        query.get("query").map(String::as_str),
        Some("properties.model:x1")
    );
    assert_eq!(
        query.get("sortBy").map(String::as_str),
        Some("properties.model")
    );
    assert_eq!(query.get("sortOrder").map(String::as_str), Some("desc"));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "ID,Name,Custom Properties,Created At,Updated At,Project ID,Enabled,Remote Access Enabled,Retain Recordings Seconds,Auto Delete After Import\n\
         dev_one,robot,,2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,prj_one,,,,\n\
         dev_two,rover,\"{\"\"model\"\":\"\"x1\"\"}\",2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,prj_one,false,true,3600,false\n"
    );
}

const PROPERTY_INTERVALS: &str = r#"[{"id":"dpi_one","deviceId":"dev_one","key":"tags","value":["red","blue"],"start":"2026-01-01T00:00:00Z","end":"2026-02-01T00:00:00Z"},{"id":"dpi_two","deviceId":"dev_one","key":"note","value":"night run","start":"2026-02-01T00:00:00Z"}]"#;

#[test]
#[ignore = "requires loopback sockets"]
fn device_property_intervals_are_listed_and_fetched() {
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json(
            "GET",
            "/v1/devices/robot%2Fone/property-time-intervals",
            PROPERTY_INTERVALS,
        ),
        Reply::json(
            "GET",
            "/v1/devices/robot%2Fone/property-time-intervals/dpi_two",
            r#"{"id":"dpi_two","deviceId":"dev_one","key":"note","value":"night run","start":"2026-02-01T00:00:00Z"}"#,
        ),
    ]);
    let list = run(
        &workspace,
        &server,
        &[
            "devices",
            "property-intervals",
            "list",
            "robot/one",
            "--format",
            "csv",
            "--query",
            "tags:red",
            "--start",
            "2026-01-01",
            "--sort-by",
            "start",
            "--sort-order",
            "desc",
            "--project-id",
            "prj_one",
        ],
    );
    let get = run(
        &workspace,
        &server,
        &[
            "devices",
            "property-intervals",
            "get",
            "robot/one",
            "dpi_two",
            "--format",
            "json",
        ],
    );
    assert_success(&list);
    assert_success(&get);
    let requests = server.finish();
    assert_eq!(
        query_pairs(&requests[0]),
        expected_pairs(&[
            ("limit", "50"),
            ("projectId", "prj_one"),
            ("query", "tags:red"),
            ("sortBy", "start"),
            ("sortOrder", "desc"),
            ("start", "2026-01-01T00:00:00Z"),
        ])
    );
    assert_eq!(
        String::from_utf8_lossy(&list.stdout),
        "ID,Device ID,Key,Value,Start,End\n\
         dpi_one,dev_one,tags,\"[\"\"red\"\",\"\"blue\"\"]\",2026-01-01T00:00:00Z,2026-02-01T00:00:00Z\n\
         dpi_two,dev_one,note,night run,2026-02-01T00:00:00Z,\n"
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&get.stdout).unwrap(),
        serde_json::json!({
            "id": "dpi_two",
            "deviceId": "dev_one",
            "key": "note",
            "value": "night run",
            "start": "2026-02-01T00:00:00Z",
        })
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn missing_devices_and_property_intervals_are_named() {
    let workspace = Workspace::new();
    let not_found = |path: &'static str, error: &str| Reply {
        status: 404,
        ..Reply::json("GET", path, &format!(r#"{{"error":"{error}"}}"#))
    };
    let server = Server::new(vec![
        not_found(
            "/v1/devices/dev_gone/property-time-intervals",
            "Device not found",
        ),
        not_found(
            "/v1/devices/dev_gone/property-time-intervals/dpi_one",
            "Device not found",
        ),
        not_found(
            "/v1/devices/dev_one/property-time-intervals/dpi_gone",
            "Property time interval not found",
        ),
    ]);
    for (args, message) in [
        (vec!["list", "dev_gone"], "Device not found: dev_gone\n"),
        (
            vec!["get", "dev_gone", "dpi_one"],
            "Device not found: dev_gone\n",
        ),
        (
            vec!["get", "dev_one", "dpi_gone"],
            "Property time interval not found: dpi_gone\n",
        ),
    ] {
        let mut argv = vec!["devices", "property-intervals"];
        argv.extend(&args);
        let output = run(&workspace, &server, &argv);
        assert!(!output.status.success(), "{args:?}");
        assert_eq!(String::from_utf8_lossy(&output.stderr), message, "{args:?}");
    }
    assert_eq!(server.finish().len(), 3);
}

#[test]
#[ignore = "requires loopback sockets"]
fn property_time_intervals_are_updated_with_typed_values_or_unset() {
    const PATH: &str = "/v1/actions/devices/dev_one/update-property-time-interval";
    let workspace = Workspace::new();
    let no_content = || Reply {
        status: 204,
        ..Reply::json("POST", PATH, "")
    };
    let server = Server::new(vec![
        Reply::json("GET", "/v1/custom-properties", DEVICE_PROPERTIES),
        no_content(),
        no_content(),
    ]);
    let range = [
        "--start",
        "2026-01-01T08:00",
        "--end",
        "2026-01-01T09:00:00Z",
    ];
    let mut set = vec![
        "devices",
        "property-intervals",
        "update",
        "dev_one",
        "--key",
        "tags",
        "--value",
        "red",
        "--value",
        "blue",
    ];
    set.extend(range);
    let mut unset = vec![
        "devices",
        "property-intervals",
        "update",
        "dev_one",
        "--key",
        "mode",
        "--unset",
    ];
    unset.extend(range);
    let set = run(&workspace, &server, &set);
    let unset = run(&workspace, &server, &unset);
    assert_success(&set);
    assert_success(&unset);
    let requests = server.finish();
    assert_eq!(
        query_pairs(&requests[0]),
        expected_pairs(&[("resourceType", "device")])
    );
    assert_eq!(
        json_body(&requests[1]),
        serde_json::json!({
            "key": "tags",
            "value": ["red", "blue"],
            "start": "2026-01-01T08:00:00Z",
            "end": "2026-01-01T09:00:00Z",
        })
    );
    assert_eq!(
        json_body(&requests[2]),
        serde_json::json!({
            "key": "mode",
            "start": "2026-01-01T08:00:00Z",
            "end": "2026-01-01T09:00:00Z",
        })
    );
    assert_eq!(
        String::from_utf8_lossy(&set.stderr),
        "Property time interval updated: tags from 2026-01-01T08:00:00Z to 2026-01-01T09:00:00Z\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn single_value_properties_take_one_interval_value() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/custom-properties",
        DEVICE_PROPERTIES,
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "devices",
            "property-intervals",
            "update",
            "dev_one",
            "--key",
            "mode",
            "--value",
            "auto",
            "--value",
            "auto",
            "--start",
            "2026-01-01",
            "--end",
            "2026-01-02",
        ],
    );
    assert_eq!(server.finish().len(), 1);
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Failed to update property time interval: --value can be repeated only for multi-enum properties; mode takes one value\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn devices_are_fetched_and_deleted_by_name_or_id() {
    const DEVICE: &str = r#"{"id":"dev_one","name":"robot","properties":{"model":"x1"},"createdAt":"2024-01-02T03:04:05Z","updatedAt":"2024-01-02T03:04:06Z","projectId":"prj_one","enabled":true,"remoteAccessEnabled":false,"retainRecordingsSeconds":0,"autoDeleteAfterImport":true}"#;
    // createdAt and updatedAt are optional on a single-device response.
    const DEVICE_WITHOUT_TIMES: &str = r#"{"id":"dev_one","name":"robot","properties":{"model":"x1"},"projectId":"prj_one","enabled":true,"remoteAccessEnabled":false,"retainRecordingsSeconds":0,"autoDeleteAfterImport":true}"#;
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json("GET", "/v1/devices/robot", DEVICE),
        Reply::json("GET", "/v1/devices/dev_one", DEVICE_WITHOUT_TIMES),
        Reply::json("DELETE", "/v1/devices/robot", r#"{"id":"dev_one"}"#),
    ]);
    let csv = run(
        &workspace,
        &server,
        &["devices", "get", "robot", "--format", "csv"],
    );
    assert_success(&csv);
    assert_eq!(
        String::from_utf8_lossy(&csv.stdout),
        "ID,Name,Custom Properties,Created At,Updated At,Project ID,Enabled,Remote Access Enabled,Retain Recordings Seconds,Auto Delete After Import\n\
         dev_one,robot,\"{\"\"model\"\":\"\"x1\"\"}\",2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,prj_one,true,false,0,true\n"
    );
    let json = run(
        &workspace,
        &server,
        &["devices", "get", "dev_one", "--format", "json"],
    );
    assert_success(&json);
    let device: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(device["id"], "dev_one");
    assert_eq!(device["properties"]["model"], "x1");
    assert_eq!(device["autoDeleteAfterImport"], true);
    assert!(device.get("createdAt").is_none(), "{device}");
    assert!(device.get("updatedAt").is_none(), "{device}");
    let deleted = run(&workspace, &server, &["devices", "delete", "robot"]);
    assert_success(&deleted);
    assert_eq!(
        String::from_utf8_lossy(&deleted.stderr),
        "Device deleted: robot\n"
    );
    assert_eq!(server.finish().len(), 3);
}

#[test]
fn device_names_cannot_be_empty() {
    let workspace = Workspace::new();
    for args in [
        vec!["devices", "add", "--name", "", "-p", "mode:auto"],
        vec![
            "devices",
            "edit",
            "dev_one",
            "--name",
            " ",
            "-p",
            "mode:auto",
        ],
    ] {
        let output = Process::spawn(workspace.command("http://127.0.0.1:1").args(&args)).finish();
        assert!(!output.status.success(), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "--name cannot be empty\n",
            "{args:?}"
        );
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn newly_scoped_commands_honor_defaults_and_explicit_empty_overrides() {
    let workspace = Workspace::new();
    for (args, method, path, in_body) in [
        (
            vec!["export", "--recording-id", "rec_one"],
            "POST",
            "/v1/data/stream",
            true,
        ),
        (
            vec!["attachments", "list"],
            "GET",
            "/v1/recording-attachments",
            false,
        ),
        (vec!["events", "list"], "GET", "/v1/events", false),
        (
            vec!["import-errors", "list"],
            "GET",
            "/v1/data/import-errors",
            false,
        ),
        (
            vec!["devices", "get", "dev_one"],
            "GET",
            "/v1/devices/dev_one",
            false,
        ),
        (
            vec!["devices", "delete", "dev_one"],
            "DELETE",
            "/v1/devices/dev_one",
            false,
        ),
        (
            vec![
                "events",
                "add",
                "--device-id",
                "dev_one",
                "--start",
                "2024-01-01T00:00:00Z",
                "--end",
                "2024-01-01T00:00:01Z",
            ],
            "POST",
            "/v1/events",
            true,
        ),
    ] {
        for (flag, expected) in [
            (Vec::new(), Some("prj_default")),
            (vec!["--project-id="], None),
            (vec!["--project-id", ""], None),
        ] {
            let server = Server::new(vec![Reply {
                status: 404,
                ..Reply::json(method, path, r#"{"message":"not found"}"#)
            }]);
            let mut command = workspace.command(&server.url);
            command
                .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_default")
                .args(&args)
                .args(&flag);
            let output = Process::spawn(&mut command).finish();
            assert!(!output.status.success());
            let request = &server.finish()[0];
            let project = if in_body {
                serde_json::from_str::<serde_json::Value>(request.split_once("\r\n\r\n").unwrap().1)
                    .unwrap()["projectId"]
                    .as_str()
                    .map(str::to_owned)
            } else {
                query_pairs(request).get("projectId").cloned()
            };
            assert_eq!(project.as_deref(), expected, "{args:?}, {flag:?}");
        }
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn unassigned_pending_imports_omit_project_defaults() {
    let workspace = Workspace::new();
    for flags in [vec![], vec!["--project-id="], vec!["--project-id", ""]] {
        let server = Server::new(vec![Reply::json("GET", "/v1/data/pending-imports", "[]")]);
        let output = Process::spawn(
            workspace
                .command(&server.url)
                .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_default")
                .args(["pending-imports", "list", "--without-project"])
                .args(&flags),
        )
        .finish();
        assert_success(&output);
        let query = query_pairs(&server.finish()[0]);
        assert_eq!(query.get("hasProjectId").map(String::as_str), Some("false"));
        assert!(!query.contains_key("projectId"));
    }
}

#[test]
fn unassigned_pending_imports_reject_conflicting_scope_before_a_request() {
    let workspace = Workspace::new();
    let output = Process::spawn(
        workspace
            .command("http://127.0.0.1:1")
            .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_default")
            .args(["pending-imports", "list", "--without-project"])
            .args(["--project-id", "prj_explicit"]),
    )
    .finish();
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "--without-project cannot be combined with a nonempty --project-id\n"
    );
}

#[test]
fn project_scope_debug_reports_each_resolution_source() {
    let workspace = Workspace::new();
    fs::write(
        workspace.0.join(".foxgloverc"),
        "default_project_id: prj_saved\n",
    )
    .unwrap();
    for (environment, legacy, flags, expected) in [
        (
            "",
            "",
            vec!["--project-id", "prj_flag"],
            "[DEBUG] Project scope: prj_flag (source: --project-id)\n",
        ),
        (
            "prj_environment",
            "prj_legacy",
            vec![],
            "[DEBUG] Project scope: prj_environment (source: FOXGLOVE_DEFAULT_PROJECT_ID)\n",
        ),
        (
            "",
            "prj_legacy",
            vec![],
            "warning: DEFAULT_PROJECT_ID is deprecated; set FOXGLOVE_DEFAULT_PROJECT_ID instead\n\
             [DEBUG] Project scope: prj_legacy (source: DEFAULT_PROJECT_ID)\n",
        ),
        (
            "",
            "",
            vec![],
            "[DEBUG] Project scope: prj_saved (source: default_project_id)\n",
        ),
    ] {
        let output = Process::spawn(
            workspace
                .command("http://127.0.0.1:1")
                .env("FOXGLOVE_DEFAULT_PROJECT_ID", environment)
                .env("DEFAULT_PROJECT_ID", legacy)
                .args([
                    "--debug",
                    "export",
                    "--recording-id",
                    "rec_one",
                    "--start",
                    "bad",
                ])
                .args(&flags),
        )
        .finish();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).starts_with(expected));
    }
    let output = Process::spawn(
        workspace
            .command("http://127.0.0.1:1")
            .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_environment")
            .args(["--debug", "pending-imports", "list", "--without-project"]),
    )
    .finish();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr)
        .starts_with("[DEBUG] Project scope: unscoped (source: --without-project)\n"));
    let unconfigured = Workspace::new();
    let output = Process::spawn(unconfigured.command("http://127.0.0.1:1").args([
        "--debug",
        "export",
        "--recording-id",
        "rec_one",
        "--start",
        "bad",
    ]))
    .finish();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr)
        .starts_with("[DEBUG] Project scope: unscoped (source: none)\n"));
}

#[test]
fn project_required_creation_reports_debug_scope() {
    let workspace = Workspace::new();
    for (command, args) in [
        ("datasets", vec!["--name", "test"]),
        ("episodes", vec!["--recording-id", "rec_one"]),
    ] {
        for flags in [vec![], vec!["--project-id="]] {
            let output = Process::spawn(
                workspace
                    .command("http://127.0.0.1:1")
                    .env("FOXGLOVE_DEFAULT_PROJECT_ID", "prj_default")
                    .args(["--debug", command, "add"])
                    .args(&args)
                    .args(&flags),
            )
            .finish();
            assert!(!output.status.success());
            let stderr = String::from_utf8_lossy(&output.stderr);
            let expected = if flags.is_empty() {
                "[DEBUG] Project scope: prj_default (source: FOXGLOVE_DEFAULT_PROJECT_ID)\n"
            } else {
                "[DEBUG] Project scope: unscoped (source: --project-id)\n"
            };
            assert!(stderr.starts_with(expected), "{command}: {stderr}");
            if !flags.is_empty() {
                assert!(stderr.contains("--project-id is required when creating"));
            }
        }
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn debug_logs_requests_and_redacts_signed_urls() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("GET", "/v1/extensions", "[]")]);
    let list = format!("[DEBUG] GET {}/v1/extensions -> 200 OK (", server.url);
    let output = Process::spawn(workspace.command(&server.url).args([
        "extensions",
        "list",
        "--format",
        "json",
        "--debug",
    ]))
    .finish();
    assert_success(&output);
    server.finish();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.starts_with(&list), "{stderr}");

    let server = Server::new(vec![
        Reply::json(
            "POST",
            "/v1/data/stream",
            r#"{"link":"{BASE_URL}/download?X-Amz-Signature=fixture-signature"}"#,
        ),
        Reply {
            body: recording(&[]),
            ..Reply::json("GET", "/download", "")
        },
    ]);
    let download = format!("[DEBUG] GET {}/download?<redacted> -> 200 OK (", server.url);
    let output = Process::spawn(
        workspace
            .command(&server.url)
            .args(["--debug", "export", "--recording-id", "rec"])
            .args(["--output-file", "output.mcap"]),
    )
    .finish();
    assert_success(&output);
    server.finish();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(&download), "{stderr}");

    let server = Server::new(vec![Reply::json(
        "POST",
        "/v1/data/stream",
        r#"{"link":"http://127.0.0.1:1/download?X-Amz-Signature=fixture-signature"}"#,
    )]);
    let output = Process::spawn(
        workspace
            .command(&server.url)
            .args(["--debug", "export", "--recording-id", "rec"])
            .args(["--output-file", "output.mcap"]),
    )
    .finish();
    assert!(!output.status.success());
    server.finish();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("[DEBUG] GET http://127.0.0.1:1/download?<redacted> -> failed ("),
        "{stderr}"
    );
    assert!(!stderr.contains("fixture-signature"), "{stderr}");
}

#[test]
#[ignore = "requires loopback sockets"]
fn upload_reports_the_request_id() {
    let workspace = Workspace::new();
    let data = recording(&[message(1, 1, vec![1])]);
    fs::write(workspace.0.join("fixture.mcap"), &data).unwrap();
    for filename in [None, Some("remote.mcap")] {
        let server = Server::new(vec![
            Reply::json(
                "POST",
                "/v1/data/upload",
                r#"{"link":"{BASE_URL}/storage/fixture","requestId":"req_fixture"}"#,
            ),
            Reply::json("PUT", "/storage/fixture", ""),
        ]);
        let mut args = vec!["upload", "--device-id", "dev_fixture", "fixture.mcap"];
        if let Some(filename) = filename {
            args.extend(["--filename", filename]);
        }
        let output = run(&workspace, &server, &args);
        assert_success(&output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let expected = if filename.is_some() {
            "\nUploaded fixture.mcap as remote.mcap (upload request ID: req_fixture)\n"
        } else {
            "\nUploaded fixture.mcap (upload request ID: req_fixture)\n"
        };
        assert!(stderr.ends_with(expected), "{stderr}");
        let requests = server.finish();
        assert_eq!(
            json_body(&requests[0]),
            serde_json::json!({
                "filename": filename.unwrap_or("fixture.mcap"),
                "deviceId": "dev_fixture",
            })
        );
        assert!(requests[1].ends_with(&*String::from_utf8_lossy(&data)));
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn table_ids_stay_on_one_line_and_piped_tables_do_not_wrap() {
    let workspace = Workspace::new();
    let body = format!(
        r#"[{{"id":"ext_0eXGTrKQ5BVPyZmG","name":"n","publisher":"p","displayName":"d","description":"{}"}}]"#,
        "word ".repeat(30).trim_end()
    );
    for columns in [None, Some("60")] {
        let server = Server::new(vec![Reply::json("GET", "/v1/extensions", &body)]);
        let mut command = workspace.command(&server.url);
        command.env_remove("COLUMNS").args(["extensions", "list"]);
        if let Some(columns) = columns {
            command.env("COLUMNS", columns);
        }
        let output = Process::spawn(&mut command).finish();
        assert_success(&output);
        server.finish();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let lines: Vec<_> = stdout.lines().collect();
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with(" ext_0eXGTrKQ5BVPyZmG ")),
            "{stdout}"
        );
        if columns.is_some() {
            assert!(lines.len() > 3, "{stdout}");
            assert!(
                lines.iter().all(|line| line.chars().count() <= 60),
                "{stdout}"
            );
        } else {
            assert_eq!(lines.len(), 3, "{stdout}");
        }
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn episode_exact_recording_set_is_comma_separated() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/episodes",
        r#"{"episodes":[]}"#,
    )]);
    assert_success(&run(
        &workspace,
        &server,
        &[
            "episodes",
            "list",
            "--exact-recording-ids",
            " rec_1 ,rec_2",
            "--exact-recording-ids",
            "rec_3",
            "--format",
            "json",
        ],
    ));
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[("exactRecordingIds", "rec_1,rec_2,rec_3"), ("limit", "50"),])
    );
    let server = Server::new(vec![]);
    let ids = (0..51)
        .map(|i| format!("rec_{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let output = run(
        &workspace,
        &server,
        &["episodes", "list", "--exact-recording-ids", &ids],
    );
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "--exact-recording-ids accepts at most 50 IDs\n"
    );
    server.finish();
}

#[test]
#[ignore = "requires loopback sockets"]
fn dataset_episode_pins_can_be_added_or_updated() {
    let workspace = Workspace::new();
    for (operation, version, response, summary) in [
        ("add", Some("3"), r#"{"added":1}"#, "Added 1 episode"),
        ("update", Some("3"), r#"{"updated":1}"#, "Updated 1 episode"),
        ("update", None, r#"{"updated":1}"#, "Updated 1 episode"),
        (
            "update",
            None,
            r#"{"updated":0}"#,
            "Updated 0 episodes (1 unchanged)",
        ),
    ] {
        let server = Server::new(vec![Reply::json(
            "PATCH",
            "/v1/datasets/ds_fixture/episodes",
            response,
        )]);
        let mut args = vec!["datasets", "episodes", operation, "ds_fixture", "ep_one"];
        if let Some(version) = version {
            args.extend(["--episode-version", version]);
        }
        let output = run(&workspace, &server, &args);
        assert_success(&output);
        let hint = if summary.contains("unchanged") {
            ""
        } else {
            "Run foxglove datasets commit ds_fixture to commit the draft as a new version.\n"
        };
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            format!("{summary}\n{hint}")
        );
        let reference = version.map_or_else(
            || serde_json::json!("ep_one"),
            |_| serde_json::json!({"id":"ep_one","version":3}),
        );
        assert_eq!(
            json_body(&server.finish()[0]),
            serde_json::json!({operation:[reference]})
        );
    }
    for operation in ["add", "update", "remove"] {
        let server = Server::new(vec![]);
        let ids: Vec<String> = (0..2001).map(|n| format!("ep_{n}")).collect();
        let mut args = vec!["datasets", "episodes", operation, "ds_fixture"];
        args.extend(ids.iter().map(String::as_str));
        let output = run(&workspace, &server, &args);
        assert!(!output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stderr), "At most 2000 episode IDs can be changed at once (got 2001). Split the IDs into more than one command.\n");
        server.finish();
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn site_tokens_are_listed_created_once_and_deleted() {
    let workspace = Workspace::new();
    let token = r#"{"id":"stkn_1","siteId":"site_1","createdAt":"2026-01-02T03:04:05Z"}"#;
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/site-tokens",
        &format!("[{token}]"),
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "site-tokens",
            "list",
            "--site-id",
            "site_1",
            "--format",
            "csv",
        ],
    );
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[("siteId", "site_1")])
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "ID,Site ID,Created At\nstkn_1,site_1,2026-01-02T03:04:05Z\n"
    );

    let created = r#"{"id":"stkn_2","siteId":"site_1","createdAt":"2026-01-02T03:04:05Z","token":"fox_st_fake"}"#;
    for (format, expected) in [
        (
            "csv",
            "ID,Site ID,Created At,Token\nstkn_2,site_1,2026-01-02T03:04:05Z,fox_st_fake\n"
                .to_owned(),
        ),
        ("json", format!("{created}\n")),
    ] {
        let server = Server::new(vec![Reply::json("POST", "/v1/site-tokens", created)]);
        let output = run(
            &workspace,
            &server,
            &[
                "site-tokens",
                "add",
                "--site-id",
                " site_1 ",
                "--format",
                format,
            ],
        );
        assert_success(&output);
        assert_eq!(
            json_body(&server.finish()[0]),
            serde_json::json!({"siteId": "site_1"})
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "Site token created. Save the token now; it is not shown again.\n"
        );
    }

    for created in [
        r#"{"id":"stkn_3","siteId":"site_1","createdAt":"2026-01-02T03:04:05Z"}"#,
        r#"{"id":"stkn_3","siteId":"site_1","createdAt":"2026-01-02T03:04:05Z","token":""}"#,
    ] {
        let server = Server::new(vec![Reply::json("POST", "/v1/site-tokens", created)]);
        let output = run(
            &workspace,
            &server,
            &["site-tokens", "add", "--site-id", "site_1"],
        );
        server.finish();
        assert!(!output.status.success(), "{created}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "", "{created}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "Site token stkn_3 was created, but the response did not include its value. Delete it with `foxglove site-tokens delete stkn_3` and try again.\n",
            "{created}"
        );
    }

    let server = Server::new(vec![Reply::json(
        "DELETE",
        "/v1/site-tokens/stkn_2",
        r#"{"success":true}"#,
    )]);
    let output = run(&workspace, &server, &["site-tokens", "delete", "stkn_2"]);
    assert_success(&output);
    server.finish();
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Site token deleted\n"
    );

    let server = Server::new(vec![]);
    let output = run(
        &workspace,
        &server,
        &["site-tokens", "add", "--site-id", " "],
    );
    assert!(!output.status.success());
    server.finish();
}

#[test]
#[ignore = "requires loopback sockets"]
fn pending_imports_accept_backfill_job_filter_and_sort() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json("GET", "/v1/data/pending-imports", "[]")]);
    assert_success(&run(
        &workspace,
        &server,
        &[
            "pending-imports",
            "list",
            "--site-backfill-job-id",
            "sbj_1",
            "--sort-by",
            "updatedAt",
            "--sort-order",
            "desc",
            "--format",
            "json",
        ],
    ));
    let query = query_pairs(&server.finish()[0]);
    assert_eq!(query["siteBackfillJobId"], "sbj_1");
    assert_eq!(query["sortBy"], "updatedAt");
    assert_eq!(query["sortOrder"], "desc");
}

#[test]
#[ignore = "requires loopback sockets"]
fn import_errors_send_filters_and_render_failed_imports() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply::json(
        "GET",
        "/v1/data/import-errors",
        r#"[{"createdAt":"2024-01-02T03:04:05Z","updatedAt":"2024-01-02T03:04:06Z","orgId":"org_1","filename":"drive.mcap","pipelineStage":"parse","requestId":"req_1","deviceId":null,"deviceName":"Robot A","siteId":"site_1","projectId":"prj_1","status":"error","error":"invalid chunk"}]"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &[
            "import-errors",
            "list",
            "--device-name",
            "Robot A",
            "--filename-matches",
            "drive*",
            "--error",
            "chunk",
            "--project-id",
            "prj_1",
            "--site-backfill-job-id",
            "sbj_1",
            "--sort-by",
            "updatedAt",
            "--sort-order",
            "desc",
            "--format",
            "csv",
        ],
    );
    assert_success(&output);
    assert_eq!(
        query_pairs(&server.finish()[0]),
        expected_pairs(&[
            ("deviceName", "Robot A"),
            ("error", "chunk"),
            ("filenameMatches", "drive*"),
            ("limit", "50"),
            ("projectId", "prj_1"),
            ("siteBackfillJobId", "sbj_1"),
            ("sortBy", "updatedAt"),
            ("sortOrder", "desc"),
        ])
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Created at,Updated at,Org ID,Filename,Pipeline stage,Request ID,Device ID,Device name,Import ID,Site ID,Project ID,Status,Error,Quarantined at\n\
         2024-01-02T03:04:05Z,2024-01-02T03:04:06Z,org_1,drive.mcap,parse,req_1,,Robot A,,site_1,prj_1,error,invalid chunk,\n"
    );
}

#[test]
#[ignore = "requires loopback sockets"]
fn episode_version_history_is_paginated_and_preserves_authors() {
    let workspace = Workspace::new();
    let server = Server::new(vec![Reply {
        headers: vec![("fg-pagination-next-cursor", "next")],
        ..Reply::json(
            "GET",
            "/v1/episodes/ep%231/versions",
            r#"{"versions":[{"version":2,"createdAt":"2026-01-01T00:00:00Z","creatorOrgMemberId":"member_1","changedFields":["properties"]}]}"#,
        )
    }]);
    let output = run(
        &workspace,
        &server,
        &[
            "episodes",
            "versions",
            "list",
            "ep#1",
            "--limit",
            "1",
            "--cursor",
            "-previous",
            "--format",
            "json",
        ],
    );
    assert_success(&output);
    let requests = server.finish();
    assert_eq!(
        query_pairs(&requests[0]),
        expected_pairs(&[("limit", "1"), ("cursor", "-previous")])
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["data"][0]["version"], 2);
    assert_eq!(value["data"][0]["creatorOrgMemberId"], "member_1");
    assert_eq!(value["data"][0]["changedFields"][0], "properties");
    assert_eq!(value["nextCursor"], "next");
    let server = Server::new(vec![Reply {
        status: 404,
        ..Reply::json(
            "GET",
            "/v1/episodes/ep_missing/versions",
            r#"{"error":"Episode not found"}"#,
        )
    }]);
    let output = run(
        &workspace,
        &server,
        &["episodes", "versions", "list", "ep_missing"],
    );
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Episode not found: ep_missing\n"
    );
    server.finish();
}

#[test]
#[ignore = "requires loopback sockets"]
fn topic_queries_select_historical_episode_versions() {
    let workspace = Workspace::new();
    for version in [None, Some("2")] {
        let server = Server::new(vec![Reply::json("GET", "/v1/data/topics", "[]")]);
        let mut args = vec!["topics", "list", "--episode-id", "ep_1", "--format", "json"];
        if let Some(version) = version {
            args.extend(["--episode-version", version]);
        }
        assert_success(&run(&workspace, &server, &args));
        let query = query_pairs(&server.finish()[0]);
        assert_eq!(query["episodeId"], "ep_1");
        assert_eq!(query.get("episodeVersion").map(String::as_str), version);
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn bulk_episode_edits_send_one_atomic_request_and_keep_result_order() {
    let workspace = Workspace::new();
    let edits = r#"{"episodes":[{"id":"ep_two","appliesToVersion":1,"properties":{"reviewer":null}},{"id":"ep_one","recordings":{"add":["rec_one"]}}]}"#;
    fs::write(workspace.0.join("edits.json"), edits).unwrap();
    let server = Server::new(vec![Reply::json(
        "PATCH",
        "/v1/episodes",
        r#"{"episodes":[{"id":"ep_two","version":2},{"id":"ep_one","version":3}]}"#,
    )]);
    let output = run(
        &workspace,
        &server,
        &["episodes", "edit-bulk", "edits.json", "--format", "json"],
    );
    assert_success(&output);
    let output: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        output["data"],
        serde_json::json!([{"id":"ep_two","version":2},{"id":"ep_one","version":3}])
    );
    let requests = server.finish();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        json_body(&requests[0]),
        serde_json::from_str::<serde_json::Value>(edits).unwrap()
    );

    let server = Server::new(vec![Reply {
        status: 409,
        ..Reply::json(
            "PATCH",
            "/v1/episodes",
            r#"{"error":"Version conflict","conflicts":[{"id":"ep_two","currentVersion":4}]}"#,
        )
    }]);
    let output = run(
        &workspace,
        &server,
        &["episodes", "edit-bulk", "edits.json", "--format", "json"],
    );
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert_eq!(String::from_utf8_lossy(&output.stderr), "Failed to edit episodes: Version conflict; ep_two: current version 4\nNo edits were applied. Get the conflicting episodes again and review their changes, then update appliesToVersion in the file before retrying.\n");
    assert_eq!(server.finish().len(), 1);
}

#[test]
#[ignore = "requires loopback sockets"]
fn resuming_a_dataset_redownloads_unverified_episode_versions() {
    let workspace = Workspace::new();
    let mut replies = dataset_replies(&[dataset_episode("ep_one", false)]);
    replies.extend(export_replies(episode_mcap()));
    let server = Server::new(replies);
    assert_success(&download_dataset(&workspace, &server, &[]));
    server.finish();
    for old_version in [None, Some(2)] {
        let mut manifest = download_manifest(&workspace);
        for episode in manifest["episodes"].as_array_mut().unwrap() {
            if let Some(version) = old_version {
                episode["version"] = serde_json::json!(version);
            } else {
                episode.as_object_mut().unwrap().remove("version");
            }
        }
        fs::write(
            workspace.0.join("Highway-merges-v4/manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let mut replies = dataset_replies(&[dataset_episode("ep_one", false)]);
        replies.extend(export_replies(episode_mcap()));
        let server = Server::new(replies);
        assert_success(&download_dataset(&workspace, &server, &[]));
        let requests = server.finish();
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.starts_with("POST /v1/data/stream "))
                .count(),
            1
        );
        assert_eq!(download_manifest(&workspace)["episodes"][0]["version"], 1);
    }
}

#[test]
#[ignore = "requires loopback sockets"]
fn project_members_are_added_and_removed() {
    let workspace = Workspace::new();
    let server = Server::new(vec![
        Reply::json(
            "PATCH",
            "/v1/projects/prj%2F1/members",
            r#"{"affectedMemberIds":["mem_1"]}"#,
        ),
        Reply::json(
            "PATCH",
            "/v1/projects/prj_1/members",
            r#"{"affectedMemberIds":[]}"#,
        ),
        Reply {
            status: 404,
            ..Reply::json(
                "PATCH",
                "/v1/projects/prj_1/members",
                r#"{"error":"Member not found"}"#,
            )
        },
    ]);
    let output = run(
        &workspace,
        &server,
        &["projects", "members", "add", "prj/1", "mem_1", "mem_2"],
    );
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Added 1 member to project prj/1: mem_1 (1 unchanged)\n"
    );
    let output = run(
        &workspace,
        &server,
        &["projects", "members", "remove", "prj_1", "mem_3"],
    );
    assert_success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Removed 0 members from project prj_1 (1 unchanged)\n"
    );
    let output = run(
        &workspace,
        &server,
        &["projects", "members", "add", "prj_1", "mem_unknown"],
    );
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Failed to add project members: Member not found\n"
    );
    let requests = server.finish();
    assert_eq!(
        json_body(&requests[0]),
        serde_json::json!({"action": "add", "memberIds": ["mem_1", "mem_2"]})
    );
    assert_eq!(
        json_body(&requests[1]),
        serde_json::json!({"action": "remove", "memberIds": ["mem_3"]})
    );

    let too_many: Vec<String> = (0..51).map(|index| format!("mem_{index}")).collect();
    let output = Process::spawn(
        workspace
            .command("http://127.0.0.1:1")
            .args(["projects", "members", "remove", "prj_1"])
            .args(&too_many),
    )
    .finish();
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "At most 50 member IDs can be changed at once (got 51). Split the IDs into more than one command.\n"
    );
}
