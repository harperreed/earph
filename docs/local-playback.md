# Local playback work

The local source reads WAV, FLAC, and AIFF without changing originals.
The qualified PCM subset uses signed 16, 24, or 32-bit samples and one or two channels.
Decoding and exact integer bypass retain integer storage.
Explicit [DSP processing](dsp-graphs.md) declares its f64 conversion and native quantization.
RF64, Wave64, float PCM, multichannel, lossy codecs, and DSD remain outside this qualification.
Unsupported inputs return typed errors.

## Offline inspection and capture

```sh
cargo run --locked -p earph-media -- inspect /path/to/music.flac
cargo run --locked -p earph-media -- render --output target/local-capture /path/to/music.flac
cargo run --locked -p earph-media -- render --output target/local-seek --seek 4097 /path/to/music.aiff
```

Inspection validates the container and first packet, rather than the complete payload.
Rendering validates every packet, expected frame positions, and actual end of input.
Pass compatible tracks as successive arguments to capture their exact concatenation.
Changed formats reject before writing the next track.
Live playback reopens the output instead; see [Queue format changes](#queue-format-changes).
Capture files contain packed, little-endian PCM at the reported format.
These commands never open an audio device.

Each capture reserves a new output directory.
Existing output directories reject without overwriting artifacts.
Failures preserve the partial capture and a failed report when publication succeeds.
The report hashes actual captured bytes, including partial writes.
It reports complete frames and any remaining partial-frame bytes separately.
An absent final report means publication did not finish.

## Bounds and safety

The reader admits regular files with nonblocking opens.
It checks container metadata before handing files to Symphonia.
Metadata has a cumulative one MiB limit and a 256-block limit.
Packets have a one MiB encoded limit and a 65,536-frame decoded limit.
Decoding, allocation, and filesystem work belong on a worker.
They never belong in a realtime output callback.

The reader rejects detected alternating DoP markers in 24-bit and 32-bit carriers.
Marker detection does not prove an arbitrary file's intended sample domain.
Keep known DoP and DSD sources outside the PCM lane.
Physical signal emission requires explicit approval for the selected output.

## Queue format changes

Tracks that share one sample rate, channel layout, and sample width join without a gap.
The join adds, drops, and repeats no frame.

If the next track has another format, the Engine reconfigures the output between the tracks.
It never converts the next track to the open format on its own.
A rate conversion needs an explicit SRC node in a prepared graph.

1. The current track plays to its last frame, and the output drains.
2. The Engine closes the output and reports the `reconfiguring` transport state.
   The stream epoch advances once here, and `playback` is null until the reopen.
3. The Engine opens the same output at the next track's format in the new epoch and reports `buffering`.
4. The next track starts from silence, and the state returns to `playing`.

Every position and counter belongs to the output of its stream epoch.
The reopened output counts from zero in the new epoch.
The closed output's facts leave the state with the old epoch, and its late events are stale.
A same-format join advances no epoch.

For standard local playback on macOS, Earph can use an Audio Unit when the output supports the track’s rate, layout and buffer size.
Pause waits for a silent output buffer. Resume starts at the next source frame and applies the configured gain ramp.
Signal shows the Core Audio client format and identifies the output callback when active.

If the output needs rate conversion, or the profile sets a frame ceiling, Earph uses AudioQueue.
An uncapped AudioQueue can start with silence while its clock settles. Earph counts only source frames toward the track position.
When the track format changes, the listener also hears silence while the device closes and opens.
The Engine does not measure that time, and a DAC can add its own relock time.
No fade runs: each track keeps its exact samples.

The change keeps the mute, the level, the consent, and the session epoch.
A new output starts at zero gain and reaches at most the level that the listener set.
A muted or paused worker submits nothing, so the change runs only during unmuted playback.
A mute or pause during `reconfiguring` holds the next track at its start in the new epoch.
The new output takes no frame before those controls act.
The friendly `earph seek SECONDS` command uses the displayed local queue entry.
It converts seconds to PCM frames or DSD source bits and sends `transport.seek_entry`.
If a compatible join moves to another entry, the worker refuses the seek before moving its cursor.
The owner restores the prior checkpoint and revision after an orderly refusal.
A crash between checkpoint writes can preserve one extra revision.
Recovery opens paused and muted. Checkpoints contain no live cursor or seek destination.
Refresh the current track before requesting another seek.
Raw `sessions.seek` and `transport.seek_dsd` keep their frame and bit contracts.

A seek during `reconfiguring` is refused with `CAPABILITY_UNSUPPORTED`: no track is open to seek in.
A command built on the state before the change fails its revision check as usual.
A pause or seek that left before the close reached the session carries the next epoch itself.
The worker then opens the output in that epoch: a pause holds the next track, a seek the drained one.
A cancel or Stop that arrives while the output is closed opens no new output.
The Core Audio activity counters also restart, because a new output instance owns them.

### Track titles and artists

When Earph opens a local PCM track, it reads the embedded title and artist.
This also applies to the next track when Earph prepares it.
The queue shows the filename until a title is available.
Track details retain the file path.

Controllers can request `queue.display` with the same offset and limit as `queue.get`.
The reply contains the queue page and a `labels` map keyed by entry ID.
Each label contains a nullable `title` and `artist`, each limited to 256 UTF-8 bytes.
Restarting clears the observed tags. Earph reads them again when it opens the file.

### Embedded album covers

The Music view on macOS and the local queue on Linux show artwork for the active local PCM track.
Earph reads embedded PNG and JPEG pictures from the admitted audio file during preparation.
It prefers a front cover. An unclassified picture can supply the thumbnail when no front cover is present.
Files without a usable picture keep playing.

The picture must fit within 256 KiB of encoded data and 1,024 pixels on each side.
The reader also limits decoded image storage to 2 MiB. A large RGB photo can exceed that limit.
The thumbnail averages source pixels and fits within 96 × 96 pixels. Linked pictures are ignored.
Larger pictures also supply a display cover, up to 680 pixels on the long edge.
Earph preserves the aspect ratio and reduces the size until the encoded cover fits within 256 KiB.

Controllers can request `queue.cover` for the active track. Set `include_detail` to true to request larger artwork.
A repeated detailed read returns `STALE_REVISION` after its prepared cover retires.
The applied result has kind `queue_cover` and contains one nullable `cover`.
A cover includes `entry_id`, `width`, `height`, and `rgba`.
Decode `rgba` as standard padded base64, with four straight-alpha RGBA bytes per pixel in row order.
When present, `detail_png` contains a standard padded base64 PNG of the larger cover.
Earph encodes the decoded pixels and discards embedded image metadata.
For a read tied to an observation, supply its owner, session and expected revision.
Discard a reply if the active entry or observed owner context changes before display.

### A track that cannot play

For WAV, FLAC and AIFF playback, Earph checks the next track while the current one plays.
If that check fails, the queue marks the affected track.
The current track plays to the end, then the queue stops at the track that needs attention.

| What happened | What to try | Typical diagnostic code |
|---|---|---|
| The file moved after you added it. | Add it again from its new location. | `ASSET_INVALID` |
| The file is damaged or incomplete. | Try a fresh copy. | `ASSET_INVALID` |
| The track is a local MP3 or AAC file. Earph’s local player currently supports WAV, FLAC and AIFF for ordinary playback. | Open a supported copy of the track. | `FORMAT_UNSUPPORTED` |
| Earph cannot decode this file. For example, a WAV can contain six channels. | Choose a mono or stereo WAV, FLAC or AIFF with 16-, 24- or 32-bit integer samples. | `FORMAT_UNSUPPORTED` |
| Your headphones disconnected, or the output cannot play the track’s format. | Reconnect them or choose a compatible device in **Output**. | Backend code, such as `DEVICE_UNAVAILABLE` |
| The next track’s format conflicts with your playback profile or DSP settings. | Select a compatible profile or prepare the DSP graph for that track. | `FIDELITY_POLICY_CONFLICT` |

A prepared graph belongs to one source format, and the Engine never replaces it with bypass.
The graph tail drains once before the session fails.
Start the queue again at the refused entry, then prepare and commit the graph for its format.
A failed open leaves no output open.
A failed session revokes output consent, as every local source failure does.
When playback stops muted after an output failure or format conflict, both desktops show recovery choices.
Approve the selected output before starting playback again.
If PCM playback reaches a DSD entry, the Engine drains the PCM track and reports the unsupported format.
When playback starts on DSD, the Engine checks the remaining queue before opening output.
A later PCM entry or a change in DSD format therefore prevents the DSD track from starting.
For a DSD retry on fixed output, renew consent and arm the selected profile before starting the DSD session.

If a PCM entry fails because the preceding source is DSD, select the PCM entry for a fresh session.
Approve the output again. If the failed session remains, explicitly allow takeover before starting.
The new session starts muted. For fixed output, arm the selected profile before unmuting.
[Recorded recovery under both fidelity policies](evidence/local-playback/ac11-linux-20261126/manual-pcm-restart.json)

## Output activity

Playback observations include nullable `output_activity` diagnostics.
Capability discovery advertises the supported backends and the measurement boundary.
Only the enabled macOS owner advertises `core_audio`; ALSA observations report null.

One Core Audio output instance owns the counters across its native stream reopens.
`sdk_write_attempts` and `sdk_start_attempts` count entries into the SDK, including failed entries.
`accepted_frames` counts only frames accepted by actual SDK write results.
These counters do not measure OS calls, callback consumption, DAC delivery, or audible output.
`native_open_successes` counts successful opens without changing the original output epochs.
Overflow saturates totals and sets `counter_overflow`; those totals are then lower bounds.

Live observations are samples and cannot establish future inactivity.
A matching Stop acknowledgment carries the final activity sample after cleanup.
Require `close_confirmed: true` to qualify that output scope as closed.
Missing observations and failed closes leave the scope unqualified.
Cancellation retains source-prefix facts while refreshing only the activity diagnostics.

Activity never changes graph identity or grants consent, arming, or signal permission.
Checkpoints and profile packages do not save activity; owner restart clears its playback observation.
Clients must retain integer precision and preserve unknown values rather than inventing zero counts.

## Verification

The public tests generate known WAV samples and lossless FLAC and AIFF counterparts.
Install FFmpeg to run these fixture-producer tests.
Tests compare integer samples, exact seeks, source bytes, and split-track captures.
Failure tests cover missing files, truncation, false lengths, metadata budgets, DoP, FIFO inputs, and partial writes.

The optional private corpus check prints aggregate results without track names or paths:

```sh
cargo run --release --locked -p earph-media --example qualify_corpus -- /path/to/private/corpus
```

On November 17, 2026, 51 qualified PCM cases matched canonical hashes and frame counts.
Four DoP carriers rejected before PCM exposure.
One RF64 case rejected as an unsupported extended container.
Another 34 cases remained outside the selected format subset.
Source hashes matched before and after every exercised case.
No physical output ran.

These checks establish decoder and offline capture behavior.
They do not establish DAC preservation, acoustic safety, DSP continuity, or full M1 completion.
