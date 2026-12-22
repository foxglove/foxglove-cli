<!-- Generated from rust/src/cli.rs by `make docs`. Do not edit directly. -->

# `foxglove episodes add`

[Command reference](README.md) · [Parent command](episodes.md)

```text
Create episodes or return existing ones with matching windows, recordings, and properties. Supply an event or recording IDs for one episode, or use --file for a batch.

Usage: foxglove episodes add [OPTIONS] <--event-id <EVENT_ID>|--recording-id <RECORDING_ID>|--file <FILE>>

Options:
      --client-id <CLIENT_ID>
          Foxglove client ID

      --end <END>
          End of the episode window (ISO 8601); give with --start (default: the end of its recordings)

      --config <CONFIG>
          Config file

      --event-id <EVENT_ID>
          Use the event's time range and its recording or the overlapping recordings from its session or device. At least one completed, accessible recording must overlap the event. Cannot be combined with --start or --end.

      --debug[=<DEBUG>]
          Print debug diagnostics, including HTTP requests, to stderr

          [default: false]

      --file <FILE>
          JSON file with an episodes array of 1–2,000 entries

      --format <FORMAT>
          Render file results in table (default), JSON, or CSV format

          [possible values: table, json, csv]

      --project-id <PROJECT_ID>
          Project ID (required; defaults to FOXGLOVE_DEFAULT_PROJECT_ID, then saved default_project_id; cannot be empty)

      --recording-id <RECORDING_ID>
          Recording in the episode; repeat to add more

      --start <START>
          Start of the episode window (ISO 8601); give with --end (default: the start of its recordings)

  -p, --property <PROPERTY>
          Custom property colon-separated key/value pair; repeat a multi-enum key to set its full list of values

  -h, --help
          Print help (see a summary with '-h')
```
