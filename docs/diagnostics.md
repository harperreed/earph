# Shared diagnostic reads

`signal_path.get` and `metrics.get` use the existing version-one command envelope and receipt path.
Send them through `earph-engine request --runtime DIRECTORY`, LocalClient, or OwnerClient.
They do not open an output, start a source, discover devices, or change product state.
They also work while the owner has no session.
A supplied owner ID must match the current owner.
A fresh request ID reads current state.
An exact retained request replay returns its original historical result.

Each result separates `binding` from `report`.
The binding contains exact local target identities and the owner cut.
Treat that wrapper and the full control reply as private.
Only `report` follows the default shareable allowlist.
It contains no free-form identities, paths, endpoints, source metadata, authored names, error messages, or logs.
Numeric node and stage aliases belong only to that report.
The report omits graph identities because existing activation hashes include private route inputs.
This policy is not a proof against inference from numeric settings.

The signal path distinguishes requested configuration, resolved active compilation, observed playback, and unknown segments.
A configured graph restored from disk is requested intent.
It does not establish an active compiled graph or any playback observation.
Resolved transformations describe the active preview's preparation facts.
Current finite software gain, exact zero, gain ramp, mute, and caps remain separate requested values.
The exact-zero bit selects effective software silence while retaining the finite setting.
Preservation and unknown downstream processing remain independent facts.

Same-rate nodes come from the actual compiler schedule.
Their latency is a path latency in their declared sample-rate domain.
The bypass flag describes an explicit compiled bypass node.
These are compiler facts, not a per-node execution trace.
Each node reports the algorithm version that its own implementation declares.
PEQ, convolution, and SRC use the `ALGORITHM_VERSION` constant of their module in `earph-dsp`.
Input, output, bypass, gain, delay, matrix, sum, and meter run inside the graph runtime and use its `STRUCTURAL_ALGORITHM_VERSION`.
Change the constant with every change that can alter an output sample.
The version is no crate version and no build identity; `running_build` carries those.
A reader accepts only a short name of lowercase letters, digits, dots, and hyphens.
For a streaming graph, the ordinary `signal_path.get` report lists stages and their timing.
Send the read-only `signal_path.stages` request to include the nodes within those stages.
It returns the complete signal path and its observation binding in the same receipt.
The desktop inspector follows a streaming report with this request when you read the signal path.
Older owners continue to provide their ordinary stage report.

Each same-rate stage numbers its authored nodes in compiled order, starting at one.
The node latency counts frames from that stage's input, at the node's reported sample rate.
A converter reports its algorithm version, both formats and any observed delay in output frames.
Aggregate latency across rates remains unknown. The standard graph, signal-path and export bodies retain their original shapes.

`resolved.conversions` lists each resolved transformation that converts rate, format, or channels, in path order.
Each entry holds the resolved fact that requires it:

| Kind | Reason | Fact |
|---|---|---|
| `sample_rate` | `authored_graph_node` | The configured graph contains an SRC node. Earph inserts no SRC of its own. |
| `channel_matrix` | `authored_graph_node` | The configured graph contains a matrix node. |
| `sample_format` | `float64_graph_processing` | The graph processes float64 samples, and the source delivers integers. |
| `sample_format` | `integer_native_output` | The native output takes integers. `dither` reports `none_by_quantization_policy`. |
| `sample_format` | `backend_client_representation` | The backend adapter takes another representation than the native format. |

`dither` is null for every other conversion. The one quantization policy adds no dither.
A reader rejects a conversion list that differs from the list that `transformations` implies.
These reasons come from the compiled plan. They explain no conversion upstream of Earph or inside the output route.
Streaming reports use actual stage formats and stage-local timing.
They supply no scalar aggregate latency or tail across rate domains.
A library's truncated output delay does not establish exact SRC group delay.

Playback observations are the last values retained by Session.
Session does not retain their original epoch or timestamp envelope.
The report therefore leaves sample origin and sample time null.
Its cut describes the owner state that retained those values.
It does not establish a fresh hardware sample or current physical presentation.
Backend format reports retain their actual measurement boundary.
Unknown boundary strings become unavailable; arbitrary strings do not enter the report.
DAC internals and unobserved output-route processing remain unknown.

On Linux and macOS, the worker measures deadline misses and CPU load for local files and HTTP PCM playback.
Linux also reports native ALSA underruns and queue depth.
Core Audio exposes neither a consumed-frame count nor an underrun count for these metrics.
The worker includes its measurements in the playback observation. `metrics.get` reports the last retained values.
State leaves them out.
A metric is null with `not_observed` until the worker measures it.
That covers an owner that has not played, an open first CPU window, and a failed output without a consumed count.
DSD and Sendspin playback report these worker metrics as null with `unsupported`.
The Sendspin source reports its own recovered underruns in `timing.underruns`.

`underruns` counts the native ALSA underruns that failed an output call since the output opened.
ALSA reports such an underrun as `EPIPE`. An underrun that no call meets stays uncounted.
The local worker does not recover from an underrun. Playback fails, and the failure observation carries the count.
No ALSA plugin produces a native `EPIPE`, so the tests inject it at the adapter and at the output seam.
Hardware underruns remain unobserved.

`deadline_misses` counts the periods whose processing took longer than the audio it handled.
That audio is the period itself, or the source audio taken in for it when that lasts longer.
Processing is the graph, gain, and quantization work for one period. It excludes decoding and output writes.
The count starts when the worker opens a playback.
A debug build can miss deadlines that a release build meets, so no test requires a zero count after rendering.

`cpu_load` is the worker thread's CPU time over wall time across the last closed window.
A window closes after one second of playback steps, and when a step ends or fails the stream.
The worker reads the thread CPU clock only then, never for each write.
A window that spans a pause includes the idle time.
A value near one means that the worker never waited for its output, as with the null plugin.

`queue_depth_frames` is the submitted frames minus the frames that the output reports as consumed.
On ALSA it equals the backend delay, because the adapter estimates consumption from that delay.

Available peaks and backend delay retain their declared playback-observation scope.
Saturation count belongs to graph processing since its last reset.
Its saturating maximum is a lower bound, not proof of an exact count.
An observed zero differs from a null value with an unavailable reason.
Software statistics do not measure analog jitter, distortion, or audibility.

## Protective alterations and runtime faults

The output quantizer clamps a sample that exceeds full scale. It never wraps one.
A clamp alters samples that no configured stage asked to alter.
`observed.protective_alteration` in the signal path reports `saturated` while the saturation count is above zero.
The same report then sets `observed.modified`.
The status holds for as long as the count does: until a graph activation resets processing, or another playback replaces the retained observation.
It also holds after playback ends, while the owner retains that observation.
The integer path without a graph applies a gain of at most one, so it reports `none`.

Headroom admission refuses a graph whose peak bound, with the current software gain, exceeds the software cap.
A real owner therefore refuses a clipping graph before it can saturate.
The owner test `executable_headroom_refuses_a_clipping_graph_and_a_clean_run_reports_no_alteration` covers that refusal.
Saturation stays a second line of defense, and the Session and render tests cover it.

A non-finite sample is a runtime fault. Earph never clamps it, zeroes it, or passes it on.
A graph kernel that produces one fails with `OUTPUT_FAULT` and names the failing node.
The quantizer checks every sample again. It refuses the whole period with `OUTPUT_FAULT` and writes nothing.
The render then stays failed, and each later call returns the same error.
The playback worker stops the output and reports a failed source. Session mutes and revokes output consent.
The compiler's peak bounds keep a real owner from producing a non-finite sample.
The worker test `a_nonfinite_sample_fails_playback_and_never_reaches_the_output` injects one through a test-only field of the render.
No release binary contains that field.

Core owns the DTOs, allowlist producer, and semantic validators.
Desktop projection reuses those DTOs and validators.
FFI continues forwarding the same bytes.
Strict readers require nullable fields to exist and reject unknown fields or unsupported versions.
Capabilities advertise each implemented method and its bounds.
Signal-path and metrics reads retain their 64 KiB limit.
Existing receipt history retains results; no event service or new dispatcher is added.

## Network source formats

State reports three formats for every network source. None stands in for another.
Each fact holds a `format`, or null with an `unknown_reason`.

The original format is what the upstream declares for its source.
It is a claim. Earph checks it against nothing.
For an HTTP or UPnP source it comes from the staged DIDL-Lite metadata, as `network_playback.original_format`.
Earph reports it only when exactly one `res` element declares `sampleFrequency`, `bitsPerSample`, and `nrAudioChannels`.
Each value must be a positive decimal number.
Opaque text, malformed XML, a document type, several resources, and a partial declaration all give `not_declared`.
Sendspin declares no original format, so `sendspin_playback.original_format` is always `not_declared`.

The received format is the format of the stream that arrived.
An HTTP or UPnP source reports it as `network_playback.format`, as the FLAC decoder read it.
A Sendspin source reports `sendspin_playback.received_format` from the stream start message.
It is null with `no_stream` while no stream is active.

The output format is the format that the open output takes.
An HTTP or UPnP source reports `network_playback.output_format`.
A Sendspin source reports `sendspin_playback.output_format`. It is null with `no_output` after the source closes.

The desktop consumer requires `network_playback.original_format`.
The desktop also reads Sendspin phase, submitted frames, and each reported format.
Older owners can omit the Sendspin observation or its formats. The desktop keeps those fields absent.
For each reported format fact, the desktop requires either a format or an unknown reason.
The Rust Signal Path screen shows original, received and output formats for HTTP and Sendspin.
Sendspin also shows its phase and submitted frames. A missing legacy field displays as unreported.
A declared original that differs from the received format proves no transcode.
Upstream processing stays an unknown segment of the signal path.

## Event recovery and preview

`events.get` requires a `cursor` field, which may be null.
A null cursor returns current public recovery facts and the latest resume sequence, without history.
A cursor contains the exact local `owner_id` and `after_sequence`.
A replacement owner rejects the old cursor.
Pages contain at most 128 retained state events in ascending order.
Sequence gaps can occur because some state updates do not append events.
The history is not a complete audit log.

`gap` reports expired or future history using Session's existing gap rule.
Adopt the current recovery snapshot after a gap, then resume at its event sequence.
Historical entries are context; do not apply them over that recovery snapshot.
Recovery covers public transport, mute, gain, error-category, and cut facts.
It is not a full private Session snapshot.
Each page has its own cut; multiple pages do not form a frozen snapshot.
An events result has a 256 KiB limit.
Event request IDs are omitted.
Event clocks retain Session's state clock; they do not timestamp receipt arrival or a fresh hardware sample.

`diagnostics.preview` captures one owner cut without a source or device query.
Its report retains an immutable UTF-8 JSON string in `bytes`.
The SHA256 and byte length describe those exact decoded string bytes.
Do not hash the outer JSON string's escape syntax or the private binding.
The bundle includes signal-path, metrics, public recovery, and up to 1024 retained state events.
The same typed validators check the producer and desktop consumer.
Sample origins remain unavailable where Session never recorded them.

Preview payloads have a 512 KiB limit, with a 64 KiB metadata allowance.
The final control receipt must also fit the existing 1 MiB frame limit.
One current candidate expires after 30 seconds on the owner's monotonic clock.
Expiry is checked on the next owner command; no background timer or queue is added.
An exact retained replay returns the original bytes after expiry.
That replay does not restore live candidate authority.
A fresh request captures a fresh cut; its revision can remain unchanged.
Failed admission preserves the previously live candidate.

All diagnostic receipts and candidates share an 8 MiB retained-payload budget.
Admission conservatively charges result bounds, metadata, shared Arcs, and staged copies.
The budget can reject new reads before the 1024-receipt count limit.
It excludes allocator and OS overhead and does not measure total process memory.
No unresolved operation is evicted to make room.

The Engine attaches its compiled-package record after restore and before publishing its endpoint.
The context accepts one Engine-validated record before diagnostic observations.
It remains outside checkpoints and State snapshots.
Without an attached producer, `running_build` explicitly reports `not_provided`.
Compiled package facts differ from runtime executable identity and execution-checkout facts.
The shared build helper declares separate Engine and harness input sets.
Both retain component sorting and u64 little-endian hash framing.
The record includes the dependency lock and selected source inputs, rather than every checkout file or build setting.
Unknown compiler, target, profile, and Git facts stay explicitly unavailable.
The preview runs no Git or build command.

The bundle's `environment` says where the owner runs.
`os` and `architecture` come from the binary that the owner executes.
`os_release` holds the three leading numbers of the kernel release.
The engine reads it once at startup from Linux’s `/proc/sys/kernel/osrelease` or Darwin’s `kern.osrelease`.
On Mac this identifies the Darwin kernel. The macOS product version uses a separate numbering scheme.
The text after those numbers never enters the bundle, and Earph reads no host name.
If the release is unavailable or lacks three leading numbers, the bundle reports `not_observed`.
The compiled target, the commit, and the dependency lock stay in `running_build`.
The selected and observed backend stay in `signal_path`.
The backend library version and the driver stay unreported.

A preview starts with `test_inventory: "not_attached"`.
In the Mac listener, open **File → Export Diagnostic Report…**. In the operator app, open **Diagnostics**.
Select **Include a playback test result** and choose `playback-test.json`.
Capture a preview to see exactly what will be exported.
The `earph-harness render` command saves `playback-test.json` alongside its capture for both completed and failed offline renders.
The file identifies the fixture, harness source inputs, fault schedule and output capture by SHA-256.
It records the PCM format, block size, fixture, decoded and output frame counts, and the pass or failure outcome.
It contains no paths, audio samples, names or log messages.

For a repeatable DSP test, run `earph-engine render-graph --playback-test branch-impulse-v1 --output NEW_DIR`.
Choose its `playback-test.json` in the same picker.
The engine decodes an embedded public stereo impulse and renders it through a three-frame delay and a parallel dry branch.
The result identifies the fixed input WAV, compiled graph, producing engine build, actual frame counts and reread capture digest.
The exported `replay_command` runs this public test in a new `earph-graph-test` directory.
Eight input frames produce eleven output frames in the reference capture.
The engine marks a completed render that differs from the reference as `mismatch`.
The test’s `producer_environment` records its OS family, architecture and numeric kernel release.
A test from an earlier build can omit this field. The export preserves that omission.
The bundle’s `environment` describes the owner that prepared the preview. That owner can use a different build or graph.

A control client can pass this file’s JSON object as `playback_test` in `diagnostics.preview`.
The preview includes this caller-supplied result under `test_inventory.reviewed_offline_render`.
The test describes virtual playback of its fixture. The diagnostic signal path describes the owner at preview time.
The command reproduces the public graph test. The owner’s listening session stays marked `incomplete` because the export omits private tracks and settings.
Review the preview before exporting it to a local directory.

## Explicit artifact publication

Review `diagnostics.preview`, then send `diagnostics.export` with its SHA256 and an explicit absolute `directory`.
Export requires the current owner and revision.
The worker writes the retained bytes; it never gathers another preview.
The active export pins that candidate and refuses new previews until the worker retires.
Profile and diagnostic artifacts share one bounded worker slot.
Cancellation and expiry preserve that slot until actual completion.

The destination must not exist.
Its parent must be private and owned by the current account.
Every path component uses a nofollow directory descriptor.
The worker stages exactly `manifest.json` and `diagnostics.json` in a private sibling directory.
It checks regular files, private permissions, single links, exact inventory, lengths and digests before installation.
It rechecks named parent and stage identities before the exclusive no-replace rename.
It syncs the files and directories, then validates the installed directory through bounded readback.
The aggregate file bound is 589824 bytes.

Artifact results are local and contain private paths and request identities.
Their binding retains the admission cut, even if product state changes during work.
The completion clock does not claim a current product snapshot.
Effects distinguish `unchanged`, `stage_retained`, `installed_verified`, `installed_sync_uncertain`, and `inspect_required`.
An accepted export uses `inspect_required` because filesystem work can begin before its reply arrives.
Only a verified installed export reports successful publication.
Failed and cancelled jobs retain their known effect phase and original staging locator.
Renamed paths can make that locator uncertain; inspect the explicit destination before deciding what happened.
The worker never deletes stages or published directories.

Send `diagnostics.inspect` with the explicit destination and expected bundle digest to reconcile uncertain outcomes.
Inspection uses the same bounded worker, reads without repair, and reports `missing`, `matching`, `conflicting`, or `unreadable`.
A missing destination says nothing about retained stages elsewhere.
Repeat the original retained envelope to obtain its pending or terminal receipt without repeating publication.
An owner replacement requires a fresh inspection request bound to the replacement owner.

Send `diagnostics.cancel` with the target request ID to request cancellation from the current owner.
The cancellation result distinguishes `requested`, `already_terminal`, and `unknown_operation`.
It does not claim that filesystem effects were undone.
An already verified installation can win the cancellation race.
The five-second deadline is cooperative; a blocked filesystem syscall can delay cancellation and normal thread joining.
Shutdown requests cancellation and drains worker completions before joining outside the UI thread.

The native export workflow still needs platform qualification.
This backend does not complete T17, OBS-03, AC-34, AC-38, or AC-39 by itself.

## Desktop workflow and Linux software checkpoint

The desktop presents current signal-path, metrics, event and preview observations with their owner cuts.
Successful diagnostic reads retire their receipt rows after adoption into those current views.
Read the visible observation identity rather than assuming its receipt remains in the history panel.
Artifact publication and inspection retain their original local receipts for reconciliation.
Raw local receipts contain private identities and paths; only the reviewed redacted payload is shareable.

Preview acknowledgment binds its request identity and explicit destination.
Destination edits, another capture and owner changes clear that acknowledgment.
The owner decides expiry and candidate replacement when export reaches admission.
An accepted operation keeps its exact polling identity while freeing foreground delivery.
Ordinary delivery pressure preserves captured intent and reconciliation in the existing waiting slot.
Mute and Stop have two independent bounded safety admissions.

The integrated Linux source passes 1157 canonical tests with zero failures and five existing skips.
Actual owners, files, CLI, Rust foreign-client and desktop workflows exercise export and uncertain delivery recovery.
The canonical test command collects failures from every test target before reporting failure.
See [the software receipt](evidence/diagnostics/artifacts-linux-software-20261119.json).

The first native diagnostic run stopped because its harness expected retired read receipts.
It does not establish diagnostic action delivery or native diagnostic acceptance.
Native verification must use current observation identities and distinguish reconstructed reads from original wire bytes.
Observer tools must not replay preview commands; an evicted receipt identity can gather another candidate.
Current-source Mac software checks and Mac window qualification remain pending.

## D1 Linux qualification

The published D1 baseline passes 1071 canonical tests, with zero failures and five existing skips.
Formatting, strict workspace Clippy, catalog validation and dependency validation pass.
Real owner cases cover CLI, Rust FFI, the shared client and standalone exact replay with output unopened.
Real compiler and Session cases prove private route inputs cannot change the shareable report.
The shared decoder rejects four independent source/native format corruptions.
Valid hardware caps survive reads and checkpoint restoration across the existing policy domain.
All source hashes remain unchanged throughout that run.
See [the Linux receipt](evidence/diagnostics/reads-linux-20261119.json) for exact products, checks and limits.

## Preview and provenance Linux qualification

The integrated source passes 1109 canonical tests, with zero failures and five existing skips.
Formatting, strict Clippy, catalog validation, dependency validation and product builds pass.
All 1835 source hashes remain unchanged during qualification.
Focused actual CLI and Rust FFI checks verify event recovery, exact preview replay and the compiled Engine record.
The standalone shared desktop client decodes the same owner results and joins the Engine with exit zero.
Real build producers verify the shared input order, length framing and explicit unavailable facts.
The compiled record stays unchanged after a real hashed input changes.
New provenance fixtures remain available for inspection.
One independent review covers the shared producer, consumers and final test changes.

Mac Clippy found Linux-only test support visible on macOS.
The source now gates that support consistently with its existing Linux-only tests.
The next committed-source Mac build must verify that fix.
No current Mac compile or window pass follows from the Linux result.
See [the preview receipt](evidence/diagnostics/preview-linux-20261119.json) for exact hashes and remaining limits.

The [active zero GUI receipt](evidence/desktop/native-zero-linux-20261120.json) binds the later frozen Linux software-output build.
Twenty-four native actions verify active graph diagnostics, exact zero, finite exit, mute independence, and FactoryDefaults.
All 109,975 exported bytes match the exact native preview text, and inspection reports Matching.
The owner, GUI, and capture reader exit normally.
This proof covers private X11 and an ALSA file-to-null PCM boundary; physical output and other platforms remain separate.
