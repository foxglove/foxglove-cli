<!-- Generated from rust/src/cli.rs by `make docs`. Do not edit directly. -->

# `foxglove events batch`

[Command reference](README.md) · [Parent command](events.md)

```text
Create, update, or delete up to 50 events in one project. The JSON file must contain at least one change in the create, update, or delete arrays. If you omit projectId, the CLI uses your default project. To move an event, include its id and the new device, recording, or session in the update.

If any change fails, the API rolls back the batch. Use --format json to print the full API response.

Usage: foxglove events batch [OPTIONS] <FILE>

Arguments:
  <FILE>
          JSON request file, or - to read from standard input

Options:
      --client-id <CLIENT_ID>
          Foxglove client ID

      --format <FORMAT>
          Render output in table, JSON, or CSV format

          [default: table]
          [possible values: table, json, csv]

      --config <CONFIG>
          Config file

      --debug[=<DEBUG>]
          Print debug diagnostics, including HTTP requests, to stderr

          [default: false]

  -h, --help
          Print help (see a summary with '-h')

Example: foxglove events batch changes.json

For the request fields, see https://docs.foxglove.dev/api/events/batch-mutate-events
```
