# Mixed-rate Mac playback capture

Use this check with a stereo virtual device that returns its output on its input. The recorder must run through a terminal with input permission. Use a private working directory with a short path. Every run creates a separate Engine, home, recording and timeline of control actions.

Generate the 17-second original excerpt with `make-excerpt.mjs` from the mixed-rate listening study. It has a silent lead, music across the seek and a trailing sync sound. `--virtual-check` names a local executable that checks Core Audio's transport type, verifies the device is alive and idle, and prints its UID. The recorder must report this same UID.

Run `uv run record.py --help` on the Mac for the capture arguments. Run the five cases `straight`, `settled`, `seek`, `seek-pause` and `settled-zero` with the same Engine and input. Give each case a new directory. `settled` pauses during music. Both seek cases jump to eight seconds. `seek-pause` sends Pause immediately after Seek returns. The zero-volume case changes the software gain while paused and plays through EOF.

Run these checks from this directory, replacing the arguments with the corresponding capture directories.

```sh
uv run compare.py /path/to/straight /path/to/settled
uv run compare.py /path/to/seek /path/to/seek-pause
uv run compare.py /path/to/straight /path/to/settled-zero
```

The comparison checks the acknowledged hold against the recorder clock. It compares both channels from the first through the last nonzero sample, allowing only inserted silence. Keep raw recordings, private output names and runtime directories outside Git.
