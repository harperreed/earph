# Sendspin display with Music Assistant

This case pairs a real Earph owner with Music Assistant 2.10.12. The server scans two generated FLAC albums. Each has distinct text, a 75-second tone and a colored cover. The private Linux client uses a temporary native keyring and an ALSA file output. Its private Docker bridge has no external route.

The operator checks title, artist, clock, and 96 × 96 pixels against each generated track. It follows an actual track skip. It checks that stale artwork cannot be retrieved and that leaving clears the display. The stock Rust native bridge attaches through the normal owner socket and fetches the cover itself.

## Repeat

Build the Earph CLI, engine, credential helper and desktop library from the source under test. Use the same Rust toolchain for the native reader. Set `DEPS` to that build’s `debug/deps` directory. Set `JSON_RLIB` to its compiled serde_json library.

```sh
rustc --edition=2024 read-native-display.rs -o /tmp/earph-read-synthetic-display \
  -L "dependency=$DEPS" --extern "earph_desktop=$DEPS/libearph_desktop.rlib" \
  --extern "serde_json=$JSON_RLIB"
./qualify EARPH_BIN_DIRECTORY RETAINED_AC16_FIXTURE /tmp/earph-read-synthetic-display NEW_RESULTS_DIRECTORY
```

Use the original AC16 operator under `.worktrees/queue-authority-owner-replay/target/ac16`. Its pinned file hashes are checked before the display scenario is applied. Supply the pinned public Music Assistant image from the [protocol record](../ac16-linux-20261126/protocol-version-lock.json). The Linux client image is rebuilt from BusyBox, D-Bus, GNOME Keyring and the frozen Earph libraries. No physical audio device is mounted. The server version check includes aiosendspin 10.2.1.

The result directory contains the local capture, full native snapshot and sanitized events. The reader checks real server and owner behavior. A separate run on macOS checks the display against an exported synthetic native snapshot.
