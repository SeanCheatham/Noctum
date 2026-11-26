# Noctum for macOS

The native app controls campaigns and shows candidate results. It connects to
the Noctum daemon through the local HTTP API. It needs macOS 26 or later.

Build the app from the repository root:

```sh
sh scripts/build-app.sh
```

Start the daemon from this source version in Terminal:

```sh
cargo run --locked --bin noctum
```

Then open `target/release/Noctum.app`. The default connection is
`http://127.0.0.1:8420`. Use Settings to change the local address. The app can
connect only to a loopback address. Quit the app to close its views. The daemon
continues to run.

Use `noctum init` in a Rust repository to register it. Select the repository in
the app. Use **Run repository** to start a campaign with the current
configuration. The menu beside this control can run all enabled repositories.
**Stop campaign** requests cancellation and waits for cleanup. It keeps the
daemon available for later campaigns. The app updates its data every three
seconds. It shows the latest run for each repository.

The Review view shows trial diffs, test checks, measured counts, and saved
commit hashes. Changes can depend on earlier commits on `noctum/perf`. Apply
them in commit order. The app does not apply changes.

The Code view has a repository file tree and a read-only source editor.
Select a file to read its current working source. Use the file filter to find
a path. A campaign is not necessary. The tree includes tracked files and new
files that Git does not ignore. Binary files, files larger than 2 MiB, and
links outside the repository cannot be opened. Use **Refresh files** to read
external changes.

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
