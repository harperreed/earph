# Music Assistant setup from the packaged desktop

**Goal.** On Linux and macOS, start with a fresh Earph identity, pair one Music Assistant server and join it from the desktop. The operator must be able to leave and return using the GUI. Existing local playback must remain available throughout setup.

**Approach.** Reuse the Rust CLI pairing driver, native Secret Service or Keychain, and checked Engine launch configuration. Add setup controls to egui and SwiftUI. Use the existing configured-server Join after setup.

**Status.** Implementation plan against `d458bab`. Only the token delivery decision gates fresh GUI enrollment. Remembering a selection across app launches is optional. The tests described here have yet to run for this feature. Preserve the existing configured-server Join.

## What already works

| Step | Current behavior and evidence |
| --- | --- |
| Find a server | The CLI browses for one bounded interval on a selected interface. It returns allowed numeric WebSocket endpoints. Selecting a result grants no connection or pairing authority. [Discovery entry point](../../../crates/earph-engine/src/bin/earph/discovery.rs) |
| Select the store | Linux uses the session Secret Service. macOS requires the operator to choose an existing, unlocked keychain file. Launch resolves the adjacent packaged helper. The existing store lock coordinates access across processes. [Launch configuration](../../../crates/earph-engine/src/sendspin_launch.rs) · [Store behavior](../../../crates/earph-engine/PLAYER-CLI.md) |
| Initialize and pair | The CLI creates an identity only after a definite missing result. It verifies the stored identity by reading it back. Pair starts a separate, time-limited connection without a playback role. Success requires a new stored record and activation using the corresponding credential. [Pairing implementation](../../../crates/earph-engine/src/bin/earph/pairing.rs) |
| Configure the owner | The Engine accepts a server URL, pinned address, paired public key and native store configuration before serving. The CLI refuses to start another owner in an occupied runtime. The desktop launcher currently starts an ordinary owner or attaches to the current one. [Engine](../../../crates/earph-engine/src/lib.rs) · [CLI](../../../crates/earph-engine/src/bin/earph/link.rs) · [Desktop launcher](../../../crates/earph-desktop/src/gui/host.rs) |
| Join and leave | The shared GUI intent fences an explicit player-only Start to the current owner and selected, consented output. Linux joined, left and rejoined a configured Music Assistant server. The Mac GUI showed a real unconfigured-owner refusal. [Linux receipt](../../evidence/desktop/configured-sendspin-join-linux-20261126.json) · [Mac receipt](../../evidence/desktop/configured-sendspin-join-macos-20261126.json) |
| Use a real server | Music Assistant 2.10.12 accepted a generated token during an open pairing window. Its server identity survived reconnect. These runs used the CLI for setup. [Discovery, pairing and stream receipt](../../evidence/network/ac16-linux-20261126/discovered-server-lifecycle.json) |

## Product decisions

1. **Delivery of the permanent pairing token.** Music Assistant requires the player token during pairing. It contains the permanent pairing secret and the player public key. The current CLI deliberately prints it only through an explicit token command. For the first release, propose an explicit, temporary, noncopyable local reveal in the desktop for manual entry in Music Assistant. Ask Doctor Biz to authorize that exposure and approve accessible handling. Conceal it initially, on dismissal, and on leaving the app. Explain that another person or screen recorder can capture a visible token. If local reveal is declined, retain the already-paired path and leave fresh GUI enrollment open. A server administration integration would require separate authority. [Operator contract](../../../crates/earph-engine/PLAYER-CLI.md) · [Token encoding](../../../crates/earph-sendspin/src/pairing_token.rs)
2. **Selection across an owner restart.** Propose saving only the chosen server URL, paired public selector and native store reference when the operator explicitly selects “Use this server on next launch.” The address and selector reveal local environment and device relationships. Use session-only selection by default. The GUI can retain the choice until it starts a new owner. Seek approval for persistence only if the product should remember the selection after the GUI exits. Either choice keeps the paired secret in its native store. Neither grants output consent, enables discovery on startup, or starts playback.

Starting an already-paired server through the existing launcher is an implementation choice. An attached owner cannot acquire new launch configuration. Do not automatically terminate an owner. Allow the operator to finish setup without interrupting it. State when the configuration will take effect. A live reconfiguration command would change the owner control contract and lies outside this plan.

## Implementation

### 1. Reuse the pairing operations with typed outcomes

- Start with the current CLI pairing, discovery and credential tests. Add a regression for using the same store across first initialization, pairing and later selection from a desktop process.
- Extract address validation, optional interface-scoped browse, identity initialization, paired server selection and bounded pairing from the executable-only modules. Keep CLI argument parsing, stdout and progress messages in the CLI. Use the existing network and credential-supervisor paths.
- Return public status, bounded choices and typed failure reasons to the desktop. Offer each existing paired server separately when the catalog has multiple entries. Reuse the freshly authenticated server key after a successful pair. A same-named discovery result establishes no identity.
- Keep secret access inside the existing private credential-helper boundary. Never run the text-producing token CLI and capture its stdout. Keep token bytes, session handoffs and credential documents out of controller IPC, JSON snapshots, logs, argv, environment, preferences and clipboard.
- Add paired, missing, locked, ambiguous, unavailable and uncertain-store cases. Preserve the current refusal to replace a damaged or ambiguous store. If store retirement is still in progress after cancellation, expose that status and wait for its verified outcome before retrying.
- Run the current CLI tests alongside the extracted operations. Verify unchanged CLI success, refusal and cancellation behavior. Commit the extraction and regression together.

### 2. Add an explicit setup flow on both desktops

- Add **Set up Music Assistant** beside the existing Join control in Linux Transport and the Swift Music view. Build on the shared desktop workflow and native bridge. Keep output selection and consent separate. [Linux Transport](../../../crates/earph-desktop/src/gui/transport.rs) · [Swift view](../../../macos/Sources/Earph/WorkflowViews.swift)
- Accept a numeric server URL directly. Offer a separate Browse action requiring an explicit interface. Run browse and pairing outside the UI thread. Results expire when the operator changes target or dismisses setup.
- Offer **Use paired server** when the store already has the chosen authenticated identity. Offer **Create player identity** only for a confirmed empty store. Let macOS select its keychain using a native file picker. Neither desktop unlocks a store or asks for an account password.
- Start the bounded, roleless pairing window only after the operator chooses **Pair**. Show its active state before asking the operator to enter the token in Music Assistant. Cancellation must revoke the permit and retire the network worker. If cancellation races a store write, reread the catalog and report what actually committed.
- Implement reveal only after decision 1. Use a process-local, short-lived native view on each desktop, outside the ordinary serialized bridge. Use a separate nonsecret accessibility label by default. Test the approved accessible reveal explicitly. Avoid general purpose text selection and copy shortcuts. Do not promise that concealment removes a previously recorded image.
- Verify that reveal and pair can coexist with the store’s exclusive lock. Derive the reveal value within the same authorized local setup operation, or finish that read before opening the pairing writer. Do not open a competing supervisor while the pairing window owns the store.
- Test both native surfaces with generated fixtures. Cover cancellation, window close, duplicate clicks, ambiguous stored servers, malformed entries and timeout. Validate every nonsecret status against the worker outcome.

### 3. Start a configured owner through the existing launch contract

- Extend the shared desktop launcher’s typed startup configuration. Keep helper discovery adjacent to the packaged executable. Accept only the existing checked numeric address, explicit paired public selector and native store reference. Avoid echoing rejected input or paths in generic status.
- When no owner runs, launch the owner using its current Sendspin options. Confirm its reported capability before offering Join. If a different owner wins the startup race, inspect its actual state and leave its configuration alone.
- When an owner already runs, keep its session intact and present the pending selection. Only replace an idle owner after an explicit, separately labeled restart confirmation. Reuse the existing fresh-state owner/revision check. Refuse a changed owner, active source, or pending operation. If shutdown cannot be confirmed, do not launch its replacement.
- Apply decision 2 to the pending selection. A saved setting must use the existing same-user private configuration rules. Revalidate it on launch. If its store record disappears or the server key changes, require selection or pairing again.
- Keep **Join**, **Stop**, volume, mute and output consent as separate existing actions. Test that setup never starts a source, changes gain, takes over playback, or selects another output. Qualify the explicit restart against an independently attached controller racing a Start.

### 4. Demonstrate packaged first use

- Use the pinned Music Assistant 2.10.12 fixture, generated identities, isolated endpoints and controlled audio capture. Use a disposable Secret Service on Linux and a dedicated test keychain on macOS. The real account, login keychain and installed Earph remain outside the fixture.
- From each packaged GUI, choose an approved output, run setup, enter the generated token in the server’s player setup during the live window, and confirm the stored pairing. Join, start the server’s generated track, observe received frames, leave and rejoin. Check the same server identity, server queue and local mute/gain policy throughout. The initial Join starts muted; separately approve any test output used to compare samples.
- Run the already-paired path without revealing another token. Repeat the native UI checks with a locked store, cancellation and an occupied owner. Inspect after restart according to decision 2.
- Record package and source hashes, binary identities, GUI actions, public receipt outcomes, frame counts and cleanup. Inspect saved logs, bridge snapshots, process arguments and screenshots for the fixture token and derived secrets before retaining anything. Retain only a boolean leak check and sanitized results.
- Preserve the Linux and Mac scopes separately. A Linux server run plus a Swift fixture cannot establish first-use playback from a packaged Mac desktop. AC-37 also includes correction import, profile switching, inspection and safe recovery. [Acceptance contract](../../SPEC.md#ac-37--desktop-usability-parity-m4)

## Review focus

Reuse the real [CLI pair cases](../../../crates/earph-engine/tests/support/sendspin_cli_pairing.rs), [native store cases](../../../crates/earph-engine/tests/sendspin_credentials_native.rs), [owner lifecycle](../../../crates/earph-engine/tests/sendspin_owner.rs), [desktop workflow](../../../crates/earph-desktop/tests/gui_workflow.rs), [native bridge](../../../crates/earph-desktop/tests/native_bridge.rs) and [Swift window fixture](../../../macos/Tests/BatchIntegrationTests.swift). Run the repository’s Linux and Mac release checks on the final integrated candidate.

The security and concurrency review should follow the token from native storage to the approved local presentation. Check the active store lock, cancellation during commit, server identity selection, and the owner-restart race. Verify that no new control request, preference or UI state grants playback authority.
