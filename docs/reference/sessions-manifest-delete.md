<!-- Generated from rust/src/cli.rs by `make docs`. Do not edit directly. -->

# `foxglove sessions manifest delete`

[Command reference](README.md) · [Parent command](sessions-manifest.md)

```text
Delete a manifest while keeping the session's recordings

Usage: foxglove sessions manifest delete [OPTIONS] --previous-revision <REVISION> <SESSION_ID_OR_KEY>

Arguments:
  <SESSION_ID_OR_KEY>


Options:
      --client-id <CLIENT_ID>
          Foxglove client ID

      --project-id <PROJECT_ID>
          Project ID (defaults to FOXGLOVE_DEFAULT_PROJECT_ID, then saved default_project_id; --project-id= bypasses defaults)

      --config <CONFIG>
          Config file

      --previous-revision <REVISION>
          Delete the manifest only if its current revision matches

      --debug[=<DEBUG>]
          Print debug diagnostics, including HTTP requests, to stderr

          [default: false]

  -h, --help
          Print help
```
