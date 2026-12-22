<!-- Generated from rust/src/cli.rs by `make docs`. Do not edit directly. -->

# `foxglove events batch`

[Command reference](README.md) · [Parent command](events.md)

```text
Apply 1 to 50 event changes in one project. Supply a JSON object with one or more of the create, update, and delete arrays. If you omit projectId, the CLI uses your default project. To move an event, include its id and the destination resource in an update. If any operation fails, the API rolls back the batch.

Print the API response as JSON, preserving the order of events in each array.

Usage: foxglove events batch [OPTIONS] <FILE>

Arguments:
  <FILE>
          JSON request file, or - to read from standard input

Options:
      --client-id <CLIENT_ID>
          Foxglove client ID

      --config <CONFIG>
          Config file

      --debug[=<DEBUG>]
          Print debug diagnostics, including HTTP requests, to stderr

          [default: false]

  -h, --help
          Print help (see a summary with '-h')

Examples:
  foxglove events batch changes.json
  echo '{"projectId":"prj_1","create":[{"deviceName":"robot-1","start":"2026-01-05T12:00:00Z","end":"2026-01-05T12:00:05Z"}]}' | foxglove events batch -

For the fields in each array, see https://docs.foxglove.dev/api/events/batch-mutate-events
```
