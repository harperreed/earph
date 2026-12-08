#!/bin/bash
# ABOUTME: Records the phoaudio Loopback input for one Sendspin capture run, with the host time of every callback.
# ABOUTME: Runs inside the tmux session that holds microphone permission. Arguments: run folder, seconds, loopcheck path.
set -e
if [ $# -ne 3 ]; then
  echo "usage: rec-job.sh RUN-FOLDER SECONDS LOOPCHECK" >&2
  echo "loopback_capture.py sends this job into the recorder tmux session. Do not run it over SSH:" >&2
  echo "macOS gives a process without microphone permission only silence." >&2
  exit 2
fi
out="$1"; seconds="$2"; loopcheck="$3"
# A retained capture has no final status while this job is in progress.
: > "$out/rec-exit.tmp"
rm -f "$out/rec-exit"
# The driver waits for this marker before it starts the player.
date +%s > "$out/rec-started"
status=0
"$loopcheck" run --record "$out/capture.wav" --seconds "$seconds" --times "$out/times.csv" > "$out/run.txt" 2>&1 || status=$?
echo "exit $status" >> "$out/run.txt"
# Publish the status only after the recorder has exited and its log is complete.
printf '%s\n' "$status" > "$out/rec-exit.tmp"
mv "$out/rec-exit.tmp" "$out/rec-exit"
exit "$status"
