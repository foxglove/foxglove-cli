<!-- Generated from rust/src/cli.rs by `make docs`. Do not edit directly. -->

# `foxglove sessions manifest set`

[Command reference](README.md) · [Parent command](sessions-manifest.md)

```text
Create or replace a manifest and print the saved manifest as JSON

Usage: foxglove sessions manifest set [OPTIONS] <--previous-revision <REVISION>|--if-missing> <SESSION_ID_OR_KEY> <FILE>

Arguments:
  <SESSION_ID_OR_KEY>


  <FILE>
          JSON file with expected recordings, e.g. {"items":[{"filename":"drive.mcap"},{"recordingKey":"front-camera"}]}

Options:
      --client-id <CLIENT_ID>
          Foxglove client ID

      --project-id <PROJECT_ID>
          Project ID (defaults to FOXGLOVE_DEFAULT_PROJECT_ID, then saved default_project_id; --project-id= bypasses defaults)

      --config <CONFIG>
          Config file

      --previous-revision <REVISION>
          Replace the manifest only if its current revision matches

      --debug[=<DEBUG>]
          Print debug diagnostics, including HTTP requests, to stderr

          [default: false]

      --if-missing
          Create only if the session has no manifest

  -h, --help
          Print help
```
