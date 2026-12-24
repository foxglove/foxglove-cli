use serde_json::{json, Value};

use super::support::fake_app::{descriptor, listening, write_descriptor, Answer, FakeApp};
use super::*;

const TAB_FIELD: &str = "__mcp_app_tab_id";

/// Tools in the shape that the app sends.
fn tools() -> Value {
    let tool = |name: &str, properties: Value, output: Value| {
        json!({
            "name": name,
            "description": format!("Run {name}, e.g. now. A second sentence."),
            "inputSchema": { "type": "object", "properties": properties, "required": [] },
            "annotations": { "readOnlyHint": true },
            "_meta": { "foxglove.dev/cli": { "output": output } },
        })
    };
    let tab = json!({ TAB_FIELD: { "type": "string" } });
    json!([
        tool("client__echo", json!({
            TAB_FIELD: { "type": "string" },
            "text": { "type": "string", "description": "Any text. More about it." },
            "count": { "type": "integer" },
            "ratio": { "type": "number" },
            "on": { "type": "boolean" },
            "mode": { "type": "string", "enum": ["fast", "slow"] },
            "items": { "type": "array" },
        }), Value::Null),
        { "name": "client__get_skills", "description": "List skills.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "client__broken", "inputSchema": "text" },
        tool("client__capture_view", tab.clone(), json!({ "kind": "image", "description": "Save the PNG." })),
        tool("client__get_script", tab.clone(), json!({ "kind": "json", "path": "sourceCode" })),
        tool("client__get_layout", tab.clone(), json!({ "kind": "json", "path": "layoutData" })),
        tool("client__record_video", tab.clone(), json!({ "kind": "job", "tool": "client__get_video_recording", "idField": "jobId" })),
        tool("client__get_video_recording", tab.clone(), json!({ "kind": "download", "path": "video.url" })),
        tool("client__future", tab, json!({ "kind": "hologram" })),
    ])
}

fn app(workspace: &Workspace, args: &[&str]) -> Output {
    Process::spawn(
        workspace
            .command("http://127.0.0.1:1")
            .arg("app")
            .args(args),
    )
    .finish()
}

fn stdout_json(output: &Output) -> Value {
    assert_success(output);
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Check the exit code and that stderr has each text. A failure prints nothing on stdout.
fn assert_failure(output: &Output, code: i32, texts: &[&str]) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    for text in texts {
        assert!(stderr.contains(text), "{text:?} is not in {stderr}");
    }
}

fn status(tabs: &Value) -> Value {
    json!({
        "view": "/view",
        "name": "Visualization",
        "account": { "email": "me@example.test", "organization": "Example" },
        "data": { "appVersion": "2.60.0", "sourceState": { "presence": "PRESENT" } },
        "appTabs": tabs,
    })
}

fn tab(id: &str) -> Value {
    json!({ "tabId": id, "title": format!("Tab {id}"), "isActive": id == "b", "windowId": 1, "windowFocused": true })
}

#[test]
fn app_is_offered_only_when_a_desktop_app_is_available() {
    let workspace = Workspace::new();
    // Read the output while the command runs, because a completion script can fill a pipe.
    let run = |args: &[&str]| {
        workspace
            .command("http://127.0.0.1:1")
            .args(args)
            .output()
            .unwrap()
    };
    let shells = ["bash", "fish", "powershell", "zsh"];
    let without_app = shells.map(|shell| run(&["completion", shell]).stdout);
    let help = run(&["--help"]).stdout;
    assert!(!String::from_utf8_lossy(&help).contains("Control the Foxglove desktop app"));
    for args in [
        &["app"][..],
        &["app", "--help"],
        &["help", "app", "tool"],
        &[
            "--config",
            "x",
            "app",
            "tool",
            "capture_view",
            "--output",
            "x.png",
        ],
    ] {
        assert_failure(
            &run(args),
            3,
            &["https://foxglove.dev/download", "open it once"],
        );
    }
    assert_eq!(run(&["config", "app"]).status.code(), Some(1));

    write_descriptor(&workspace, &descriptor("closed"));
    assert!(String::from_utf8_lossy(&run(&["--help"]).stdout)
        .contains("Control the Foxglove desktop app"));
    let tool_help = run(&["app", "tool", "--help"]);
    assert_success(&tool_help);
    assert!(String::from_utf8_lossy(&tool_help.stdout).contains("Usage: foxglove app tool"));
    for (shell, without_app) in shells.iter().zip(without_app) {
        let without_app = String::from_utf8(without_app).unwrap();
        let with_app = String::from_utf8(run(&["completion", shell]).stdout).unwrap();
        assert!(
            !without_app.contains("Control the Foxglove desktop app"),
            "{shell}"
        );
        assert!(with_app.len() > without_app.len(), "{shell}");
    }
}

#[test]
fn an_unusable_descriptor_says_what_to_do() {
    let workspace = Workspace::new();
    let mut moved = descriptor("closed");
    moved["executablePath"] = "/no/such/app".into();
    for (value, text) in [
        (json!("text"), "Failed to read"),
        (
            json!({ "schemaVersion": 1, "state": "unknown" }),
            "Failed to read",
        ),
        (json!({ "schemaVersion": 2 }), "Update the Foxglove CLI"),
        (moved, "is not at /no/such/app"),
    ] {
        write_descriptor(&workspace, &value);
        assert_failure(&app(&workspace, &["status"]), 3, &[text]);
    }
}

#[test]
#[ignore = "requires local sockets"]
fn each_state_of_a_closed_app_has_its_own_message() {
    let workspace = Workspace::new();
    let stale = FakeApp::start_without_descriptor(&workspace, tools(), |_, _| Answer::Close);
    let endpoint = stale.endpoint.clone();
    // On Unix this leaves a socket file that refuses connections, as a crash does.
    drop(stale);
    let mut error = descriptor("error");
    error["error"] = "The path is too long.".into();
    for (value, texts) in [
        (
            descriptor("closed"),
            &["not running", "foxglove app open"][..],
        ),
        (
            listening(&workspace, &endpoint),
            &["not running", "foxglove app open"],
        ),
        (
            descriptor("disabled"),
            &["not allowed", "Allow the CLI to control the app"],
        ),
        (error, &["The path is too long.", "quit it"]),
    ] {
        write_descriptor(&workspace, &value);
        for args in [&["status"][..], &["tool"], &["tool", "echo", "--help"]] {
            assert_failure(&app(&workspace, args), 3, texts);
        }
    }
    for state in ["disabled", "error"] {
        write_descriptor(&workspace, &descriptor(state));
        assert_failure(&app(&workspace, &["open"]), 3, &[]);
    }
}

#[test]
#[ignore = "requires local sockets"]
fn tool_inputs_come_from_json_files_stdin_and_fields() {
    let workspace = Workspace::new();
    let fake = FakeApp::start(&workspace, tools(), |_, arguments| {
        Answer::ok(json!({ "got": arguments }))
    });
    fs::write(
        workspace.0.join("input.json"),
        "\u{feff}{\"text\":\"file\",\"count\":1}",
    )
    .unwrap();
    fs::write(workspace.0.join("text.txt"), "\u{feff}line one\nline two\n").unwrap();
    for (args, expected) in [
        (
            &["--input", r#"{"text":"inline"}"#][..],
            json!({ "text": "inline" }),
        ),
        (
            &["--input", "@input.json", "--field", "count=2"],
            json!({ "text": "file", "count": 2 }),
        ),
        (
            &[
                "--field",
                "text=12",
                "--field",
                "ratio=-0.5",
                "--field",
                "on=true",
                "--field",
                "items=[1,\"a\"]",
            ],
            json!({ "text": "12", "ratio": -0.5, "on": true, "items": [1, "a"] }),
        ),
        (
            &["--field", "text=@text.txt"],
            json!({ "text": "line one\nline two\n" }),
        ),
        (&["--field", "text=@@home=1"], json!({ "text": "@home=1" })),
        (&["--tab", "t-1"], json!({ TAB_FIELD: "t-1" })),
    ] {
        let output = app(&workspace, &[&["tool", "echo"], args].concat());
        assert_eq!(stdout_json(&output), json!({ "got": expected }), "{args:?}");
    }

    let mut command = workspace.command("http://127.0.0.1:1");
    command
        .args(["app", "tool", "client__echo", "--input", "-"])
        .stdin(fs::File::open(workspace.0.join("input.json")).unwrap());
    let output = Process::spawn(&mut command).finish();
    assert_eq!(stdout_json(&output)["got"]["text"], "file");

    fake.take_calls();
    for (args, text) in [
        (&["echo", "--input", "[]"][..], "must be a JSON object"),
        (
            &["echo", "--input", "input.json"],
            "`--input \"@input.json\"`",
        ),
        (&["echo", "--field", "count=x"], "must be an integer"),
        (
            &["echo", "--field", "other=1"],
            "Its inputs are: count, items",
        ),
        (&["echo", "--field", "__mcp_app_tab_id=t"], "Use --tab"),
        (&["get_skills", "--tab", "t"], "does not act on a tab"),
        (&["capture_veiw"], "Similar tools: capture_view"),
    ] {
        assert_failure(&app(&workspace, &[&["tool"], args].concat()), 1, &[text]);
    }
    let huge = format!("{{\"text\":\"{}\"}}", "a".repeat(10 * 1024 * 1024));
    fs::write(workspace.0.join("huge.json"), huge).unwrap();
    assert_failure(
        &app(&workspace, &["tool", "echo", "--input", "@huge.json"]),
        1,
        &["too large"],
    );
    assert_eq!(fake.take_calls(), []);
}

#[test]
#[ignore = "requires local sockets"]
fn tools_are_listed_and_described_without_the_prefix_of_the_app() {
    let workspace = Workspace::new();
    let _fake = FakeApp::start(&workspace, tools(), |_, _| Answer::Close);
    let list = app(&workspace, &["tool", "--format", "csv"]);
    assert_success(&list);
    let list = String::from_utf8(list.stdout).unwrap();
    assert!(
        list.starts_with("Name,Description\necho,\"Run echo, e.g. now.\"\n"),
        "{list}"
    );

    let help = app(&workspace, &["tool", "echo", "--help"]);
    assert_success(&help);
    let help = String::from_utf8(help.stdout).unwrap();
    for text in [
        "A second sentence.",
        "  text (string)  Any text.\n",
        "  mode (string: fast, slow)\n",
        "  --tab <TAB_ID>",
    ] {
        assert!(help.contains(text), "{text:?} is not in {help}");
    }
    assert!(!help.contains(TAB_FIELD));
    let help = app(&workspace, &["tool", "capture_view", "-h"]);
    assert!(String::from_utf8_lossy(&help.stdout).contains("--output <FILE>  Save the PNG."));

    let schema = stdout_json(&app(
        &workspace,
        &["tool", "capture_view", "--help", "--json"],
    ));
    assert_eq!(schema["inputSchema"]["properties"], json!({}));
    assert_eq!(schema["output"]["kind"], "image");
    let recording = app(&workspace, &["tool", "record_video", "--help", "--json"]);
    let recording = stdout_json(&recording);
    assert_eq!(recording["name"], "record_video");
    assert_eq!(recording["output"]["tool"], "get_video_recording");
    let broken = stdout_json(&app(&workspace, &["tool", "broken", "--help", "--json"]));
    assert_eq!(broken["inputSchema"], "text");
}

#[test]
#[ignore = "requires local sockets"]
fn a_result_names_tools_without_the_prefix_and_keeps_user_data() {
    let workspace = Workspace::new();
    let _fake = FakeApp::start(&workspace, tools(), |_, _| {
        Answer::ok(json!({ "hints": ["Call client__echo."], "text": "client__echo" }))
    });
    assert_eq!(
        stdout_json(&app(&workspace, &["tool", "echo"])),
        json!({ "hints": ["Call echo."], "text": "client__echo" })
    );
}

#[test]
#[ignore = "requires local sockets"]
fn each_error_code_has_its_exit_code() {
    let workspace = Workspace::new();
    let _fake = FakeApp::start(&workspace, tools(), |_, arguments| {
        Answer::error(arguments["text"].as_str().unwrap())
    });
    for (error, code) in [
        ("NO_CONSUMER", 4),
        ("APP_NOT_ALLOWED", 4),
        ("APP_TAB_REQUIRED", 5),
        ("APP_TAB_NOT_FOUND", 5),
        ("TOOL_TIMEOUT", 6),
        ("PLAYBACK_FAILED", 1),
    ] {
        let output = app(
            &workspace,
            &["tool", "echo", "--field", &format!("text={error}")],
        );
        assert_failure(
            &output,
            code,
            &[
                &format!("{error}: It failed.\n"),
                "Hint: Call echo again.\n",
            ],
        );
    }
}

#[test]
#[ignore = "requires local sockets"]
fn a_bad_reply_is_a_clear_error() {
    // The CLI sends initialize, tools/list and tools/call, so the call has ID 3.
    let denied = json!({ "jsonrpc": "2.0", "id": 3, "error": {
        "code": -32001, "message": "denied", "data": { "error": "APP_NOT_ALLOWED", "message": "Not in this plan." }
    }});
    let no_error = json!({ "jsonrpc": "2.0", "id": 3, "result": { "content": [{ "type": "text", "text": "{}" }] } });
    let no_text = json!({ "jsonrpc": "2.0", "id": 3, "result": { "content": [] } });
    let answers = [
        (denied.to_string(), 4, "APP_NOT_ALLOWED: Not in this plan."),
        ("not JSON".to_owned(), 1, "cannot read"),
        ("{\"jsonrpc\":\"2.0\",\"id\":3}".to_owned(), 1, "no result"),
        (no_text.to_string(), 1, "no text block"),
        (no_error.to_string(), 1, "not valid"),
        (String::new(), 1, "The call may have run"),
    ];
    for (line, code, text) in answers {
        let workspace = Workspace::new();
        let _fake = FakeApp::start(&workspace, tools(), move |_, _| {
            if line.is_empty() {
                Answer::Close
            } else {
                Answer::Line(line.clone())
            }
        });
        assert_failure(&app(&workspace, &["tool", "echo"]), code, &[text]);
    }
}

#[test]
#[ignore = "requires local sockets"]
fn output_saves_the_file_that_each_tool_makes() {
    // One reply line is longer than the 10 MB that the app accepts for a request.
    const IMAGE_SIZE: usize = 9 * 1024 * 1024;

    let workspace = Workspace::new();
    // Each group of three zero bytes is `AAAA` in base64.
    let image = "AAAA".repeat(IMAGE_SIZE / 3);
    let fake = FakeApp::start(&workspace, tools(), move |name, _| match name {
        "client__capture_view" => Answer::Image(json!({ "width": 2 }), image.clone()),
        "client__get_script" => Answer::ok(json!({ "name": "s", "sourceCode": "a\nb" })),
        "client__get_layout" => Answer::ok(json!({ "layoutData": { "b": 1 }, "layoutId": "lay" })),
        _ => Answer::ok(json!({ "echo": [1] })),
    });
    let save = |tool: &str, file: &str| {
        let mut result = stdout_json(&app(&workspace, &["tool", tool, "--output", file]));
        let path = result["savedTo"].take();
        assert_eq!(
            fs::canonicalize(path.as_str().unwrap()).unwrap(),
            fs::canonicalize(workspace.0.join(file)).unwrap()
        );
        result
    };

    assert_eq!(
        save("capture_view", "shot.png"),
        json!({ "width": 2, "savedTo": null })
    );
    assert_eq!(
        fs::read(workspace.0.join("shot.png")).unwrap(),
        vec![0; IMAGE_SIZE]
    );
    assert_eq!(
        save("get_script", "s.ts"),
        json!({ "name": "s", "savedTo": null })
    );
    assert_eq!(fs::read(workspace.0.join("s.ts")).unwrap(), b"a\nb");
    assert_eq!(
        save("get_layout", "l.json"),
        json!({ "layoutId": "lay", "savedTo": null })
    );
    assert_eq!(
        fs::read(workspace.0.join("l.json")).unwrap(),
        b"{\n  \"b\": 1\n}\n"
    );
    assert_eq!(save("echo", "e.json"), json!({ "savedTo": null }));
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(workspace.0.join("e.json")).unwrap()).unwrap(),
        json!({ "echo": [1] })
    );

    let captured = stdout_json(&app(&workspace, &["tool", "capture_view"]));
    let temporary = std::path::PathBuf::from(captured["savedTo"].as_str().unwrap());
    assert!(temporary.is_absolute());
    assert_eq!(fs::metadata(&temporary).unwrap().len(), IMAGE_SIZE as u64);
    fs::remove_file(temporary).unwrap();
    assert_eq!(
        stdout_json(&app(&workspace, &["tool", "get_script"])),
        json!({ "name": "s", "sourceCode": "a\nb" })
    );

    fake.take_calls();
    let long_name = "x".repeat(300);
    for (tool, file, text) in [
        ("echo", "s.ts", "already exists"),
        ("echo", "missing/e.json", "does not exist"),
        ("echo", "missing/", "not a file name"),
        ("echo", &long_name, "Failed to write"),
        ("future", "f.bin", "Update the Foxglove CLI"),
    ] {
        let output = app(&workspace, &["tool", tool, "--output", file]);
        assert_failure(&output, 1, &[text]);
    }
    assert_eq!(fs::read(workspace.0.join("s.ts")).unwrap(), b"a\nb");
    assert_eq!(
        fake.take_calls(),
        [],
        "no tool runs when its result cannot be saved"
    );
}

#[test]
#[ignore = "requires local sockets"]
fn an_absent_value_saves_no_file() {
    let workspace = Workspace::new();
    let _fake = FakeApp::start(&workspace, tools(), |name, _| {
        Answer::ok(match name {
            "client__get_layout" => json!({ "layoutId": "lay" }),
            _ => json!({ "jobId": "job-1", "status": "recording" }),
        })
    });
    for (tool, texts) in [
        ("get_layout", &["no layoutData"][..]),
        ("get_video_recording", &["no video.url", "\"recording\""]),
        ("capture_view", &["no image"]),
    ] {
        let output = app(&workspace, &["tool", tool, "--output", "file"]);
        assert_failure(&output, 1, texts);
        assert!(!workspace.0.join("file").exists());
    }
}

fn video(url: &str) -> Value {
    json!({
        "jobId": "job-1", "status": "completed", "framesEncoded": 9, "totalFrames": 9,
        "video": { "url": url, "mimeType": "video/mp4" },
    })
}

/// A fake app with two tabs. The job exists only in tab `b`.
fn recording_app(
    workspace: &Workspace,
    mut progress: impl FnMut(usize) -> Answer + Send + 'static,
) -> FakeApp {
    let mut polls = 0;
    FakeApp::start(workspace, tools(), move |name, arguments| {
        if arguments[TAB_FIELD] != "b" {
            return Answer::error("APP_TAB_REQUIRED");
        }
        if name == "client__record_video" {
            return Answer::Envelope(json!({
                "ok": true, "data": { "jobId": "job-1", "status": "recording" }, "target": { "tabId": "b" }
            }));
        }
        polls += 1;
        progress(polls)
    })
}

#[test]
#[ignore = "requires local sockets"]
fn recording_a_video_waits_and_downloads_it_without_credentials() {
    let workspace = Workspace::new();
    let reply = Reply::json("GET", "/final.mp4", "video");
    let mut redirect = Reply::json("GET", "/signed.mp4", "").with_header("Location", "/final.mp4");
    redirect.status = 302;
    let server = Server::new(vec![redirect, reply]);
    let url = format!("{}/signed.mp4?signature=secret", server.url);
    let fake = recording_app(&workspace, move |polls| {
        Answer::ok(if polls == 1 {
            json!({ "jobId": "job-1", "status": "recording", "framesEncoded": 4, "totalFrames": 9 })
        } else {
            video(&url)
        })
    });
    let output = app(
        &workspace,
        &["tool", "record_video", "--tab", "b", "--output", "v.webm"],
    );
    let result = stdout_json(&output);
    assert_eq!(result["status"], "completed");
    assert!(result["savedTo"].as_str().unwrap().ends_with("v.webm"));
    assert_eq!(fs::read(workspace.0.join("v.webm")).unwrap(), b"video");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("recording: 4 of 9 frames"), "{stderr}");
    assert!(stderr.contains("Warning: v.webm has mp4 data"), "{stderr}");

    assert_eq!(
        fake.take_calls()[1],
        (
            "client__get_video_recording".to_owned(),
            json!({ "jobId": "job-1", "waitMs": 30000, TAB_FIELD: "b" })
        )
    );
    for request in server.finish() {
        let request = request.to_lowercase();
        assert!(!request.contains("authorization") && !request.contains("fixture"));
        assert!(!request.contains("referer"), "{request}");
    }
}

#[test]
#[ignore = "requires local sockets"]
fn a_download_that_fails_leaves_no_file_and_says_how_to_get_the_video() {
    let workspace = Workspace::new();
    let args = &["tool", "record_video", "--tab", "b", "--output", "v.mp4"];
    let recovery = "get_video_recording --field jobId=job-1 --tab b --output";
    let mut to_http =
        Reply::json("GET", "/v.mp4", "").with_header("Location", "http://example.test/v.mp4");
    to_http.status = 302;
    let mut expired = Reply::json("GET", "/v.mp4", "");
    expired.status = 403;
    for (reply, text) in [(to_http, "redirect"), (expired, "403")] {
        let workspace = Workspace::new();
        let server = Server::new(vec![reply]);
        let url = format!("{}/v.mp4?signature=secret", server.url);
        let _fake = recording_app(&workspace, move |_| Answer::ok(video(&url)));
        let output = app(&workspace, args);
        assert_failure(&output, 1, &[text, recovery]);
        assert!(!String::from_utf8_lossy(&output.stderr).contains("secret"));
        assert!(!workspace.0.join("v.mp4").exists());
        server.finish();
    }

    let _fake = recording_app(&workspace, |_| {
        Answer::ok(json!({ "jobId": "job-1", "status": "failed", "error": "The encoder stopped." }))
    });
    assert_failure(
        &app(&workspace, args),
        1,
        &["failed", "The encoder stopped."],
    );
}

#[cfg(all(unix, feature = "test-support"))]
#[test]
#[ignore = "requires local sockets"]
fn ctrl_c_during_a_recording_or_its_download_exits_with_130() {
    for downloading in [false, true] {
        let workspace = Workspace::new();
        let mut reply = Reply::json("GET", "/v.mp4", "partial");
        reply.stall = true;
        let server = downloading.then(|| Server::new(vec![reply]));
        let url = server
            .as_ref()
            .map(|server| format!("{}/v.mp4", server.url));
        let (sender, polled) = std::sync::mpsc::channel();
        let _fake = recording_app(&workspace, move |_| {
            sender.send(()).unwrap();
            url.as_ref()
                .map_or(Answer::Silence, |url| Answer::ok(video(url)))
        });
        let process = Process::spawn(workspace.command("http://127.0.0.1:1").args([
            "app",
            "tool",
            "record_video",
            "--tab",
            "b",
            "--output",
            "v.mp4",
        ]));
        polled
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        while downloading && !workspace.0.join("v.mp4").exists() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        process.interrupt();
        let output = process.finish();
        assert_failure(&output, 130, &["jobId: job-1", "--tab b"]);
        assert!(!workspace.0.join("v.mp4").exists());
    }
}

#[test]
#[ignore = "requires local sockets"]
fn status_reads_the_account_from_the_active_tab() {
    let workspace = Workspace::new();
    let fake = FakeApp::start(&workspace, tools(), |_, arguments| {
        let tabs = json!([tab("a"), tab("b")]);
        Answer::ok(if arguments == &json!({}) {
            json!({ "appTabs": tabs })
        } else {
            status(&tabs)
        })
    });
    let output = app(&workspace, &["status"]);
    assert_success(&output);
    let text = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "App version: 2.60.0",
        "Account: me@example.test",
        "Organization: Example",
        "Tab b",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    assert_eq!(fake.take_calls()[1].1, json!({ TAB_FIELD: "b" }));
    let result = stdout_json(&app(&workspace, &["status", "--format", "json"]));
    assert_eq!(result["account"]["organization"], "Example");
    assert_eq!(result["appTabs"][1]["tabId"], "b");
}

#[test]
#[ignore = "requires local sockets"]
fn open_without_a_file_does_nothing_when_the_app_is_ready() {
    let workspace = Workspace::new();
    let _fake = FakeApp::start(&workspace, tools(), |_, _| {
        Answer::ok(status(&json!([tab("a")])))
    });
    let result = stdout_json(&app(&workspace, &["open"]));
    assert_eq!(result["tabId"], "a");
    let output = app(&workspace, &["open", "missing.mcap"]);
    assert_failure(&output, 1, &["Failed to open missing.mcap"]);
}

/// Tests that start the app. On Linux the fake executable is a shell script that records how it
/// was started and puts a new descriptor in place.
#[cfg(target_os = "linux")]
mod start {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn install(workspace: &Workspace, before: &Value, after: &Value) {
        let script = workspace.0.join("Foxglove App");
        fs::write(
            &script,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > args\nenv > environment\n\
             ps -o pgid= -p $$ > group\necho $$ > pid\ncp after.json .foxglove/app.json\n",
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let with_script = |value: &Value| {
            let mut value = value.clone();
            value["executablePath"] = script.to_str().unwrap().into();
            value
        };
        fs::write(
            workspace.0.join("after.json"),
            with_script(after).to_string(),
        )
        .unwrap();
        write_descriptor(workspace, &with_script(before));
    }

    fn started(workspace: &Workspace) -> bool {
        // The script can still run when the CLI does not wait for the app.
        std::thread::sleep(std::time::Duration::from_millis(300));
        workspace.0.join("pid").exists()
    }

    fn read(workspace: &Workspace, file: &str) -> String {
        fs::read_to_string(workspace.0.join(file))
            .unwrap()
            .trim()
            .to_owned()
    }

    #[test]
    #[ignore = "requires local sockets"]
    fn a_closed_app_is_started_apart_from_the_cli() {
        let workspace = Workspace::new();
        let mut calls = 0;
        let fake = FakeApp::start_without_descriptor(&workspace, tools(), move |_, _| {
            calls += 1;
            if calls == 1 {
                Answer::error("TOOL_OUT_OF_CONTEXT")
            } else {
                Answer::ok(status(&json!([tab("a")])))
            }
        });
        install(
            &workspace,
            &descriptor("closed"),
            &listening(&workspace, &fake.endpoint),
        );
        let output = Process::spawn(
            workspace
                .command("http://127.0.0.1:1")
                .env("ELECTRON_RUN_AS_NODE", "1")
                .env("SNAP", "/snap")
                .env("FLATPAK_ID", "id")
                .args(["app", "open"]),
        )
        .finish();
        assert_eq!(stdout_json(&output)["tabId"], "a");
        assert_eq!(read(&workspace, "args"), "");
        assert_eq!(read(&workspace, "group"), read(&workspace, "pid"));
        let environment = read(&workspace, "environment");
        for name in ["ELECTRON_RUN_AS_NODE=", "SNAP=", "FLATPAK_ID="] {
            assert!(!environment.contains(&format!("\n{name}")), "{environment}");
        }
    }

    /// What one tab of the fake app reports on each check.
    type Checks = fn(usize) -> Option<(&'static str, &'static str)>;

    /// Open `drive.mcap` through a symlink, in an app that has the ready tab `old`. After the start
    /// `new` and `restored` are ready too. `restored` was open before, but it was still loading.
    fn open_recording(new: Checks, restored: Checks, timeout: &str) -> Output {
        let workspace = Workspace::new();
        let started = workspace.0.join("pid");
        let mut counts = BTreeMap::<String, usize>::new();
        let fake = FakeApp::start(&workspace, tools(), move |name, arguments| {
            let Some(id) = arguments[TAB_FIELD].as_str() else {
                return Answer::ok(json!({ "appTabs": if started.exists() {
                    json!([tab("old"), tab("restored"), tab("new")])
                } else {
                    json!([tab("old")])
                }}));
            };
            assert_ne!(id, "old", "a tab from before the start is not checked");
            let count = counts.entry(id.to_owned()).or_default();
            if name == "client__get_data_source_info" {
                *count += 1;
            }
            let Some((file, presence)) = (if id == "new" { new } else { restored })(*count) else {
                return Answer::error("NO_DATA_SOURCE");
            };
            if file == "silent" {
                return Answer::Silence;
            }
            Answer::ok(if name == "client__status" {
                json!({ "data": { "sourceState": { "presence": presence } }, "appTabs": [] })
            } else {
                json!({ "sources": [{ "name": file }] })
            })
        });
        fs::write(workspace.0.join("drive.mcap"), "").unwrap();
        std::os::unix::fs::symlink("drive.mcap", workspace.0.join("link.mcap")).unwrap();
        let state = listening(&workspace, &fake.endpoint);
        install(&workspace, &state, &state);
        let output = app(&workspace, &["open", "link.mcap", "--timeout", timeout]);
        assert!(read(&workspace, "args").ends_with("/drive.mcap"));
        output
    }

    #[test]
    #[ignore = "requires local sockets"]
    fn a_recording_is_open_when_a_new_tab_has_it() {
        const FILE: &str = "drive.mcap";
        let opens_later: Checks = |count| match count {
            1 => None,
            2 => Some((FILE, "INITIALIZING")),
            _ => Some((FILE, "PRESENT")),
        };
        for restored in [
            (|_| None) as Checks,
            |_| Some(("other.mcap", "PRESENT")),
            |_| Some(("other.mcap", "ERROR")),
            // A tab that never answers does not hide the tab after it.
            |_| Some(("silent", "")),
        ] {
            let output = open_recording(opens_later, restored, "40");
            let result = stdout_json(&output);
            assert_eq!(result["tabId"], "new");
            assert_eq!(result["appTabs"].as_array().unwrap().len(), 3);
        }
        let output = open_recording(|_| Some((FILE, "ERROR")), |_| None, "20");
        assert_failure(&output, 1, &["could not open drive.mcap"]);
        let output = open_recording(|_| None, |_| Some(("other.mcap", "PRESENT")), "1");
        assert_failure(
            &output,
            6,
            &["did not report drive.mcap as open", "No new tab"],
        );
    }

    #[test]
    #[ignore = "requires local sockets"]
    fn control_that_is_off_stops_the_command() {
        let workspace = Workspace::new();
        fs::write(workspace.0.join("drive.mcap"), "").unwrap();
        install(&workspace, &descriptor("disabled"), &descriptor("disabled"));
        assert_failure(&app(&workspace, &["open"]), 3, &["not allowed"]);
        assert!(!started(&workspace));
        let output = app(&workspace, &["open", "drive.mcap"]);
        assert_failure(&output, 3, &["not allowed"]);
        assert!(started(&workspace), "the file still opens");
    }

    #[test]
    #[ignore = "requires local sockets"]
    fn an_app_that_crashed_is_started_and_installs_an_extension() {
        let workspace = Workspace::new();
        let fake = FakeApp::start_without_descriptor(&workspace, tools(), |_, _| {
            Answer::ok(status(&json!([tab("a")])))
        });
        fs::write(workspace.0.join("panel.foxe"), "").unwrap();
        // The crashed app left a socket path that nothing listens on.
        install(
            &workspace,
            &listening(&workspace, "/no/such/app.sock"),
            &listening(&workspace, &fake.endpoint),
        );
        let output = app(&workspace, &["open", "panel.foxe"]);
        assert_eq!(stdout_json(&output)["tabId"], "a");
        assert!(read(&workspace, "args").ends_with("/panel.foxe"));
    }

    #[test]
    #[ignore = "requires local sockets"]
    fn a_result_that_cannot_change_ends_the_wait() {
        let workspace = Workspace::new();
        let fake = FakeApp::start_without_descriptor(&workspace, tools(), |_, _| {
            Answer::error("APP_NOT_ALLOWED")
        });
        for (after, code, text) in [
            (listening(&workspace, &fake.endpoint), 4, "APP_NOT_ALLOWED"),
            (descriptor("disabled"), 3, "not allowed"),
            (json!({ "schemaVersion": 2 }), 3, "Update the Foxglove CLI"),
        ] {
            install(&workspace, &descriptor("closed"), &after);
            // The harness stops the command before this timeout.
            let output = app(&workspace, &["open", "--timeout", "3600"]);
            assert_failure(&output, code, &[text]);
        }

        install(&workspace, &descriptor("closed"), &descriptor("closed"));
        let output = app(&workspace, &["open", "--timeout", "1"]);
        assert_failure(&output, 6, &["not ready within 1 s", "not running"]);
        assert!(!String::from_utf8_lossy(&output.stderr).contains("Hint"));
    }

    #[test]
    #[ignore = "requires local sockets"]
    fn a_file_without_read_permission_starts_nothing() {
        let workspace = Workspace::new();
        let recording = workspace.0.join("drive.mcap");
        fs::write(&recording, "").unwrap();
        fs::set_permissions(&recording, fs::Permissions::from_mode(0o000)).unwrap();
        // Permissions do not stop root.
        if fs::File::open(&recording).is_ok() {
            return;
        }
        install(&workspace, &descriptor("closed"), &descriptor("closed"));
        let output = app(&workspace, &["open", "drive.mcap"]);
        assert_failure(&output, 1, &["Permission denied"]);
        assert!(!started(&workspace));
    }

    #[test]
    #[ignore = "requires local sockets"]
    fn an_error_or_a_denied_connection_starts_nothing() {
        let workspace = Workspace::new();
        fs::write(workspace.0.join("drive.mcap"), "").unwrap();
        let fake = FakeApp::start_without_descriptor(&workspace, tools(), |_, _| Answer::Close);
        fs::set_permissions(&fake.endpoint, fs::Permissions::from_mode(0o000)).unwrap();
        let mut cases = vec![descriptor("error")];
        // Permissions do not stop root.
        if std::os::unix::net::UnixStream::connect(&fake.endpoint).is_err() {
            cases.push(listening(&workspace, &fake.endpoint));
        }
        for case in cases {
            install(&workspace, &case, &case);
            for args in [&["open"][..], &["open", "drive.mcap"]] {
                assert_failure(&app(&workspace, args), 3, &[]);
            }
            assert!(!started(&workspace));
        }
    }

    #[test]
    #[ignore = "requires local sockets"]
    fn an_app_with_no_ready_tab_gets_time_before_a_start() {
        let workspace = Workspace::new();
        let mut calls = 0;
        let fake = FakeApp::start_without_descriptor(&workspace, tools(), move |_, _| {
            calls += 1;
            if calls < 3 {
                Answer::error("NO_CONSUMER")
            } else {
                Answer::ok(status(&json!([tab("a")])))
            }
        });
        let state = listening(&workspace, &fake.endpoint);
        install(&workspace, &state, &state);
        assert_success(&app(&workspace, &["open"]));
        assert!(!started(&workspace));
    }
}

/// Another user can create a pipe with the name that a crashed app left in the descriptor.
#[cfg(windows)]
#[test]
#[ignore = "requires local sockets"]
fn a_pipe_of_another_process_gets_no_tool_call() {
    let workspace = Workspace::new();
    let fake = FakeApp::start(&workspace, tools(), |_, _| Answer::ok(json!({})));
    let mut value = listening(&workspace, &fake.endpoint);
    value["pid"] = 4.into();
    write_descriptor(&workspace, &value);
    assert_failure(&app(&workspace, &["tool", "echo"]), 3, &["not running"]);
    assert_eq!(fake.take_calls(), []);
}

/// The app must not hold the output pipes of the program that runs the CLI.
#[cfg(windows)]
#[test]
#[ignore = "requires local sockets"]
fn open_does_not_pass_its_output_pipes_to_the_app() {
    let workspace = Workspace::new();
    let directory = workspace.0.join("Foxglove App");
    fs::create_dir(&directory).unwrap();
    let source = workspace.0.join("app.rs");
    fs::write(
        &source,
        r#"fn main() {
            let args: Vec<String> = std::env::args().skip(1).collect();
            let directory = std::env::current_exe().unwrap().parent().unwrap().to_owned();
            std::fs::write(directory.join("args.tmp"), args.join("\n")).unwrap();
            std::fs::rename(directory.join("args.tmp"), directory.join("args")).unwrap();
            // The CLI stops waiting when it reads that the app does not allow it.
            let descriptor = directory.parent().unwrap().join(".foxglove").join("app.json");
            std::fs::rename(directory.join("disabled.json"), descriptor).unwrap();
            std::thread::sleep(std::time::Duration::from_secs(120));
        }"#,
    )
    .unwrap();
    let executable = directory.join("fake app.exe");
    assert!(std::process::Command::new("rustc")
        .arg(&source)
        .arg("-o")
        .arg(&executable)
        .status()
        .unwrap()
        .success());
    // The path of a PowerShell 7 module folder must not break the start.
    let modules = workspace.0.join("modules");
    let module = modules.join("Microsoft.PowerShell.Management");
    fs::create_dir_all(&module).unwrap();
    fs::write(
        module.join("Microsoft.PowerShell.Management.psm1"),
        "throw 'broken'",
    )
    .unwrap();
    let recording = workspace.0.join("my drive.mcap");
    fs::write(&recording, "").unwrap();
    let mut value = descriptor("closed");
    value["executablePath"] = executable.to_str().unwrap().into();
    write_descriptor(&workspace, &value);
    value["state"] = "disabled".into();
    fs::write(directory.join("disabled.json"), value.to_string()).unwrap();

    // PowerShell can need more than 15 s to start on a busy computer.
    let begin = std::time::Instant::now();
    let output = workspace
        .command("http://127.0.0.1:1")
        .env("PSModulePath", &modules)
        .args(["app", "open", "my drive.mcap", "--timeout", "90"])
        .output()
        .unwrap();
    assert_failure(&output, 3, &["not allowed to control"]);
    assert!(begin.elapsed() < std::time::Duration::from_secs(110));
    assert_eq!(
        fs::read_to_string(directory.join("args")).unwrap(),
        recording.to_str().unwrap()
    );
    // The fake app still runs, and Windows cannot remove a program that runs.
    let _ = std::process::Command::new("taskkill")
        .args(["/F", "/IM", "fake app.exe"])
        .output();
}
