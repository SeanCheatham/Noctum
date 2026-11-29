# Noctum for macOS

The native app controls campaigns and shows candidate results. It connects to
the Noctum daemon through the local HTTP API. It needs macOS 26 or later.

Build the app from the repository root:

```sh
sh scripts/build-app.sh
```

Build and install the host tools from this source version:

```sh
./install_local.sh
```

Then open `target/release/Noctum.app`. The app connects to a running daemon.
If the connection is refused, it starts `noctum start` and waits for a response.
It uses the host tools in the build directory or the installation directory.
The default connection is
`http://127.0.0.1:8420`. Use Settings to change the local address. The app can
connect only to a loopback address. The address must match the daemon web
configuration. Startup output is in `~/Library/Logs/Noctum/daemon.log`.
If startup fails, correct the error and select **Try again**.
Use the **Daemon** menu in the sidebar to start, stop, or restart the daemon.
Stop and restart cancel the active campaign and wait for cleanup. These two
commands require a daemon that supports the shutdown request. After a stop,
the app keeps the daemon off until you select **Start daemon**, select
**Connect**, or open the app again.
Quit the app to close its views. The daemon
continues to run.

Use `noctum init` in a Rust repository to register it. Select the repository in
the app. Use **Run repository** to start a campaign with the current
configuration. The menu beside this control can run all enabled repositories.
**Stop campaign** requests cancellation and waits for cleanup. It keeps the
daemon available for later campaigns. The app updates its data every three
seconds. It shows the latest run for each repository.

The Campaigns view shows result status, workload counts, and the result update
time. Expand **Run details** to read commit hashes and measurement settings.
Use **Review candidates** to open the Review view. Press Command-R to refresh.
If a report update fails, the app keeps the last results and shows a warning.

During a daemon campaign, the Campaigns view shows the phase, current operation,
requested repositories, and elapsed time. It also shows completed trials for
the selected repository's report. Campaigns have no fixed trial total. The app
does not show a completion percentage. After **Stop campaign**, the control
shows **Stopping…** until the daemon finishes cleanup.

The Review view shows trial diffs, test checks, measured counts, and saved
commit hashes. Changes can depend on earlier commits on `noctum/perf`. Apply
them in commit order. The app does not apply changes.

Search candidates by function, file path, harness, or workload. Search words
must all match. Use the workload and result filters to reduce the list. Sort
by instruction share, function name, or trial count. The Accepted filter shows
candidates with at least one accepted trial. Other trials shows candidates with
trials but no accepted trial. Use **Copy diff** or **Copy commit** to copy saved
evidence.

Each trial shows before and after instruction counts, allocation requests, and
requested bytes when available. The Change column shows increases and
reductions. A zero baseline has no percentage. Missing or invalid measurements
show **Not measured**. Memory values describe allocation requests, not peak
memory use. Expand **Checks and tool output** to read saved workload check
counts and evidence paths.

Use **Previous function** and **Next function** to move through the filtered
candidate list. **Open in Code** opens the candidate's saved measured source.
The selected measurement stays available when newer heat data exists. If no
saved source exists, the app shows working source when available. Use
**Back to Review** to return to the candidate.

Expand **Saved commit order** to read workload and change commits in order.
Each saved trial commit also shows its position in that order. Earlier commits
can be necessary for later changes. **Copy commit order** copies the hashes.
Pending commits are not listed. The app does not apply commits.

Search baseline workloads by harness, test name, status, or saved reason. Use
**Needs review** to show skipped and failed results. A skipped workload can
have an instruction count. Its result status determines the filter. Each
skipped result shows guidance. Expand **Saved reason** to read the daemon's
original explanation.

Build and restart the daemon from this source version to get elapsed time,
stop state, and saved commit order. Older daemons still permit result review.

The Code view has a repository file tree and a read-only source editor.
Select a file to read its current working source. Use the file filter to find
a path. A campaign is not necessary. The tree includes tracked files and new
files that Git does not ignore. Binary files, files larger than 2 MiB, and
links outside the repository cannot be opened. Use **Refresh files** to read
external changes.

Use **Find in source** or Command-F to search the displayed source. The native
Find bar has controls for the next and previous matches. Source stays
read-only. Use **Retry measured source** or **Retry file** after a source
request fails.

An orange flame marks files with measured candidates in saved history.
Directory marks include candidates in their child files. The number beside
each flame is the candidate count. The latest measurement for each function
and workload is used. An empty campaign keeps earlier measurements available.
These marks also apply to old measurements
without saved source. They do not establish that the current file has heat data.

For a file with candidates, select a function and workload to show heat.
Heat appears on working source only when it matches the saved measured source.
Use **Show measured source** to read the saved source when the working file has
changed. The measured view shows its file hash. Old candidates without saved
source still permit working file access, with no heat.

Heat uses the function's share of its workload's guest instruction count, on a
fixed zero to 100 percent scale. The colour marks the full function. It does
not give a count for each line. Source outside that function has no heat data
in this view. Instruction reductions do not establish macOS execution-time
improvements. Memory values are allocation requests and requested bytes.

Use the application configuration and `noctum.toml` to change goals, limits,
and workloads. The app uses these files through the daemon.

Run app tests with:

```sh
swift test --package-path apps/macos
```
