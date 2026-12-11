# Earph

**Earph Native turns your Mac into a Music Assistant player.** Choose Earph in Music Assistant and start a track. Earph receives audio over Sendspin, plays it through your selected output, and shows the cover, track clock and signal path. [Set up the Mac receiver](macos/README.md#listen-with-earph-native)

## Play local files with the other Earph clients

In the compact GPUI player, choose **Open folder…** in the playlist or drop an album folder onto the window.
Click **OUT**, choose your headphones or speakers, then press **Play**.
To switch during a song, plug in the new device, click **Refresh** in **OUT**, and choose it.

In the desktop controller, choose **Music → Open** on Mac or **Queue → Add file** on Linux.
Choose and approve your output, then play a track.

From a terminal, run `earph play "track.flac"` with the path to your file.
If you have several outputs, run `earph devices`, then `earph play "track.flac" --output "NAME"` with the name you want.

Earph supports mono and stereo WAV, FLAC and AIFF with signed 16-, 24- or 32-bit samples.
DSD playback through a DAC is still in development. [If a track won’t play](docs/local-playback.md#a-track-that-cannot-play)

## Use a Raspberry Pi as a Music Assistant player

Earph Room runs headless on 64-bit Linux. Open its phone interface to join Music Assistant, select a DAC and adjust parametric EQ. Music Assistant owns the queue. [Install Earph Room](appliance/INSTALL.md)

## Development

The Rust engine owns the queue, audio output and DSP graph. The desktop and CLI control the same engine.
After a crash, the player restores the queue muted.
The full product contract lives in [the specification](docs/SPEC.md).
The Mac Music Assistant receiver and the standalone engine have separate release decisions. [Release tracks and current status](docs/superpowers/plans/2026-11-21-release-completion.md#release-tracks)
See [local decoding](docs/local-playback.md) for supported files and offline commands.
See [the state-machine map](docs/state-machines.md) for state owners, transitions, and recovery actions.
See [renderer ownership](docs/renderer-control.md) and [UPnP wire handling](docs/upnp-protocol-surface.md) for the disabled protocol foundation.
See [renderer execution](docs/upnp-core-contract.md) for graph authorization, callbacks, subscriptions, and their remaining adapter gates.
See [owner execution](docs/upnp-owner-execution.md) for the explicit Engine bridge, the owner's opt-in renderer option, and pending controller qualification.
See [Sendspin sessions](docs/sendspin-session.md) for bounded pairing, encrypted messages and key rotation.
See [outbound Sendspin transport](docs/sendspin-runtime.md) for explicit roleless connections and bounded retirement.
See [committed credentials](docs/sendspin-credentials.md) for the bounded secret format and its remaining native-storage work.
See [DSD software transport](docs/dsd-software.md) for the typed DSF/DFF reader and DoP codec.
See [native package candidates](docs/native-packaging.md) for unsigned construction, verification, and scoped Linux GUI evidence.
See [the ALSA spike](docs/alsa-spike.md) for Linux output commands, evidence, and qualification limits.
See [the Core Audio spike](docs/coreaudio-spike.md) for macOS inspection, precision assessment, and silent registration checks.

The project landing page lives in `site/` and deploys to GitHub Pages from `main`.
Regenerate its guilloche art with `scripts/generate-site-art site/art`.

Use Rust 1.98.1, selected in `mise.toml`.
Run `scripts/check` for formatting, lint, tests, traceability, and dependency checks.
The check runs in a private directory under the worktree's ignored `target/tmp`.
Use `scripts/test-workspace -- COMMAND [ARGS...]` for ad hoc tests and fault injection.
Run `scripts/clean-test-artifacts` to see build sizes and abandoned test directories.
See [test storage and cleanup](docs/test-storage.md) for retention, limits and recovery.

On a shared desktop, `scripts/check --skip-installer-interruptions` excludes the two installer process-kill sweeps.
The lossless fixture tests require FFmpeg.

Generate owned PCM fixtures into a new directory:

```sh
cargo run --locked -p earph-harness -- fixtures --output target/fixtures
```

The tool writes 72 signed integer fixtures and versioned manifests.
Patterns include silence, tagged impulses, signed boundaries, and seeded noise.
Every fixture has 1031 frames at a declared format and seed.
The generator never overwrites an existing output directory.

Render a fixture through virtual output:

```sh
cargo run --locked -p earph-harness -- render \
  --fixture target/fixtures/signed24-stereo-48000-boundary.json \
  --block-frames 256 --output target/capture
```

The tool consumes the actual payload after validating its manifest and hash.
It writes `capture.pcm`, `capture.sha256`, and `report.json`.
Only engine-output preservation is measured.
Decoded progress and output consumption remain separate.
The virtual clock derives time from total consumed frames without block-rounding drift.

Append `--faults PATH` to inject a version 1 fault schedule.
Each entry declares `at_frame` and a typed `fault` object.
Supported fault kinds are `short_write`, `zero_progress`, `underrun`, `backend_failure`, `malformed_chunk`, and `stale_epoch`.
Short writes include a positive `max_frames` field.
Fault positions increase strictly and precede the fixture's end.
Failures retain partial output and a failed report.
The final render report appears only after capture and hash writes succeed.
Qualification validates evidence before publishing a passing final record.

Prepared processing uses bounded buffers and performs no filesystem work.
The allocator test instruments allocations and frees during normal and faulty processing.
This does not qualify real backends or their blocking behavior.

Run the full offline qualification into a new directory:

```sh
mkdir -p target/evidence
cargo run --locked -p earph-harness -- qualify --output target/evidence/foundation
cargo run --locked -p earph-harness -- evidence-check \
  --record target/evidence/foundation/evidence.json
```

Qualification runs 288 clean renders and 18 fault cases, each repeated twice.
It compares actual decoded sample values and captures against on-disk fixtures.
Records include source revision, dirty state, executable hash, dependency-lock hash, environment, and artifact hashes.
The build embeds its source revision, source digest, lock hash, compiler, target, and profile.
Execution-time checkout state remains a separate observation.
Inspect embedded provenance with `cargo run --locked -p earph-harness -- build-info`.
Recorded arguments redact local output paths.
Timestamps use Unix nanoseconds, declared in each record.

`evidence-check` checks the current foundation matrix and its measurement boundary.
It rejects corrupt artifacts, missing provenance, changed outcomes, and broader qualification claims.
It does not authenticate an author or replace independent review.
Interrupted writes leave partial artifacts without a passing final report.

The offline qualified scope is AC-06 on Linux virtual output.
Other scenarios have partial test coverage or remain not run.
The next gate covers real backend spikes and the remaining M0 decisions.

The session model starts muted and keeps paused intent across repeated seeks.
Output progress advances event sequences without invalidating transport-command revisions.
Fixture loading admits raw bytes and typed samples together before reading the payload.

Inspect command syntax with `cargo run --locked -p earph-harness -- --help`.
Output is JSON. Failures exit with status 2.
The harness commands remain offline and never select a physical output.
The separate `earph-alsa` executable opens only an explicitly selected endpoint.
Its fixture exercise requires `--allow-signal` after approval for that route.

First-party code uses MIT. Dependencies retain their own terms.
See `THIRD_PARTY_NOTICES.txt` and `docs/dependency-lock.json`.
After intentional dependency changes, regenerate them with:

```sh
cargo run --locked -p earph-harness -- dependency-lock \
  --output docs/dependency-lock.json --notices THIRD_PARTY_NOTICES.txt

cargo run --locked -p earph-harness -- sbom --output docs/sbom.json
```

Review exact versions, enabled features, source hashes, and notices before accepting the change.
`docs/sbom.json` is the CycloneDX 1.6 bill of materials for the same locked graph.
[The election record](docs/adr/0008-license-elections-and-candidates.md) names the dual-license choices, rejected candidates, and protocol pins.
