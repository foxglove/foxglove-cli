<!-- Generated from rust/src/cli.rs by `make docs`. Do not edit directly. -->

# `foxglove events add`

[Command reference](README.md) · [Parent command](events.md)

```text
Add an event to a device, recording, or session

Usage: foxglove events add [OPTIONS] --end <END> --start <START> <--device-id <DEVICE_ID>|--device-name <DEVICE_NAME>|--recording-id <RECORDING_ID>|--recording-key <RECORDING_KEY>|--session-id <SESSION_ID>|--session-key <SESSION_KEY>>

Options:
      --client-id <CLIENT_ID>
          Foxglove client ID

      --project-id <PROJECT_ID>
          Project ID (defaults to FOXGLOVE_DEFAULT_PROJECT_ID, then saved default_project_id; --project-id= bypasses defaults)

      --config <CONFIG>
          Config file

      --device-id <DEVICE_ID>
          Device ID

      --debug[=<DEBUG>]
          Print debug diagnostics, including HTTP requests, to stderr

          [default: false]

      --device-name <DEVICE_NAME>
          Device name in the event's project

      --recording-id <RECORDING_ID>
          Recording ID

      --recording-key <RECORDING_KEY>
          Recording key in the event's project

      --session-id <SESSION_ID>
          Session ID

      --session-key <SESSION_KEY>
          Session key in the event's project

      --end <END>
          End of event (inclusive, ISO 8601) (required)

      --event-type-id <EVENT_TYPE_ID>
          Associated event type ID

  -m, --metadata <METADATA>
          Metadata colon-separated key/value pair

  -p, --property <PROPERTY>
          Custom property colon-separated key/value pair; repeat a multi-enum key to set its full list of values

      --start <START>
          Start of event (ISO 8601) (required)

  -h, --help
          Print help

Example: foxglove events add --project-id prj_123 --session-key run-42 --start 2026-01-01T00:00:00Z --end 2026-01-01T00:00:01Z
```
