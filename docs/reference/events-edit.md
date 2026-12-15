<!-- Generated from rust/src/cli.rs by `make docs`. Do not edit directly. -->

# `foxglove events edit`

[Command reference](README.md) · [Parent command](events.md)

```text
Move an event or edit its time range, event type, metadata, or properties

Usage: foxglove events edit [OPTIONS] <EVENT_ID>

Arguments:
  <EVENT_ID>


Options:
      --client-id <CLIENT_ID>
          Foxglove client ID

      --device-id <DEVICE_ID>
          Device ID

      --config <CONFIG>
          Config file

      --device-name <DEVICE_NAME>
          Device name, scoped to the project

      --debug[=<DEBUG>]
          Print debug diagnostics, including HTTP requests, to stderr

          [default: false]

      --recording-id <RECORDING_ID>
          Recording ID

      --recording-key <RECORDING_KEY>
          Recording key, scoped to the project

      --session-id <SESSION_ID>
          Session ID

      --session-key <SESSION_KEY>
          Session key, scoped to the project

      --start <START>
          New start of the event (inclusive, ISO 8601)

      --end <END>
          New end of the event (inclusive, ISO 8601)

      --event-type-id <EVENT_TYPE_ID>
          Event type ID; the event must conform to the event type's schema

      --remove-event-type
          Remove the event's event type

  -m, --metadata <METADATA>
          Metadata colon-separated key/value pair; replaces all of the event's metadata, repeat for more pairs

      --clear-metadata
          Remove all of the event's metadata

  -p, --property <PROPERTY>
          Custom property colon-separated key/value pair; repeat a multi-enum key to set its full list of values

      --remove-property <REMOVE_PROPERTY>
          Remove a property assignment; repeat for more keys

  -h, --help
          Print help

Example: foxglove events edit evt_1 --recording-id rec_1
```
