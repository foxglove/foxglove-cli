<!-- Generated from rust/src/cli.rs by `make docs`. Do not edit directly. -->

# `foxglove sessions manifest`

[Command reference](README.md) · [Parent command](sessions.md)

```text
Manage the expected recordings for a session

Usage: foxglove sessions manifest [OPTIONS] <COMMAND>

Commands:
  get     Get the manifest revision and recording statuses as JSON
  set     Create or replace a manifest and print the saved manifest as JSON
  delete  Delete a manifest while keeping the session's recordings
  help    Print this message or the help of the given subcommand(s)

Options:
      --client-id <CLIENT_ID>
          Foxglove client ID

      --config <CONFIG>
          Config file

      --debug[=<DEBUG>]
          Print debug diagnostics, including HTTP requests, to stderr

          [default: false]

  -h, --help
          Print help
```

## Subcommands

- [`foxglove sessions manifest get`](sessions-manifest-get.md)
- [`foxglove sessions manifest set`](sessions-manifest-set.md)
- [`foxglove sessions manifest delete`](sessions-manifest-delete.md)
