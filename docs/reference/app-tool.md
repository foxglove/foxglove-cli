<!-- Generated from rust/src/cli.rs by `make docs`. Do not edit directly. -->

# `foxglove app tool`

[Command reference](README.md) · [Parent command](app.md)

```text
List, describe, or call the app's tools. Without NAME, lists the tools that the running app offers. With NAME and --help, describes that tool. Prints the result as JSON.

Usage: foxglove app tool [OPTIONS] [NAME]

Arguments:
  [NAME]
          Tool name, with or without the client__ prefix

Options:
      --client-id <CLIENT_ID>
          Foxglove client ID

      --format <FORMAT>
          Render the tool list in table, JSON, or CSV format

          [default: table]
          [possible values: table, json, csv]

      --config <CONFIG>
          Config file

      --input <JSON>
          Tool inputs as a JSON object, @file to read a file, or - to read standard input

      --debug[=<DEBUG>]
          Print debug diagnostics, including HTTP requests, to stderr

          [default: false]

      --field <NAME=VALUE>
          One tool input; repeat for more. Takes precedence over --input. Use NAME=@file to read the value from a file, and @@ for a value that starts with @

      --tab <TAB_ID>
          App tab to use, from `foxglove app status`; required when several tabs are open

  -o, --output <FILE>
          Save the result to a new file, such as the image of capture_view or the video of record_video

  -h, --help
          Print help, or the description and inputs of NAME

      --json
          With NAME and --help, print the full input schema as JSON
```
