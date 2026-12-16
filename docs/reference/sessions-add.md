<!-- Generated from rust/src/cli.rs by `make docs`. Do not edit directly. -->

# `foxglove sessions add`

[Command reference](README.md) · [Parent command](sessions.md)

```text
Create a session

Usage: foxglove sessions add [OPTIONS]

Options:
      --client-id <CLIENT_ID>
          Foxglove client ID

      --device-id <DEVICE_ID>
          Device ID (omit, with no --recording-id, for a session without a device)

      --config <CONFIG>
          Config file

      --recording-id <RECORDING_ID>
          Recording to add to the session; repeat for more. All must belong to one device, or all have no device. The session takes their device when --device-id is omitted

      --debug[=<DEBUG>]
          Print debug diagnostics, including HTTP requests, to stderr

          [default: false]

      --manifest <FILE>
          JSON file with expected recordings, e.g. {"items":[{"filename":"drive.mcap"},{"recordingKey":"front-camera"}]}

      --key <KEY>
          Session key, unique within the project (cannot start or end with whitespace)

      --project-id <PROJECT_ID>
          Project ID (defaults to FOXGLOVE_DEFAULT_PROJECT_ID, then saved default_project_id; --project-id= bypasses defaults)

  -p, --property <PROPERTY>
          Custom property colon-separated key/value pair; repeat a multi-enum key to set its full list of values

  -h, --help
          Print help
```
