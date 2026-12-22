<!-- Generated from rust/src/cli.rs by `make docs`. Do not edit directly. -->

# `foxglove datasets episodes edit`

[Command reference](README.md) · [Parent command](datasets-episodes.md)

```text
Add, update, and remove episodes in one dataset draft edit. For --add and --update, ID sends a plain episode ID, ID=VERSION selects a specific version, and ID=latest requests the latest version explicitly. A plain --add ID leaves an existing member's version selected and restores the committed version of a pending removal. --add ID=latest requires the episode to be absent from the draft.

Usage: foxglove datasets episodes edit [OPTIONS] <--add <ID[=VERSION]>|--update <ID[=VERSION]>|--remove <ID>> <DATASET_ID>

Arguments:
  <DATASET_ID>


Options:
      --add <ID[=VERSION]>
          Episode to add; repeat for more

      --client-id <CLIENT_ID>
          Foxglove client ID

      --config <CONFIG>
          Config file

      --update <ID[=VERSION]>
          Episode version to update; repeat for more

      --debug[=<DEBUG>]
          Print debug diagnostics, including HTTP requests, to stderr

          [default: false]

      --remove <ID>
          Episode ID to remove; repeat for more

  -h, --help
          Print help (see a summary with '-h')
```
