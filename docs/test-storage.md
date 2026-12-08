# Test storage

Run `scripts/check` for the full gate in a disposable machine. Use
`scripts/check --skip-installer-interruptions` on a shared desktop.
Both commands create a private workspace. For a single qualification, run
`scripts/test-workspace -- COMMAND [ARGS...]`. The command keeps its working directory.

## Where files go

| Resource | Owner and lifetime |
| --- | --- |
| PCM, traces, temporary builds, Go compiler scratch and generic temp files | The launcher points `TMPDIR`, `TMP`, `TEMP` and `GOTMPDIR` into a new `target/tmp/earph-run-*/work` directory. |
| Short Unix sockets and fixtures requiring isolation from Cargo manifest discovery | The launcher creates a private `/var/tmp/es-*` directory on the same run lease. This avoids platform socket length limits. |
| Go build cache | The launcher sets a disposable `GOCACHE` unless the caller supplies a cache. |
| Canonical and directly supervised Cargo builds | The launcher defaults to a disposable build directory. An explicitly supplied `CARGO_TARGET_DIR` selects a caller-owned cache. |
| Retained qualification results | Scripts that accept an output path own their temporary work. The caller keeps the result. ARM and FIR replays accept `EARPH_KEEP_REPLAY_ARTIFACTS=1` for explicit retention. |
| Native output ownership | The engine coordinates real devices through stable lock files under `/tmp/earph-output-UID`. Removing a live lock file can let two engines open the same output. |
| VM disks, package archives and prior verification receipts | Follow the individual qualification's retention rules. The workspace cleaner preserves these artifacts. |

Set `EARPH_TEST_TMP_BASE` to select another disk directory. On Linux, the
launcher refuses tmpfs and ramfs. It checks free space before launch, during
execution and after success. The default growth budget per monitored filesystem
is 32 GiB. Set a positive `EARPH_TEST_DISK_BUDGET_BYTES` to change it. A
check stops with exit 75 if free space falls below 1 GiB or growth exceeds the
budget. Other writers on the filesystem affect this measurement. A burst between
samples can overshoot it. Existing build caches can exceed the growth budget.

For a single Rust test use `scripts/test-workspace -- cargo test …`. Standalone
Rust fixtures honor an explicit `TMPDIR`; use a disk path. Process termination
can skip Rust destructors. For Go, wrap the `go test` command to cover compiler
scratch created before the test executable starts.

## Failure and recovery

The launcher forwards a failed command's exit status. It stops the command's
process group before removing its work. Linux also adopts and reaps orphaned
descendants, including children that start another session. On macOS, cleanup
covers the process group. SIGKILL of the launcher and power loss can leave
files on disk.

Run `scripts/clean-test-artifacts` to list build sizes for registered worktrees.
The default scan checks each worktree's `target/tmp`. An explicit
`EARPH_TEST_TMP_BASE` scopes the scan for managed runs to that location.
An unreadable build subtree makes its reported size a lower bound.
A missing checkout has no size to measure.

Review the report before running `scripts/clean-test-artifacts --delete`.
Deletion requires an inactive lease identifying the checkout and directory.
If the supervisor died with a command in flight, the cleaner preserves its run
until the next boot. A detached child could still be using it.
The cleaner checks the short directory's identity and preserves mounted paths.
Unmarked directories, build caches, old worktrees and historical receipts require
separate review. Prefixes such as `er-` alone do not establish ownership.

The [script inventory](test-script-storage.md) covers language-specific workflows,
archived executables, explicit evidence paths and platform limits. The
[Room harness notes](../appliance/tests/README.md) cover browser, pairing and
container tests.

## Fault injection and archived harnesses

Run a fault-injection command under the launcher. Put its trace, receiver
state and generated media in the managed workspace. For container replays,
bind a private disk-backed workspace into the container. A container's explicit
`--tmpfs /tmp` overrides the host's choice of storage.

The December 7 Room experiments used separate join and leave drivers under
`.scratch/room-live-gain-persistence`. Treat their exact inputs and recorded
receipts as historical evidence. The original attempt to attach to PID 11
reported a ptrace permission failure. A new Linux regression starts a real Room
receiver, exercises fsync failure when strace is available, and checks cleanup
after a failing test and a panic. The surviving historical records cannot
establish the cause of the December 8 host freeze.
