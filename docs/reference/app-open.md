<!-- Generated from rust/src/cli.rs by `make docs`. Do not edit directly. -->

# `foxglove app open`

[Command reference](README.md) · [Parent command](app.md)

```text
Start the desktop app, or open a file in it, and wait until the app is ready. Prints the ready app tabs and, when there is one answer, the ID of the tab to use.

Usage: foxglove app open [OPTIONS] [FILE]

Arguments:
  [FILE]
          Recording or extension file to open

Options:
      --client-id <CLIENT_ID>
          Foxglove client ID

      --timeout <SECONDS>
          How long to wait until the app is ready (1-3600)

          [default: 60]

      --config <CONFIG>
          Config file

      --debug[=<DEBUG>]
          Print debug diagnostics, including HTTP requests, to stderr

          [default: false]

  -h, --help
          Print help (see a summary with '-h')
```
