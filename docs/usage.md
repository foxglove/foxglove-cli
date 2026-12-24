# Using the Foxglove CLI

[Documentation index](README.md) · [Command reference](reference/README.md)

- [Authentication](#authentication)
- [Lists and pagination](#lists-and-pagination)
- [Devices](#devices)
- [Device tokens](#device-tokens)
- [Projects](#projects)
- [Organization members](#organization-members)
- [Sites](#sites)
- [Custom properties](#custom-properties)
- [Uploads and recordings](#uploads-and-recordings)
- [Exports](#exports)
- [Events](#events)
- [Datasets and episodes](#datasets-and-episodes)
- [Extensions](#extensions)
- [Site tokens](#site-tokens)
- [Site notification tokens](#site-notification-tokens)
- [Layouts](#layouts)
- [Automations](#automations)
- [Desktop app](#desktop-app)
- [Shell autocompletion](#shell-autocompletion)

Create a [free Foxglove account](https://app.foxglove.dev/signup) to start importing and interacting with data.

## Authentication

Log in to your Foxglove account from the command line:

```
$ foxglove auth login
```

Alternatively, you can configure the tool to use a [Foxglove API key](https://docs.foxglove.dev/docs/organization-setup/settings/#api-keys):

```
$ foxglove auth configure-api-key
```

This will overwrite any previously set credential. Use the [API key settings page](https://app.foxglove.dev/~/settings/apikeys)
to add the capabilities you intend to use (e.g. `data.upload` for importing data, `data.stream` for exporting, etc.).

In CI, set `FOXGLOVE_BEARER_TOKEN` (and optionally `FOXGLOVE_BASE_URL`) instead; they take precedence over the config file.
`BEARER_TOKEN`, `BASE_URL`, and `AUTH_TYPE` are no longer read. The base URL must use `https` unless the host is loopback.
`FOXGLOVE_DEFAULT_PROJECT_ID` sets the default project; `DEFAULT_PROJECT_ID` still works but is deprecated.

## Lists and pagination

List commands that accept `--limit` return 50 results by default; pass `--limit`
(1-2000) to change the page size. With `--format json`, list output is an object
whose `data` array holds the results:

```
$ foxglove devices list --format json
    {"data":[{"id":"dev_mHH1Cp4gPybCPR8y","name":"Adrian's Robot",...}]}
```

When more results may exist, a hint on stderr says how to get the next page.
Datasets, dataset episodes, dataset versions, episodes, episode versions, and
`datasets versions compare` page with cursors: their JSON output includes
`nextCursor`, which you pass to `--cursor`. The other commands that accept
`--limit` page with `--offset`.

## Devices

Before importing data, you must first create a device:

```
$ foxglove devices add --name RobotA
    Device created: dev_drpLqjBZYUzus3gv
```

List all devices:

```
$ foxglove devices list
    |          ID          |        NAME        |      CREATED AT      |      UPDATED AT      |
    |----------------------|--------------------|----------------------|----------------------|
    | dev_mHH1Cp4gPybCPR8y | Adrian's Robot     | 2021-10-28T17:20:55Z | 2021-10-28T17:20:55Z |
    | dev_WEJUVEOVApoIpe1M | GPS                | 2021-11-01T17:38:55Z | 2021-11-01T17:38:55Z |
    | dev_drpLqjBZYUzus3gv | updog              | 2021-11-25T02:22:45Z | 2021-11-25T02:22:45Z |
    | dev_lwjzOMxryMmP3yXg | nuScenes-v1.0-mini | 2021-12-09T21:45:51Z | 2021-12-09T21:45:51Z |
```

Filter devices by custom property, and sort them with `--sort-by` and `--sort-order`:

```
$ foxglove devices list --query 'properties.location:sf' --sort-by name --sort-order asc
```

Change a device's settings. Boolean flags take an optional `=true` or `=false`:

```
$ foxglove devices edit dev_drpLqjBZYUzus3gv --enabled=false --retain-recordings-seconds 604800 --auto-delete-after-import
    Device updated: RobotA
$ foxglove devices edit dev_drpLqjBZYUzus3gv --property location:sf --remove-property owner
    Device updated: RobotA
```

Get one device by name or ID:

```
$ foxglove devices get RobotA --format json
```

Delete a device. The API refuses while the device still has associated data, so delete that data first:

```
$ foxglove devices delete RobotA
    Device deleted: RobotA
```

List the values a device's custom properties held over time, by device name or ID:

```
$ foxglove devices property-intervals list RobotA --query 'location:*' --start 2026-01-01
```

Record the value a property held over a past time range, or that it had none. Overlapping
intervals are split, trimmed, or removed; repeat `--value` for each value of a multi-enum
property:

```
$ foxglove devices property-intervals update RobotA --key location --value sf --start 2026-01-01 --end 2026-02-01
    Property time interval updated: location from 2026-01-01T00:00:00Z to 2026-02-01T00:00:00Z
$ foxglove devices property-intervals update RobotA --key location --unset --start 2026-02-01 --end 2026-03-01
```

## Device tokens

Device tokens authenticate a device to Foxglove. Create a token for a device; the token
itself is printed once, so store it when you create it:

```
$ foxglove device-tokens add --device-id dev_drpLqjBZYUzus3gv --format json
    Device token created: dt_2Zg4kXJmTvSE1F5a
    Store the token now; it is not shown again.
{"id":"dt_2Zg4kXJmTvSE1F5a","deviceId":"dev_drpLqjBZYUzus3gv","projectId":"prj_3x9Zm2Hq","enabled":true,"preapproved":true,"createdAt":"2024-05-01T12:00:00.000Z","token":"..."}
```

Without `--device-id`, the token can be used to create a new device in the project. List,
inspect, disable, and delete tokens:

```
$ foxglove device-tokens list --device-id dev_drpLqjBZYUzus3gv
$ foxglove device-tokens get dt_2Zg4kXJmTvSE1F5a
$ foxglove device-tokens edit dt_2Zg4kXJmTvSE1F5a --enabled=false
    Device token disabled: dt_2Zg4kXJmTvSE1F5a
$ foxglove device-tokens delete dt_2Zg4kXJmTvSE1F5a
    Device token deleted: dt_2Zg4kXJmTvSE1F5a
```

## Projects

Projects provide data isolation and access control to resources. See if your organization's
plan supports [Projects](https://docs.foxglove.dev/docs/projects).

List all projects:

```
$ foxglove projects list
    |          ID          |        NAME        | MEMBER COUNT | LAST RECORDING UPLOADED AT | INVITE ONLY |
    |----------------------|--------------------|--------------|----------------------------|-------------|
    | prj_mHH1Cp4gPybCPR8y |                    | 7            | 2021-10-28T17:20:55Z       | false       |
    | prj_WEJUVEOVApoIpe1M | My First Project   | 11           | 2021-11-01T17:38:55Z       | true        |
```

Members with the user role need to be added to an invite-only project to use it; organization
admins can access every project. Organization admins, or API keys with the
`projectMembers.update` capability, can add or remove up to 50 organization members at a time.
If any ID to add is not an organization member, no members are added. Members already in the
requested state are left unchanged:

```
$ foxglove projects members add prj_123 mem_1 mem_2
    Added 1 member to project prj_123: mem_1 (1 unchanged)
$ foxglove projects members remove prj_123 mem_1
    Removed 1 member from project prj_123: mem_1
```

## Organization members

List your organization's members. This requires an API key with the `orgMembers.list`
capability that is not limited to specific projects. The list covers the whole organization;
the default project does not apply, so pass `--project-id` to list only one project's members.

```
$ foxglove org-members list
$ foxglove org-members list --project-id prj_123
$ foxglove org-members list --search ada --role admin --status active --sort-by lastSeenAt --sort-order desc
```

## Sites

List your organization's sites, and create, edit, or delete them:

```
$ foxglove sites list
$ foxglove sites add --name Garage --type edge --retain-recordings-seconds 604800
    Site created: site_drpLqjBZYUzus3gv
$ foxglove sites edit site_drpLqjBZYUzus3gv --name "Garage 2"
```

Save a Bring Your Own Storage site's ingest path policy, edit the copy, and save it back. `set`
sends the saved revision's `policy` and refuses to overwrite a newer save, because the file
records the revision it was edited from. A file holding only `schemaVersion` and `rules` works
too; pass `--previous-revision` with it to get the same check:

```
$ foxglove sites ingest-path-policy get site_drpLqjBZYUzus3gv > policy.json
$ foxglove sites ingest-path-policy set site_drpLqjBZYUzus3gv policy.json
    Ingest path policy for site site_drpLqjBZYUzus3gv is at revision 5
```

Tell a Primary Site that an object in its bucket was created or removed. Most users should have
their storage provider send these notifications automatically instead. This request authenticates
with a Site Bucket Notification Token, passed with `--token` or `FOXGLOVE_SITE_NOTIFICATION_TOKEN`,
and the CLI never saves it:

```
$ FOXGLOVE_SITE_NOTIFICATION_TOKEN=fox_snt_... foxglove sites notify-bucket \
    --message-id msg-1 --file-name robot/run.mcap --bucket-name inbox --storage-provider aws
    Bucket notification sent: robot/run.mcap
```

## Custom properties

Custom properties define typed fields for devices, events, sessions, and
episodes; the `add` and `edit` commands for each set them with `--property`, and
the `edit` commands remove them with `--remove-property`. Create
one, giving the allowed values for an enum or multi-enum property:

```
$ foxglove custom-properties add --key weather --label Weather \
    --resource-type device --value-type enum --enum-value rain --enum-value sun
    Custom property created: cp_Nfx3KbCvT0pWdy9Z
```

List them, optionally for one resource type:

```
$ foxglove custom-properties list --resource-type device
```

Change a property's label, or reorder or add to its enum values by passing the
complete list:

```
$ foxglove custom-properties edit cp_Nfx3KbCvT0pWdy9Z --enum-value sun --enum-value rain --enum-value snow
    Custom property updated: cp_Nfx3KbCvT0pWdy9Z
```

## Uploads and recordings

Upload ROS 1 bag and [MCAP](https://mcap.dev) files into the Foxglove platform:

```
$ foxglove upload ~/data/bags/gps.bag --device-name RobotA
```

List recordings:

```
$ foxglove recordings list
```

List only recordings that contain a topic:

```
$ foxglove recordings list --topic /camera/image
```

List recordings whose metadata matches a query:

```
$ foxglove recordings list --metadata-query robot:alpha
```

Get a single recording by ID or key:

```
$ foxglove recordings get rec_123 --format json
```

List sessions whose recordings overlap a time range, with each session's recording count and data range:

```
$ foxglove sessions list --key-matches drive --start 2026-04-19 --end 2026-04-20 --sort-by updatedAt
```

Find sessions created within an inclusive time range, regardless of the timestamps in their recordings.
Use either creation time bound on its own or both together. Use `--has-recordings` for sessions
with recordings or `--has-recordings=false` for empty sessions.

```
$ foxglove sessions list --created-after 2026-04-19T00:00:00Z --created-before 2026-04-19T06:00:00Z --has-recordings
```

Create a session for a device, or from recordings that all belong to one device or all have
none, and change its key or custom properties later:

```
$ foxglove sessions add --recording-id rec_123 --recording-id rec_456 --key drive-41 --property vehicle:car
$ foxglove sessions edit drive-41 --property vehicle:truck --remove-property driver
```

Create a session without a device, such as for a simulation run, and list only those sessions:

```
$ foxglove sessions add --project-id prj_123 --key sim-1
$ foxglove sessions list --without-device
```

Declare expected recordings in a JSON file, such as `manifest.json`. Each entry
matches by exact filename or recording key.

```json
{"items":[{"filename":"drive.mcap"},{"recordingKey":"front-camera"}]}
```

Supply the file when creating a session, or add a manifest to an existing
session that has none. Use `manifest get` to read each entry's status and the
current revision.

```sh
foxglove sessions add --device-id dev_123 --key drive-41 --manifest manifest.json
foxglove sessions manifest set drive-42 manifest.json --if-missing
foxglove sessions manifest get drive-41
```

To replace a manifest, save the output of `manifest get` and edit its expected
recordings. The saved revision guards against concurrent changes. The CLI ignores
the read-only `status` and `recordingId` fields.

```sh
foxglove sessions manifest get drive-41 > saved.json
# Edit the items in saved.json.
foxglove sessions manifest set drive-41 saved.json
```

To replace a manifest from a file that contains only selectors, pass the current
revision with `--previous-revision`. When the file contains a revision, use
that revision alone. Deleting a manifest requires the current revision and keeps
the session's recordings.

```sh
foxglove sessions manifest set drive-41 manifest.json --previous-revision "$revision"
foxglove sessions manifest delete drive-41 --previous-revision "$saved_revision"
```

Request transfer of an existing edge recording to its configured Primary Site:

```sh
foxglove recordings transfer rec_123
```

List the per-topic MCAP files that imports wrote to a self-managed Primary Site's lake bucket. Query by recording, by device and session, or by device with a time range of at most 24 hours:

```
$ foxglove lake-files list --site-id site_123 --recording-id rec_123
$ foxglove lake-files list --site-id site_123 --device-name RobotA --start 2026-04-19 --end 2026-04-20 --topic /gps
```

## Exports

Retrieve data for a device, time range, and optional list of topics, and export it directly to the console (`--output-format json`) or to a new file (`--output-format mcap` or `--output-format bag1`):

```
# Output JSON (directly to console)
$ foxglove export --device-name RobotA --start 2001-01-01T00:00:00Z --end 2022-01-01T00:00:00Z --topics /tf --output-format json | head -n 5
    {"topic":"/tf","sequence":0,"log_time":1490149580.103843113,"publish_time":1490149580.103843113,"data":{"transforms":[{"header":{"seq":0,"stamp":1490149580.117017840,"frame_id":"base_link"},"child_frame_id":"radar","transform":{"translation":{"x":3.835,"y":0,"z":0},"rotation":{"x":0,"y":0,"z":0,"w":1}}}]}}
    {"topic":"/tf","sequence":0,"log_time":1490149580.113944947,"publish_time":1490149580.113944947,"data":{"transforms":[{"header":{"seq":0,"stamp":1490149580.127078895,"frame_id":"base_link"},"child_frame_id":"radar","transform":{"translation":{"x":3.835,"y":0,"z":0},"rotation":{"x":0,"y":0,"z":0,"w":1}}}]}}
    {"topic":"/tf","sequence":0,"log_time":1490149580.124028613,"publish_time":1490149580.124028613,"data":{"transforms":[{"header":{"seq":0,"stamp":1490149580.137141823,"frame_id":"base_link"},"child_frame_id":"radar","transform":{"translation":{"x":3.835,"y":0,"z":0},"rotation":{"x":0,"y":0,"z":0,"w":1}}}]}}
    {"topic":"/tf","sequence":0,"log_time":1490149580.134219155,"publish_time":1490149580.134219155,"data":{"transforms":[{"header":{"seq":0,"stamp":1490149580.147199242,"frame_id":"base_link"},"child_frame_id":"radar","transform":{"translation":{"x":3.835,"y":0,"z":0},"rotation":{"x":0,"y":0,"z":0,"w":1}}}]}}
    {"topic":"/tf","sequence":0,"log_time":1490149580.144292780,"publish_time":1490149580.144292780,"data":{"transforms":[{"header":{"seq":0,"stamp":1490149580.157286100,"frame_id":"base_link"},"child_frame_id":"radar","transform":{"translation":{"x":3.835,"y":0,"z":0},"rotation":{"x":0,"y":0,"z":0,"w":1}}}]}}

# Output MCAP file (output.mcap)
$ foxglove export --device-name RobotA --start 2001-01-01T00:00:00Z --end 2022-01-01T00:00:00Z --output-format mcap --topics /gps/fix,/gps/fix_velocity > output.mcap

# Output ROS 1 bag file (output.bag)
$ foxglove export --device-name RobotA --start 2001-01-01T00:00:00Z --end 2022-01-01T00:00:00Z --output-format bag1 --topics /gps/fix,/gps/fix_velocity > output.bag

# Export an episode to an MCAP file
$ foxglove export --episode-id <episode-id> --output-file episode.mcap

# Export version 2 of an episode to an MCAP file
$ foxglove export --episode-id <episode-id> --episode-version 2 --output-file episode.mcap
```

If you've output a file, inspect its contents:

```
# MCAP file
$ mcap info output.mcap
    profile: ros1
    messages: 6728
    duration: 5m39.304931438s
    start: 2021-03-22T08:03:38.473036858-07:00 (1616425418.473036858)
    end: 2021-03-22T08:09:17.777968296-07:00 (1616425757.777968296)
    compression:
            lz4: [1/1 chunks] (86.05%)
    channels:
            (1) /gps/fix           3364 msgs (9.91 Hz)   : sensor_msgs/NavSatFix [ros1msg]
            (2) /gps/fix_velocity  3364 msgs (9.91 Hz)   : geometry_msgs/TwistWithCovarianceStamped [ros1msg]
    attachments: 0

# ROS 1 bag file
$ rosbag reindex output.bag
$ rosbag info output.bag
    path:         output.bag
    version:      2.0
    duration:     5:39s (339s)
    start:        Mar 22 2021 08:03:38.47 (1616425418.47)
    end:          Mar 22 2021 08:09:17.78 (1616425757.78)
    size:         328.6 KB
    messages:     6728
    compression:  lz4 [1/1 chunks; 12.87%]
    uncompressed:   1.8 MB @ 5.5 KB/s
    compressed:   240.0 KB @ 0.7 KB/s (12.87%)
    types:        geometry_msgs/TwistWithCovarianceStamped [b00b6ce36bf21f646151de97da2c485c]
                  sensor_msgs/NavSatFix                    [7f6e605ad1e52d05162190ff17be80b6]
    topics:       /gps/fix            3364 msgs    : sensor_msgs/NavSatFix
                  /gps/fix_velocity   3364 msgs    : geometry_msgs/TwistWithCovarianceStamped
```

## Events

Create events to denote instances or time ranges of interest:

```
$ foxglove events add --device-id dev_mHH1Cp4gPybCPR8y \
    --start 2023-04-19T13:26:37.030302Z --end 2023-04-19T13:26:37.030302Z \
    --metadata requires-labeling:true
```

Name the device with `--device-name` instead of `--device-id`, and set event
custom properties with `--property`:

```
$ foxglove events add --device-name RobotA \
    --start 2023-04-19T13:26:37Z --end 2023-04-19T13:27:00Z --property speed:3.5
```

To annotate a simulation run, choose one session (`--session-id` or
`--session-key`) or one recording (`--recording-id` or `--recording-key`).
With `events add`, use `--project-id` when a key occurs in more than one project.

```
$ foxglove events add --project-id prj_123 --session-key run-42 \
    --start 2026-01-01T00:00:00Z --end 2026-01-01T00:00:01Z
$ foxglove events add --recording-id rec_123 \
    --start 2026-01-01T00:00:02Z --end 2026-01-01T00:00:03Z
```

Run `foxglove events list` to list all events. A session filter also includes
events on its recordings and overlapping device events. A recording filter
also includes overlapping device events. Add `--resource-type` to show only
events attached directly to the specified session or recording.

```
$ foxglove events list --session-id rs_123 --resource-type session
$ foxglove events list --recording-id rec_123 --resource-type recording
```

Narrow the list to one event with `--event-id`, or to events created or updated
since a given time with `--created-after` and `--updated-after`:

```
$ foxglove events list --updated-after 2023-04-19T13:25:00Z
```

To move an event, use `events edit` with a new device, recording, or session.
Foxglove looks up names and keys only in the event's current project, even
when another project uses the same name or key.

```
$ foxglove events edit evt_idMGJImlICYP4dcy --session-key run-42
```

Show one event, change it, or delete it. `--metadata` replaces all of the
event's metadata; `--clear-metadata`, `--remove-event-type`, and
`--remove-property` remove those values:

```
$ foxglove events get evt_idMGJImlICYP4dcy
$ foxglove events edit evt_idMGJImlICYP4dcy --end 2023-04-19T13:27:00Z \
    --metadata requires-labeling:false
$ foxglove events delete evt_idMGJImlICYP4dcy
```

Use `events batch` to create, update, or delete up to 50 events in one project.
Specify `projectId` in the [batch request](https://docs.foxglove.dev/api/events/batch-mutate-events)
or use your default project. If any change fails, Foxglove applies none of them.

For example, record a stop and the time the robot started moving again:

```
$ cat changes.json
{
  "projectId": "prj_123",
  "create": [
    {"deviceName": "RobotA", "start": "2023-04-19T13:26:37Z", "end": "2023-04-19T13:26:42Z", "metadata": {"state": "stopped"}},
    {"deviceName": "RobotA", "start": "2023-04-19T13:26:42Z", "end": "2023-04-19T13:26:42Z", "metadata": {"state": "moving"}}
  ]
}
$ foxglove events batch changes.json
```

To read the request from standard input, use `foxglove events batch -`.
The table lists deleted, updated, and created events in that order.
Use `--format csv` for the same rows or `--format json` for the full API response.

Event types define the custom properties an event carries. Create one with its
custom properties in display order, marking those every event must set with
`:required`:

```
$ foxglove event-types add --name Stop --color red \
    --custom-property cprop_reason:required --custom-property cprop_operator
Event type created: evtt_5Ch2ztVt8M9w9fsu
```

`event-types edit` changes the name or color; `--custom-property` replaces the
whole list, and `--clear-custom-properties` removes it. Use `event-types get` to
show one event type, and `event-types delete` to remove one that no events use.

## Datasets and episodes

An episode is a time window over one or more recordings; a dataset is a named,
versioned collection of episodes. Both require a plan that supports
[datasets](https://docs.foxglove.dev/docs/datasets).

List datasets. `--name` keeps only those whose name contains a value, ignoring case:

```
$ foxglove datasets list --name highway
ID | Name | Project ID | Description | Episode Count | Created At | Updated At
--- | --- | --- | --- | --- | --- | ---
ds_mHH1Cp4gPybCPR8y | Highway merges | prj_WEJUVEOVApoIpe1M | Curated merge maneuvers | 128 | 2026-04-19T13:22:44Z | 2026-05-02T09:11:03Z
```

List episodes, optionally narrowing to a time range, a member recording, or
episodes whose recordings are no longer all available:

```
$ foxglove episodes list --start 2026-04-19 --end 2026-04-20 --include-recordings
$ foxglove episodes list --recording-id rec_lwjzOMxryMmP3yXg --has-missing-recordings
```

Match an exact set of recording display IDs, with none missing or extra
(maximum 50 IDs). The flag accepts comma-separated values and may be repeated:

```
$ foxglove episodes list --exact-recording-ids rec_lwjzOMxryMmP3yXg,rec_4lVQ9mTp7vRqJY2s
```

Inspect an episode's version history, newest first. Use `--cursor` with the
returned `nextCursor` to request the next page:

```
$ foxglove episodes versions list ep_BCUw2zxpBnToJbOS --limit 20 --format json
```

Create an episode from one or more recordings. The window defaults to the span
of its recordings, and an existing episode whose latest version has the same
window, recordings, and custom properties is reused:

```
$ foxglove episodes add --recording-id rec_lwjzOMxryMmP3yXg \
    --start 2026-04-19T13:22:44Z --end 2026-04-19T13:23:14Z
Episode created: ep_BCUw2zxpBnToJbOS
```

Use `--event-id` to create an episode from an event's time range. The event
determines which recordings Foxglove checks.

- For a recording event, Foxglove checks only that recording.
- For a session event, it checks the recordings in that session.
- For a device event, it checks the recordings on that device.

Foxglove includes a recording if it overlaps the event, has finished importing,
and is available to you. If no recordings match, the command fails. Later edits
to the event and new imports leave the episode unchanged.

```
$ foxglove episodes add --event-id evt_Tn4kWq8sLx2BvR6p
Episode created: ep_Rz6pXk3mWq9TfLbN
```

Create up to 2,000 episodes in the same project with one request. Put an
`episodes` array in a JSON file and pass it to `episodes add --file`:

```json
{
  "episodes": [
    {"eventId": "evt_Tn4kWq8sLx2BvR6p"},
    {
      "recordings": ["rec_lwjzOMxryMmP3yXg"],
      "startTime": "2026-04-19T13:22:44.000000001Z",
      "endTime": "2026-04-19T13:23:14.000000001Z",
      "properties": {"weather": "rain"}
    }
  ]
}
```

```sh
foxglove episodes add --project-id prj_123 --file episodes.json --format json
```

Each result reports its episode ID and whether this request created it, in file
order. Each input uses either `eventId` or `recordings`. Recording inputs can
include both `startTime` and `endTime` to set the window. File timestamps must
use RFC 3339. Both input types can include `properties` with JSON values matching
the configured property types.
The API allows at most 100,000 recording memberships and 10,000 memberships
resolved from events per request.

List the episodes in one dataset. The same filters apply, plus `addedAt` sorting
on when each episode joined the dataset:

```
$ foxglove datasets episodes list ds_mHH1Cp4gPybCPR8y --sort-by addedAt --sort-order desc
```

Member recordings are omitted unless you pass `--include-recordings`. List
commands and `datasets versions compare` also accept `--include-creation-context`
to add the selection or search that produced each episode to JSON output;
`episodes get` always returns it.

Episode custom properties are also omitted by default. Organizations with API
access to episode properties can set them during creation, request them on reads,
and filter by them:

```
$ foxglove episodes add --recording-id rec_lwjzOMxryMmP3yXg --property weather:rain
Episode created: ep_BCUw2zxpBnToJbOS
$ foxglove episodes list --properties-query 'weather:rain note:"night run"' --include-properties
$ foxglove episodes get ep_BCUw2zxpBnToJbOS --version 2 --include-properties --format json
$ foxglove datasets episodes list ds_mHH1Cp4gPybCPR8y --version 4 --properties-query 'weather:rain' --include-properties
```

`--property` (or `-p`) uses the same typed `key:value` syntax as device properties.
The CLI reads the organization's episode property definitions to convert strings,
numbers, booleans, enums, and multi-enums. Repeat a multi-enum key to set its full
list of values; it cannot set an empty list. Separate filter terms with spaces and
quote values that contain spaces. Filtering alone does not include properties in
the output; add `--include-properties` to see them.

Edit one episode's properties, time bounds, or recordings:

```
$ foxglove episodes edit ep_BCUw2zxpBnToJbOS --property weather:sun --remove-property reviewer --applies-to-version 2
Episode updated: ep_BCUw2zxpBnToJbOS (version 3)
$ foxglove episodes edit ep_BCUw2zxpBnToJbOS --end 2026-04-19T13:24:00Z --add-recording-id rec_lwjzOMxryMmP3yXg
```

Edits require `episodes.update`. Omitted fields keep their values, and
`--remove-property` removes a property. An edit that changes something creates a
new episode version; one that changes nothing keeps the current version. With
`--applies-to-version`, the edit fails instead of overwriting changes made since
that version. Existing datasets keep their pinned episode versions. `episodes get --version` reads an episode's
historical version; dataset membership reads return the version pinned by the
selected dataset version.

Apply edits to many episodes atomically from a JSON file: the API applies all of
them or none. Each entry requires `id` and can contain `appliesToVersion`,
`startTime`, `endTime`, `recordings` with `add`/`remove` arrays, and `properties`.
Property values merge by key; `null` removes a property. An ID-only entry changes
nothing and returns the current version. Timestamps are sent unchanged and must
use RFC 3339, up to nanosecond precision (for example `2026-04-19T13:22:44.123456789Z`).
A version conflict names each conflicting episode's current version.

```
$ cat edits.json
{"episodes":[{"id":"ep_BCUw2zxpBnToJbOS","appliesToVersion":3,"recordings":{"add":["rec_lwjzOMxryMmP3yXg"]}}]}
$ foxglove episodes edit-bulk edits.json --format json
```

Episode JSON includes `version` and `latestVersion`. Episode and dataset membership
table/CSV output append Version, Latest Version, Custom Properties, and Missing
Recordings columns. Missing Recordings is `true` when a member recording no longer
has data; for `episodes list` and `episodes get` it is filled only with
`--include-recordings`. Comparison output has no Missing Recordings column and
appends Previous Version and Previous Custom Properties;
JSON preserves the previous episode snapshot, and summaries report changed
members alongside additions and removals.

Property options and `episodes edit` return an error if your organization does
not have access to episode properties.

Create a dataset and change its episodes. Changes stay pending in the dataset's
draft until you commit them as a new version, or discard them with
`foxglove datasets discard`. `datasets episodes list --version draft` lists the
draft, pending changes included:

```
$ foxglove datasets add --name "Night merges" --episode-id ep_BCUw2zxpBnToJbOS
Dataset created: ds_Qp4sT7vKx2NbLm9W
Added 1 episode
Run foxglove datasets commit ds_Qp4sT7vKx2NbLm9W to commit the draft as a new version.
$ foxglove datasets episodes add ds_Qp4sT7vKx2NbLm9W ep_Vt3oQm8LkDs2PaXn ep_Hq7sWd1ZrNc4YbEe
$ foxglove datasets episodes remove ds_Qp4sT7vKx2NbLm9W ep_BCUw2zxpBnToJbOS
$ foxglove datasets episodes list ds_Qp4sT7vKx2NbLm9W --version draft
$ foxglove datasets commit ds_Qp4sT7vKx2NbLm9W --description "Merges after the lane change"
Committed version 1 with 2 episodes (2 added, 0 removed, 0 changed); version 2 is now the draft
```

Without `--description`, the new version keeps the draft's description; pass an
empty `--description` to commit it without one. Edit a version's description
later with `datasets versions edit`; pass an empty `--description` to clear it:

```
$ foxglove datasets versions edit ds_Qp4sT7vKx2NbLm9W 1 --description "Merges at night"
Version 1 of dataset ds_Qp4sT7vKx2NbLm9W updated
```

Version output includes the description and who committed the version: an org
member ID, or an API key ID when an API key committed it.

Select an episode version when adding an episode or updating one in the draft.
Omit `--episode-version` to select the latest version. An already selected version
is reported as unchanged; the API rejects update IDs outside the draft.

```
$ foxglove datasets episodes add ds_Qp4sT7vKx2NbLm9W ep_BCUw2zxpBnToJbOS --episode-version 2
$ foxglove datasets episodes update ds_Qp4sT7vKx2NbLm9W ep_BCUw2zxpBnToJbOS --episode-version 3
Updated 1 episode
Run foxglove datasets commit ds_Qp4sT7vKx2NbLm9W to commit the draft as a new version.
```

List a dataset's versions, see which episodes changed between two of them, or
restore an earlier one into the draft. `datasets episodes list --version` lists
any version by number:

```
$ foxglove datasets versions list ds_mHH1Cp4gPybCPR8y
$ foxglove datasets versions compare ds_mHH1Cp4gPybCPR8y 3 5
$ foxglove datasets versions restore ds_mHH1Cp4gPybCPR8y 3
```

Restoring a dataset version also restores the selected version of each episode.
In the restore summary, `changed` counts episodes that stay in the dataset
but now use a different episode version. With `--force`, the discard summary includes
pending episode version updates.

Clone a committed version into a new dataset in the same project. The new
dataset has a single committed version; pass `--include-history` to copy every
version up to and including the cloned one:

```
$ foxglove datasets versions clone ds_mHH1Cp4gPybCPR8y 3 --name "Night merges v3"
Dataset created: ds_Wn5rKc8TzQ2xHb7M
Cloned from version 3 of dataset ds_mHH1Cp4gPybCPR8y
```

Download a version of a dataset. The CLI writes one MCAP file per episode, at
the episode version selected by the dataset version, plus a `manifest.json`
that records each episode's version. Without `--version`, it downloads the
newest committed version:

```
$ foxglove datasets download ds_mHH1Cp4gPybCPR8y --version 4
Episode 1 of 128: 41231 bytes
...
Downloaded 127 of 128 episodes to Highway-merges-v4 (1 failed)
```

To download the uncommitted draft, pass its version number with `--version <draft number>`.
A draft's episodes can change until it is committed, so its manifest records
`"uncommitted": true` instead of `committedAt`. Only the files listed in
`manifest.json` belong to the version: if the draft changed since an earlier
download into the same directory, files for removed or reordered episodes stay
there, so download into a new `--output` directory instead.

If an earlier manifest does not record the same episode version, the CLI
downloads that episode again.

A version with recordings that are no longer available can't be downloaded.
Select another version, or remove the affected episodes from the dataset and
commit a new version. List them with
`foxglove datasets episodes list DATASET_ID --version N --has-missing-recordings`.

Use `--include-properties` to add episode custom properties to each manifest
entry, including empty `{}` values. This also works when resuming a download:

```
$ foxglove datasets download ds_mHH1Cp4gPybCPR8y --version 4 --include-properties
$ foxglove datasets versions compare ds_mHH1Cp4gPybCPR8y 3 4 --include-properties --format json
```

Changing `--include-properties` on a later run updates the manifest without
downloading completed MCAP files again. If your organization does not have
access to episode properties, the command fails and leaves earlier downloads
as they were.

## Extensions

With a Foxglove [Team plan](https://foxglove.dev/pricing), you can upload and share
[extensions](https://foxglove.dev/docs/studio/extensions/getting-started)
within your organization.

Create and package an extension with the
[`foxglove-extension`](https://github.com/foxglove/create-foxglove-extension/)
tool.

Publish an extension to install it for all Foxglove organization members:

```
$ foxglove extensions publish ./my-extension.1.0.0.foxe
```

Use this same command to update an existing extension with a newer version –
the last published version of an extension will be installed across your organization.

List all extensions:

```
$ foxglove extensions list
    [
        {
            "id": "ext_BsGXKGsZ9c4WQF1",
            "name": "my_new_panel",
            "publisher": "panel-publisher",
            "displayName": "My New Panel",
            "description": "Creates a panel",
            "activeVersion": "1.0.0",
            "sha256Sum": "395c3af8745ab104cd902d937366719a402bda4677ed3671cb38522c1ba13cbe"
        }
    ]
```

Show one extension, including a signed link to download its `.foxe` file:

```
$ foxglove extensions get ext_BsGXKGsZ9c4WQF1 --format json
```

Unpublish an extension by its ID to **delete** its files and uninstall it for
all Foxglove organization members:

```
$ foxglove extensions unpublish ext_BsGXKGsZ9c4WQF1
```

## Site tokens

Site tokens authenticate site controllers for a Primary or Edge Site. Create a
token for a site; the token value is printed only once, so save it right away:

```
$ foxglove site-tokens add --site-id site_example
```

List tokens, optionally for one site, and delete a token by its ID:

```
$ foxglove site-tokens list --site-id site_example
$ foxglove site-tokens delete stkn_example
```

## Site notification tokens

Site notification tokens authenticate bucket notifications for a self-managed or
Bring Your Own Storage Primary Site. Create one for a site; the token value is
printed only once:

```
$ foxglove site-notification-tokens add --site-id site_example
```

List tokens, optionally for one site, and delete a token by its ID:

```
$ foxglove site-notification-tokens list --site-id site_example
$ foxglove site-notification-tokens delete sint_example
```

## Layouts

List the layouts shared with your organization, plus your personal layouts when
signed in with `foxglove auth login`:

```
$ foxglove layouts list
```

Save a layout's data to a file, then create a copy from it. The layout data
format is not stable; treat it as opaque and send back what the API returned.

```
$ foxglove layouts get lay_123 --include-data --format json | jq .data > layout.json
$ foxglove layouts add --name "Overview (copy)" --permission ORG_WRITE --data layout.json
```

Rename a layout, move it out of its folder, or replace its data:

```
$ foxglove layouts edit lay_123 --name "Overview" --folder-name ""
$ foxglove layouts edit lay_123 --data layout.json
```

Delete a layout, and restore it if needed:

```
$ foxglove layouts delete lay_123
$ foxglove layouts restore lay_123
```

API keys can only create and change layouts shared with the organization
(`ORG_READ` or `ORG_WRITE`).

## Automations

[Automations](https://docs.foxglove.dev/docs/automations) run an AI agent on
your data on a schedule, when an event occurs, or on demand. Each automation
acts as its owner, with the owner's access to data in its project. Signed-in members and personal access tokens can create automations.
Who can edit, delete, or run an automation depends on its permissions, which
`automations get` shows: the owner and organization admins can delete it and
enable or disable its trigger. Organization API keys can list automations and their runs, and start runs, but
can't edit or delete automations.

Create an automation, then list or get it:

```
$ foxglove automations add --project-id prj_123 --name "Recording triage" --action-prompt "Summarize each new recording"
    Automation created: auto_123
$ foxglove automations list --project-id prj_123
$ foxglove automations get auto_123 --format json
$ foxglove automations edit auto_123 --name "Nightly triage"
```

Runs use the organization's default model unless the automation saves a model
family with `--model-selection auto`, `sonnet`, or `opus`. `auto` picks the
recommended model; `sonnet` and `opus` pick the current version of that family.
Clear the saved choice to return to the default:

```
$ foxglove automations edit auto_123 --model-selection opus
$ foxglove automations edit auto_123 --clear-model-selection
```

Set the trigger that starts runs. A `clock.updated` trigger runs on a UTC
schedule. Other event types, such as `recording.imported`, start a run each time
a matching recording, session, or event is created or updated. Setting a
trigger replaces the current one, so the new trigger is enabled unless you pass
`--enabled=false`, even if the trigger it replaces was disabled:

```
$ foxglove automations trigger set auto_123 --event-type clock.updated --schedule-cadence daily --schedule-anchor 2026-01-05T09:00:00Z
$ foxglove automations trigger set auto_123 --event-type event.created --event-type-id evt_type_123 --enabled=false
$ foxglove automations trigger get auto_123
$ foxglove automations trigger delete auto_123
```

Start a run on demand and follow it. Members and personal access tokens give
`--run-prompt`; organization API keys omit it, and the run uses only the
automation's saved instructions:

```
$ foxglove automations runs add auto_123 --run-prompt "Look at rec_123"
    Automation run created: run_123
$ foxglove automations runs list --project-id prj_123 --automation-id auto_123 --status running,failed
$ foxglove automations runs get run_123 --format json
```

Filter independently with `--execution` and `--result`. Both accept comma-separated
or repeated values. Runs without a result never match `--result`.

Use `--summary-search` for a case-insensitive literal substring of saved summaries.
Use `--response-mode summary` to count matching stored runs across pages. Both options
require `--created-after` and `--created-before` at most 31 days apart.
Summary JSON also includes counts by UTC day, execution, and result.

```sh
foxglove automations runs list --project-id prj_123 --execution finished \
  --result needs_review,failed --summary-search "wheel slip" \
  --created-after 2026-01-01 --created-before 2026-01-08 --response-mode summary
```

A run's `status` stays `pending`, `running`, `succeeded`, or `failed`. Run output
also shows `execution`, whether Foxglove ran the automation to the end
(`pending`, `running`, `finished`, `error`, or `blocked`), and the recorded `result`
(`succeeded`, `needs_review`, `failed`, `no_result`, or `not_applicable`). The output
also includes the agent's one-sentence result summary and the model the run used.

Delete a run and its chat. A run that is still in progress stops:

```
$ foxglove automations runs delete run_123
    Automation run deleted: run_123
```

## Desktop app

`foxglove app` controls the Foxglove desktop app on the same computer. The command appears in the
help and in shell completion when a desktop app that supports it is installed and was opened once.
Turn on "Allow the CLI to control the app" in the settings of the desktop app. These commands use
the account that is signed in to the app, not the CLI's credentials.

```
$ foxglove app open drive.mcap
$ foxglove app status
```

When the app is closed, wait until one `app open` command ends before you run the next one.

List the app's tools, describe one, and call it. The result is JSON:

```
$ foxglove app tool
$ foxglove app tool update_global_variables --help
$ foxglove app tool get_current_layout --field configScope=all --output layout.json
$ foxglove app tool capture_view --field target=app --output view.png
$ foxglove app tool record_video --output drive.mp4
```

`--output` never overwrites a file. When several app tabs are open, choose one with `--tab`.

The exit code is 3 when the CLI cannot reach the app, 4 when no tab is ready or the account does
not have access, 5 when `--tab` is necessary or wrong, and 6 after a timeout.

## Shell autocompletion

Certain shells (bash, zsh, fish, and PowerShell) support generated
autocompletion for commands, flags, and file paths.

To enable this, consult your shell instructions under `$ foxglove completion <shell> -h`.
