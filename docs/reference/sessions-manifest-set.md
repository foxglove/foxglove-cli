<!-- Generated from rust/src/cli.rs by `make docs`. Do not edit directly. -->

# `foxglove sessions manifest set`

[Command reference](README.md) · [Parent command](sessions-manifest.md)

```text
Create or replace a manifest and print the saved manifest as JSON

Usage: foxglove sessions manifest set [OPTIONS] <SESSION_ID_OR_KEY> <FILE>

Arguments:
  <SESSION_ID_OR_KEY>


  <FILE>
          JSON from manifest get, or a JSON file with filename or recordingKey selectors in an items array. Files without a revision require --previous-revision or --if-missing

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
