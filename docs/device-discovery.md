# Owner device discovery

Use the shared `devices.list` and `devices.inspect` commands through private owner IPC.
Supply an explicit `backend`; discovery never chooses another backend or a default output.

```json
{"method":"devices.list","backend":"alsa"}
```

```json
{"method":"devices.inspect","backend":"alsa","endpoint":"null"}
```

The payload belongs in the existing versioned command envelope.
Discovery does not require an active session or an expected configuration revision.
Check `capabilities.get` and its `devices.backends` before requesting native work.
Empty backends mean that this owner has no configured discovery implementation.

## Reads and evidence

ALSA returns advertised playback hints, including compatibility plugins.
Inspection matches the exact hint when present; absent hints leave target presence unknown.
ALSA current properties, native formats, periods, and persistent hardware identity remain unknown.

Core Audio returns current native properties and advertised format ranges.
It preserves raw format IDs and flags, nullable properties, and per-object failures.
An incomplete inventory cannot prove a missing UID is absent.
Duplicate display labels do not merge distinct endpoints.
UIDs longer than the current 256-byte output endpoint limit remain unselectable; the owner never truncates them.

Discovery evidence remains advertised, with an explicit `alsa_pcm_hints` or `core_audio_properties` read boundary.
Property observations do not establish that an output opened, ran, preserved samples, or reached a DAC.
Discovery never returns opened-output identity proof or creates device associations.
Raw names and UIDs stay within private IPC; public diagnostics need redaction.

Selection intent contains only a backend and exact endpoint.
It means the target fits the current output contract, not that it can open or play.
Keep output configuration, profile selection, signal consent, arming, gain, and Unmute separate.
Discovery performs no output open, registration, format write, ownership write, or signal test.

## Receipts and limits

The native list and inspection queries first return `accepted` with no result.
Replay the same command envelope and request ID until its retained receipt becomes terminal.
Matching replay never dispatches the native query again.
Reusing an ID with changed content rejects with `ASSET_INVALID`.
A fresh refresh requires a fresh ID.

Successful terminal receipts contain `result.kind: devices`.
The value binds the owner, backend, completion time, read boundary, and tagged observation.
Observation kinds are `list`, `inspection`, and `failed`.
Lists and inspections include explicit completeness and per-object failures.
Failed observations preserve typed reasons and report confirmed helper cleanup.
An empty complete list differs from enumeration failure.

One pending query remains pinned outside transport operations, including during ordinary receipt-history rotation.
Completed data remains subject to the existing bounded replay window and result-storage admission.
Owner restart clears old discovery receipts; no durable exactly-once guarantee applies.
Queries do not change playback revisions, epochs, output intent, or saved profiles.

Only one helper may run; another new query returns `SOURCE_BUSY`.
Limits are 256 entries, 4096 text bytes, 256 KiB per result, and 2 MiB of retained device-result capacity.
Core Audio keeps its tighter native array bounds.
Oversize data rejects with a typed resource error rather than silently truncating a complete result.
ALSA bounds Rust hint copies before allocating their strings or growing the result vector.
SDK-owned allocations and total native RSS remain unqualified.

The supervisor enforces a five-second native-child deadline and bounded stdout/stderr pipes.
It terminates and reaps the exact owned helper before publishing completion or releasing its slot.
Owner shutdown requests cancellation while the control loop remains responsive.
A committed shutdown request does not prove process exit; actual owner/helper absence establishes that separately.
Unconfirmed native cleanup cannot be claimed as successful or reused for replacement work.

## Embedding and helper configuration

The production CLI explicitly supplies its own verified executable as the discovery helper.
`EngineOwner::bind` alone advertises no discovery backend.
An embedding host must explicitly provide the actual production engine helper:

```rust
let helper = earph_engine::DeviceDiscoveryHelper::from_executable(engine_executable)?;
let owner = earph_engine::EngineOwner::bind(runtime)?.with_device_discovery(helper);
owner.serve()?;
```

The library never assumes that its current executable understands engine helper arguments.
Configuration pins a canonical regular executable owned by the current user or root.
It rejects world-writable executables and checks executable bytes before each dispatch.
The explicitly configuring host owns trust in that executable and its writable groups.
Executable hashing happens before serving or on the supervisor thread, never in the owner control loop.
Neither device-query payload accepts executable paths or helper configuration.

The child runs through exec and receives only a bounded framed query.
It receives no owner runtime path or token and inherits no owner descriptors across exec.
Its environment contains locale and the validated startup `ALSA_CONFIG_PATH`, when configured.
Relative native configuration paths retain their startup working-directory meaning.
Other inherited environment values, loader overrides, and credentials are excluded.
No fallback native thread or alternate receipt cache exists.

Controlled process fixtures establish supervisor behavior only.
Linux ALSA read-only tests do not establish native Mac properties or completed output qualification.

## Saved advertisement evidence

Send `{"method":"devices.evidence.capabilities"}` to discover evidence support.
Its `device_evidence_capabilities` reply lists configured backends, the `record` and `compare` actions, and the `advertised` level.
The owner returns this metadata immediately. The query needs no endpoint and reads no device. Empty backends indicate that the owner has no configured discovery helper.
An older owner returns `CAPABILITY_UNSUPPORTED` for this optional query. Its ordinary `capabilities.get` reply remains usable.

Use `devices.evidence` with an explicit `owner_id`, a null session target, and an exact backend and endpoint.
Set `action` to `record` to inspect that endpoint and save its advertisement.
Supply the current expected revision when recording. Set `action` to `compare` to inspect it against the saved record.
After restart or profile reload, compare again with the current owner.
Both operations use the existing read-only helper and receipt polling.
The terminal result kind is `device_evidence`.

The private runtime holds up to 64 endpoint records across owner restarts.
Each record contains the advertised level, backend, read boundary, observation time and hashes of the endpoint, environment and advertisement.
The environment digest binds the helper executable, OS version, architecture and backend version information.
Recording the same endpoint replaces its baseline. Comparison preserves it.
A changed environment or advertisement makes the prior record stale.
An empty, complete ALSA hint inspection makes a prior record stale. CoreAudio reports a missing UID as a native query failure.
Missing records, unavailable environment facts and incomplete inspections yield unknown freshness.

Freshness describes the logical advertisement at its native read boundary.
ALSA hints contain no observed hardware identity or format.
Firmware identity and independent measurements remain unknown.
These operations grant no playback or signal permission and open no output.

## Saved opened PCM evidence

A local file session can record the format its native PCM output already negotiated.
Keep the owner ID, session ID, revision, device epoch, route and endpoint from the same state snapshot.
Send the IDs and revision in the command envelope. Put the epoch in the action.

```json
{"method":"devices.evidence","backend":"alsa","endpoint":"selected","action":{"record_opened":{"route":"system","expected_device_epoch":2}}}
```

The owner captures the current native observation at admission.
The device worker saves it without querying discovery, opening an output or submitting samples.
The terminal result kind is `opened_device_evidence`.
Its record contains the client format, any observed device format, the native measurement boundary and a hashed session binding.
Save the returned `format_sha256` to look up this format again.
The private runtime retains up to 64 combinations of endpoint, route and negotiated client format in a separate 64 KiB file.

After restart, send the current owner ID and a null session ID.
Supply the digest from the original receipt in place of the example digest.

```json
{"method":"devices.evidence","backend":"alsa","endpoint":"selected","action":{"compare_opened":{"route":"system","format_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}}
```

A matching live negotiation gives `current`.
A changed owner build or OS/backend environment gives `stale`, even while idle.
A changed device identity or device format for the same negotiated client format also gives `stale`.
If the matching format is no longer open, the owner returns the saved record with `unknown` freshness.
Comparison preserves the record. A later explicit record replaces that format's baseline.
These actions confer no playback consent. Exercised and independently measured evidence require separate observations.

## Exercised ALSA client evidence

While the selected local PCM session plays with current output consent, send `record_exercised`.
Use the same envelope, route and device epoch as `record_opened`.
The owner requires positive ALSA client consumption and zero observed native underruns.
It records the submitted and estimated consumed frame counts at admission.
The result kind is `exercised_device_evidence`.
The `device` object holds the opened record and its `format_sha256`.
The `exercise` object binds the counts and test method to that negotiation and session with `observation_sha256`.
This operation reads existing playback observations. It grants no consent and starts no playback.

Use `compare_exercised` with the route and saved format digest to read the private record.
A matching healthy observation must belong to the same session binding and cover the recorded counts.
After a stop or restart, the record remains available with unknown freshness.
An observed change in the recorded environment returns stale.
The exercised ledger retains up to 64 records in 64 KiB and leaves the other evidence levels intact.
The method describes the ALSA client boundary. Physical delivery and payload preservation require independent measurements.

## Review an independent digital capture

Use this procedure to compare one short interval of captured PCM with a device-bound reference.
Select a direct Core Audio output with an observed native UID, or a direct ALSA USB playback PCM with a verified port binding.
The opened client and device formats must agree on packed, interleaved signed 16-, 24- or 32-bit mono or stereo PCM.
On Linux, Earph checks the selected open hardware descriptor against its playback node.
The USB identity includes the kernel controller and port path, vendor, product, serial, configuration, control and playback interfaces, PCM and subdevice.
Earph retains only their digest.
An absent serial, ambiguous playback interface, software route or file/null plugin cannot establish this identity.
Moving a DAC to another port requires a fresh review. Two same-serial DACs on different ports also require separate reviews.
A changed controller or kernel USB topology can also require a fresh review.
Two units with identical descriptors and serials sharing one port at different times cannot be distinguished by these fields.
For a live USB evidence read, the owner asks the worker to check its held PCM, including while muted.
A disconnected PCM cannot confirm a current result.

1. Save the native opening with `record_opened`. Retain its `binding_sha256` and `format_sha256`.
2. Identify the independent digital recorder, return port and transport. Include the firmware revision when known.
   Use the same capture-point description throughout. Earph retains only its digest.
3. Create a reference WAV at an absolute path outside the runtime. Supply the two hashes from step 1.

```sh
earph-engine measure-capture reference \
  --runtime "$runtime" --binding "$binding" --format "$format" \
  --capture-point "$point" --wav "$reference_wav"
```

The reference contains 1,031 frames and its peak is at most −60 dBFS.
The opening, capture point and measurement method determine its samples.
The command writes the WAV and returns its PCM digest. It starts no playback.

4. With explicit signal permission, play the reference through the identified route and capture the independent digital return.
   Export precisely that interval as headerless signed little-endian PCM at the reported geometry.
   Keep the recording outside Earph. Check the recorder, transport, channel order and connection yourself.
5. Preview the comparison. Inspect its binding, format, frame count, reference digest and capture digest.

```sh
earph-engine measure-capture preview \
  --runtime "$runtime" --binding "$binding" --format "$format" \
  --capture-point "$point" --pcm "$recording"
```

6. After reviewing the wiring and recording provenance, stop the owner. Supply the preview's `review_sha256`.

```sh
earph-engine measure-capture record \
  --runtime "$runtime" --binding "$binding" --format "$format" \
  --capture-point "$point" --pcm "$recording" --reviewed-digital-loopback "$review_sha256"
```

Earph rereads the capture and checks every sample before saving the reviewed result.
Replacing or rewriting the capture requires fresh review, even when its payload digest matches.
The review also binds the original opening and capture point.
Matching bytes establish equality for this reference and interval. The operator attests the external recording's origin.
A copy of the generated reference contains identical bytes and cannot establish an independent measurement.
The private ledger retains at most 64 summaries in 64 KiB. It stores hashes, facts, method and timestamps.
The recording, reference, paths and recorder description stay outside the ledger.

To compare the saved measurement, send the current owner ID, a null session ID and the original endpoint.
Replace the example digest with the one you reviewed.

```json
{"method":"devices.evidence","backend":"core_audio","endpoint":"selected","action":{"compare_measured":{"route":"direct_hardware","review_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}}
```

The result kind is `measured_device_evidence`. A later session can match the same observed native identity, route, format and environment.
A closed output gives `unknown`. A changed build or OS/backend environment gives `stale`, including while closed.
A known change to the observed identity or format also gives `stale`. Other endpoints and routes cannot inherit this receipt.
Comparison reads existing observations and leaves output, consent and gain untouched.
Live comparisons cannot inspect the external wiring or device firmware. Repeat the measurement when either changes.
This measured property covers only digital payload equality at the reviewed capture point. Analog output remains unmeasured.

## Read the driver's current playback gain

In the Linux desktop, open **Output / Safety** and choose **Read driver gain**.
The form shows the sampled channel levels, playback switch and owner completion time.
Choose the action again for a fresh sample.

Send `devices.evidence` with the current owner, session, revision, endpoint and epochs.
The owner must already have opened the selected direct ALSA output for local PCM playback.

```json
{"method":"devices.evidence","backend":"alsa","endpoint":"hw:0,0,0","action":{"observe_driver_gain":{"expected_epochs":{"session":1,"stream":0},"expected_device_epoch":1}}}
```

Replay the accepted request to obtain its terminal receipt. An applied result has kind `device_driver_gain`.
Its `gain` contains `channel_centidb` in front-left, front-right order and the master `playback_enabled` switch.
These are separate driver reads. The result also carries the original epochs, endpoint and session binding hashes,
the `alsa_usb_mixer` read boundary and the owner's monotonic completion time.
A null gain means the driver reading was unavailable for that open.
Only the single-feature USB Audio Class 1 S16 stereo 48 kHz route has qualified readback.

A new read shares the existing device helper slot and timeout. A changed stream can return `STALE_SESSION`.
The helper checks the selected PCM node and the thread group that holds the substream.
It opens only the matching control for reading. Stop can close the native PCM during the query.
A replay returns the original receipt. Use a new request ID to sample again.
This observation is transient. Physical attenuation, arming, unmute and volume caps remain separate.
