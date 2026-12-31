# Outbound Sendspin transport

`earph_network::sendspin` owns one explicitly started, roleless outbound connection.
It drives the existing `ClientSession` through an unsplit WebSocket.
It creates one current-thread Tokio runtime and one operating-system thread.
The CLI requests discovery separately from the transport.

To find a server, run `earph sendspin discover --interface INDEX` with a positive OS interface index.
The command asks the native service for `_sendspin-server._tcp.local.` on that interface.
It prints up to 16 permitted numeric WebSocket URLs, one per line.
A browse lasts up to five seconds. Empty output means it found no usable candidate.
On Linux the system bus and an existing Avahi daemon must be available.
Use a selected URL with `earph sendspin pair --server URL`. Start playback separately.

Call `SendspinConnectPermit::new` with an opaque owner, nonzero connection and grant generations, expiry, endpoint, and pins.
The endpoint must use explicit `ws`, a nonzero port, and an absolute path.
The conservative syntax rejects userinfo, queries, fragments, whitespace, controls, backslashes, and percent escapes.
Pins use the unchanged Network address predicate.
Literal endpoint addresses must match every supplied pin.
Hostnames never invoke DNS.
The client opens pinned addresses sequentially within one absolute connect deadline.
`wss` returns `TlsUnsupported`; it never downgrades.
No ambient proxy, cookie, Origin, authentication header, redirect, or TLS root enters this transport.
Mandatory Noise authentication remains inside `ClientSession`.

Construct `SessionConfig` with injected credentials and an authoritative catalog.
Pass one explicit `ClockConfiguration` with a caller-owned `MonotonicDomain` and `TimePolicy`.
The domain uses a private monotonic origin and a nonzero generation.
Clones sample that same domain.
Choose a fresh generation when replacing the clock domain.
Transport admission grants no clock or output authority.
Set `supported_roles` to an empty array.
Role-specific `_support` fields are rejected, including player format offers.
Use `roleless_session_limits()` or tighter values.
The catalog must have capacity five and at most five records and superseded identifiers.
This bound places its canonical encoded payload below 65536 bytes.
The driver retains the session's authoritative catalog and never maintains a second copy.
Protected credentials remain subject to the existing catalog planner.
`start` compares the supplied permit with the caller's exact current permit.
It also fences the session's connection generation.
Retire the existing owner before replacement.

Implement `SendspinServices` for admission, candidate generation, and catalog commit.
Each method must return promptly with an owned `Operation`.
Polling that operation must never block or prompt.
Service methods and futures must not panic.
Dropping admission or candidate work must cancel that work and release its resources.
Keep synchronous keyring calls outside this runtime.
Acknowledge commit success only after the caller's required durable write and fresh readback.
Return `Unchanged` only when the previous document definitely remains unchanged.
Return `Uncertain` when the exact storage outcome needs recovery.
Never retry an uncertain commit inside the service.
An uncertain result blocks another `start` on that worker after retirement.
Call `acknowledge_recovery` only after fresh caller-owned storage recovery resolves the prior document.
The prior observer keeps its uncertainty visible after that acknowledgment.
The driver applies each result with its captured original session ID.
It stores at most one operation of each kind without a completion queue.
These three owned slots remain below the four-completion ceiling.

Pairing and empty activities still require affirmative admission.
The driver rejects every active role and every activity except pairing.
Application sends are limited to explicit core JSON `client/goodbye` traffic.
The dedicated clock driver owns every `client/time`; generic producer APIs reject caller-stamped probes.
The caller must validate each core payload before submitting it.
Rejected sends return their original producer message.
Rotation suppression returns producers through bounded `Unsent` event leases.
No internal queue retains an unbounded rejected-producer list.

`SendspinHandle` controls commands and cancellation.
Dropping the handle requests cancellation.
`SendspinObserver` only reads diagnostics and drains events.
Dropping an observer grants or revokes no authority.
An `EventLease` retains byte and entry credits until it drops.
Holding a consumer lease therefore still consumes queue capacity.
Producer admission reserves byte and entry credits before any JSON parsing.
Pending enqueues share those credits with queued commands.
Dequeued commands keep their credits through session validation and ownership transfer.
Parsing holds no state lock, so cancellation and commit completion can proceed.
Concurrent decoded producer payloads share an outer allowance bounded by the aggregate producer limit.
Invalid or cancelled input releases its reservation and returns the original producer.
Cancellation and acknowledged commit completion bypass ordinary queue capacity.
Queue exhaustion fails closed without cancelling acknowledged durable work.

The transport retains each `WriteId` through complete WebSocket flush.
Successful buffering alone never acknowledges a session write.
A local complete flush proves no remote delivery or processing.
Observed close, partial failure, expiry, or cancellation poisons any outstanding write as uncertain.
For a valid peer Close, the original socket drains its existing buffer and queued Close reply within `close_ms`.
Draining an already-issued frame creates no Complete receipt for the poisoned session write.
Successful reply flush reports `PeerClosed`; an expired flush reports `Deadline`.
A socket that fails or ends without a Close reports `Lost`, which is no protocol error.
`Observation.close_code` keeps the status code of a peer Close, and decides nothing.
An upgrade that HTTP 401 or 403 answers reports `UpgradeRefused`. Every other failed upgrade reports `Upgrade`.
`Observation.upgrade_status` keeps the HTTP status of either.
A `server/unpair` on a player connection that runs on a pairing record ends the connection with `Unpaired`.
The driver first sends `client/goodbye` with the reason `unpaired`, then a WebSocket Close.
The write deadline bounds that goodbye, and a session that cannot send ends without it.
The consumer never sees that `server/unpair`. A connection without a pairing record ignores it and passes it on.
The driver removes no pairing record. The specification asks the client to remove it; see [Refused or gone](#refused-or-gone).
If the transport stays unwritable, the deadline ends the reply attempt and the socket closes.
The transport never re-encrypts, retransmits, or resumes that write on another socket.
RFC fragmentation and Ping/Pong remain below the complete-message session boundary.
The driver sends a Ping every `ping_ms` and ends the connection with `Deadline` when no frame arrives within `pong_ms` of that Ping.
Every frame from the peer answers a pending Ping: a Pong, a Ping, and any message.
The driver judges that allowance only after its socket had nothing to read and its runtime parked once with the allowance spent.
A Network thread that stalled past the allowance therefore reads a waiting answer first.
A peer that still sends audio or clock replies is therefore never lost for a late Pong.
The worker samples checked monotonic microseconds when WebSocket delivery returns a complete message.
Its single `ReceiveStamp` survives ciphertext queues, plaintext queues, and final-fragment reassembly.
The session derives milliseconds from that stamp for its existing deadlines.
It never reconstructs microseconds from truncated milliseconds.

The existing Network thread also owns one roleless `TimeSync` driver.
A probe stays an opaque, bounded offer while earlier output or socket readiness blocks it.
After socket readiness, the worker samples T1 immediately before serialization and encryption.
Only accepted `start_send` records an emitted probe.
Probe writes use existing control ownership and leave the ordinary producer slot available.
Probe fragments finish before a queued producer starts.
The original `WriteId` still waits for complete flush and retains uncertain-write shutdown.
Authenticated `server/time` replies feed the clock before ordinary event publication or timeout polling.
The worker consumes these protocol replies internally, without charging consumer event credits.
Integer, echo, binding, and domain checks reject unauthorized samples without extending a deadline.
Suppression or blocked ordered session delivery abandons the incomplete burst before later clock advancement.
A released held reply retains its original stamp and cannot update an abandoned probe.
Re-handshake preserves the established filter; activation permits fresh probes.
A fresh connection, server binding, or domain creates a fresh filter.
The existing reducer owns every numeric, burst, timeout, age, and cadence policy.

Transport and service deadlines use absolute monotonic instants.
Control traffic never extends a partially flushed write or a handshake exchange.
Admission and candidate timeout cancel their owned operation and close the socket.
Commit timeout closes the socket while retaining its acknowledged operation.
`AwaitCommit` remains observable until the exact callback reaches the original closed session.
`retire` performs one bounded wait and returns `CleanupTimeout` while retaining its thread handle.
A later `retire` joins that same owner.
`Drop` requests cancellation and joins owned work; only explicit retirement promises a bounded wait.
A caller service that never resolves its acknowledged commit therefore prevents successful retirement.

`Observation` exposes redacted phases, generations, deadlines, queue usage, operation ownership, terminal reason, and join state.
The reducer owns its phase deadline and exposes no getter.
`session_deadline_ms` explicitly remains unavailable.
Root accepted this diagnostic limitation without changing reducer deadline enforcement.
Transport and service deadlines report only the actual deadlines this module owns.
Message counters and `last_arrival` expose the single checked microsecond delivery stamp.
Receive stamps and mapping facts use the supplied clock domain.
Transport and service deadline diagnostics retain their existing worker-relative millisecond origin.
`Observation.clock` copies the bound mapping snapshot, revision, age, status, and diagnostics.
Debug output omits mapping estimates and authenticated identity bytes.
A mapped snapshot grants neither player availability nor output readiness.
An availability declaration has no playback timestamp. If its clock estimate improves while the declaration waits to flush,
the receiver uses the current estimate for the same connection and clock domain. Both estimates must still be usable.
The activation and playback authority must remain valid through the final write.
Errors and Debug output omit URLs, identities, pins, credentials, tokens, and raw messages.

The default ceilings are 8192 endpoint bytes, eight pins, and one socket.
Connect and upgrade each allow 3000 ms.
Complete writes and caller services each allow 5000 ms.
Cleartext and WebSocket messages allow 100000 bytes; encrypted messages allow 65535 bytes.
Frame payloads allow 100000 bytes.
WebSocket read, write target, and maximum write buffers are 4096, zero, and 131072 bytes.
Session input, output, and reassembled bodies each allow 1048576 bytes.
Session metadata allows 64 pending messages and 4096 fragments.
Exchange and assembly deadlines each allow 30000 ms.
Ordinary commands allow 16 entries; events allow 32 outstanding entries, including leases.
Producer and event bytes each share a 1048576-byte aggregate ceiling.
A paired player limits its generic goodbye producer to 65,536 bytes to reserve space for its track display.
The conservative outer payload allowance is 8388608 bytes.
This bound describes owned payload capacity, rather than allocator RSS or kernel buffers.
Ping, Pong, close, and retirement ceilings are 30000, 10000, 1000, and 1000 ms.
Callers may tighten these ceilings; construction rejects zero or excessive allowances.
The explicit zero WebSocket write target is intentional.

The selected WebSocket dependency is exact `tokio-tungstenite 0.30.0` with only `handshake`.
It uses exact Tokio 1.54.1 and futures-util 0.3.34.
Only futures `sink` and `std` are requested directly.
The existing workspace already enables its other shared futures features.
The exact locked closure and actual license hashes appear in `docs/dependency-lock.json`.
`THIRD_PARTY_NOTICES.txt` retains their actual license texts.
MIT terms permit this use while preserving their notices.
No upstream implementation was copied into Earph.
The pinned Python peer remains a separately installed Apache-2.0 test tool.
Its distribution must preserve its own license and any applicable notices.

Run focused tests with `cargo test --locked -p earph-network` and `cargo test --locked -p earph-sendspin`.
Set `EARPH_SENDSPIN_PEER` to the pinned existing interpreter launcher for the ignored `sendspin_python` test.
Set `EARPH_PAIRING_FIXTURE_ROOT` to private retained storage before that test.
The peer verifies the installed Noise, wire, handshake, and pairing module hashes.
It also checks aiohttp source hashes against the exact wheel pinned by the existing lockfile.
The fixture uses an admitted private interface and ephemeral ports.
Its filesystem store contains synthetic credentials and is development-only.
Each scenario restarts a separate process to read and verify its committed catalog.
Do not use it as a production persistence fallback.

The [pure player timeline](sendspin-timing.md#pure-player-timeline) now provides bounded, generation-bound PCM ownership and lifecycle handling.
The transport advertises that player and delivers its typed events; the Engine's playback worker operates it.
See [Player stream lifecycle](#player-stream-lifecycle) and [Pinned Python player peer](#pinned-python-player-peer).
Timing stays `unqualified`: output-clock mapping, drift correction, and physical synchronization remain unqualified.
The worker measures drift and changes no frame for it by default; see [Drift correction](#drift-correction).

The dormant Engine [native services bridge](sendspin-native-services.md) connects explicit credential ownership to these services.
It requires a definitively committed document and explicit activity admission.
It does not start the transport or provide a player.

## Owner control surface

`EngineOwner::with_sendspin` enables the player source for one server.
The launch configuration holds the server URL, one pinned address, the server public key, and the credential store.
IPC never supplies a connection target.
Capabilities list `sendspin` only for an owner launched with this configuration.

`sources.sendspin.start { device_id, takeover, drift_correction }` starts a new muted session.
`drift_correction` is optional and defaults to `false`; see [Drift correction](#drift-correction).
The native listener sends its mute preference in the optional `listener_keep_muted` field when the listener chooses Join.
A value of `false` requests one release of startup mute on the first prepared connection.
Core checks the current output, gain, mute and processing policy at that point. If the connection drops before that release, Earph stays muted.
Omitting the field retains the manual unmute behavior.

The command needs an approved matching output and a disconnected source. If a compatible filter was saved, the session stays muted until that filter is prepared and committed.
`takeover` is optional and defaults to `false`. With an existing session, only `takeover: true` starts; see [Source takeover](#source-takeover).
`sources.sendspin.get {}` reports the phase, the connection generation, the source observation, and the last failure.
State reports the source as `sendspin_playback` with timing qualification `unqualified` and no audible position.

During a stream, local `graph.validate` can preview a same-rate Float64 graph, including an imported FIR.
Validation requires matching received and worker-output PCM formats and an output policy that permits processing.
The preview reports the opened backend’s client format separately.
The preview reports the graph’s declared latency and includes the live transport, timeline, and output in memory admission.
Validation leaves playback untouched. Use `graph.prepare` and `graph.commit` to install the filter at a muted output boundary.
The preparation token expires when the stream restarts, even if the replacement uses the same format.
After commit, unmute to hear the filter. The scheduler includes its declared delay in frames exactly once.
The player requests additional server lead and buffer time, rounded up to whole milliseconds.
Preparation refuses a graph when its delay and the device delay would exceed the five-second server buffer.
The existing stream keeps playing after this refusal.
For an active graph, `metrics.get` reports the quantizer saturation count since its latest reset.
`signal_path.get` reports protective saturation when that count is positive.
To switch named profiles, choose one saved for Sendspin and prepare and apply it on the current output.
After a successful switch, approve that output for the selected profile and unmute.
A frame limit below the filter delay leaves the current profile playing.
Profiles with the same filter request the same server lead even when their frame limits differ.
A reconnect mutes the session. Prepare and commit the saved filter against the new stream before unmuting.
Between chunks, idle silence carries the delayed samples through the filter.
A server stream end cancels pending audio and clears filter history immediately.
See the [Linux filtered output capture](evidence/sendspin/fir-application-linux-20261127.json).
The [Linux profile-switch capture](evidence/sendspin/latency-profiles-linux-20261128.json) records the rendered frames and server timing through three profile activations.

Unmute waits until the server knows that the player is available.
The server moves transport between `buffering` and `playing` inside the session.
It cannot create a session, change epochs, unmute Earph, or change Earph's volume.
It can set its own volume and mute, which only attenuate; see [Server volume and mute](#server-volume-and-mute).
`sessions.pause` is a safety control and ends the session exactly as `sessions.stop` does.
This source cannot hold a stream, so nothing resumes it; start a new session instead.
Pause keeps its ordinary fences: the owner, the exact session, and the exact expected revision.
Stop alone accepts an older revision for the observed session.
The Host sends the worker its stop before it persists the pause.
Core rejects `sessions.resume` and seeks for this source with `CAPABILITY_UNSUPPORTED`.
The server owns the queue of this source. A session that declares the controller role sends play, pause, next, previous, and seek to it; see [Upstream transport commands](#upstream-transport-commands).
Core ignores a source event whose connection generation or epochs are stale.
A source that closes with an error fails the session with that error code.
A clean close, a stop, or a pause clears the session.
A lost server is the exception once the server knew this player: the session stays, and the Host connects again.

## Source takeover

Sendspin follows the one rule of every source, from [SPEC.md section 5](SPEC.md#5-playback-sessions-and-source-arbitration).
Only one source owns the zone. An explicit start with takeover stops the prior session, invalidates its data, and starts the new source muted.
A start without takeover fails with `SOURCE_BUSY` and the message `explicit takeover required`.
Connecting Sendspin steals nothing. The server cannot create a session, so a server stream alone never interrupts another source.
The explicit request is always an owner command: `sessions.start`, `sources.start_http_flac`, a renderer Play with the takeover right, or `sources.sendspin.start`.

One playback worker thread opens and closes the output. It handles one action at a time, so two sources never hold the output together.

Out of Sendspin, for example `sessions.start` with `takeover: true` during a stream:

1. Sendspin owns the output: the worker's Sendspin source writes it.
2. Core commits the new session with the next session epoch, muted. It closes the Sendspin connection fence in the same commit.
   From here Core refuses every event and every progress report of that connection with `STALE_SESSION`.
3. The Host sends the new source's start action. Sending it sets the cancel flag of the Sendspin source.
4. The worker takes the start action. It closes the Sendspin source first: it cancels the connection handle, stops the output, and resets the scheduler.
   The cancel carries the goodbye reason. Network sends the goodbye on its own thread, and the worker does not wait for it.
   The stop drops the audio that the output held. The timeline and its queued chunks go with the source.
   No source owns the output now.
5. The worker prepares the new source, which opens the output. The new source owns the output and stays muted until an explicit unmute.
6. The Host runtime sees the released fence. It revokes the admission policy, joins Network, and joins the credential supervisor.
   The phase goes from `closing` to `disconnected`. It drops the reconnect facts, so no retry runs and no attempt opens the output.

The player first sends `client/goodbye` with the reason `user_request`, as it does after `sessions.stop`.
See [Goodbye on a local close](#goodbye-on-a-local-close).
It sends no `client/state` with `available: false`; that declaration does not exist in this player yet.
A chunk of the retired stream has no way back: its socket is cancelled, its timeline is dropped, and Core fences its connection generation.
The server gets the output back only through a new `sources.sendspin.start`, and that start waits for `disconnected`.
A takeover during `reconnecting` follows the same steps from step 2. The pending retry ends at step 6.

Into Sendspin, `sources.sendspin.start` with `takeover: true` during local playback:

1. The local source owns the output.
2. Core commits the Sendspin session with the next session epoch, muted, in `preparing`. Core refuses local events while Sendspin owns the session.
3. The Host sends the worker a retire action for the local source in the same command.
   The Sendspin start action comes only after the credential load, and the local source must not play until then.
4. The worker stops the local source and closes its output. No source owns the output.
   It keeps a close failure, and the Sendspin start at step 6 then fails the session with that error.
5. The Host runtime loads the credentials, starts Network, and sends the Sendspin start action.
6. The worker opens the output for the Sendspin source. Sendspin owns the output. Unmute waits until the server knows the player.

An outgoing HTTP or renderer source retires through its own retirement action at step 3, and the worker defers the Sendspin start until that retirement ends.
A saved local graph prevents takeover while another source is active. Stop that source before joining Sendspin with its saved filter.
A renderer-owned graph can retire with its source when the owner has no saved local graph.
Sendspin cannot take over its own session: a second start fails with `SOURCE_BUSY` until the first connection is `disconnected`.
A stop or a shutdown after either commit acts on the new session and cancels what the handover left pending.

The `sendspin_owner` test target covers both directions through a real owner and the in-repo test peer.
Its takeover cases capture through a FIFO, so the capture keeps the audio of both sources in order.
They check the retired chunks, the missing reconnect, a takeover during `reconnecting`, and a stop and a shutdown inside a handover.
The stop, pause, shutdown, and takeover cases also read the goodbye and its reason at the test peer.
A name runs single cases, for example `cargo test --locked -p earph-engine --test sendspin_owner -- takes`.
Core tests cover the HTTP directions. No test runs an HTTP or renderer handover with Sendspin through a real owner.

## Goodbye on a local close

The player tells the server why it ends a connection for a local reason.
The specification defines `client/goodbye` for a deliberate close, and it lets the client close right after that message.

| Local reason | `reason` |
| --- | --- |
| `sessions.stop`, `sessions.pause`, and a takeover by another source | `user_request` |
| `owner.shutdown`, and an owner process that ends with a live source | `shutdown` |

The specification says what the server then does:

- `user_request`: the user asked to disconnect from this server. The server should not connect again by itself.
- `shutdown`: the client goes offline. The server should connect again by itself.

Both rules mean little here. The specification leaves the next connection to the client when the client dialed, and this player always dials.
The pinned aiosendspin 10.2.1 server removes the player from its registry at once after either reason.
Without a goodbye it assumes a restart and keeps the player for 180 seconds.
A takeover is no `another_server`. That reason names a switch to another Sendspin server, and the pinned Music Assistant provider then shows the player as held elsewhere.

The player sends no goodbye in these cases:

- The source failed, for example on an output fault. No reason of the specification fits.
- The connection ended by itself, or its permit expired.
- The server never activated the session, so the session can send nothing.

`server/unpair` keeps its own goodbye with the reason `unpaired`.

The goodbye is best effort and bounded. The Network thread sends it after the cancel:

1. It finishes the writes that the session already owes the socket.
2. It sends the goodbye.
3. It sends the WebSocket Close, as it did before.

Steps 1 and 2 share one bound of 200 ms. Step 3 keeps the transport's close ceiling of one second.
A socket that takes no bytes ends the attempt at the bound, and the connection closes without the goodbye.
The playback worker stops the output before any of this and never waits for it.
A takeover therefore opens the output for its new source as fast as before.
The phase stays `closing` for at most 200 ms longer, and an owner shutdown waits for that join.

The playback worker and the Host runtime both end a connection, and either can be first.
Each gives the same reason, and Network keeps the first one.
A connection that was cancelled without a reason takes none afterwards, so a failed source never says `user_request`.
The worker learns of a shutdown from a flag that the Host sets before it cancels the source.
An `owner.shutdown` that the full command queue refuses sets no flag. Its cancel still ends the source, with `user_request`.

Unverified: no test ran a goodbye against a real Music Assistant server.
The pinned Python peer parses the goodbye with the pinned model; see [Pinned Python player peer](#pinned-python-player-peer).

## Server volume and mute

The player offers the `volume` and `mute` commands of the player role.
Its `client/state` player object carries `volume`, `muted`, and `supported_commands: ["volume", "mute"]`.
The hello declares nothing for them: the pinned specification names the commands only in the state.
The player does not offer `set_output_delay`.

Earph's own volume, caps, and mute are the user's safety controls. No server command touches them.
The server's volume and mute form a second stage that belongs to the Sendspin source:

- Volume 100 passes every sample unchanged. Volume 0 is silence. Every value between attenuates.
- The amplitude is `(volume / 100)^1.5`, the curve that the specification gives. Volume 50 is about -9 dB.
- The stage runs behind Earph's gain, and its amplitude never exceeds 1. The output is therefore never louder than Earph's level.
- The server's mute is a flag on that stage. A server unmute restores the server's volume and nothing else.
- An Earph mute silences the audio before the stage, so a server unmute cannot clear it.
- A volume command never clears the server's mute, as the specification requires.

A change inside contiguous audio ramps over 960 frames, which is 20 ms. The ramp advances with scheduled audio.
A change while no audio flows applies at once: between two streams, before an anchor, and during idle silence.
A ramp that is still open when the audio breaks off ends at its level, because silence follows.
The next audio therefore starts at the commanded level from its first frame.
Each stage rounds to whole samples, so audio that both stages attenuate is rounded twice. No dither exists.
At volume 100 without a mute the stage changes no bit, and the worker test compares that capture bit for bit.

The stage attenuates under every volume mode and fidelity policy of the output profile, also a fixed or strict one.
State shows that as `server_volume` and `server_muted`. No other fidelity fact changes.

A session starts at volume 100, unmuted, and the first state says so.
The stage belongs to the session. A reconnect starts its new source at the last values and declares them.
The Host runtime keeps the values in its reconnect facts and hands them over in the shared observation.
The next session starts at 100 again, because Earph stores nothing. The specification only recommends storage.

State shows the stage as `sendspin_playback.server_volume` and `sendspin_playback.server_muted`.
`earph status` prints `server volume N` below 100 and `server muted`. The closed observation keeps the last values.
A start that the worker refuses and a local failure that the Host reports keep them as well.
A refused start inside a reconnect therefore hands the stage on to the next attempt.

After each change the player sends a new `client/state`, as the specification requires.
Network returns a state as unsent while an earlier state still waits for its flush. The worker then declares again.

Network types a `server/command` only once the state that offers the commands left the socket.
The specification tells a client to ignore a command that its current state does not offer, so an earlier command stays unvalidated.
The same holds for `set_output_delay` and for an unknown command name.

The player cannot refuse a bad value and keep the session. The specification calls a value outside a fixed range a protocol error and requires a closed connection, and the command has no rule of its own.
A `volume` outside 0 to 100, a missing or mistyped `volume` or `mute`, and a player object without a `command` text all end the transport with `Protocol`.
The session then fails with `ASSET_INVALID`, and no reconnect runs. Earph's volume and mute stay as they were.

The tests cover the curve and the ramp, the capture at the worker seam, a real owner with the in-repo test server, and the pinned Python peer.
Music Assistant 2.10.12 set the paired player's volume to 65, muted and unmuted it, and restored volume to 100. Group volume remains unqualified. [Pinned player transcript](evidence/network/ac16-linux-20261126/sendspin-transcript.json)
The pinned server's own check of a player state did not run, because `aiosendspin.server` cannot import in the pinned environment.

## Track display

Doctor Biz approved receiving track information and album artwork from the paired server during playback.
The server activates the metadata and artwork roles independently. A player-only server still plays audio.

Earph reads title, artist, album and progress from the authenticated `server/state` metadata object.
Earph keeps up to 255 UTF-8 bytes per field, ending at a full character. An update replaces the previous fields.
The time filter schedules one pending track change on the server clock.
The player advances the reported position at the supplied speed. Zero speed holds it, and zero duration means unknown.

The player requests one 256 × 256 PNG album image through `client/state`. Only in-band transfers supply artwork.
A smaller square announcement also works. The image must match the announced size.
Earph discards transfers over 256 KiB and limits decoded pixels to 512 KiB.
Cover reads include a thumbnail up to 96 × 96. Set `include_detail` for a larger PNG.
If the encoded detail exceeds 256 KiB, Earph retries at 208 × 208 when the original is larger.
Earph strips source image metadata before publishing the cover.
The socket reader assembles the image. A decoder owned by the connection prepares its pixels while the reader continues receiving audio.
A newer image or clear supersedes unfinished artwork.
Earph ignores artwork URLs. The playback roles grant no access to local files.
The local controller reads the current track from `state.get`.
It reads the current cover with `sources.sendspin.cover`, the cover ID, and the observed owner, session and revision.
Artwork follows its own server clock. A title change alone leaves the current album cover in place.
Role withdrawal removes the withdrawn display. Leaving the session or losing the connection clears it.
A repeated read returns its original receipt while that media remains current.
Retiring the media clears its cached results. A retired read returns `STALE_REVISION`. Use a fresh request ID to read the current track.
Diagnostic reports and checkpoints omit track labels and pixels.

## Receiver meters

The optional `sendspin_playback.meter` reports the latest complete 50 ms window of accepted stereo PCM.
The engine measures after processing and gain, before device playback.
`bands_dbfs` holds 40 bands spaced logarithmically from 20 Hz through 20 kHz.
`rms_dbfs` and `peak_dbfs` each hold left and right values. All readings use integer dBFS with a −120 floor.
Silence resets the filters. Stop clears the reading. The meter retains no audio samples.

## Upstream transport commands

A Sendspin server owns its queue. Earph keeps no copy of that queue and sends the server transport commands only.
The local queue stays apart. No upstream command reads or changes it, and no local-queue command goes upstream.

Earph Native requests the controller role on Join and retry. The server decides which commands it accepts.
The CLI and full desktop controller still start in receiver mode by default.
Deploy the owner and desktop together. Older desktops reject state containing unfamiliar command names.
Music Assistant 2.10.12 accepted upstream Next and Seek from Earph. [Queue authority record](evidence/network/ac19-linux-20261126/queue-authority-events.json)
`sources.sendspin.start { ..., controller: true }` declares it, and `earph sendspin --controller` sends that.
An absent field leaves upstream commands off. A reconnect keeps this choice.
Without the option:

- The paired playback hello offers `player@v1`, `metadata@v1`, and `artwork@v1`.
- Network and the Host's admission policy refuse an activation that names the controller role. That ends the connection with `Admission`.
- Core refuses `sources.sendspin.command` with `CAPABILITY_UNSUPPORTED`.
- `earph pause` stops the stream, and `earph resume` and `earph seek` are refused, as before.

The `controller` role of the pinned specification carries the commands:

- With the option, the player lists `controller@v1` behind `player@v1` in the `supported_roles` of its hello. The role has no support object.
- The server names the role in the `active_roles` of a `server/activate`. A later activation may add it or remove it.
  Earph takes an offer only from an activation with the `playback` activity.
  The Host checks only that activation against the paired record of its server.
- The server then sends a `server/state` with a `controller` object. Its `supported_commands` list is the offer.
- The player sends `client/command` with `controller: {"command": NAME}`. A seek adds `position_ms`.
- The specification allows a command only from the latest offer, and it tells the server to ignore every other one.
- The specification defines no reply. The server answers with its stream and with a new state.

Earph can send `play`, `pause`, `stop`, `next`, `previous`, `seek`, `shuffle`, `unshuffle`, `repeat_off`, `repeat_one` and `repeat_all`.
Earph never sends `volume`, `mute`, `switch` or `seek_relative` upstream.
The server must name `seek_max_ms` with a seek, and it ignores a position beyond that. Earph treats a seek without that range as not offered.

`sources.sendspin.command { command, position_ms }` sends one command. `position_ms` belongs to a seek only.
The command needs the owner, the exact Sendspin session, and the exact expected revision.
Core admits it only while the server's latest offer holds it, and every refusal is typed:

| Case | Error |
| --- | --- |
| No session exists, or the command names another session | `STALE_SESSION` |
| The session plays another source, or it declared no controller role | `CAPABILITY_UNSUPPORTED` |
| The server does not offer the command now, or the seek lies beyond `seek_max_ms` | `CAPABILITY_UNSUPPORTED` |
| A seek without `position_ms`, or another command with it | `ASSET_INVALID` |
| Eight admitted commands still wait for the connection | `SOURCE_BUSY` |

An applied receipt says that Core admitted the command and raised the revision. It changes no transport state, no mute, and no queue.
The Host runtime hands the command to Network on its next pass through `SendspinWorker::control`.
Core and Network each remove waiting commands as soon as they observe a withdrawal.
A smaller seek range removes only seeks past its limit. Restoring an offer cannot revive a discarded command.
Network checks the offer again when the socket can take the command.
The session writes one application message at a time, so a command waits behind a player state and keeps its place.
A lost connection drops a command that still waits in Core, so no command reaches a later connection.

State shows the offer as `sendspin_playback.upstream`:

- `controller` says whether the session declared the controller role. Core writes it from the start command.
- `commands` lists the offered commands that Earph sends. It is empty until the server activates the role and sends a state.
- `seek_max_ms` holds the seek range, and `null` without an offered seek.
- Optional `shuffle` and `repeat` report the server's modes. A command receipt never changes them.
- `sent` counts the admitted commands that the transport took for the current connection.
- `unsent` counts the admitted commands that never left, because the offer, the role, or the connection changed first.
- `malformed_offers` counts the controller states of the current connection that Earph could not read.

A reconnect starts the counts at zero and the offer empty. A closed source offers nothing.
A change of `commands`, `seek_max_ms`, `shuffle` or `repeat` raises the revision and the event sequence, as a transport change does. The counts raise nothing.
`earph status` prints `server takes` with the offered commands.

Earph's own controls stay local and immediate:

- `sessions.stop` and `mute.set` never wait for the server. They act as before, and a stop still says `user_request` in its goodbye.
- `sessions.pause` stays the safety control that ends the session. It sends nothing upstream.
- The upstream `pause` asks the server to hold its stream, and the session stays. The server ends the stream, and `play` starts it again.
- The upstream `stop` asks the server to stop its group. It does not end the Earph session, and `earph stop` never sends it.

The `earph` command sends `pause`, `resume` as `play`, `next`, `previous`, and `seek` upstream while a stream of `earph sendspin --controller` plays.
It prints `queued NAME for the Sendspin server`: Core admitted the command, and the command can still end as `unsent`.
With an idle owner, select and approve the output. Choose **Join configured Sendspin server** in Transport.
The owner uses its saved server and pairing. The listener requests the supported playback and display roles.
The session starts muted and retains the selected gain. Use **Stop** to leave before joining again.
If the owner has no server configuration, the receipt reports `CAPABILITY_UNSUPPORTED`.

The desktop transport shows the active server offer under **Output / Safety**. Its Next, Play, Pause and millisecond Seek controls submit `sources.sendspin.command`. The desktop keeps its selected local queue entry when the remote queue advances.

The controller role is optional, so no controller state ends a connection:

- A `controller` object without a `supported_commands` list of names leaves the empty offer and adds one to `malformed_offers`.
- A `controller: null` leaves the empty offer and counts nothing. Older aiosendspin versions clear the state of a removed role that way.
- A `server/state` without a `controller` object leaves the offer as it was, as the specification says.

The next readable state restores the offer. The stream plays on through all three.
Network keeps each `server/state` that carries a controller object; the playback worker never sees it.
`Observation.controller` holds the offer, and `Observation.controller_dropped` counts the commands that Network dropped.

The tests cover the messages, the Network pump, Core admission, a real owner with the in-repo test server, and the pinned Python peer.
Music Assistant 2.10.12 received real desktop and CLI commands on a private Linux bridge. Both clients advanced the server queue and sought to the requested track position. The server retained its queue identity and all three entry IDs across a fresh Earph session. This run covered one player. See the [queue authority evidence](evidence/network/ac19-linux-20261126/queue-authority-events.json).

## Player stream lifecycle

The original 16-bit-only player advertised stereo 48 kHz signed PCM. Music Assistant converted 44.1 kHz WAV and 96 kHz FLAC fixtures to that wire format. After reconnection, the captured output contained the new track's marker and none of the prior tracks' markers. The test connected to an explicit server address. A separate DNS-SD observer saw the server advertisement. [Formats, controls and protocol revisions](evidence/network/ac16-linux-20261126/protocol-version-lock.json)

Earph offers signed 16-bit and packed 24-bit stereo PCM at 48 kHz when the output has no configured filter. Music Assistant keeps the first offer under its Automatic preference. To select 24-bit PCM, change the player's preferred format in Music Assistant and start a new stream. The received and output fields in Signal show the negotiated precision. [Wire and native output comparison](evidence/network/sendspin-wire-transition-20261128/sendspin-transcript.json)

A configured filter narrows the next hello to its compatible width. If a filter activates after the hello and the server later chooses an incompatible width, the owner stops the output and rejoins with a fresh offer. The connection records `filter_format_changed`. Reapply the saved filter before unmuting. The server retains its queue.

The playback worker anchors a chunk to its own server timestamp at each stream start.
It anchors again after a full clear, an output underrun, idle silence, and a timestamp gap longer than 100 ms.
A shorter gap becomes silence and keeps the anchor.

While a stream is active and no audio is due, the worker feeds the output idle silence.
Idle silence starts the output at the stream start, so the device runs before the first anchor.
A chunk takes an anchor only on a running output.
A device that still starts would delay every frame behind that anchor.
Idle silence then keeps the output from running dry through an anchor wait, a server gap, and starvation.
It keeps three periods in the output, and at least 30 ms, never more than the buffer once the output runs.
Scheduled audio has its own depth: 100 ms, and at least the idle depth.
The worker writes a chunk only while a running output holds less than that.
The rest waits in the timeline, where a clear can still drop it.
The depth trades two costs. A worker that stalls longer starves the output, and the audio that was due meanwhile is lost.
The measured AudioQueue takes its audio 512 to 1024 frames before its clock reaches it, so it survives a stall that much shorter than the depth.
A full clear leaves up to that much old audio to play on, and the next audio needs a head start beyond it.
The server's head start is at least 200 ms plus the device latency, so 100 ms leaves 100 ms for a clear.
A depth of 30 ms lost frames on a loaded Mac: 4 of 44 four-second segments had holes of 64 to 4928 frames.
Without a bound a Core Audio output takes audio until its staging ring and its queue window are full.
With the command's default sizes that is up to 8192 frames, about 170 ms. This comes from the code; no run measured it.
The bound applies only to an output that counts its queued frames from a cursor, as Core Audio does.
An ALSA delay can count frames that already left the buffer, and a bound on that report could starve the device.
So an ALSA output has no bound from the worker. Its buffer is the bound: 256 frames with the command's default.
A clear then plays on for the buffer length: `buffer_frames` / 48000 s, about 5 ms at 256 frames.
The worker therefore refuses an ALSA buffer that holds more than the declared lead time: more than 7200 frames, which is 150 ms.
The source then closes at its start with `CAPABILITY_UNSUPPORTED`, before it opens the output.
`earph sendspin` checks the same limit first, starts no session, and names `--buffer 7200`.
Without `--output` the command keeps the Engine's approved output, and `--buffer` changes nothing.
The refusal then says to pass `--output NAME` together with `--buffer 7200` or less.
The limit comes from the specification: while a stream runs, the declared `required_lead_time_ms` must be at least the audio that the backend can still play after a `stream/clear`.
The server owes the next audio a head start of `min_buffer_ms`, 200 ms, so the longest admitted buffer leaves 50 ms.
Before this guard a buffer above about 9600 frames held more than that head start, and each clear dropped new audio as late.
A buffer between 7201 and 9600 frames played, and is refused now.
The guard does not bound frames behind the buffer: an ALSA delay can count them, and the worker cannot tell them apart.
Unverified on hardware: the worker test models the ALSA delay with a clocked seam in front of the file device.
The Core Audio system route stages audio in whole buffers of one period. A tail that fills no whole buffer waits there for more frames.
The worker flushes the output when no scheduled frame follows, and the route then enqueues that tail as one short buffer.
So the tail leaves with its audio, up to 100 ms ahead of the queue clock.
Until November 23, 2026 the tail waited for the first idle silence, which starts when the output holds less than 20 ms.
The Mac loopback capture put that buffer 780 to 882 frames ahead of the queue clock. The queue needed 512 to 1024 frames.
29 of 160 segments lost their last 3 to 62 frames, and no counter moved.
After the fix, 260 measured segments that ran out lost no frame.
See [the capture record](superpowers/plans/2026-11-22-sendspin-best-effort.md#tail-frames) for the measurement.
While a Core Audio output still starts, silence can pile up to about two buffers, and audio due inside that backlog drops once as late.
The worker estimates the held frames from the accepted frames and its monotonic clock.
A running output's own report corrects that estimate; an output without a clock reports zero and corrects nothing.
So a clockless output gets idle silence no faster than real time.
Idle silence ends before a waiting chunk's target, so it makes no chunk late.
During contiguous playback it starts only below two thirds of that depth.
It then ends contiguous playback, and the next chunk anchors again.
With direct playback, idle silence bypasses gain and leaves the ramp for the first scheduled frame.
With an active graph, idle periods carry delayed audio through both gain stages.

The scheduler counts the frames that the output still holds as its delay.
ALSA reports that delay. For Core Audio the worker counts the accepted frames past the restart cursor.
That cursor is callback delivery or the queue clock; it is no audible position.

On Core Audio the scheduler also adds the latency that the output device reports.
The worker reads that latency when the output opens, and again after each reopen.
These reads start no IO and change no setting.
The latency is the sum of three properties: `kAudioDevicePropertyLatency` and `kAudioDevicePropertySafetyOffset` in the output scope, and `kAudioStreamPropertyLatency` of the first output stream.
The device counts them in frames at its nominal rate, and the worker converts them to stream frames.
The AudioQueue route adds no IO buffer. Its cursor is the queue clock, and a frame in the device IO buffer still lies past that clock.
The direct hardware route adds one device IO buffer, because a delivered frame leaves its count and still waits in that buffer.
The scheduler writes each chunk earlier by this latency.
The idle silence depth ignores it, because the latency lies behind the frames that the output holds.

`timing.device_latency_frames` shows the reported latency in stream frames.
An unreadable property counts as zero. With no readable property the value is `null`, and the scheduler adds nothing.
`timing.device_latency_applied` says whether the scheduler adds the latency.
The scheduler refuses a report above one second: state shows the frames, and `device_latency_applied` stays `false`.
While the latency applies, `timing.backend_delay_basis` names it: `audio_queue_sample_time_plus_reported_device_latency_not_audible_position`.
The direct hardware route uses `core_audio_ioproc_delivery_plus_reported_device_latency_not_audible_position`.
The player declares a required lead time and a minimum buffer that both grow by the applied latency.
A server holds a live source at the minimum buffer, so the lead time alone would leave such a source late.
The latency is a device report, not a measurement. Timing stays `unqualified`, and state claims no audible position.
ALSA reports no device latency through this path, so Linux scheduling is unchanged.
Local file playback reads the same properties when it opens a Core Audio output and uses none of them.

The player declares a required lead time of 150 ms plus the applied latency, rounded up to a whole millisecond.
The declaration uses the latency of the first open.
If the server sends a chunk later than that lead, the chunk arrives inside the device latency and drops as late.
With a 200 ms latency and a 150 ms server lead, every chunk drops.

A Mac listening test on November 22, 2026 met its own schedule within 1.5 ms on built-in speakers.
The owner still heard Earph behind another synchronized player, because the schedule ended at the queue clock.
No Mac has run the device latency code.
Unverified on a Mac: the property reads, the choice to add the safety offset and no IO buffer on the AudioQueue route, and a server that honors the larger lead time.

A `stream/clear` with `from_timestamp` drops only the queued audio from that server time on.
Audio that already left for the output stays.
The timeline trims replacement audio that overlaps it, and the anchor stays.
A full clear (`stream/clear` without `from_timestamp`) keeps the output running on both backends.
The worker drops the queued audio and the part of a chunk that the output has not accepted.
It cannot take back the audio that the output already holds, so that audio plays out.
Idle silence follows it, and the next chunk anchors on the running output.
That anchor counts the held frames, old audio and idle silence alike, as its delay.
The held audio is at most the scheduled depth, so cleared audio plays on for at most about 100 ms on Core Audio.
On ALSA it is at most the buffer, about 5 ms with the default 256 frames.
The device latency lies behind it and plays out as well.
A head start shorter than the held audio loses the difference at the head of the new audio, as late frames.
`timing.clear_held_frames` shows the scheduled frames that the output held at the latest full clear.
Idle silence before and behind those frames does not count.
It is `null` before the first full clear and for an output that reported no held frames.
`timing.max_clear_held_frames` keeps the largest value since the source started.
Neither backend can drop its held audio without a restart through the interface that the worker uses.
ALSA drops only by stopping the stream, and the Core Audio adapter drops only by closing its queue.
Until November 23, 2026 a full clear restarted an output that had accepted scheduled audio.
The loopback capture timed that restart at 152 ms to 174 ms, which is more than a short head start leaves.
A stream end closes a Core Audio output without pausing it, because a starting output has no restart position.
A `stream/end` and a lost player role stop the stream without a drain.
Both stop and release the output at once. Nothing feeds the output between streams.
The release drops the audio that the output still holds.
`timing.output_discarded_frames` counts the scheduled frames measured at those releases and at precision changes.
If any release cannot measure its hold, `timing.output_discard_count_incomplete` stays true for that source. Earlier records omit this qualifier.
While this flag is true, the measured frame total gives a lower bound.
These measurements exclude local stops and pauses.
The next `stream/start` starts it again, so audio due before the device runs is dropped as late.
Each new activation gets a new available player state.

Idle silence keeps a running output fed, so only a stalled worker starves it.
A starved Core Audio system output reports no failure.
The Mac loopback capture showed that its queue clock runs on, and that audio which arrives behind that clock never plays.
The audio after the hole stays on schedule, so the anchor stays.
`timing.starved_frames` counts the queue frames that passed with nothing queued: gaps between buffers, and buffer starts behind the queue clock.
The queue clock is no deadline, so the count has a second part.
The measured queue took each device cycle of 512 frames when its clock was 512 frames before that cycle.
A buffer that arrives inside a taken cycle never plays. The queue still returns a start time ahead of its clock.
So the count adds audible frames that reach a dry queue and the audible frames behind them.
It runs through one device cycle past the dry buffer's start, and at least through two cycles past the queue clock.
By the measured rule, no taken cycle ends later than that.
A dry queue has released every buffer that it held. This part is an upper bound: a dry queue whose next cycle is not yet taken loses nothing.
A buffer of digital silence never counts in this part. Late idle silence loses nothing.
The first part counts silence too. A worker that stalls while the output plays idle silence moves the count, and nothing audible is lost.
The Mac capture measured both parts once: a stalled worker lost 422 frames and the count rose by 512; two stalls in idle silence added 1285 and 1842.
It is `null` for an output that fails instead, as ALSA does.
`timing.late_chunks` counts the contiguous chunks that were due more than 20 ms before the output could play them.
A late chunk writes at once, keeps the anchor, and records its error. The drift estimate ignores it as an outlier.
Drift is measured and, by default, not corrected and not bounded; see [Drift correction](#drift-correction).
A starved ALSA output underruns.
After an underrun the worker prepares the same ALSA stream again and anchors the unwritten audio again.
It reopens no device, and mute and volume stay unchanged.
A second failure before the recovered output accepts a frame ends the source with `OUTPUT_FAULT`.
Every other output failure ends the source, and Core Audio has no underrun recovery.
Audio beyond the timeline budget ends the source with `RESOURCE_BUDGET_EXCEEDED`.

`timing.anchors` counts the anchors and `timing.underruns` counts the recovered underruns since the source started.
`timing.idle_silence_frames` counts accepted frames filled from idle input.
An active filter can emit delayed audio during these frames.
It grows with waiting time, so it stays apart from `timing.inserted_silence_frames`.
That counter holds only the scheduler's bounded silence: the anchor pads and the short gaps.
`submitted_frames` includes both.
`timing.dropped_frames` counts received frames that were due before the player could write them.
It does not count cleared audio and it does not count `timing.output_discarded_frames`.

`timing.first_lead_us` shows the head start of the first chunk after the latest stream start, clear, underrun, long gap, or idle silence.
It is that chunk's local target time minus the time the player first saw it.
It measures lead at the point of observation, before applying any output delay.
`timing.min_first_lead_us` keeps the smallest first lead since the source started.
`timing.first_wait_us` shows the time from that first sight to the first scheduling decision.
The player decides only on a running output, so this wait includes the output's start time.
The player sees a chunk only between two output writes.
While a starting output is full, a silence period waits for room and the player sees no chunk.
A chunk that arrives then gets a first lead and a first wait that both read low, by up to the output's start time.
The decision itself is not later for it: no chunk gets a decision before the output runs.
`timing.max_first_wait_us` keeps the longest first wait since the source started.
The first decision can tell the worker to wait. Later wakes leave the first-wait counter unchanged.
To diagnose a late start, compare the target time with the time of the actual write decision.
Include the backend delay and the signal delay of the active graph in that comparison.
If the frame would reach the output late, the scheduler skips expired frames, up to the entire chunk.

An output underrun can also lose audio the scheduler already submitted.
In virtual USB captures, the first ramp lost trailing frames even when the scheduler reported zero drops.
Use an output capture to measure that loss. Physical DAC behavior needs a capture from that device.
The worker tests put a clock in front of the file capture: a start time, a 48 kHz drain, and a final failure when dry.
That clock can run fast or slow by a set number of parts per million, for the drift tests.
For steady drift, the fixture advances playback time in 250 µs steps after the worker handles each tick.
Socket delivery and the ALSA file capture stay real. A host scheduling pause consumes no simulated audio.
The gap, clear, and starvation scenarios also exercise the threaded worker against elapsed host time.
The worker tests fail one write at the output interface and then prepare the real file-capture stream again.
The ALSA adapter test hands its failure path the `EPIPE` error number of a native underrun.

### Drift correction

The server clock and the output clock run at different rates, so an anchored stream drifts from its targets.
The worker always measures that drift. It changes no frame for it unless the session start asks.

**Correction is off by default.** The reasons:

- `docs/SPEC.md` counts sample insertion and removal as modifications, and a strict policy must refuse them (sections 6.3 and 9).
- No capture has shown the correction on a real output. Only simulated clocks have tested it.
- The measurement rests on the output's held-frame report, and no Mac or hardware run has checked that report for drift.

A start asks with `sources.sendspin.start { ..., drift_correction: true }`, and `earph sendspin --correct-drift` sends that.
An output with `strict_preservation` refuses such a start with `FIDELITY_POLICY_CONFLICT`. The same output accepts a start without it.
A reconnect keeps the choice of its session.

What would justify turning it on: a loopback capture on the target output with a clock that is independent of the server.
`loopback_analysis.py` must reconcile every missing and doubled frame with the counters below, in a run long enough to correct.
The offset slope of that capture must fall to zero, and a run without drift must change no frame.
A listening test or a distortion measurement must back "inaudible". None of these exists yet.

The measurement, in every mode:

- Each contiguous chunk gives one error: the time its first frame leaves the output's held frames, minus its target.
  The clock mapping sets the target, and the output's own report sets the held frames.
- The worker averages these errors over 500 ms of audio. The mean of the first 500 ms after an anchor is the baseline.
  `timing.drift_baseline_us` shows it. It holds the anchor's own placement error and any constant bias of the report.
- `timing.drift_error_us` is the average minus that baseline, in microseconds. A positive value means that the audio moved late.
  Drift is that move, never the offset. A constant bias is no drift, and the reading that placed the anchor decides nothing.
- `timing.report_step_frames` shows how far the held-frame report steps: the smallest move of its playback position between two reads.
  A cursor that moves in steps moves by whole steps, so this value is never under the step.
  The worker reads at each decision and at the write behind it, so an exact cursor shows a move of a frame or two.
  A stepped report can sit anywhere within one step of the truth. So the average may move one step without drift, and every band below grows by one step.
- A chunk error more than 2 ms plus one step from the average is an outlier, and the average ignores it.
  A stalled worker or a starved output causes such errors, and neither is drift.
  500 ms of outliers are a new position. The average then takes their mean.
- An output that reports no held frames at a decision gives no error. The ALSA null and file devices report none.
- `timing.max_abs_drift_error_us` keeps the largest drift since the source started.
- `timing.resync_conditions` counts the times the drift went beyond 51 ms plus one step.
  The specification sets that limit: 1 ms plus what a speed change of 0.5 % recovers in 10 s.

`timing.drift_mode` says what the source does:

- `off`: the output gives no usable report, so nothing is measured.
- `measuring`: the default. The facts above are reported, no frame changes, and nothing anchors again for drift.
  Drift then grows without limit, as before this unit. A slow output still ends in `RESOURCE_BUDGET_EXCEEDED` after a long stream.
- `correcting`: the start asked for correction, and the report steps no further than 2 ms.

`timing.correction_requested` shows the request. A request on a coarser report stays `measuring`,
and `timing.correction_refusal` says `report_step_too_coarse`. An ALSA delay that steps by a period of 256 frames or more is that coarse.

The correction, only while `correcting`:

- Tolerance band: 0.4 ms plus one report step. Inside it every frame passes unchanged.
  Without drift, a simulated jitter of 0.67 ms moved the average by at most 0.5 ms, so a report of that kind needs its step in the band.
- Hysteresis: correction starts beyond 0.4 ms plus one step and stops within 0.1 ms plus one step.
  0.1 ms is the dead band that the specification suggests. It stops near the band, so it removes no more than the drift it has seen.
- Step: a late stream drops frames at a chunk start. An early stream writes the chunk's first frame again.
  The step removes the drift beyond the release band over one second of audio, and it is at least one frame.
  A 25 ms chunk at 48 kHz gives one frame, which is 833 ppm, until that drift exceeds 0.83 ms.
- Maximum rate: one frame in 200 for each chunk, the 0.5 % speed limit of the specification.
  A chunk under 200 frames takes no correction.
- A position that moved up to 51 ms plus one step is corrected softly, at that maximum rate. The specification asks for that.
  A larger move anchors the chunk again: it drops the audio that is due, or it waits in silence.
  `timing.resyncs` counts that, and `timing.anchors` counts it too.
- `timing.correction_dropped_frames` counts dropped frames once the frame behind them reached the output.
  `timing.correction_repeated_frames` counts repeated frames as the output takes them.
  A chunk that a clear discards counts nothing, and neither does a repeat that an underrun interrupts.
  `timing.dropped_frames` and `timing.inserted_silence_frames` count none of them.
  The output accepted `submitted_frames`: the received frames, less both dropped counts, plus the repeated frames and both silence counts.
- `timing.correction_preservation` turns `modified` with the first counted frame and never returns.
  It says nothing about volume, mute, or the server's volume stage.
- `timing.correction` says what the latest decision did: `none`, `drop_frames`, or `repeat_frames`.

Simulated in the scheduler tests, with a stream of 25 ms chunks:

| Report | No drift, 200 anchors of 120 s | 50 ppm, 10 min | 500 ppm, 10 min |
|---|---|---|---|
| Exact | no frame changed; drift within 0.01 ms | moved 0.44 ms | moved 0.77 ms |
| Spread evenly by 32 frames either way | no frame changed; drift within 0.47 ms | moved 1.87 ms | moved 2.32 ms |
| Steps of 64 frames, read at random times | no frame changed; drift within 0.48 ms | moved 1.89 ms | moved 2.39 ms |
| Steps of 64 frames, read time beats over 33 s | no frame changed; drift within 1.30 ms | moved 3.02 ms | moved 3.39 ms |
| Steps of 64 frames, beat over 11 s | no frame changed; drift within 1.24 ms | moved 2.24 ms | moved 3.27 ms |
| Steps of 64 frames, beat over 3.3 s | no frame changed; drift within 1.04 ms | moved 2.04 ms | moved 3.01 ms |

"Moved" is the largest move of a chunk from the stream's first position, by the simulated output clock itself.
A report that steps 64 frames is 1.33 ms. Its bound is 0.4 ms plus two steps plus the lag of the average.
So only an exact report stays inside the 1 ms that the specification demands, and a stepped report cannot.
In every row the corrections matched the drift, and a slow output only dropped while a fast one only repeated.
A report that steps 256, 512, or 1024 frames changed no frame and anchored nothing again, with and without drift, across 100 anchors each.
At 2 % drift, four times the speed limit, a correcting source anchored again 142 times in 10 minutes, and no chunk moved more than 69 ms.

The limits:

- Timing stays `unqualified`. Every number above comes from a simulated output clock on one host.
  Qualification needs two independent clocks and a capture.
- The estimate rests on the output's report. It claims no audible position.
- The report step is an upper bound from the reads that happened. A cursor that steps irregularly could show too small a step.
  No Mac run has measured the step of the AudioQueue clock this way. The 64 frames are an inference from earlier captures.
- A step repeats or removes one frame of 20.8 us at 48 kHz. No listening test or distortion measurement backs "inaudible".
- The estimate takes each correction at once. A correction that never reached the output leaves it wrong until the average catches up.

The Host runtime loads credentials, starts Network, and gives the handle to the playback worker.
Each owner loop iteration polls it, and no step blocks.
After a stop, a pause, a close, or an owner shutdown it joins Network first and then the credential supervisor.
The phase stays `closing` until both joined; a new start waits for `disconnected`.
The joins do not wait for the playback worker to close its output.

A credential operation can end with an unknown outcome.
The supervisor reports one when a native operation outlives its timeout, including a load.
It also reports one for a lost completion or a failed supervisor thread.
Network reports one when it joins with an unresolved commit.
After any of these, every later start in that owner process fails with `AUTH_DENIED`.
`sources.sendspin.get` then reports `credential_recovery_required: true`.
Only a restarted owner clears that fact; the credential store keeps its own pending marker.
The permit and the admission policy last 12 hours. An expired permit ends the session and does not reconnect.

### Reconnect

The Host runtime owns the reconnect. Core, the playback worker, and Network each still handle one connection.
The runtime retries only after the server knew this player in the current session.
It retries these transport ends: `PeerClosed`, `Lost`, `Connect`, `Upgrade`, and `Deadline`.
It never retries `Unpaired`, `UpgradeRefused`, `Authentication`, `Admission`, `Expired`, `Protocol`, `Clock`, a cancel, or a budget, service, or storage failure.
`Unpaired` and `UpgradeRefused` end the session with `AUTH_DENIED`, on a first connection as well.
It never retries a source that closed for its own reason, such as an output fault.
A stop, a pause, an owner shutdown, and a takeover by another source release the session, so they end a pending retry at once.

A lost connection closes the worker's source through its ordinary close path, which stops the output.
The runtime turns that close into the phase `reconnecting`, and Core keeps the session, its epochs, and its mute state.
The transport shows `buffering`. The runtime joins Network and the credential supervisor as it does for a stop.
The runtime also keeps the server's volume and mute, and the next source starts with them.
Then it waits: 250 ms at first, doubled after each failed attempt, and 10 seconds at most. The wait has no random part.
Only a connection that the server kept for 30 seconds starts the wait at 250 ms again.
A server that accepts the player and drops it at once therefore sees the same growing wait.
Each attempt spawns a new supervisor, loads the credentials again, and takes a new permit and a new admission policy.
The worker gets a new source, so the handshake, the available declaration, the clock, the timeline, and the anchor are all new.
The phase stays `reconnecting` until the server knows this player again.
`reconnects` in the source observation counts the restored connections of the session.
The worker's source reports zero, and the runtime writes the count into each observation that it forwards.
`submitted_frames` and the `timing` facts count from the latest connection.
A worker that reports no close within two seconds of a healable transport end starts the same reconnect.
Retries share the session's epochs. Each worker report carries the progress record of its own connection attempt.
The runtime ignores reports from earlier attempts, even if both sources have already closed.
An attempt whose credential load fails ends the session with that failure.
An attempt that leaves an uncertain credential outcome ends the session with `AUTH_DENIED`.

Each attempt opens the output before the socket connects, as a first start does.
While the server stays away, the output therefore opens and closes once for each attempt.

The source observation shows why the runtime retries:

- `reconnect_attempts` counts the attempts that began since the server last knew this player. It is zero while that connection holds.
- `last_end` names why the latest connection or attempt ended: `peer_closed`, `lost`, `connect_failed`, `upgrade_failed`, or `deadline`.
  A session that ends on a refusal shows `unpaired` or `upgrade_refused` in its closed observation.
- `last_end_code` holds the WebSocket close code of a `peer_closed`, or the HTTP status of an `upgrade_failed` or `upgrade_refused`.

A restored connection keeps `last_end`. `earph status` prints the attempt and the last end while the phase is `reconnecting`.

The closed observation of a session shows the end of its latest connection or attempt, with the attempts and reconnects counted so far.
An end without a name there shows `last_end: null`: a protocol violation, a failed credential load, or a source that closed for its own reason.
The session error then tells the reason. No earlier end stays in its place.
A session that closes before its next attempt begins keeps the end of the last one.

#### Manual retry after a failed Join

After a failed Sendspin session releases its workers, `state.get` can report `sendspin_retry_ready`.
Choosing another output clears observations about the previous output but keeps retry available for that failed session.
A later session or a credential recovery requirement invalidates that readiness.
Join still needs an approved output, a muted player, an empty session, and an explicit listener action.

The closed observation can report `failure_stage` separately from the server connection end.
`credential_load` identifies a failed pairing lookup or handoff.
`credential_load_timeout` identifies the deadline while waiting for that handoff.
`output_prepare` identifies an unavailable output while the playback worker prepares it.

#### Refused or gone

The pinned specification and the pinned aiosendspin 10.2.1 server give one refusal that the player can tell from a restart:

- `server/unpair`. The specification defines it: the server drops its pairing record, and the client sends `client/goodbye` with `unpaired` and closes.
  The pinned `SendspinServer.unpair` removes its record, sends that message, and waits five seconds for the goodbye.
  The pinned Music Assistant provider unpairs a player through that call.

These signals tell nothing, so the runtime keeps retrying after them and shows them in the state:

- A WebSocket Close with any code. The specification defines no close code.
  Every close path of the pinned server calls `close()` without a code: a server that stops, a dropped client, and a failed writer all send 1000.
- A lost socket, a refused TCP connection, and an HTTP status other than 401 and 403.

HTTP 401 and 403 are no Sendspin signal. The pinned server answers every upgrade on its path with 101, and the specification names no HTTP status.
The runtime ends the session on them because of HTTP itself: both refuse the request, and this player sends no HTTP credential that a later attempt could change.
A proxy or another program in front of the server is the likely sender.

A server can also drop its pairing record while the player is away.
The next handshake then runs on the public Sentinel secret, and the server may send only an idle activation.
The player admits an idle activation, so the connection holds and the phase stays `reconnecting`. No retry runs, and no error shows.
Unverified: no test produced that case, and no test ran a refusal by a real Music Assistant server.

The player keeps its pairing record after `server/unpair`, although the specification tells it to remove the record.
The record is useless without the server's own record. A new pairing with that server replaces it.

#### Silent server

A network that fails without a reset leaves an open socket that says nothing: a pulled cable, a server host that lost power.
The specification names WebSocket Ping and Pong as the liveness check and sets no time.
The player runtime pings every 2 seconds and allows 3 seconds for any frame after a Ping.
It therefore finds a silent server within 5 seconds, and the reconnect starts as after any lost connection.
State then shows `last_end: "deadline"`. The transport's own ceilings stay 30 and 10 seconds; the pairing command still uses them.

The two numbers are admitted, not measured:

- 3 seconds is what the transport already gives a server to accept a TCP connection, and to answer the upgrade.
- 2 seconds is the time that one clock burst takes when no reply comes: eight probes of 250 ms each.
  The advertised buffer holds about half a second of audio, so a server that streams sends frames far more often.

A slow server is kept: any frame inside the 3 seconds counts, not only a Pong.
A server that sends nothing at all for 5 seconds is lost, also when it only stalled. The reconnect then finds it again after 250 ms.
The clock exchange alone could not give this bound: bursts start up to 10 seconds apart, as the specification allows.
The pinned server pings the player every 30 seconds as well; the player answers those from its transport.
Unverified: a pulled cable and a real Music Assistant server. The tests use a local peer that stops reading its socket.

## Pinned Python player peer

`crates/earph-engine/tests/support/sendspin_player_server.py` is a second producer for the player role.
It uses the pinned aiosendspin 10.2.1 Noise driver in strict mode and the pinned message models.
Those models parse the player's `client/hello` and `client/state`.
They also build `server/activate`, `stream/start`, the audio frames, `stream/clear`, `stream/end`, and the player commands.
The peer stamps each chunk on its own monotonic clock and answers the clock requests from that clock.
It checks the source hashes of thirteen pinned modules before it listens.
It activates the roles that the hello declared, of `player@v1` and `controller@v1`. Its `controller` command sends an offer that the pinned `ControllerStatePayload` model builds.
The case `control_python` runs `earph sendspin --controller` against it, also only by name.
Its `audio` command sends a pattern as fast as the player's queue allows.
Its `stream` command sends a pattern in real time with a constant send-ahead, and a later `clear` or `end` cuts it.
A second argument raises the 60 second limit of one connection.
The pairing server takes a second argument: a new private file that keeps its side of the pairing for the player server.
The [loopback timing capture](#loopback-timing-capture) uses both.

The case `play_python` in the `sendspin_cli` test target runs the real `earph sendspin` command against that peer.
The target has no harness, so the case runs only by name, as `pair_python` does.
Set `EARPH_SENDSPIN_PEER` to the pinned Python launcher, then run:

```
cargo test --locked -p earph-engine --test sendspin_cli -- play_python
```

The default test run skips the case, so a machine without the pinned peer runs nothing of it.
The case checks these outcomes:

- The strict handshake accepts the player on a stored long-term record, and the hello offers `player@v1` with 48 kHz stereo 16-bit PCM.
  The hello lists that role alone, and the pinned hello model flags nothing.
- In `control_python` the hello also lists `controller@v1`, and the pinned hello model flags nothing.
  The pinned `ClientCommandMessage` model reads `pause`, `play`, `next`, `previous`, a seek with its `position_ms`, and `stop`.
  The first five come from the `earph` verbs. The stop comes over IPC, because `earph stop` is local.
- `client/state` carries `available: true` beside the player object.
  The player object declares an output delay of 0 ms, a required lead time of 150 ms, and a minimum buffer of 200 ms.
  It also declares volume 100, no mute, and the commands `volume` and `mute`.
- The pinned `PlayerCommandPayload` model builds a volume and a mute command, and the pinned `PlayerStatePayload` model reads each state that reports the change.
- Audio stamped 2 seconds ahead and then cleared never reaches the capture and takes no anchor.
- The audio after the clear reaches the ALSA file capture complete and in order, with no dropped frame.
- A `stream/end` returns the transport to `buffering`. A second stream on the same connection anchors once and plays complete.
- After `earph stop`, the pinned `ClientGoodbyeMessage` model reads the goodbye and knows its reason, `user_request`.
- `earph status --json` shows `unqualified`, `correction: "none"`, one anchor, and a first lead close to the 300 ms that the peer gave.

`client/state` carries `available` at the top level, as the pinned specification requires.
Before this test the player sent it inside the `player` object.
The pinned server tolerates that by default and treats the player as available, so the Music Assistant runs did not show it.

The unqualified boundary of this test:

- The pinned environment lacks the `server` extra of aiosendspin: PyAV, NumPy, and Pillow.
  `aiosendspin.server` cannot import there, so the test runs no `SendspinServer`, no `PushStream`, and no group.
  The peer's send-ahead, pacing, and clear timing are test code, not the pinned server's policy.
- The peer sends PCM only, and it resamples nothing. Its player commands change no audio in this case: the stage is back at full volume before the first stream.
- The capture is an ALSA file device without a clock. It proves content and order, not timing.
  The start error on that device is about -28 ms with either test server, so the case asserts no error size.
- The case proves no synchronization accuracy. Timing stays `unqualified`.
- No Mac has run the case. It needs Linux and ALSA.

## Loopback timing capture

`scripts/sendspin-loopback/loopback_capture.py` measures the player's timing on a Mac without sound.
Earph plays a stream from the pinned Python player peer into the "phoaudio Loopback" device.
That virtual device returns its output on its input, sample for sample, and plays nothing.
The `loopcheck` recorder of phoaudio records that input and lists the host time of every input callback.

The harness needs these parts on the Mac:

- The phoaudio Loopback driver at 48 kHz stereo, and a built `loopcheck`. The harness changes no device setting.
- A tmux session that a Terminal window on that Mac started: `tmux -L phoaudio new -d -s rec`.
  macOS gives a recorder without microphone permission only silence, and an SSH session has none.
  The harness sends one recorder job into that session and reads the job's files.
- `earph` and `earph-credential-helper` built for the Mac.
- `uv` and an installed Python 3.12 or later. `setup` downloads no Python; pass `--python VERSION` to name the installed one.

Copy `scripts/sendspin-loopback/` and the three `tests/support` folders of `earph-engine`, `earph-network`, and `earph-sendspin` to the Mac.
Keep their paths under one folder, as in the repository. Then run on the Mac:

```
mkdir -m 700 WORK-FOLDER
python3 scripts/sendspin-loopback/loopback_capture.py --root WORK-FOLDER --earph EARPH --helper HELPER setup
WORK-FOLDER/py/venv/bin/python scripts/sendspin-loopback/loopback_capture.py --root WORK-FOLDER \
    --earph EARPH --helper HELPER --loopcheck LOOPCHECK run NAME --streams 11 --seconds 4
```

`setup` installs the pinned peer packages from `peer-requirements.txt` with hash checks.
It creates a keychain file with a throwaway password inside the work folder and touches no other keychain.
It creates a player identity there and pairs it with the pinned Python pairing server.
The pairing server keeps its side of the record in a private file for the player server.
The pairing token goes from `earph sendspin token` straight into the peer; no file and no log holds it.
The peer listens on the Mac's own local network address, because the command refuses loopback addresses.
Every command prints its usage with `--help`, and every failure names its fix.
The harness names one output only, "phoaudio Loopback", and it deletes nothing.

### What a run does

A run sends one or more segments of the counter pattern and records until the last one ends.
Frame n of the pattern holds n + 1 on the left channel and the complement of n on the right channel, modulo 65536.
The peer sends each segment in real time and holds a constant send-ahead, the head start.
The default head start is the send-ahead of aiosendspin 10.2.1 for a buffered source at the stream's own rate.
That is the larger of the declared minimum buffer, the declared required lead time, and 50 ms, plus the declared output delay.
For Earph on a device without latency it is 200 ms. `--lead-us` sets another head start.

`--transition` chooses what separates two segments:

- `clear`: a full `stream/clear` cuts the playing segment, and the next segment follows at once.
  Music Assistant changes tracks this way.
- `clear` with `--idle-seconds`: the segment runs out first, so the clear meets an output that plays idle silence.
- `end`: a `stream/end` and a new `stream/start`.
- `gap`: the segment runs out, and the next one follows on the same stream with no message between.
  The player then anchors again on its running output.

A segment after a `stream/start` begins with silence, 4800 frames by default, so the gain ramp ends before the pattern.
The run takes `earph status --json` snapshots during each segment.

### What the analysis measures

`loopback_analysis.py` reads `capture.wav`, `times.csv`, and `run.json` of the run folder and writes `analysis.json`.
Each captured pattern frame names its own number, so the analysis needs no correlation.
Input callback host times must advance. The analyzer marks repeated or backward ticks invalid and exits with status 4.

- **Offset.** The host time at which a frame left the device, minus the server time of that frame.
  A positive offset is late. The analysis takes one offset at each input callback: mean, spread, minimum, maximum, and slope.
- **Missing frames.** The sent frames that never left: at the head of a segment, inside it, and at its tail.
  A clear drops queued audio, so a cut segment always misses its tail.
  A segment that runs out must miss none. `--transition end` and `--transition gap` runs check that.
- **Silence.** The time between the last frame of one segment and the first frame of the next.
  The analysis also gives both times relative to the server time of the clear.
- **Status.** The first lead, the first wait, the start error, the last errors, and the dropped frames that the player reported for each segment.
- **Drift corrections.** The frames that a segment lacks inside and the frames that it holds twice, against the player's
  `correction_dropped_frames` and `correction_repeated_frames` for that segment. The summary says `reconciled` or `NOT reconciled`.
  The last status snapshot of a segment must follow its last audio, or it lacks the latest corrections.
  A player that reports no such counters gets no verdict.

The clocks: the peer stamps audio and answers clock requests with `time.monotonic_ns`.
`loopcheck --times` writes the `mHostTime` of each input callback, in `mach_absolute_time` ticks.
The `clock` command reads monotonic, absolute, monotonic 2000 times and checks that each scaled absolute reading lies between its neighbours.
`run` repeats that check and refuses to run when it fails, because both times must lie on one clock.
The device reports no latency and no safety offset, and its clock follows the host clock exactly.
So the host time of a captured frame is the time at which the device took that frame from the player.

`loopback_analysis.py` runs on any machine. Its tests use small synthetic captures:

```
cd scripts/sendspin-loopback && python3 -m unittest test_loopback_analysis.py
```

The limits of this capture:

- It covers one virtual device on one machine. Timing stays `unqualified`.
- The server and the device share one host clock, so the capture shows no drift between two machines.
  It shows only whether the player's own path gains or loses time.
- The recorder keeps the device running. A device that must start from idle can take longer to restart.
- The device has no latency, so the capture measures the AudioQueue path and no speaker.
- The offset includes the error of the player's clock estimate against the Python peer.
  The peer stamps its clock replies in Python, and that error has no measurement.
- The peer's pacing is test code. Only the size of the head start follows the pinned server's source.
- A gain ramp over pattern frames gives frames that look like other pattern frames. Keep the silent preamble.
- Counter 65535 is zero on both channels. A segment that ends on that frame looks one frame shorter.
