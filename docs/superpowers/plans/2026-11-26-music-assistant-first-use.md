# Music Assistant setup from the packaged desktop

**Goal.** On Linux and macOS, start with a fresh Earph identity, pair one Music Assistant server and join it from the desktop. The operator must be able to leave and return using the GUI. Existing local playback must remain available throughout setup.

**Approach.** Reuse the Rust CLI pairing driver, native Secret Service or Keychain, and checked Engine launch configuration. Add setup controls to egui and SwiftUI. Use the existing configured-server Join after setup.

**Status.** Doctor Biz approved one-time desktop pairing on November 28, 2026. The pairing helper landed in `fa3e471d`. Its Linux helper paired through Music Assistant’s actual setup form using a fresh native keyring. Cancellation, expiry and incorrect entry each cleared the code and left the server unpaired. Seven existing CLI pairing cases also passed. [Linux setup results](../../evidence/desktop/music-assistant-code-linux-20261128.json)

The packaged Linux player in `471477e7` completed first use from its window. It displayed the code in two groups and verified the paired key after restart. Join accepted the approved output on a paused, muted owner with no active source. [Linux desktop workflow](../../evidence/desktop/music-assistant-window-linux-20261128.json)

The Mac player paired with Music Assistant and joined as a player on a virtual output. The app cleared the code. That first build still showed Paused after the server connected. The test supplied the selected keychain and address. [Native pairing and Join](../../evidence/desktop/macos-first-use-pairing-20261128/package.json)

After the polling fix in `bff4dfc2`, the Linux window changed from Paused to Preparing playback while the server queue was empty. Signal Path showed zero submitted frames. [Packaged Linux window and owner readings](../../evidence/desktop/music-assistant-idle-window-linux-20261128.json)

The native Mac window now shows **Server playback** before the first track starts. During playback, **Signal** displayed the received 48 kHz stream and the open output. [Mac network playback](../../evidence/desktop/macos-live-network-journey-20261128/gui-acceptance.json)

The desktop usability scenario passed on both platforms. It also covered local playback, saved profiles, correction import and recovery. [Desktop acceptance record](../../evidence/desktop/desktop-parity-20261128/gui-acceptance.json)

## What already works

| Step | Current behavior and evidence |
| --- | --- |
| Find a server | The CLI browses for one bounded interval on a selected interface. It returns allowed numeric WebSocket endpoints. Selecting a result grants no connection or pairing authority. [Discovery entry point](../../../crates/earph-engine/src/bin/earph/discovery.rs) |
| Select the store | Linux uses the session Secret Service. The Mac app supplies the login keychain. More options accepts an existing custom keychain. Launch resolves the adjacent packaged helper. The existing store lock coordinates access across processes. [Launch configuration](../../../crates/earph-engine/src/sendspin_launch.rs) · [Store behavior](../../../crates/earph-engine/PLAYER-CLI.md) |
| Initialize and pair | The CLI creates an identity only after a definite missing result. It verifies the stored identity by reading it back. Pair starts a separate, time-limited connection without a playback role. Success requires a new stored record and activation using the corresponding credential. [Pairing implementation](../../../crates/earph-engine/src/bin/earph/pairing.rs) |
| Configure the owner | The Engine accepts a server URL, pinned address, paired public key and native store configuration before serving. The CLI refuses to start another owner in an occupied runtime. The desktop launcher currently starts an ordinary owner or attaches to the current one. [Engine](../../../crates/earph-engine/src/lib.rs) · [CLI](../../../crates/earph-engine/src/bin/earph/link.rs) · [Desktop launcher](../../../crates/earph-desktop/src/gui/host.rs) |
| Join and leave | The shared GUI intent fences an explicit player-only Start to the current owner and selected, consented output. Linux joined, left and rejoined a configured Music Assistant server. The Mac GUI showed a real unconfigured-owner refusal. [Linux receipt](../../evidence/desktop/configured-sendspin-join-linux-20261126.json) · [Mac receipt](../../evidence/desktop/configured-sendspin-join-macos-20261126.json) |
| Use a real server | Music Assistant 2.10.12 accepted a generated token during an open pairing window. Its server identity survived reconnect. These runs used the CLI for setup. [Discovery, pairing and stream receipt](../../evidence/network/ac16-linux-20261126/discovered-server-lifecycle.json) |

## Listener workflows

**Already paired.** Open Music Assistant setup. The Mac app reads the saved pairing and fills in its IP and optional port. For an older pairing, enter the address once and choose **Save server address**. Choose **Use paired server** to switch the local player. Choose **Join** after the current owner has that server configuration and the selected output has consent. Keep this path short. No token, pairing window, account password or credential export is needed. If the running owner lacks the configuration, follow the explicit handoff in step 3. [Existing catalog selection](../../../crates/earph-engine/src/bin/earph/pairing.rs) · [Launch and Join](../../../crates/earph-engine/src/bin/earph/sendspin.rs)

**First-time pairing.** Choose **Pair with Music Assistant**. Open the Earph player’s setup in Music Assistant. Enter the six digits shown in Earph. Wait for Earph to confirm the stored pairing. Start the Engine with the server and choose **Join configured Sendspin server**. [Pinned player setup form](https://github.com/music-assistant/server/blob/6ab5bfa63f02d0daa237d342097a42feae5c5aae/music_assistant/providers/sendspin/player.py#L1079-L1102) · [PIN submission](https://github.com/music-assistant/server/blob/6ab5bfa63f02d0daa237d342097a42feae5c5aae/music_assistant/providers/sendspin/player.py#L1124-L1208) · [Dynamic pairing protocol](https://github.com/Sendspin/spec/blob/9d2f15ee8f172c67ce00dc0d9f6603c3b1030d9f/pairing.md#dynamic-pairing-code-flow)

The existing CLI’s permanent token is **107 ASCII characters**. Earph writes the four-character prefix `SP:0`, then 103 unpadded base32 symbols for a 32-byte public key and a 32-byte permanent PSK. The token CLI continues to advertise and use `pairing_psk`. The desktop code helper additionally advertises dynamic digits and accepts a fresh code exchange only on the selected connection. The pinned provider shows the token form as a fallback when it has no usable PIN method. Keep the CLI contract intact. The desktop plan excludes permanent-token transcription, clipboard transfer, screenshots of secrets and copying a token into an owner command. [Encoder](../../../crates/earph-sendspin/src/pairing_token.rs) · [Client hello](../../../crates/earph-sendspin/src/session.rs) · [Pairing reducer](../../../crates/earph-sendspin/src/pairing.rs)

**Approved scope.** Start a code only when the listener requests pairing. Consume it after use, expiry or cancellation. Validate the display path on Mac and Linux against Music Assistant before offering it in a release. Store the paired credential through the existing native helper.

**Remembering a server.** Doctor Biz requested that the Mac app remember the address and use the login keychain by default. Store the numeric address and optional port by runtime, keychain and paired public identity in local preferences. Read the native catalog again before offering that pairing. Keep credentials in Keychain. Linux keeps its session-only selection.

Starting an already-paired server through the existing launcher is an implementation choice. An attached owner cannot acquire new launch configuration. Do not automatically terminate an owner. Allow the operator to finish setup without interrupting it. State when the configuration will take effect. A live reconfiguration command would change the owner control contract and lies outside this plan.

## Implementation

### 1. Reuse the pairing operations with typed outcomes

- Extend the current CLI pairing, discovery and credential tests. Prove a desktop process can select a stored pairing, join, leave and rejoin. Exercise fresh-store enrollment using the approved dynamic code.
- Extract address validation, optional interface-scoped browse, identity initialization, paired server selection and bounded pairing from the executable-only modules. Keep CLI argument parsing, stdout and progress messages in the CLI. Use the existing network and credential-supervisor paths.
- Return nonsecret status, bounded choices and typed failure reasons to the desktop. Offer each existing paired server separately when the catalog has multiple entries. Reuse the freshly authenticated server key after a successful pair. A same-named discovery result establishes no identity.
- Keep secret access inside the existing private credential-helper boundary. Never run the text-producing token CLI and capture its stdout. Keep token bytes, session handoffs and credential documents out of controller IPC, JSON snapshots, logs, argv, environment, preferences and clipboard.
- Add paired, missing, locked, ambiguous, unavailable and uncertain-store cases. Preserve the current refusal to replace a damaged or ambiguous store. If store retirement is still in progress after cancellation, expose that status and wait for its verified outcome before retrying.
- Run the current CLI tests alongside the extracted operations. Verify unchanged CLI success, refusal and cancellation behavior. Commit the extraction and regression together.

### 2. Add an explicit setup flow on both desktops

- Add **Set up Music Assistant** beside the existing Join control in Linux Transport and the Swift Music view. Build on the shared desktop workflow and native bridge. Keep output selection and consent separate. [Linux Transport](../../../crates/earph-desktop/src/gui/transport.rs) · [Swift view](../../../macos/Sources/Earph/WorkflowViews.swift)
- Accept a numeric server URL directly. Offer a separate Browse action requiring an explicit interface. Run browse and pairing outside the UI thread. Results expire when the operator changes target or dismisses setup.
- Offer **Use paired server** when the store already has the chosen authenticated identity. Once fresh enrollment is supported, offer **Create player identity** only for a confirmed empty store. On Mac, reserve the file picker for a custom keychain. Neither desktop unlocks a store or asks for an account password.
- For the already-paired release slice, test both GUIs with a generated stored identity, multiple paired records, locked storage and an occupied owner. Use an explicit server choice. The normal Join must still validate the chosen identity.
- If dynamic pairing is selected, implement its handshake and reducer first. Use the pinned commit-and-reveal, CPace key confirmation, wrapped long-term secret and catalog commit rules. Qualify against an independent peer before advertising `dynamic_pairing_code` with the `display` output channel and `digits` format. Use the existing native store for private keys and paired records. [Pinned method declaration and protocol](https://github.com/Sendspin/spec/blob/9d2f15ee8f172c67ce00dc0d9f6603c3b1030d9f/pairing.md)
- Start the bounded pairing window only after the operator chooses **Pair**. Present the session code only while its matching exchange is active. Supply an intentional accessible readout in the local pairing view. Keep the code out of ordinary snapshots, logs, notifications, clipboard and retained screenshots. Do not emit audio to convey the code.
- Test wrong codes, timeout, cancel, window close, repeat attempts, stale challenges, key-confirmation failures and interrupted store writes. Follow the protocol’s retry limits. Revoke the permit on cancel. If cancellation races a commit, reread the catalog and report the settled result. Only report paired after a verified re-handshake with the new credential.

### 3. Start a configured owner through the existing launch contract

- Extend the shared desktop launcher’s typed startup configuration. Keep helper discovery adjacent to the packaged executable. Accept only the existing checked numeric address, explicit paired public selector and native store reference. Avoid echoing rejected input or paths in generic status.
- When no owner runs, launch the owner using its current Sendspin options. Confirm its reported capability before offering Join. If a different owner wins the startup race, inspect its actual state and leave its configuration alone.
- When an owner already runs, keep its session intact and present the pending selection. The Mac listener may replace its own idle or paused local player after the listener confirms the switch. Reuse the existing fresh-state owner/revision check. Refuse a changed owner, playing source, foreign session or pending operation. If shutdown cannot be confirmed, do not launch its replacement.
- Keep the pending selection in memory for the already-paired workflow. A saved setting must use the existing same-user private configuration rules. Revalidate it on launch. If its store record disappears or the server key changes, require selection or pairing again.
- Keep **Join**, **Stop**, volume, mute and output consent as separate existing actions. Test that setup never starts a source, changes gain, takes over playback, or selects another output. Qualify the explicit restart against an independently attached controller racing a Start.

### 4. Demonstrate packaged first use

- Use the pinned Music Assistant 2.10.12 fixture, generated identities, isolated endpoints and controlled audio capture. Use a disposable Secret Service on Linux and a dedicated test keychain on macOS. The real account, login keychain and installed Earph remain outside the fixture.
- From each packaged GUI, choose an approved output, start with a generated stored pairing and select the matching server. Join, start the server’s generated track, observe received frames, leave and rejoin. Check the same server identity, server queue and local mute/gain policy throughout. The initial Join starts muted; separately approve any test output used to compare samples.
- If dynamic pairing ships, repeat from an empty store using the real server’s PIN form. Confirm both the authenticated re-handshake and the stored result. Repeat the native UI checks with a locked store, cancellation and an occupied owner. Check that Linux drops its session-only choice and macOS restores the address for the same saved identity.
- Record package and source hashes, binary identities, GUI actions, public receipt outcomes, frame counts and cleanup. Inspect saved logs, bridge snapshots, process arguments and screenshots for the session code and fixture secrets before retaining anything. Retain only a boolean leak check and sanitized results.
- Preserve the Linux and Mac scopes separately. A Linux server run plus a Swift fixture cannot establish first-use playback from a packaged Mac desktop. AC-37 also includes correction import, profile switching, inspection and safe recovery. [Acceptance contract](../../SPEC.md#ac-37--desktop-usability-parity-m4)

## Review focus

Reuse the real [CLI pair cases](../../../crates/earph-engine/tests/support/sendspin_cli_pairing.rs), [native store cases](../../../crates/earph-engine/tests/sendspin_credentials_native.rs), [owner lifecycle](../../../crates/earph-engine/tests/sendspin_owner.rs), [desktop workflow](../../../crates/earph-desktop/tests/gui_workflow.rs), [native bridge](../../../crates/earph-desktop/tests/native_bridge.rs) and [Swift window fixture](../../../macos/Tests/BatchIntegrationTests.swift). Run the repository’s Linux and Mac release checks on the final integrated candidate.

Review the existing stored-record path separately from any new dynamic pairing protocol. Trace the short-lived code and long-term keys across their distinct boundaries. Check the active store lock, cancellation during commit, server identity selection, and the owner-restart race. Verify that no new control request, preference or UI state grants playback authority.
