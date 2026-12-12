# Finish the first Earph release

Doctor Biz authorized continued implementation of the whole first release.
Use the definition of done in [SPEC.md section 19](../../SPEC.md#19-release-evidence-and-definition-of-done).
Its M0–M4 requirements define this release. Requirements marked LATER remain future work.
Keep [requirements.json](../../requirements.json) as the canonical requirement catalog.
Keep exact execution evidence separate from intended behavior and catalog progress labels.

## Release tracks

Doctor Biz approved separate release decisions on December 11, 2026. The [behavior ledger](../../../behavior_verification.csv) tracks the Mac receiver candidate under TRACE-06667 and standalone engine DSD under TRACE-00201.

| Track | Evidence on hand | Next release check |
| --- | --- | --- |
| Earph Native for Mac | The Apple silicon preview from `6ef69cff` is ad hoc signed and unnotarized. All four executable hashes matched on recheck. | Build the named Mac candidate, check the extracted app, and exercise pairing or saved Join, PCM playback, track changes and output on macOS. Assess distribution signing for the intended channel. |
| Standalone engine | The public engine prepares DSF and uncompressed DFF. It currently refuses direct DSD output to every DAC. | Implement a qualified route and verify actual DoP output before claiming direct DSD support. PLAY-07 and AC-13 stay open. |

The integrated v0.1 counts cover the whole catalog. A shared engine issue that affects Sendspin PCM playback still applies to the Mac receiver. [Mac build and packaging](../../../macos/README.md#build-and-check) · [DSD implementation](../../dsd-software.md)

## Using the player today

Earph Native receives music from Music Assistant. Opening the app starts Join with the pairing saved on this Mac. On first use, enter the server IP, choose **Pair and Join**, and enter Earph’s code in Music Assistant.
If Earph asks for an output, select it and choose **Use and Join**. When Earph shows **Waiting for music**, select Earph in Music Assistant and play a track. [Set up the Mac receiver](../../../macos/README.md#listen-with-earph-native)
For local files, open the separate desktop controller. [Play local files](../../../macos/README.md#play-a-local-file-in-the-desktop-controller)

## Archived player previews

The November checks below cover several preview builds, including a [SwiftUI player](https://artifacts.folk-fujita.ts.net/p/earph-progress/@files/Earph-Native-macOS-arm64-a96e0ad0.zip) that played local files.
One preview selected the default output with an empty queue. [Output selection](../../evidence/desktop/macos-native-reconnect-20261128/empty-launch.json) A separate check used the Mac’s reported speaker properties to test selection when no default was available. [Speaker selection check](../../evidence/desktop/macos-sendspin-signal-20261127/observations.json)
The earlier **Add folder…**, **Play**, **Signal** and **Profiles** controls supported local playback and playlist restore. [Extracted preview](../../evidence/desktop/macos-native-reconnect-20261128/package.json)
Importing an AutoEq correction kept the track playing. Applying the profile muted playback until the listener selected the output and pressed **Play**. [Mac correction test](../../evidence/desktop/macos-listener-correction-20261128/gui-acceptance.json)
**Reconnect** recovered the saved queue and waited for playback input. [Queue recovery](../../evidence/desktop/macos-listener-recovery-20261128/gui-acceptance.json)

The pairing preview used **File → Music Assistant…**, a keychain picker and a single-use six-digit code that expired after two minutes.
After pairing, the listener chose **Start Engine with paired server**, selected an output and clicked **Join configured Sendspin server**. [Mac pairing and join](../../evidence/desktop/macos-receipt-replay-preview-20261128/package.json) · [Linux pairing and expiry](../../evidence/desktop/receipt-recovery-preview-linux-20261128.json)
**Signal** showed the received format during playback. [Mac network playback](../../evidence/desktop/macos-live-network-journey-20261128/gui-acceptance.json)
The [Linux player](https://artifacts.folk-fujita.ts.net/p/earph-progress/@files/Earph-Linux-x86_64-5ce2ab98.tar.gz) uses the same code and saves the pairing in your desktop keyring.

The Linux window keeps **Mute** and **Stop** above changing status messages. Mouse clicks and accessibility actions stopped the selected session during Resume. [Linux Stop checks](../../evidence/desktop/recipient-stable-stop-linux-20261128.json)

If a queued file has moved, Earph names the problem and stays muted. Add the file from its current location and press Play. [Mac recovery](../../evidence/desktop/macos-missing-file-recipient-20261128/package.json) · [Linux recovery](../../evidence/desktop/recipient-file-guidance-linux-20261128.json)

Choose **File → Export Diagnostic Report…** to review and save a local report.
Each export starts with **Include a playback test result** unchecked. The 1,031-frame test produced 4,492 reviewed bytes, which matched the exported file exactly.
A Linux player exported a Mac test while playing a different track. The report identified both systems and reproduced the Mac test’s eleven output frames. [Cross-platform playback report](../../evidence/diagnostics/reproducible-export-20261128/qualification.json)

On a supported same-rate Mac System output, you can pause immediately after seeking. Resume starts at the next source frame and keeps the configured volume ramp. A separate recording of the default player matched all 65,536 frames across a mid-track Pause. [Packaged Mac playback test](../../evidence/desktop/macos-sdk-inventory-preview-20261128/package.json)

Open **Signal** to see whether the output uses the Core Audio callback. A saved Balanced profile can use it. An explicit Low Latency profile keeps its frame ceiling. If the output needs rate conversion, playback uses AudioQueue. A 44.1 kHz track on a 48 kHz virtual output repeated at least 30 ms on Resume. The hold stayed silent. [Mixed-rate recording](../../evidence/coreaudio/startup-pause-20261128/mixed-rate-queue-pause.json) [Profile comparison](../../evidence/coreaudio/startup-pause-20261128/named-profile-owner.json)

If Pause takes effect but the listener cannot confirm it, choose **Check Pause**. A [Mac virtual-output test](../../evidence/desktop/mac-listener-pause-recovery-20261128.json) recovered the original request, kept the playlist visible and resumed playback.

The native app keeps playlist rows visible during volume and transport changes. Relaunch restores the playlist muted and preserves the saved output.
The native Signal popover displayed the playing track, its decoded format, and the Core Audio client and device formats. [Signal during virtual playback](../../evidence/desktop/macos-native-live-signal-20261128/listener-signal.png) · [Packaged Mac checks](../../evidence/desktop/macos-native-live-signal-20261128/verification.json)

Mac window tests covered these controls on a virtual device. [Playing window](../../evidence/packaging/macos-listener-controls-20261127/listener-playing.png) · [Mac checks](../../evidence/packaging/macos-listener-controls-20261127/verified.json)

The compact GPUI player opens its own engine.
Choose **Open folder…** in the playlist, click **OUT**, choose your speakers, then press **Play**.
Doctor Biz approved treating a listener’s explicit click on an output as consent for that route.
Listing or connecting a device grants no consent.
On Linux, connecting a second output during a song made it available after **Refresh**.
Selecting it continued the same track beyond the intro. Both private output captures confirmed the switch.
[Mid-song switch test](../../evidence/desktop/compact-output-choice-linux-20261127.json)
Two emulated USB DACs also switched during the same track. The captures showed a 5 ms gap.
Unplugging the selected DAC muted playback. [USB hot-plug captures](../../evidence/output/live-usb-choice-20261128/verification.json)

On Apple silicon with macOS 26 or later, unzip the [compact Mac preview](https://artifacts.folk-fujita.ts.net/p/earph-progress/@files/Earph-Compact-macOS-arm64-91fa76b7.zip) and open **Earph.app**.
Each launch uses a fresh queue and settings. This preview is unnotarized.
The packaged Mac controller chose a virtual output in one step and refreshed its device list during playback.
The packaged CLI played seven silent FLACs. Switching between physical Mac outputs still needs a listening check.
**Signal** showed the output client during playback on virtual Mac and Linux devices.
[Mac preview checks](../../evidence/packaging/macos-compact-signal-20261127/verified.json) · [Linux playback and workspace checks](../../evidence/desktop/compact-listener-signal-linux-20261127.json)

Doctor Biz heard the [earlier Mac preview](https://artifacts.folk-fujita.ts.net/p/earph-progress/@files/Earph-Preview-macOS-arm64-ce4cae9.zip) play through speakers.
The Bluetooth listening check on Orbit still needs five or six track changes. The installed copies stay on hold.

Drop local files or a folder onto Music on macOS or Queue on Linux. Earph adds the tracks in order. If playback is idle, press Play to start.
Linux queue rows show the filename and a readable error if Earph cannot open the track. [Listener checks](../../evidence/release/queue-drops-and-listener-rows-20261126.json)

DSD is an optional audio format for some DACs. Earph reads DSD files, but the normal player cannot yet play them through a DAC.
We can use the same DSD-capable DAC on Linux and macOS. List each setup that we actually test.
If we have no suitable DAC, leave DSD untested and continue work on ordinary playback.
Ordinary playback does not ask the listener to capture or certify their audio.

## Current software qualification

The release gate currently verifies 38 of 59 requirements and 26 of 41 scenarios. The combined Linux build passed its workspace checks and both installer recovery runs. [Linux check results](../../evidence/release/renderer-and-usb-dop-linux-474257a3.json) The Mac seek-and-Pause failure reopened one requirement and one scenario. Both desktop players passed the separate workflow for output selection, local and server playback, correction, profiles, Signal and recovery. [Desktop workflow on Linux and macOS](../../evidence/desktop/desktop-parity-20261128/gui-acceptance.json)

- A Linux queue played stereo, reopened for mono, and recovered after a DSD refusal. All three played PCM tracks matched their source bytes under both policies. Public DSD playback remains open. [Queue transitions](../../evidence/local-playback/mixed-queue-20261128/transition-events.json)
- On Linux, Stop, source takeover, and shutdown each completed while a local decoder held a seek and another seek waited. Reusing queue IDs reduced allocations in the warmed seek from five to one. Across the full worker command loop, a plain seek went from eleven allocations to seven. The worker still copies settings to handle a possible failure. [Whole-command allocation counts](../../evidence/foundation/pcm-command-identities-20261128/allocation-report.json) [Seek controls](../../evidence/foundation/local-pcm-seek-wakeup-20261128/realtime-trace.json) · [Allocation counts](../../evidence/foundation/local-pcm-seek-wakeup-20261128/allocation-report.json)

- A Linux kernel loopback accepted 1,024 DoP frames before an underrun. Earph stopped, released the output, and kept the track at the last submitted bit. The captured carrier matched the submitted prefix exactly. [Kernel loopback test](../../evidence/dsd/alsa-loopback-underrun-20261128/qualification.json) On a separate virtual USB setup, the same device produced different port identities after it moved. All six opens stayed silent. [USB port check](../../evidence/dsd/alsa-loopback-underrun-20261128/usb-port.json)

- The installed Linux player finished the same 8,192-frame track before and after upgrading to the pairing preview and after rollback. All three recordings matched. Uninstall preserved the track inside the installation directory. [Installed Linux previews](../../evidence/packaging/linux-pairing-preview-20261128/installation-matrix.json)

- The downloadable Mac and Linux previews contain identical notices, lockfile, dependency inventory, licenses, and 15 MPL source archives. Audits also identified the embedded desktop fonts and the system libraries each executable requests. Final release attribution and legal review remain open. [Mac package](../../evidence/packaging/macos-pairing-preview-20261128/qualification.json) · [Linux package](../../evidence/packaging/linux-pairing-preview-20261128/qualification.json)

- A Mac virtual output retired all 36,352 frames through pause, resume and drain. The local decoder now retains discarded track labels until the reader retires. [Core Audio returns](../../evidence/coreaudio/ac05-macos-20261128/queue-return.json) · [Tagged PCM ownership](../../evidence/foundation/tagged-pcm-decoder-retirement-20261128.json)
- The native Signal panel showed the FIR filter, its delay and clipping when the engine counted 1,200 clipped samples. The same panel cleared old readings after reconnect. [Eight captured signal paths](../../evidence/diagnostics/listener-signal-20261128/signal-path-comparison.json)
- A Linux diagnostic read reported live worker load, queue depth and deadlines while a Kotlin client held its event page. All 196,608 stereo frames matched the source. [Metrics during playback](../../evidence/diagnostics/metrics-during-observer-20261128/worker-metrics.json)
- Music Assistant and GUPnP independently controlled playback, subscribed to changes and rediscovered Earph after restart. [UPnP controller runs](../../evidence/network/upnp-two-controllers-20261128/upnp-conformance.json)

- Changing the audio driver or device description made saved capabilities stale. Earph kept the profile and stayed silent until playback was explicitly enabled. [Capability reload checks](../../evidence/output/capability-reload-20261128/capability-provenance.json)

- Local files, UPnP and Sendspin switched in all six directions. Across 792,918 captured stereo frames, the previous source never appeared after the replacement started playing. Its delayed Stop was refused each time. [Source changes and captures](../../evidence/local-playback/three-source-handoffs-20261128/handoff-events.json)

- The supported graph reproduced 128 samples exactly. Five unsupported or malformed graphs returned a typed error, produced no samples and preserved their inputs. Nine command, profile and package checks passed on the same build. [Schema checks](../../evidence/foundation/schema-replay-20261128/schema-tests.json)

- The Mac played for two hours through a virtual output. Its independent recording matched 345,888,768 consecutive stereo frames with zero missing, repeated or changed frames. The engine reported one missed deadline. [Mac playback and recording](../../evidence/dsp/ac32-macos-20261128/endurance.json)

- Linux passed the workspace checks for live Sendspin filters and named listening profiles. The installer also recovered from interrupted upgrades in a disposable Linux guest. [Workspace and installer results](../../evidence/release/native-and-sendspin-candidate-linux-20261128.json)
- The diagnostic export and Sendspin candidate passed Linux verification after 201 targeted test replays. Both installer interruption tests passed in disposable VMs. [Candidate checks and Mac retest](../../evidence/release/diagnostics-and-sendspin-candidate-20261128.json)

- After a forced exit during playback, both queue entries returned in order. The player stayed paused and muted and wrote zero new frames. Restart required fresh consent for the saved output. [Crash and queue recovery](../../evidence/local-playback/crash-and-restore-20261128/qualification.json)

- The downloadable Mac player and the Linux build returned matching state through both command-line clients. With an owner reply held, every client returned a typed timeout in about one second. [Command-line deadline checks](../../evidence/control/packaged-cli-deadlines-20261128/qualification.json)

- The CLI and local socket returned identical receipts for a saved profile and a failed package read. Retrying a queue edit kept one entry. A client that resumed after the first event received only the second. [Owner control checks](../../evidence/control/typed-owner-20261128/qualification.json)

- Local WAV, AIFF and FLAC playback matched all 26,112 expected PCM bytes with internet sockets disabled. Another OS user could not edit the queue. The local diagnostics export matched its preview and omitted the private test values. [Offline listening and export](../../evidence/release/offline-listening-20261128/qualification.json)

- Linux and Apple silicon produced identical EQ samples at all six tested rates. Both matched the independent three-tap FIR reference at 96 kHz and refused an incompatible filter at 48 kHz. An active Linux track also switched EQ settings. [EQ captures](../../evidence/dsp/numerical-replay-20261127/peq-qualification.json) · [FIR captures](../../evidence/dsp/numerical-replay-20261127/fir-qualification.json)

- A Linux owner rejected sixteen unsafe filter changes while keeping its active correction. When a filter produced a non-finite sample, Earph muted and stopped before writing the faulty period. The 448 frames already written matched the expected samples. [Filter fault and captured output](../../evidence/dsp/live-filter-fault-20261128/fault-events.json)

- Both resampling presets reproduced the same six 48 kHz to 44.1 kHz captures on Linux and Apple silicon. The compiled filter fingerprints differed between engines. [Resampler measurements](../../evidence/dsp/numerical-replay-20261127/resampler-benchmarks.json)

- The packaged CLI sought to 12 seconds on the build Mac’s built-in speakers, then paused, resumed and stopped. Core Audio reported no audible-position estimate. The Linux capture verified output position and sample boundaries. PLAY-02 remains partial pending an independent recording of Pause and Resume after a seek on the Mac AudioQueue fallback. [Physical seek and transport checks](../../evidence/local-playback/mac-speaker-seek-20261127/transport-qualification.json) · [Mac callback route recordings](../../evidence/coreaudio/mixed-rate-local-owner-20261130/verification.json)

- Both Mac Signal views displayed received and output PCM during recorded Music Assistant playback. At stream end they kept only the still-open output. Reconnect and retirement removed both readings. The native listener also recognized the MacBook’s built-in speaker terminal during discovery. [Rendered Mac checks](../../evidence/desktop/macos-sendspin-signal-20261127/observations.json) · [Packaged preview](../../evidence/desktop/macos-sendspin-signal-20261127/package.json)

- Two Linux owners exchanged five correction profiles. All 25 package files survived export and reimport byte-for-byte. The receiver stayed muted until explicitly controlled. Its stored stereo filter reproduced all 386 reference frames offline. [Correction package checks](../../evidence/dsp/correction-packages-20261128/qualification.json)

- Changing one parallel branch from three frames of delay to five moved the summed impulse exactly two frames. Reordering the graph preserved its plan and all output samples. [Compiler and branch captures](../../evidence/dsp/graph-replay-20261128/qualification.json)

- All 534 external package archives matched their locked SHA-256 digests. The pinned Sendspin and UPnP revisions matched the implementations. [Dependency and protocol check](../../evidence/release/dependency-pins-20261128/qualification.json)

- A Linux player applied a FIR filter during a Sendspin stream. All 43,200 stereo frames matched the expected half-volume result. The player told the server about the filter delay and reported the exact clipping count in a separate trial. Synchronization across physical devices remains open. [Live filter and stream restart](../../evidence/sendspin/fir-application-linux-20261127.json)

- During playback from a Sendspin test server, the Linux owner switched between Quality Focused and Low Latency on the same output. A 255-frame ceiling refused a 256-frame filter and kept the previous profile playing. [Profile switch and captured samples](../../evidence/sendspin/latency-profiles-linux-20261128.json)

- The packaged Linux player paired through Music Assistant’s setup form. It joined the same server after restart with the selected output approved and playback muted. [Linux desktop pairing and Join](../../evidence/desktop/music-assistant-window-linux-20261128.json)

- The Mac player paired with Music Assistant and joined as a player on a virtual output. The app cleared the code. The first pairing build still displayed Paused after Join. The current window shows Server playback while Music Assistant waits for a track. The test supplied the selected keychain and address. [Native pairing and Join](../../evidence/desktop/macos-first-use-pairing-20261128/package.json)

- A Mac player answered discovery on its selected loopback interface. The reply identified the same player as its device description. A test with an independent controller on a physical Mac network remains open. [Mac discovery](../../evidence/network/macos-selected-ssdp-20261126/verification.json)

- Linux and Mac queue rows showed the embedded title and artist after Earph opened a local track. All 1,025 stereo frames matched in the Linux capture. Unopened tracks use their filenames. [Queue rows and audio capture](../../evidence/desktop/local-track-labels-20261126/verification.json)

- Both desktop players showed embedded cover art. A broken cover still let the whole track play. [Artwork and captured audio](../../evidence/desktop/track-covers-20261126/verification.json)

- The inspector now identifies bypass, EQ, gain and delay inside a mixed-rate graph. Its Linux window matched the active owner and all 2,868 captured frames matched the earlier run. This verified the local compiler and backend comparisons. [Inspector comparisons](../../evidence/diagnostics/ac38-complete-20261126/signal-path-comparison.json)

- The native Signal window matched captured local formats and graph timing. During filtered Sendspin playback, the owner reported 1,200 clipped samples. The earlier window showed the FIR filter and its delay but omitted the clipping. Both current Mac Signal views show the warning when replaying that captured report. [Native window and owner comparisons](../../evidence/diagnostics/native-signal-replay-20261127/signal-path-comparison.json)

- A track that Earph wrongly refused now plays through a mixed-rate profile at its exact memory limits. The private Linux output matched all 2,296 expected stereo frames. [Playback regression](../../evidence/dsp/ac32-linux-20261126/profile-memory-admission.json)

- The same imported room correction stayed selected across three latency modes. A 255-frame limit left Balanced active. At 256 frames, Low Latency played all 1,283 output frames as expected. [Profile switch and captured audio](../../evidence/dsp/ac32-linux-20261126/listening-mode-switch.json)

- The Mac and Linux inspectors show formats and reported delays for each conversion. Both rendered two recorded paths. [Stage formats and timing](../../evidence/desktop/inspector-stage-timing-20261126.json)

Use the [live catalog](../../requirements.json) for current status. The reconciliation table below records the earlier baseline.

- A reviewed virtual USB DAC matched on its original port. Its same-serial twin did not match. Unplugging the muted DAC returned a stale result before Stop. Moving it to another port required a fresh review even after ALSA reused the PCM name. The guest submitted zero samples. [Device and port verification](../../evidence/output/usb-port-bound-capture-20261126/verification.json)

- After a mixed-format track failed, the desktop guided the operator through Stop, compatible track selection and fresh output approval. The same output reopened and the replacement stayed muted. [Desktop recovery](../../evidence/desktop/mixed-format-recovery-20261126.json)

- Linux passed 2,342 top-level Rust tests, two nested cases and 39 Sendspin process checks for the private owner and installer updates. macOS passed 98 targeted Rust tests and 24 desktop stages. The real packaged Mac player also quit cleanly during a private uninstall. [Combined checks](../../evidence/release/private-owner-and-quit-helper-20261126.json) · [Mac uninstall](../../evidence/packaging/installer-quit-helper-deadline-macos-20261126.json)

- In a private Linux guest, root connected to another user’s control socket and received EOF before sending a command. The owner’s user then read state and quit normally. On macOS the kernel identified a matching client, and a missing identity failed closed. [Local peer tests](../../evidence/diagnostics/private-owner-peer-user-20261126.json)

- Graph retirement released both admitted pipelines without allocating or freeing memory on the renderer, including after the graph service stopped. The private Linux owner completed replacement and seek. [Graph retirement measurements](../../evidence/foundation/prepared-graph-retirement-20261126.json)

- When stderr could not report two injected close faults, the owner retained the latest unreported DSD close in its private runtime. The recorded position matched the output in each case at 31 accepted carrier frames and source bit 496. [Close recovery and restart](../../evidence/foundation/dsd-close-recovery-20261126.json)

- The installer stopped only its own hung quit helper on Linux and macOS. The same owner stayed alive on each platform. The Mac timeout took 5.061 seconds. All 33 installed files and six directories retained their identities, modes and contents. Dry-run and responsive quit also passed. [Linux result](../../evidence/packaging/installer-quit-helper-deadline-linux-20261126.json) [macOS result](../../evidence/packaging/installer-quit-helper-deadline-macos-20261126.json)

- The combined Linux inspector and DSD mailbox changes passed 2,334 top-level Rust tests, two nested cases and 39 Sendspin process cases. macOS passed nine targeted Rust tests and 24 native desktop stages. The two installer interruption tests remain qualified separately in a disposable Linux guest. [Combined checks](../../evidence/release/inspector-gain-and-dsd-mailboxes-20261126.json)

- Output adapter qualification (OUT-01) now awaits the named hardware matrix. Direct ALSA reported the format and geometry independently observed in the guest kernel. Core Audio reported its distinct client and device formats on a live route. Discovery, busy, reopen and strict refusal have software records. AC-21 remains partial pending the specified machines and DACs. [Negotiation and refusal](../../evidence/output/backend-20261124/backend-negotiation.json) [Core Audio formats](../../evidence/output/backend-20261124/hardware-matrix.json) [ALSA kernel comparison](../../evidence/local-playback/ac14-linux-20261126/device-trace.json)

- Formatting the output name digest in one buffer reduced DSD startup allocations from 64 to 30. All 134 carrier writes used zero measured Rust allocations or frees. The two-track capture matched every payload byte and marker. [Output lifetime measurements](../../evidence/foundation/dsd-output-lifetime-20261126/verification.json)

- All 139 warmed renderer calls across a two-track DSD join used zero Rust allocations or frees. The 4,102-frame capture matched both distinct source tracks and preserved every marker. That revision used 64 allocations and 50 frees in the complete first renderer step. Terminal cleanup used eight frees. [Matched carrier and per-call heap counts](../../evidence/foundation/dsd-mailbox-switch-20261126/verification.json)

- The Linux Signal Path inspector displayed the selected USB mixer at −0.50 dB on both channels. It labeled the sample separately from the earlier signal-path report. Reopening the output made the sample stale. Unplugging the virtual DAC during a fresh read returned unknown. [Inspector and two-device guest](../../evidence/desktop/inspector-driver-gain-20261126.json)

- The combined DSD entry, Mac profile selection and kernel diagnostic changes passed 2,330 top-level Linux Rust tests, two nested cases and 39 Sendspin process cases. The same revision passed four targeted Mac Rust tests and all 24 native desktop stages. [Combined checks](../../evidence/release/mac-profile-selection-and-dsd-entries-20261126.json)

- Normal AppKit Quit closed both the extracted Mac application and its private engine. A cold relaunch in the same runtime produced a different owner, paused and muted with no selected output. A second Quit closed both processes. [Packaged Mac application Quit](../../evidence/desktop/packaged-owner-startup-20261126/macos-application-quit.json)

- Sharing DSD queue entries eliminated the allocation on the first write of the next track. The two different tracks yielded identical 24,612-byte captures before and after the change. At that revision, opening the next source allocated four times and retiring the previous source freed four times. [Track-switch measurements](../../evidence/foundation/dsd-track-switch-20261126/verification.json)

- The packaged Ubuntu window applied two saved profiles. Their displayed IDs, revisions and digests matched the owner. The cap moved from −20 to −30 dB while the same session stayed muted at −40 dB. Both changes revoked consent and produced zero capture bytes. [Owner results](../../evidence/desktop/packaged-profile-switch-20261126/gui-acceptance.json) [Window captures](../../evidence/desktop/packaged-profile-switch-20261126/screenshots-manifest.json)

- During packaged Mac startup, the loader listed 1,165 image paths for the desktop and 549 each for the owner and CLI. Each list contained one packaged executable and otherwise only system images. [Private archive startup and loader traces](../../evidence/packaging/macos-startup-dynamic-images-20261126.json)

- The Mac AudioQueue buffer-return callback counted 48 frames across 32 calls with zero Rust allocations or frees. A different buffer claiming the same slot raised a fault. It added no frames and left the slot reserved. [Native buffer callback](../../evidence/coreaudio/ac05-macos-20261126/audioqueue-release-callback.json)

- The native Mac Apply button requires the selected profile’s ID, revision and digest. A stale catalog row and a refused selection change both kept the previous profile from being applied under a different selection. The private owner stayed muted. [Native profile clicks and catalog refresh](../../evidence/desktop/macos-selected-profile-activation-20261126.json)

- The Mac owner preview and exported bundle both reported Darwin 27.2.0. An independent kernel query returned the same version. The default bundle still reports an incomplete reproduction and no attached tests. [Native Mac diagnostic export](../../evidence/diagnostics/macos-kernel-release-20261126.json)

- The same revision passed 2,328 top-level Linux Rust tests, two nested cases and 39 Sendspin process cases. Mac passed 22 targeted Rust tests and all 24 native desktop stages. Two installer interruption cases retain separate guest evidence. [Combined software qualification](../../evidence/release/fixed-arming-and-dsd-progress-linux-20261126.json)

- The unsigned Mac ZIP passed verification after extraction under `Écoute Room`. The GUI and CLI reached one private owner. It remained idle and muted and quit cleanly. A second reader checked all 29 manifest members in the archived copy. [Archive digest and packaged startup](../../evidence/packaging/relocated-macos-zip-20261126.json)

- Returning decoded DSD payloads to their decoder removed the last renderer free from all 32 warmed packet fills. The 32 native writes also allocated and freed nothing. Source cancellation and reader retirement each stopped further reads. Six two-entry captures matched the original payloads. Track-switch allocation and startup costs remain open. [Allocator counts and exact captures](../../evidence/foundation/dsd-packet-return-20261126/verification.json)

- The native Mac Output form showed unknown before its first read, then unarmed at owner revision 2. Clicking Arm cleared the sample. A second read showed armed at revision 3. The private owner stayed idle and muted. [Native controls and all 24 Mac desktop stages](../../evidence/safety/fixed-arming-read-macos-20261126/native-controls.json)

- In both fidelity modes, a failed DSD queue restarted on a selected PCM entry after explicit consent and takeover. The new session stayed muted until the operator armed the fixed output. All 1,031 stereo PCM frames matched the source. [Manual mixed-queue recovery](../../evidence/local-playback/ac11-linux-20261126/manual-pcm-restart.json)

- In the packaged Ubuntu window, Stop cleared a failed session and preserved the selected track. The operator selected a working file output, approved it and started that track muted. After unmute all 384,000 stereo frames matched the source. Quit left zero packaged owners. The shared desktop hint now names Stop. [Packaged recovery](../../evidence/desktop/packaged-local-playback-20261126/gui-acceptance.json) [Five window captures](../../evidence/desktop/packaged-local-playback-20261126/screenshots-manifest.json)

- Native DSD submission and progress used zero Rust allocations or frees on all 32 warmed writes. A held progress reader did not stop submission. All 999 stereo carrier frames matched the earlier capture. Packing still freed one decoded packet per period. [Warmed writes and exact carrier bytes](../../evidence/foundation/dsd-submit-progress-20261126/verification.json)

- The Linux Output form read both driver channels at −0.50 dB and displayed the switch and sample time. Reopening the virtual DAC marked the sample stale. Unplugging it during a second read displayed unknown. The peer DAC stayed closed. [USB guest and desktop controls](../../evidence/desktop/driver-gain-form-20261126/verification.json)

- The Rust inspector displays the format, bypass, gain and path latency of each fixed-rate compiled node. Two recorded Linux paths exercised the accessible view on Mac. The streaming path reported that its per-node details were unavailable. [Compiler facts in the inspector](../../evidence/desktop/rust-compiled-node-details-20261126.json)

- On Mac, an explicit read reported the selected fixed output as unarmed, then armed after approval. The previous desktop decoder accepted State replies from both owners in both states. The UI discarded the old sample after arming and stayed muted. [Native readback and compatibility checks](../../evidence/safety/fixed-arming-read-macos-20261126/verification.json)

- The combined owner gain and DSD changes passed 2,316 top-level Linux Rust tests, two nested cases and 39 Sendspin process cases. The same revision passed 19 targeted Rust tests and all 23 native desktop stages on Mac. [Combined software qualification](../../evidence/release/owner-gain-dsd-carrier-linux-20261126.json)

- With the host reader stalled, the Linux worker retained 1,285 ordered events through shutdown. These included all 256 DSD queue entries and the matching Stop failure. Pressure stopped preparation before output opened. [Production queue test](../../evidence/foundation/dsd-queue-pressure-linux-20261126.json)

- Reusing a fully submitted carrier removed one allocation and one free per warmed packet. The private ALSA capture preserved all 999 frames. The complete native write and progress step still allocated four times and freed four times. [Carrier allocation and byte checks](../../evidence/foundation/dsd-carrier-storage-20261126/verification.json)

- The muted owner read −0.50 dB on both channels of its selected virtual USB output. Stop and reopen made a pending result stale, helper timeout returned device unavailable, and unplug returned unknown. The peer output stayed closed. [Owner gain and isolation checks](../../evidence/safety/owner-driver-gain-20261126/verification.json)

- The packaged Mac app and CLI reached the same owner with `EARPH_RUNTIME`. A second private trial verified startup at the existing Mac default. Both owners stayed muted and quit cleanly. [Packaged runtime selection](../../evidence/desktop/packaged-owner-startup-20261126/macos-runtime-selection.json)

- The integrated desktop startup, DSD source handoff and ALSA driver read passed 2,310 top-level Linux Rust tests, two nested cases and 39 Sendspin process cases. The same source passed ten native Mac Rust tests and all 23 desktop stages. [Integrated software checks](../../evidence/release/desktop-startup-dsd-handoff-linux-20261126.json)

- At −500 and +500 ppm, enabled Sendspin correction dropped 149 and repeated 150 frames respectively. The uncorrected slow clock and corrected zero-drift clock preserved every source frame. Five private ALSA captures matched the worker counters. [Software clocks and captured samples](../../evidence/sendspin/ac17-linux-macos-20261126/clock-test.json)

- The loopback analyzer rejected repeated and backward recorder timestamps on Linux and Mac. It measured 99.99 microseconds per second for a generated +100 ppm clock. Independent output clocks still need a simultaneous capture. [Recorder clock checks](../../evidence/sendspin/ac17-linux-macos-20261126/recorder-clock.json)

- In a Linux package directory containing a non-UTF-8 byte, both automatic and manual startup found the adjacent engine. The second owner restored paused and muted. Clicking Quit left zero engines. [Ubuntu operator result](../../evidence/desktop/packaged-owner-startup-20261126/native-package-path.json)

- The Linux DSD renderer issued zero source reads during four carrier refills and a compatible track change. All 12,288 carrier bytes matched the baseline. Stop closed the output while the decoder remained stalled. Carrier packing allocations and native output timing still need evidence. [DSD source handoff](../../evidence/foundation/dsd-renderer-source-handoff-linux-20261126.json)

- The unsigned Ubuntu package opened its queue on one idle owner, both on first launch and with an existing owner. Clicking Quit retired the owner in both trials. The Mac package also launched one idle, muted private engine. Its packaged CLI confirmed shutdown. Quit kept a replacement owner alive in the shared controller regression. [Packaged startup and Quit](../../evidence/desktop/packaged-owner-startup-20261126/verification.json)

- The integrated join, correction and DSD close build passed 2,299 top-level Linux Rust tests and 39 Sendspin process cases. The same source passed 11 native Mac Rust tests and 23 desktop stages. [Integrated software checks](../../evidence/release/pcm-join-correction-and-dsd-close-linux-20261126.json)

- After 31 accepted DoP frames, a PCM append failed under both fidelity policies. The worker preserved the 496-bit position and correctly reported a successful native stop. [Private carrier captures and failure receipts](../../evidence/local-playback/ac11-linux-20261126/submitted-dsd-to-pcm.json)

- On the packaged Ubuntu desktop, clicking Attach showed the running owner's ID and revision. Appending an eight-frame WAV with the CLI changed the painted queue from zero entries to one. Playback stayed idle and muted. [Captured window and owner reads](../../evidence/packaging/ubuntu-built-runtime-20261126/attachment.json)

- A Mac correction draft can import or verify only its acknowledged preview. A rejected request left the earlier Rust capture present, but the form refused to use it. A fresh import saved the exact edited report. [Native form and owner checks](../../evidence/desktop/macos-correction-preview-20261126.json)

- The same two-track fixture now records zero renderer allocations or frees in all 1,547 calls, including the switch. Its 393,220 output bytes matched the earlier capture. All source reads ran on decoder threads. [Compatible join after the fix](../../evidence/foundation/local-pcm-join-ownership-20261126/verification.json)

- The Ubuntu 24.04 build opened on Ubuntu 24.04.5, Debian 13.6 and Ubuntu 26.04.1. On each, the packaged CLI observed one idle, muted owner and confirmed clean Quit. The desktop’s default window stayed disconnected. [Build inputs](../../evidence/packaging/ubuntu-built-runtime-20261126/build.json) · [Packaged startup and shutdown](../../evidence/packaging/ubuntu-built-runtime-20261126.json)

- The graph service rejected an eight-frame delay at a seven-frame limit and accepted it at eight. The refusal names the latency limit and the node. A Linux owner preserved the profile revision on refusal. [Linux and Mac checks](../../evidence/dsp/ac32-linux-20261126/known-latency-refusal.json)

- Before the mailbox fix, a two-track join preserved all 98,305 stereo frames. The renderer allocated 11 times to reserve the next track. It allocated six times and freed five during the switch. Eight waits for the decoder had zero heap operations. [Compatible PCM join trace](../../evidence/foundation/compatible-pcm-render-steps-20261126/verification.json)

- The decoder handoff build passed 2,295 top-level Linux Rust tests, two nested cases and 39 Sendspin process cases. The same source passed both native Mac decoder tests and 23 desktop stages. [Combined software qualification](../../evidence/release/local-decoder-handoff-linux-20261126.json)

- The previous Linux candidate’s desktop imports `atan2f@GLIBC_2.43`. It failed to load on Ubuntu 24.04 and Debian 13.6. With the runtime libraries present on Ubuntu 26.04, the candidate displayed its window. The Linux CI build uses Ubuntu 24.04. [Packaged startup matrix](../../evidence/packaging/linux-package-runtime-abi-20261126.json)

- The local PCM decoder handed 98,305 frames to the renderer. Across 1,540 measured steps the renderer made zero Rust allocations, frees or source-file reads. All 393,220 captured bytes matched. [Decoder handoff and full-step trace](../../evidence/foundation/local-pcm-decoder-handoff-20261126.json)

- A disposable Linux VM reset halfway through activating an upgrade on ext4. After reboot, recovery restored 34 files and nine directories. The operator’s separate music file retained its digest. [Installer restart and recovery](../../evidence/packaging/guest-restart-20261126/verification.json)

- Event pressure during Linux playback stopped a 4,096-frame source after 64 submitted frames. The host recovered all five transitions in order, including the source failure and its matching Stop receipt. [Captured output and event order](../../evidence/foundation/active-pcm-event-pressure-linux-20261126.json)

- The Mac inspector showed a recorded fixed-rate graph’s gain, bypass and latency. A streaming report showed its conversion reasons and missing node details. All 23 native desktop stages passed. [Mac signal-path inspector](../../evidence/desktop/macos-compiled-signal-path-20261126.json)

- On the Linux i7-8809G, all ten prepared DSP workloads met the 70% CPU margin over one million measured blocks. The highest p99.9 used 30.12% of the block period. No block exceeded its deadline. [Linux prepared DSP timing](../../evidence/dsp/ac32-linux-20261126/prepared-cpu-margin.json)
- Whole local PCM worker steps delivered all 98,305 source frames byte-for-byte. All 1,365 writes from a retained packet had zero Rust heap operations. The 85 refills allocated, 86 writes freed their packet, and 14 source reads ran on the worker thread. Local file decoding remains open under ARCH-05. [Complete PCM worker measurement](../../evidence/foundation/ordinary-pcm-render-step-20261126.json)
- During active private PCM playback, all 24 Linux queue edits applied. The CLI took 66.3 ms p95 and the painted queue took 244.7 ms p95. Accessibility observed the queue in 606.1 ms p95. [Active queue measurements](../../evidence/desktop/linux-queue-visibility/active-playback.json)
- The Sendspin buffer reuse build passed 2,288 top-level Linux Rust tests, two nested cases and 39 Sendspin process cases. The same source passed 19 Mac timeline tests and 23 native desktop stages. [Combined qualification](../../evidence/release/sendspin-pcm-reuse-linux-20261126.json)
- An emulated Linux USB output played for 7,209.50 seconds. ALSA estimated 345,830,256 consumed frames with zero underruns. The worker recorded one deadline miss and the owner exited cleanly. [Endurance and memory trace](../../evidence/dsp/ac32-linux-20261126/endurance.json)
- Removing the active emulated DAC muted the owner and revoked consent. The second DAC remained connected and its playback node had zero opens through shutdown. [Unplug and recovery](../../evidence/local-playback/ac14-linux-20261126/safety-event-log.json)
- Sendspin reused its decoded buffer for successive 25 ms stereo chunks. The measured interval had zero allocations and frees after warmup. An authenticated local peer produced bit-exact private ALSA output and both clear operations passed. [Sendspin buffer reuse](../../evidence/foundation/sendspin-decoded-chunk-reuse-20261126.json)
- The prepared-graph and notice build passed 2,285 top-level Linux Rust tests, two nested cases and 39 Sendspin cases. The same source passed 18 targeted Mac tests and all 23 native desktop stages. [Integrated qualification](../../evidence/release/prepared-graph-and-native-notices-linux-20261126.json)
- Both platforms imported 192 generated EQ presets and reproduced all 674 filter settings. All 192 incomplete presets received a typed refusal. [Cross-platform correction corpus](../../evidence/safety/generated-correction-roundtrips-20261126.json)
- The native Mac and Linux packages now include four nested notices from the locked AWS-LC and ring archives. Both package verifiers passed, and the recipient notice bytes matched the archives. [Native code and recipient notices](../../evidence/packaging/nested-native-notices-20261126.json)
- The PCM progress change passed 2,283 top-level Linux Rust tests and 39 Sendspin cases. On Mac, the first update still allocated until the owner prepared its progress mutex before spawning the worker. The corrected Mac source passed 17 targeted Rust tests and all 23 desktop stages. [PCM progress qualification](../../evidence/release/plain-pcm-progress-linux-20261126.json)
- The Mac queue trial measured controller adoption. An AppKit probe found no readable pixels in the natural draw. Measuring painted-window latency remains open. [Mac draw observation](../../evidence/desktop/window-surface-feasibility-macos-20261126.json)
- The queue retry, source retirement and native fault writer passed 2,280 top-level Linux Rust tests and 39 Sendspin cases. The exact native Mac source passed 76 targeted Rust tests and all 23 desktop stages. [Combined qualification](../../evidence/release/queue-fence-and-fault-writer-linux-20261126.json)
- On Apple M4 Max, ten prepared DSP cases completed one million measured 48 kHz blocks with zero processing deadline misses. The worst p99.9 used 10.78% of its block period. [Optimized Mac DSP measurement](../../evidence/dsp/ac32-macos-20261126/prepared-cpu-margin.json)
- The combined desktop, PCM reader and correction importer build passed 2,273 top-level Linux Rust tests and 39 Sendspin cases. The native Mac passed 92 targeted Rust tests and its desktop checks. [Combined software check](../../evidence/release/desktop-control-and-pcm-reader-linux-20261126.json)
- The Mac Diagnostics screen exported the exact 3,373-byte reviewed preview. Inspection showed Matching for its digest and Conflicting for a wrong digest. [Mac diagnostics workflow](../../evidence/desktop/native-diagnostics-macos-20261126.json)
- A fresh queue read now retries once after a concurrent edit. Across 24 Linux edits, the command took 82 ms p95 and the visible queue took 232 ms p95. The accessibility read took 581 ms p95. [Matched display trial](../../evidence/desktop/linux-queue-visibility/queue-read-retry.json)
- Waking the Linux desktop on each owner reply passed its regression. On the private display, seven of 24 fresh queue paints still exceeded 250 ms. The p95 was 743 ms. [Repaint trial](../../evidence/desktop/linux-queue-visibility/repaint-on-reply.json)
- Linux painted the fresh queue at 262.2 ms p95 across 24 idle edits on a private software-rendered display. Four edits exceeded 250 ms. The CLI reply took 93.2 ms p95. [Visible queue timing](../../evidence/desktop/linux-queue-visibility/verification.json)
- Both Linux installer interruption suites passed in separate disposable kernel boots. Recovery required 2 GiB scratch after the first guest exhausted 512 MiB. Existing installations and power-loss durability remain unqualified. [Isolated installer runs](../../evidence/packaging/installer-interruptions-kvm-linux-20261126.json)
- The native Mac desktop published idle queue edits in 207 ms at p95 across 24 edits. Its owner acknowledged the edits in 56 ms. The gesture tests kept a volume drag bound to its original safety state through 65 refreshes. Active playback and physical display latency remain open. [Desktop control timing](../../evidence/desktop/desktop-control-latency-20261126.json)
- The combined desktop seek and DSD queue build passed 2,269 top-level Linux Rust cases. All 39 custom Sendspin cases also passed. The native Mac passed 72 targeted Rust tests and its desktop suite. This shared-host run omitted both installer interruption tests. [Combined software check](../../evidence/release/desktop-seek-and-dsd-boundary-linux-20261126.json)
- A full stderr pipe no longer delays Earph’s ALSA error handling. The real owner muted and revoked consent after a native write failure. [ALSA fault reporting](../../evidence/foundation/bounded-alsa-fault-writer-linux-20261126.json)
- Fixed-rate and streaming DSP graphs published progress without allocating or freeing memory. Across three publication intervals, the earlier worker allocated four times per fixed-rate update and three times per streaming update. [Graph allocation measurement](../../evidence/foundation/prepared-graph-progress-allocation-linux-20261126.json)
- The plain PCM worker published to an empty slot, replaced an unread sample and published after a host read without allocating or freeing memory. The previous worker allocated four times per publication. [Measured allocation counts](../../evidence/foundation/ordinary-pcm-progress-allocation-linux-20261126.json)
- A held progress reader allowed source retirement, canceled local preparation, Stop and worker shutdown to finish. The host discarded the retired sample. [Source retirement](../../evidence/foundation/held-progress-source-retirement-linux-20261126.json)
- A held diagnostics reader no longer makes local PCM build a sample it must discard. Both ordinary PCM and a streaming graph kept their native counts current. [PCM progress](../../evidence/foundation/held-pcm-progress-reader-linux-20261126.json)
- Under both fidelity policies, a muted DFF refused a later PCM append before output opened. Playing a qualified PCM/DSD mode transition remains open. [Late PCM refusal](../../evidence/local-playback/ac11-linux-20261126/transition-events.json)
- A held queue reader allowed a prepared DSD track to finish and a late third track to join. The private capture preserved all 744 source bytes. Two real owners played 8,192 exact PCM frames before refusing the following DFF and muting. [DSD queue](../../evidence/foundation/dsd-queue-reader-linux-20261126.json) · [PCM to DFF](../../evidence/local-playback/pcm-to-dff-boundary-linux-20261126.json)
- Both desktops seek the displayed local entry. PCM uses source frames. DSD uses source bits per channel. The Linux owner reached both requested positions, and the native Mac form passed its unit checks. [Desktop seek](../../evidence/desktop/entry-bound-seek-controls-20261126.json)
- Concurrent local volume and mute requests both took effect. Importing a fixed profile preserved the receiving owner’s caps, mute and consent. Hardware gain set and readback remain open. [Volume policy](../../evidence/safety/ac33-linux-20261126/volume-policy-tests.json) · [Gain stages](../../evidence/safety/ac33-linux-20261126/gain-ledger.json)
- The combined Linux check passed 2,266 top-level Rust cases and all 39 Sendspin command-line and owner cases. Two nested cases also passed. The shared desktop skipped both installer interruption sweeps. [Scoped release check](../../evidence/release/entry-seek-and-sendspin-linux-20261126.json)
- The Linux package records 492 compiled Rust units and 342 external packages. Every observed feature appears in the reviewed inventory. The correction importer retained all 32 allowed attenuation nodes and returned the same limit error for both groupings of 33. [Linux package](../../evidence/packaging/compiled-features-linux-20261126/verification.json) · [Correction quota](../../evidence/safety/correction-reference-budget-macos-20261126.json)
- The fresh Mac package binds all four executables to 469 compiled Rust units. The Swift binding generator alone enabled the binding-generation feature. The package remains unsigned. [Compiled features](../../evidence/packaging/compiled-features-macos-20261126/verification.json)
- The two desktop packages contain the upstream eframe window icon. All eight executable hashes now have direct native library inventories. [Native dependencies and icon](../../evidence/packaging/native-package-linkage-20261126.json)
- The Mac and Linux desktop executables contain all three default font files byte for byte. Both packages include their upstream notice text. [Packaged font evidence](../../evidence/packaging/embedded-font-assets-20261126.json)
- Both unsigned packages contain the checked notice text for all 533 locked dependencies and the 15 matching MPL source archives. The dispatch notice and Apple SDK distribution still need legal review. [Package contents and checksums](../../evidence/packaging/license-audit.json)
- Local queue playback and transport recovery passed on private Linux output. The restored owner kept both tracks paused and muted.
- Split and continuous recordings matched through bypass, EQ and convolution on Linux and macOS. The Mac virtual return matched all 8,199 bypass frames, 8,468 EQ frames and 8,457 FIR frames. Physical DAC joins remain open for PLAY-03. PLAY-04 passed after the active graph drained its tail and refused the next incompatible track. [Mac gapless captures](../../evidence/local-playback/ac10-macos-20261127/gapless-comparison.json) · [Queue transition](../../evidence/local-playback/active-graph-queue-transition-20261126.json)
- The software graph passed AC-24 through AC-31, including live changes, observable refusals, resampling and fault containment.
- Installer recovery reports edited paths before changing package files. Seventeen disposable-package tests passed. Existing installations remain on hold pending native release qualification.
- The [private output check](../../evidence/output/capability-20261125/capability-provenance.json) separated advertisements, a silent open and an explicitly authorized 1,031-frame exercise. The [owner now retains actual local PCM opens](../../evidence/output/opened-capability-20261125/capability-provenance.json), including separate 44.1 and 48 kHz records. With output closed, current negotiation remains unknown. Profile reload, exercised and independently measured records remain partial.
- [Offline playback and local privacy](../../evidence/diagnostics/ac34-linux-20261125/privacy-tests.json) passed AC-34. The default export omitted the private source markers. A second OS user could neither change the queue nor write the socket.
- A packet-spanning DoP marker sequence now stops both WAV and streaming FLAC decoding before a marker reaches PCM output.
- Sample safety and named profile persistence passed. Eight manual resolutions on one unchanged output kept headphones and speakers distinct.
- Swift on macOS and Kotlin on Linux each matched 52 CLI replies. Both report the library version and support explicit wait cancellation.
- A cancelled queue append can still complete. Replaying its original envelope returned the applied receipt and advanced the revision only once.
- A closing owner serves the [original terminal Stop receipt](../../evidence/local-playback/hosted-stop-replay-linux-20261124.json) for up to one second.
- The [live transcode comparison](../../evidence/network/ac18-linux-20261125/fidelity-snapshots.json) qualifies AC-18 and SRC-04. The inspector and API distinguished 192 kHz source metadata from 48 kHz received and opened audio before and after a gain change.
- [Rust ownership](../../evidence/foundation/graph-ownership-20261124.json) and [v1 schema compatibility](../../evidence/foundation/schema-compatibility-20261124/schema-tests.json) passed. The [Linux owner and filter replay](../../evidence/foundation/owner-architecture-20261128/architecture-qualification.json) verified a live graph change and matched all 1,282 offline output frames. Both archived [candidate filter trials](../../evidence/foundation/candidate-filters-20261125/verification.json) matched the independent convolution.
- Four control clients matched 26 results through playback, a graph change, and a named profile change. Swift and Kotlin each recovered the exact receipt after cancelling a wait. [Linux control replay](../../evidence/control/cross-client-replay-20261128/control-transcripts.json)
- All first-release scenarios now have evidence. The release gate reports the current counts from the catalog.
- Sendspin queue authority passed SRC-05 and AC-19. Music Assistant retained all three server entries across leave and rejoin. Earph kept the selected local entry. Linux GUI and CLI Next and Seek changed the server queue. [Server observations](../../evidence/network/ac19-linux-20261126/queue-authority-events.json)
- The pinned player passed SRC-02 with Music Assistant 2.10.12. Music Assistant converted WAV and FLAC sources to Earph’s advertised stereo 48 kHz, 16-bit PCM. After reconnect, the capture contained silence followed by the new track. AC-16 still needs a change in negotiated stream format. [Discovery and playback](../../evidence/network/ac16-linux-20261126/discovered-server-lifecycle.json)
- Both desktops can join an already configured server from idle. The Linux GUI joined, left and rejoined Music Assistant. The Mac GUI showed the owner's refusal when no server was configured. The subsequent [packaged first-run checks](2026-11-26-music-assistant-first-use.md) cover enrollment from the desktop. [Linux playback](../../evidence/desktop/configured-sendspin-join-linux-20261126.json) · [Mac owner response](../../evidence/desktop/configured-sendspin-join-macos-20261126.json)
- The [shared-runtime GUI and CLI test](../../evidence/local-playback/ac03-linux-20261124/owner-lifecycle.json) passed. The competing host attached to the existing owner. The [cross-runtime regression](../../evidence/local-playback/ac03-linux-20261124/endpoint-reservation.json) now passes. One owner kept the private output and its rival reported `SOURCE_BUSY`. ARCH-03 passed.
- [Queue recovery](../../evidence/local-playback/ac09-linux-20261124/recovery-authorization.json) passed. A restored owner required matching consent and a separate Start before opening output.
- [Swift and Kotlin](../../evidence/ffi/in-flight-cancellation-20261124.json) both cancelled a wait after the real owner applied the command. Exact replay recovered the receipt.
- [Signal-path reporting](../../evidence/diagnostics/native-signal-path-20261124.json) passed OBS-01. The [Mac inspector](../../evidence/desktop/macos-signal-path-formats-20261126.json) displays the source, graph destination, observed client and observed device separately. Mixed-rate plans report node details and timing within each stage.
- Low Latency profiles stay editable with an empty frame limit. The owner refused preparation until the operator set a limit. An explicit zero activated a zero-delay graph while muted. [Owner test](../../evidence/dsp/ac32-linux-20261126/low-latency-activation.json) · [Integrated checks](../../evidence/release/integrated-low-latency-activation-linux-20261126.json)
- Doctor Biz chose to save exact output targets in profiles. Preparation refuses rate or width mismatches without an authored conversion. A private Linux player matched a Mac offline render byte for byte. The inverse test sought within a 44.1 kHz track and matched all 109,032 bytes at 96 kHz/24-bit. Strict, compatible and expert negotiation passed OUT-06. Named hardware qualification remains open under AC-04 and AC-21. [Negotiation](../../evidence/output/exact-profile-output-20261126.json) · [Seek and resume](../../evidence/output/exact-pcm-seek-linux-20261126.json) · [Native editors](../../evidence/desktop/profile-output-intent-macos-20261126.json)
- Doctor Biz chose safe shutdown when distinct transitions fill the worker event queue. Earph stops the source and retains recorded transitions. The Mac worker exited before the reader resumed and delivered all 66 accepted Stops in order. Linux verified the PCM and Sendspin failure paths on private outputs. [Linux lifecycle tests](../../evidence/foundation/lifecycle-pressure-linux-20261126.json) · [Mac shutdown and ordering](../../evidence/foundation/lifecycle-pressure-macos-20261126.json)
- OBS-03 passed. The Linux owner reported worker load, deadlines, clipping and backend depth during active sample-rate conversion. Submitted frames advanced from 128 to 13,440 under the same session and graph. AC-32 endurance remains open. [Playing metrics](../../evidence/diagnostics/active-pcm-metrics-linux-20261126.json)
- The Linux workspace and two complete target reruns recorded 2,257 passing results and 23 ignored. Two custom Sendspin targets selected zero cases because they received the installer exclusions. On a shared desktop, pass the exclusions only to the installer package. [Linux release checks](../../evidence/release/integrated-lifecycle-and-profiles-linux-20261126.json)
- The PCM worker can play its reserved compatible track while a queue edit holds the lock. All 195 frames reached the test output. Other worker locks, allocations and observer pressure still need qualification. [Queue contention test](../../evidence/foundation/compatible-queue-join-linux-20261126.json)
- OBS-04 permits optional reviewed playback-test results in a local diagnostic export.
- The Bluetooth skip result is pending. Continue software work independently. Signing, real-device timing and the legal review retain separate gates.
- AC-23 passed. Reloading a saved profile preserved the original records. Changing the engine build or the ALSA library marked all three records stale. The private output emitted no extra frames until explicit unmute. Independent device measurement remains open for OUT-03. [Capability invalidation](../../evidence/output/profile-reload-20261126/invalidation-tests.json)
- Doctor Biz approved independently measured capability records only for a reviewed capture tied to the exact device and route. Earph now retains the reviewed result and digests. The recording stays outside Earph. A real muted ALSA owner declined measurement and emitted zero bytes. Four Mac engine cases and a typed desktop-to-owner test passed with generated inputs. The named DAC and external digital return are still unmeasured. [Review workflow](../../evidence/output/reviewed-digital-capture-20261126.json) · [Combined release checks](../../evidence/release/integrated-reviewed-capture-linux-20261126.json)

Use the [gapless capture record](../../evidence/local-playback/ac10-linux-20261124/gapless-comparison.json),
[restart record](../../evidence/local-playback/ac09-linux-20261124/recovery-state.json)
and [installer results](../../evidence/packaging/installer-recovery-linux-20261124.json) for the measured boundaries.

The [combined Linux check](../../evidence/release/integrated-control-and-decoder-linux-20261124.json) passed on the Stop, schema and decoder fixes.
The Rust summaries reported 2,198 passes and 23 ignored results. Both installer interruption sweeps remain excluded on the shared desktop.
That run recorded 19 of 59 requirements and 15 of 41 scenarios passing. Read the live catalog for later qualifications.

The [earlier integrated Linux check](../../evidence/release/integrated-software-check-20261124.json) passed under the same exclusions.
It includes the desktop capability compatibility check and the loopback renderer discovery regression.
All four catalog, evidence, dependency and SBOM checks passed. The release gate still reports outstanding requirements.

Doctor Biz confirmed on November 25 that native packages are greenfield. Use one package manifest with the credential helper required. Upgrade and rollback qualify between candidates of that format. The [Linux run](../../evidence/packaging/linux-helper-package-20261125.json) restored an earlier helper digest. The [Mac run](../../evidence/packaging/macos-helper-package-20261125.json) checked 29 files through each lifecycle step. Existing installed copies stay on hold.

### Same-user output reservation

The [baseline trace](../../evidence/local-playback/ac03-linux-20261124/cross-runtime-output-ownership.json) captured two owners writing to the same endpoint before the fix.
Doctor Biz delegated the same-user choice on November 24. We selected the exact backend and endpoint. Acquire the reservation before native open, including muted PCM and DoP preparation.
Refuse a second Earph opener with `SOURCE_BUSY`.
ALSA configuration aliases can name one physical device differently. Separate configurations can also reuse a name for different sinks.
The decision affects applications and tests that deliberately share a mixable output.
Linux passed same-name contention, distinct endpoints, clean shutdown, process exit, PCM reopen and DoP exclusion. Both Core Audio teardown paths passed native lifetime tests without opening a device.
Keep cross-user and physical-device exclusivity outside this evidence until separately qualified.

The [packaged Linux controls](../../evidence/control/packaged-cli-handshake-linux-20261124.json) also retained the real IPC deadline when an owner withheld an applied response. Both CLIs exited 3 after about one second. The [native Mac package](../../evidence/control/packaged-cli-handshake-macos-20261124.json) passed the same controls and deadlines. CTL-04 passed. The [four control surfaces](../../evidence/control/ac02-linux-20261125/control-transcripts.json) matched 20 outcomes during real playback. Generated Swift and Kotlin also passed the [cancellation and replay checks](../../evidence/control/ac02-linux-20261125/ffi-test-results.json). AC-02 and ARCH-02 passed. The [versioned SDK archives](../../evidence/ffi/versioned-consumer-sdk-20261125.json) passed CTL-05. Swift ran from both unpacked archives. Kotlin ran from the Linux archive.

The [UPnP renderer qualification](../../evidence/network/ac15-linux-20261126/upnp-conformance.json) passed SRC-01 and AC-15. Music Assistant 2.10.12 and GUPnP 1.6.9 discovered the renderer. The second controller verified the fault response and rediscovery after restart.

The resident owner now accepts both renderer and Sendspin settings at startup.
Both network handoffs passed with late traffic and stale commands on the private Linux output.
The [handoff receipts](../../evidence/network/ac12-linux-20261125/handoff-events.json) record the original failures and their causes.
The [captured samples](../../evidence/network/ac12-linux-20261125/tagged-output-analysis.json) match both replacement streams.
The [six-direction qualification](../../evidence/local-playback/ac12-all-sources-linux-20261125/handoff-events.json) rejected stale commands and late data in every pairing. The [integrated rerun](../../evidence/local-playback/ac12-all-sources-linux-20261125/integrated-verification.json) confirms six directions on the clean owner. Overlapping CLI setup preserved the winning session, gain and queue. An interrupted earlier CLI also preserved its successor. PLAY-05 and AC-12 passed.

The [combined Linux verification](../../evidence/release/integrated-output-ownership-linux-20261124.json) passed with both installer interruption sweeps excluded.
All three corrected Engine fixtures passed in isolation and in the workspace run.
The gate records 24 of 59 requirements and 15 of 41 scenarios passing.

The [private PipeWire recording](../../evidence/output/pipewire-linux-20261126/linux-route-test.json) contains both Earph and a second application at 48 and 44.1 kHz. The server stayed up when direct output failed. Earph now retains downstream delay beyond its first submitted frames. Doctor Biz approved two silent streams and a temporary rate change on the idle desktop. On its ALC700 analog output, both players advanced at both rates. Earph explained the busy direct output and the other player continued. The desktop clock, default output and volume matched their original values afterward. The release gate verifies OUT-02 and AC-22 for this configuration. [Physical measurements](../../evidence/output/pipewire-desktop-20261208/linux-route-test.json)

The [combined Linux run](../../evidence/release/integrated-shared-output-and-controls-linux-20261126.json) recorded 2,215 passing test results, 23 ignored results and four matching control clients. Both shared-desktop interruption sweeps remain excluded.

## Completion rule

A passing unit, review, commit, or package is a checkpoint.
Continue through dependent work after each checkpoint.
Finish only when the first-release gates pass or a real external blocker prevents further authorized progress.
If one path needs physical evidence or approval, continue independent implementation and verification.
Ask Doctor Biz before deletion, credential expansion, or a new irreversible action.
Preserve all earlier builds, worktrees, evidence, user files, and unsaved windows.

## Verified starting point

The Play fix is published in `2c6ab56`; its evidence and usage notes are published in `4d8f6d5`.
The full repository check and six native Mac control checks pass for their recorded source snapshots.
The selected local track submitted all frames and closed output without an Engine error.
Doctor Biz later confirmed audible local PCM playback from the installed Orbit app.
He reported that Stop did nothing; a fresh fenced owner command stopped playback and confirmed output closure.
The controller fix passes independent review, the full Linux check, and hosted native Mac UI checks.
The later simpler-player installation described below supersedes its pending Orbit delivery.
See the [Stop evidence](../../evidence/local-playback/controller-stop-20261121.json).

The same unsigned Mac development app now occupies the user's `Applications/Earph.app` path.
All 27 bundle files match the verified source package.
The copied app launches, while the existing Engine and window remain running.
This verifies one same-user delivery, not the complete AC-50 installation and rollback matrix.
See [delivery evidence](../../evidence/packaging/macos-user-install-20261121.json).

## Integration order and ownership

1. Implement the [pure Sendspin player timeline](2026-11-21-sendspin-player.md).
   Its isolated owner changes only Sendspin protocol, mapping, timeline, and focused tests.
2. Implement [typed DSD ownership](2026-11-21-dsd-engine-playback.md) in a separate worktree.
   Its owner holds the Core, Engine, and DSD projection files until Root integrates the result.
3. Resolve UPnP controller interoperability from actual producer and consumer evidence.
   Keep strict SOAP argument validation unless the inspected contract proves our behavior wrong.
4. Integrate Sendspin's paired admission, single source lease, scheduling, latency ledger, and live correction.
   Root starts shared Core/Engine edits only after DSD integration releases those files.
5. Run real Music Assistant and independent-controller scenarios against the resulting owner.
   Keep software, native, independent-clock, and acoustic evidence boundaries explicit.
6. Reconcile the remaining first-release requirements with their actual implemented entry points and evidence.
   Repair missing behavior before changing its status to complete.
7. Build and install the final named Mac/Linux candidates, then run the remaining release gates.
   Complete notices, source obligations, performance, failure, upgrade, rollback, and signing work within approved authority.

Root owns canonical integration, full checks, independent review, commits, and publication.
Workers own disjoint implementation files and retain failing-baseline and passing-test evidence.
Assign one subagent to the [progress dashboard](../../../dashboard/README.md) at session start.
Doctor Biz requested updates at milestones and hourly during active work. Send the subagent new evidence as it lands.
Do not create another output owner, credential store, transport, requirement catalog, or progress page.

## Approved product decisions

On November 28, Doctor Biz chose a quiet, exact Pause and Resume after a Mac seek. The standard player may start with silence. Preserve explicit Low Latency limits. [Actual player experiment](../../evidence/coreaudio/startup-pause-20261128/owner-silent-prime.json)

The standard same-rate player uses the tested output callback. Three virtual recordings of the standalone mixed-rate converter preserved all 48,000 frames across Pause. Its uninterrupted output differed from AudioQueue on aligned test markers. [Mac callback recordings](../../evidence/coreaudio/startup-pause-20261128/callback-pause.json)

On November 30 the shipped Mac player repeated about 41 ms on a fresh mixed-rate music capture. The standalone converter preserved every recorded frame across Pause. Doctor Biz heard no difference between the two 15-second recordings of uninterrupted music. Use the continuous converter for standard local System playback on supported Mac outputs. Preserve the current paths for exact-format targets and explicit latency ceilings. [Mixed-rate comparison](../../evidence/coreaudio/mixed-rate-listening-20261130/README.md)

The signed Mac preview matched uninterrupted playback across both a settled Pause and a Pause immediately after seeking. The independent 48 kHz stereo capture also stayed silent through EOF after setting volume to zero while paused. Mac outputs that fall back to AudioQueue still need their own Pause qualification. [Packaged player recordings](../../evidence/coreaudio/mixed-rate-local-owner-20261130/verification.json)

Doctor Biz approved these boundaries on November 26, 2026.

- Accept local control only when the kernel confirms the peer's effective user matches the owner's. Close other connections before reading commands, including privileged clients from another user.
- Bind a reviewed Linux USB capture to the same device, port, interface and PCM. Moving the DAC to another port requires a fresh review.
- If shutdown cannot report a failed DSD output close, retain the latest exact close record in the owner's private runtime directory. Preserve its identifiers, frame counts and native error for recovery.
- Give the installer’s own `earph quit` helper five seconds. On timeout, stop and reap only that child. Report the timeout and leave the owner and installation untouched. Qualify the timeout in a disposable installation.

## Diagnostic exports

Doctor Biz approved optional playback-test results on November 27, 2026. Start each export without an attachment. Show the exact report before export and write only the reviewed bytes to the selected local directory.
A [local export test](../../evidence/diagnostics/reviewed-playback-test-linux-20261128.json) matched all 3,998 preview bytes and rejected the previous digest after the attachment changed.

During playback on emulated DAC A, the kernel mapped the owner’s open PCM and the observer’s read-only mixer to the same USB device. Both channels reported −0.50 dB. Unplugging A invalidated its held controls. DAC B retained its levels with zero PCM opens. The ALSA adapter now reads the same two driver values on its open PCM. It returned unknown after unplug and submitted zero audio frames during the read. [Adapter and guest tests](../../evidence/safety/alsa-driver-gain-20261126/verification.json) [Kernel handles, levels and unplug](../../evidence/safety/open-pcm-mixer-20261126/verification.json)

## Gates that implementation cannot manufacture

DSD requires endpoint-specific qualification before physical submission.
PCM device negotiation cannot establish that qualification.
Sendspin readiness requires current admission, clock mapping, source ownership, and honest output timing.
A timestamp queue alone does not meet that contract.
Independent-clock and acoustic results require the named real setup and capture boundary.
Doctor Biz confirmed that no calibrated two-output capture setup is available.
Physical Sendspin sync qualification is blocked until that setup becomes available.
Keep output timing unqualified; this does not waive the first-release timing requirement.
Continue independent software integration and controller qualification.
Signing requires authorized signing material; an unsigned build remains unsigned.
Do not claim any of these gates from source inspection or a software file/null capture.

## Current work

Doctor Biz approved simplifying the native player to Open a file, then Play.
Connect and preparation become controller work; output approval remains explicit.
Keep Play, Pause, Stop, and ordinary volume controls easy to reach.
Keep runtime paths and Engine diagnostics under Advanced.
Prioritize this usable local-player flow before resuming shared Sendspin runtime integration.
Preserve the sealed Sendspin components and private integration work during this change.

Verify the simplified flow against these concrete outcomes:

- Launch attaches the existing owner or starts one owner without selecting output or starting audio.
- Open adds files without playback. Play starts the selected or first file through an already approved output.
- Play waits for actual preparation before one fenced Unmute. Mute and Stop cancel that continuation.
- Pause and Play resume the current file without restarting it. A different local selection replaces that local source.
- After automatic queue advance, default Play resumes the active file instead of the older Engine selection.
- Consume a row selection after its Play completes. Preserve a later selection and any refused selection.
- Volume uses current output facts and caps. Ordinary playback progress cannot invalidate an otherwise unchanged volume gesture.
- Native controls pass Mac checks without clipboard, recording, or accessibility grants.
- Inspect actual visual evidence before claiming the simplified interface is visually verified.
- Quit and background playback retain their current policy until the deferred product decision.

The pure Sendspin timeline is integrated and passes the full repository check.
Its independent review cleared both findings after focused fixes and failing-baseline regressions.
See the [scoped evidence](../../evidence/network/sendspin-player-timeline-20261121.json).
Typed Network admission and bounded player leases are integrated after independent review.
Their paired native policy grants no source or output authority.
See the [transport evidence](../../evidence/network/sendspin-player-transport-20261121.json).
Engine ownership, scheduling, and actual output qualification remain the next Sendspin work.
Typed DSD software ownership is integrated after independent review and focused worker checks.
The combined source passes the full Linux canonical check with the published Stop fix preserved.
See the [retirement evidence](../../evidence/dsd/engine-retirement-linux-20261121.json).
Public DSD submission and Core Audio DSD remain unavailable pending their release gates.
Native output timing adapters pass source review, the full Linux check, and hosted Mac compilation.
See the [timing evidence](../../evidence/local-playback/native-timing-observations-20261121.json).
UPnP's independent SDK passes a native GetMute against interim source `ef87602` and clean scoped retirement.
See the [scoped controller evidence](../../evidence/network/upnp-native-getmute-20261121.json).
The full controller matrix and qualification against the later DSD source remain pending.
Root continues release integration while the dashboard records verified milestones.
Git commits and scoped evidence record completed work; this document defines the continuing execution boundary.

The native Mac build now shares one deployment target across Rust, C, and Swift.
Hosted Linux and Mac checks pass for source `6318d6a`, including strict linking and native controls.
The later DSD source exposed a Linux-only test variant in the Mac test build.
Its conditional build boundary now matches its Linux-only consumer.
See the [build evidence](../../evidence/packaging/macos-deployment-target-20261121.json).

Published checkpoint `700ad16` passes hosted Linux and Mac checks in run `44939701838`.
Those checks precede the simpler player interface and do not qualify its current changes.
The simpler player now passes the full Linux check and six native Mac checks on the same 2,097 source files.
Nineteen real-owner playback cases pass, including cancellation, automatic advance, Stop, and guarded volume.
Independent review cleared the controller, native selection, refresh classification, and guarded-volume changes.
See the [simpler-player evidence](../../evidence/local-playback/simple-player-20261121.json).

One earlier full run failed an existing renderer callback-expiry test at its local IPC deadline.
The unchanged isolated test and the later unchanged full run pass.
The cause remains unestablished. No product or test deadline changed.

Core accepts Stop after playback progress only for its exact owner and active session with a supplied revision.
Guarded volume preserves its original output, source, consent, policy, mute, and exact-silence observations.
An older gesture cannot clear a later repeated Silence.
The native row intent preserves later selections and follows the actual active entry after Play completes.

Orbit returned online. The simpler player is installed at `~/Applications/Earph.app` with all 27 files verified.
The prior bundle, prior window, and checkpoint backups remain retained.
Doctor Biz confirmed audible local playback after raising the app volume.
Keep his current playback, queue, volume, and output untouched during later interface updates.
See the [delivery and user confirmation](../../evidence/packaging/macos-player-delivery-20261122.json).
AppKit bitmap and layer captures omit composited SwiftUI content. They do not qualify the visual result.
These checks do not complete the first release or its physical output gates.

Hosted Linux and Mac software checks pass for `fcfc892` in run `44963876067`.
Two unsigned candidates now pass package integrity checks with their exact retained products.
The Linux package passes an actual owner and CLI lifecycle without selecting output.
The Mac package passes native plist validation and the scoped installation checks recorded above.
These products retain working-snapshot provenance; they are not named `fcfc892` builds.
See the [candidate evidence](../../evidence/packaging/simple-player-candidates-20261122.json).

The independent native UPnP SDK now passes rendering reads against frozen clean `fcfc892` source.
SetMute and SetVolume correctly refuse without an active renderer source.
The SDK, owner, and discovery tasks join, and the isolated bridge retains no peers.
See the [current rendering evidence](../../evidence/network/upnp-current-rendering-20261121.json).

The muted active-source scenario now passes all nine native actions with HTTP 200.
Actual source, output, and graph readiness precede Mute true and volume zero.
Native Stop retires the source. Submitted frames and captured bytes stay zero.
All native tasks join, grants are revoked, containers stop, and the bridge retains no peers.
The earlier harness failure remains retained; its correction polls only original device-read receipts.
The broader controller matrix remains open.
See the [muted-source evidence](../../evidence/network/upnp-muted-source-20261122.json).

The independent native controller also passes muted Pause settlement and same-source Resume admission.
Twelve actions include the declared Seek and Next refusals.
Resume remains Buffering while muted; resumed audio progress remains unqualified.
All tasks join, containers stop, and the bridge retains no peers.
See the [muted transport evidence](../../evidence/network/upnp-muted-transport-20261122.json).

The footer now separates playback preparation from ordinary background reads.
Its four-file snapshot passes six native Mac checks and the full Linux canonical check.
Independent delivery review caught an owner-launch fallback during normal GUI startup.
Explicit attach-only startup now passes the actual failing-baseline regression, six native checks, and independent source review.
The replacement package passed delivery review and installed with explicit attach-only startup.
Fresh reads verify the new GUI, all 27 files, the original Engine, and all 12 queue entries.
The installer preserved the observed Idle/muted state and sent no playback or volume mutation.
Its wrapper used the wrong receipt path after successful activation; read-only recovery verified the actual result without replay.
See the [attach-only delivery evidence](../../evidence/packaging/macos-attach-only-delivery-20261122.json).
See the [native status and startup evidence](../../evidence/local-playback/native-status-20261122.json).

Doctor Biz's next Play attempt exposed an existing AudioQueue startup clock failure in the unchanged Engine.
The native call succeeded but returned a discontinuous negative sample before any accepted clock origin.
The narrow correction keeps that reading unknown under the existing five-second deadline.
It preserves faults after an established origin and does not retire payload from the invalid reading.
The actual regression fails before the correction; all 56 CoreAudio unit tests pass afterward.
Independent review and the full Linux canonical check pass for this correction.
The same 2,107 source files remained unchanged throughout that check.
The replacement Mac Engine passes its build, 32 pure clock tests, strict CoreAudio Clippy, and control-only owner integration.
The replacement remains uninstalled. Real playback recovery remains unverified.

Hosted checks for `2d37afe` pass on Mac but fail one Linux Pause-to-Play scenario.
Core accepts Pause before the worker acknowledges it. The controller previously enabled Resume during that interval.
The controller now derives its waiting state from the exact accepted Pause receipt and current owner and session.
Ordinary controls wait for acknowledgement. Stop and Mute retain their safety paths.
Four model tests pass through real Core receipts and the reply decoder.
All 19 real-owner playback cases pass, including the previously failing Pause-to-Play scenario.
Independent review clears the exact-owner predicate, receipt polling, and Stop and Mute safety paths.
Combined canonical checks and native delivery remain pending for this change.

## Running clock retreat on headphones

Doctor Biz reported that playback through his headphones failed.
The native queue clock read one to two frames behind its last accepted reading during ordinary playback.
The strict validator treated that reading as a backward clock and faulted the output.
Two retained failures show the same shape after substantial playback.
The cause being the headphone route or the 44.1 kHz to 48 kHz conversion remains unproved.

The correction keeps the strict validator.
For ordinary running progress reads only, a retreat of at most one whole coordinate stays unknown.
It retires no payload, releases no enqueue credit, and keeps the existing five-second deadline.
Pause, drain, cancellation, a finished source, discontinuities, and larger retreats stay strict.
This is Earph policy, not an Apple guarantee.

Both regression tests fail on the Mac before the correction for the intended assertions.
All 62 CoreAudio unit tests, every CoreAudio test target, and strict Clippy pass on the Mac afterward.
Independent review found no defect.
The macOS wiring that selects the progress purpose has no direct test; the pure decision does.
A retreat after the source finishes still faults, as the policy states.
The corrected Engine is installed on Orbit, paused and muted, with the queue and volume preserved.
Doctor Biz played a track through his headphones with `earph` on Orbit on November 22, 2026, and reported that it worked.
That report names no duration and no build, and no state was retained from that run.
An earlier speaker run on the same day showed no validated queue clock reading after 11 seconds of playback.
Whether that clock settles later remains unexamined.
See the [running-retreat evidence](../../evidence/local-playback/coreaudio-running-retreat-20261122.json).

## Product decision: Quit stops playback

Doctor Biz decided the quit and background-playback policy on November 21, 2026.
Quit stops playback and shuts down the Engine. Earph offers no background-playback service.
See [the quit decision](../../adr/0007-quit-stops-playback.md).
Both desktop apps now send Quit when the user quits or closes the only window.
Quit reads current State on the safety lane, then sends the fenced owner shutdown.
It retries a stale shutdown twice and closes within five seconds if the Engine never confirms.
Five regressions fail against the earlier close-only behavior and pass afterward.
They cover a changed revision, real playback, an owned child, an unconfirmed shutdown, and the native action.
A sixth regression covers the deadline while the Engine holds its reply.
The Mac owner integration test now quits through the Swift store and checks that the Engine process exits.
Independent review found no path that holds the application open.
Its four findings about closing without a shutdown are corrected.
The full Linux canonical check and the native Mac check pass on the same unchanged source.
An Engine that refuses or never answers can outlive the application; the application never kills a process.
A Quit during Engine launch still leaves that idle Engine running.
The separate confirmed **Stop Engine and Quit…** control remains.
The corrected application is not installed on Orbit.

## Command-line player

Doctor Biz chose a command-line player as the main way to exercise playback on November 22, 2026.
Both headphone faults were Engine faults, and each desktop delivery cost a full package and install.
The desktop application stays at its current state until the Engine work needs it again.

`earph` plays local files through the same Engine and reports the result by exit status.
It starts an Engine in its own process when none runs at its runtime directory.
Its default runtime is separate from the desktop application's runtime.
Naming an output on the command line approves that output. The volume changes only on request.
See [the player guide](../../../crates/earph-engine/PLAYER-CLI.md).

Thirteen process tests run the real binary against a private ALSA capture device.
They cover finished, refused, failed, stopped, interrupted, attached, replaced, and repositioned playback.
Independent review found two cases where `play` stopped playback that it did not start; both are corrected.
The Mac build passes strict Clippy, and `earph devices` lists outputs through Core Audio.
Doctor Biz heard a 44.1 kHz FLAC through the Orbit speakers at 0 dB on November 22, 2026.
The first runs seemed silent because the track opens near -38 dB and the Engine starts at -40 dB.
`play` therefore prints a hint at -30 dB or lower, and `earph seek` skips a quiet opening.
With no named output, `play` uses the only listed output and refuses to pick between several.
Package candidates bundle `earph`; no Mac package with it has been built or installed.
`earph seek` and the device-rate display remain unverified on a Mac output.
Use `earph` for Engine regression checks.

## Requirement reconciliation

This section records step 6 of the integration order, done on November 23, 2026 against source `93133c7`.
It compares each first-release requirement in [requirements.json](../../requirements.json) with code, tests, and recorded evidence.
The reconciliation read source and evidence; it ran no cargo build and no test suite.
A source reading supports an implementation label. It supports no verification label.

### Label rules

`implemented` means every clause of the requirement has code, tests, and at least one recorded run.
`in_progress` means code exists, and one or more clauses have no code or no reachable entry point.
`partial` means recorded evidence covers part of the acceptance scenario.
`pass` requires the complete acceptance scenario on its named environments.
No requirement moved to `pass`.
A requirement with software evidence and a physical gate stays `partial`; the table names its gate.
The catalog value `blocked` stays unused, because every gated requirement also has recorded software evidence.

### Counts at the initial catalog review

At that review, only `ARCH-06` had a complete record. The [live progress page](https://artifacts.folk-fujita.ts.net/a/earph-progress/view) reports current results.

| Implementation status | Before | After |
|---|---|---|
| `implemented` | 4 | 25 |
| `in_progress` | 29 | 33 |
| `not_started` | 26 | 1 |

| Verification status | Before | After |
|---|---|---|
| `pass` | 1 | 1 |
| `partial` | 32 | 56 |
| `not_run` | 26 | 2 |

Thirty-six requirements changed a label. Twenty-five of them carried `not_started` while tested code and evidence already existed.
`REL-04` stays `not_started`. `SRC-05` is `in_progress` with `not_run`, because no record covers queue authority.

### Open requirements

Gap kinds: (a) software work we can do now; (b) needs a physical setup or Doctor Biz; (c) needs signing material or another approval.
A row with two letters has both gaps. The first letter is the gap that blocks next.

| ID | Status | Gap | Kind |
|---|---|---|---|
| `ARCH-01` | implemented / partial | No check proves that transport libraries stay off the playback worker. | a |
| `ARCH-02` | in_progress / partial | No run compares the same commands across GUI, CLI, Rust, Swift, and Kotlin (AC-02). The foreign bindings lack cancellation. | a |
| `ARCH-03` | in_progress / partial | The owner lock covers one runtime directory, not one output. `earph` and the desktop app use separate directories. | a |
| `ARCH-04` | implemented / partial | PCM comparison on a real route and a DSD hardware route remain open. | b |
| `ARCH-05` | in_progress / partial | The playback worker allocates and locks. Only prepared processing is measured as allocation-free. | a |
| `ARCH-07` | in_progress / partial | Every schema has one version. No migration path and no older-version fixture exist. | a |
| `PLAY-01` | implemented / partial | No AC-08 record with source hashes exists. A bad later entry now fails the session at its turn, after the earlier tracks play; the queue stops and does not skip. | a |
| `PLAY-02` | implemented / partial | The [transport timeline](../../evidence/local-playback/ac09-linux-20261124/transport-timeline.json) verifies pause, resume, seek and position accounting. Run `earph seek` during playback on a named Mac output. | b |
| `PLAY-03` | implemented / partial | Gapless is exact at the ALSA capture boundary only. Core Audio and hardware joins are unqualified. | b |
| `PLAY-04` | implemented / pass | Linux captures retained EQ and FIR state across compatible tracks. The packaged owner drained the FIR tail, muted, and identified the next incompatible track. Physical DAC joins remain open under PLAY-03. [Boundary captures](../../evidence/local-playback/track-boundaries-20261128/verification.json) | a, b |
| `PLAY-05` | in_progress / partial | Sendspin takeover has owner tests since build 3 and no recorded run. No HTTP or renderer handover with Sendspin runs through a real owner. No AC-12 handoff record exists. | a |
| `PLAY-06` | implemented / partial | No test kills the owner during playback. AC-14 needs two physical outputs. | a, b |
| `PLAY-07` | in_progress / partial | Public DSD submission is refused in code until an endpoint is qualified. Core Audio has no DSD output. | b, a |
| `SRC-01` | in_progress / partial | `earph-engine owner --renderer-listen` starts the renderer; `earph` has no renderer command. SSDP is Linux-only. The AC-15 controller matrix is incomplete. | a |
| `SRC-02` | in_progress / partial | The player offers 48 kHz 16-bit PCM only. It has no discovery, no FLAC, and no server volume or mute. | a |
| `SRC-03` | in_progress / partial | The player measures drift since November 23, 2026. Correction by whole frames is off by default and tested against simulated clocks only. Qualification needs two independent output clocks and a capture setup. No resampler ratio control exists. | a, b |
| `SRC-04` | in_progress / partial | State has no field for original source metadata. The Sendspin observation carries no format. | a |
| `SRC-05` | in_progress / not_run | The owner and the `earph` command send transport commands upstream behind the `controller` start option, which is off until a real server has run it; the desktop and Mac applications send none. No record covers queue authority (AC-19). | a |
| `SRC-06` | in_progress / partial | No fuzz corpus and no single AC-20 run exist. A refused Sendspin authentication over HTTP retries without end. | a |
| `OUT-01` | in_progress / partial | ALSA discovery reports no native formats and no stable identity. AC-21 needs the named machines and DACs. | a, b |
| `OUT-02` | in_progress / partial | The system route has run on the host, but never beside another application on a PipeWire desktop. | b |
| `OUT-03` | implemented / partial | Earph stores advertised, opened, exercised and reviewed measurements separately. A changed environment or USB port invalidates the relevant record. A named DAC and an independent digital recording remain open. [Environment changes](../../evidence/output/profile-reload-20261126/invalidation-tests.json) · [Capture review](../../evidence/output/reviewed-digital-capture-20261126.json) · [USB port changes](../../evidence/output/usb-port-bound-capture-20261126/verification.json) | b |
| `OUT-04` | implemented / partial | AC-17 needs independent clocks. Core Audio reports no backend delay. | b |
| `OUT-05` | in_progress / partial | The macOS window shows corrective action after a format refusal. Linux covers contention, unavailable outputs and recovery. [A live USB switch](../../evidence/output/live-usb-choice-20261128/verification.json) preserved the playing track and approved the new output in one choice. The two emulated DAC captures had a 5 ms discontinuity. AC-14 still needs two physical outputs for the full safety sequence. [Native window and Linux records](../../evidence/desktop/macos-output-recovery-window-20261126.json) | b |
| `OUT-06` | implemented / pass | The packaged owner preserved all 65,536 stereo frames in Strict mode. Compatible and Expert explained an unsupported request, then rendered the authored 24-bit target exactly. AC-04 and AC-21 still need physical routes. [All three policies](../../evidence/output/listener-format-policy-20261128/verification.json) | |
| `DSP-01` | implemented / partial | No AC-24 record binds graph fixtures to a compiled plan. | a |
| `DSP-02` | implemented / partial | No AC-25, AC-26, or AC-27 record exists for current source. The component numbers bind a November 18 commit. | a |
| `DSP-03` | implemented / partial | Same as `DSP-02`: current-source acceptance records are missing. | a |
| `DSP-04` | implemented / partial | No AC-28 record exists. Fractional alignment is absent by design. | a |
| `DSP-05` | implemented / partial | No owner-level run commits two revisions at once (AC-29). | a |
| `DSP-06` | implemented / partial | No AC-30 round-trip record exists for current source. | a |
| `DSP-07` | implemented / partial | No AC-31 record exists. A measurement impulse response is identified by its manifest only. | a |
| `DSP-08` | in_progress / partial | The named latency modes change nothing. The two-hour endurance run needs reference hardware. | a, b |
| `SAFE-01` | implemented / partial | The GUI and CLI preserve mute during concurrent changes. [UPnP respects the local cap](../../evidence/safety/ac33-linux-20261126/upnp-maximum-volume.json). Two physical outputs remain for reconnect and level checks. | b |
| `SAFE-02` | in_progress / partial | Saturation changes no fidelity status. No owner test injects a non-finite sample. | a |
| `SAFE-03` | in_progress / partial | Hardware volume is refused as unsupported. Its test needs a device with hardware volume. | a, b |
| `SAFE-04` | in_progress / partial | Mute closes the output; no DSD-aware transition is verified. That needs a qualified DSD endpoint. | b |
| `SAFE-05` | in_progress / partial | The server checks no peer credential. No test connects as another user. | a |
| `SAFE-06` | in_progress / partial | No fuzz target exists in the repository. | a |
| `PROF-01` | implemented / partial | Profile application covers software mode only on current output. AC-35 needs several DACs. | b |
| `PROF-02` | implemented / partial | Core Audio and direct USB ALSA support exact association. Verify headphone and speaker profile selection on the named physical DACs. [USB selection](../../evidence/profiles/alsa-usb-association-20261126/verification.json) · [Five-profile gain and correction round trip](../../evidence/profiles/ac35-linux-20261126/profile-roundtrip.json) | b |
| `PROF-03` | implemented / partial | A foreign-client package import and a Mac package run are unqualified. | a |
| `CTL-01` | implemented / partial | No AC-36 record exists. Events are pull-only with a cursor and a gap flag. | a |
| `CTL-02` | implemented / partial | No AC-36 record exists. The dedupe window does not survive a restart. | a |
| `CTL-03` | in_progress / partial | Neither GUI controls a network source. The Mac GUI shows the signal path as raw JSON. No composited visual check exists. | a, b |
| `CTL-04` | implemented / partial | No evidence record covers the `earph` player commands. | a |
| `CTL-05` | in_progress / partial | The bindings have no version call and no cancellation. | a |
| `CTL-06` | implemented / partial | No test shows playback continuing beside a slow client. | a |
| `OBS-01` | implemented / partial | No AC-38 comparison against backend instrumentation exists. | a |
| `OBS-02` | in_progress / partial | Node versions are always null. No conversion reason is reported. | a |
| `OBS-03` | in_progress / partial | Underruns, deadline misses, CPU load, and queue depth always report `unsupported`. | a |
| `OBS-04` | in_progress / partial | The bundle attaches no environment, fixture, or test outcome. | a |
| `COR-01` | implemented / partial | The target is free text. No AC-30 record exists for current source. | a |
| `REL-01` | in_progress / partial | The SBOM and license elections are recorded. An unsigned Mac package has a [native archive inventory](../../evidence/packaging/macos-static-objects-20261126/verification.json). Final package attribution and legal review remain open. | a, c |
| `REL-02` | in_progress / partial | Three candidates stay `unselected` with no recorded decision. No protocol version lock file exists. | a |
| `REL-03` | in_progress / partial | No install, upgrade, rollback, or uninstall tool exists. Every candidate is unsigned. | a, c |
| `REL-04` | not_started / not_run | No tool requires passing evidence for each requirement. No stress suite and no hardware matrix exist. | a, b |
| `REL-05` | implemented / partial | No run blocks the network and inspects outbound connections (AC-34). | a |

### Gates that software cannot close

- Independent clocks and a calibrated capture: `SRC-03`, `OUT-04`.
- A qualified DSD endpoint on each launch system: `PLAY-07`, `SAFE-04`, `ARCH-04`.
- Named DACs and two physical outputs: `OUT-01`, `OUT-05`, `PLAY-03`, `PLAY-06`, `SAFE-01`, `SAFE-03`, `PROF-01`, `PROF-02`.
- A PipeWire desktop with another application playing: `OUT-02`.
- Reference hardware for endurance and the published matrix: `DSP-08`, `REL-04`.
- The Mac and a viewer for composited appearance and Mac seek: `CTL-03`, `PLAY-02`.
- Signing material: `REL-03`.
- A legal review of one upstream notice and of Apple SDK distribution: `REL-01`.

### Ranked build list

The rank follows the definition of done: receive both network protocols, install, show reproducible evidence, inspect the pipeline, use every control surface, survive failures.
Sizes are source lines plus test lines.

| Rank | Build | Requirements | Likely files | Size |
|---|---|---|---|---|
| 1 | Start the UPnP renderer from the owner with an explicit option, and add macOS multicast. Default ingress stays off until Doctor Biz approves it. | `SRC-01` | `crates/earph-engine/src/main.rs`, `src/lib.rs`, `src/renderer.rs`, `src/bin/earph/main.rs`, `crates/earph-network/src/upnp/ssdp.rs`, `crates/earph-engine/tests/renderer_owner.rs` | 400 + 500 |
| 2 | Finish the Sendspin player: server volume and mute, FLAC, and discovery. | `SRC-02` | `crates/earph-sendspin/src/player.rs`, `src/message.rs`, `crates/earph-network/src/sendspin/player.rs`, `crates/earph-engine/src/worker/sendspin.rs`, `src/bin/earph/sendspin.rs` | 900 + 1000 |
| 3 | Hand playback into and out of Sendspin, and reject old chunks after a handoff. | `PLAY-05` | `crates/earph-core/src/session_sendspin.rs`, `src/session.rs`, `crates/earph-engine/src/host.rs`, `crates/earph-engine/tests/sendspin_owner.rs` | 300 + 450 |
| 4 | Send next, seek, play, and pause upstream, and keep the local queue apart. | `SRC-05` | `crates/earph-network/src/sendspin/worker.rs`, `crates/earph-core/src/sendspin_control.rs`, `crates/earph-engine/src/sendspin_runtime.rs`, `src/bin/earph/main.rs` | 450 + 500 |
| 5 | Build the release evidence gate: require a passing record for each requirement, and write the software acceptance records. | `REL-04`, the `DSP`, `CTL`, and `PLAY` rows that lack a record | `crates/earph-harness/src/evidence.rs`, `src/catalog.rs`, `src/main.rs`, `docs/evidence/` | 600 + 500 |
| 6 | Add install, upgrade, rollback, and uninstall tools, and one control reference. | `REL-03` | `scripts/`, `crates/earph-harness/src/package.rs`, `docs/native-packaging.md` | 450 + 350 |
| 7 | Reconfigure the output, muted, between tracks that differ in rate or format. | `PLAY-04` | `crates/earph-engine/src/worker.rs`, `crates/earph-core/src/session.rs`, `crates/earph-engine/tests/worker_playback.rs` | 400 + 450 |
| 8 | Count underruns, deadline misses, queue depth, and CPU load. | `OBS-03` | `crates/earph-core/src/session_diagnostics.rs`, `src/diagnostics.rs`, `crates/earph-engine/src/worker.rs`, `crates/earph-alsa/src/output.rs` | 350 + 350 |
| 9 | Add network source controls to both GUIs, and a typed Mac signal path. | `CTL-03` | `crates/earph-desktop/src/gui/queue.rs`, `src/gui/app.rs`, `macos/Sources/Earph/` | 700 + 600 |
| 10 | Add fuzz targets for every untrusted parser, and stop the endless Sendspin retry. | `SAFE-06`, `SRC-06` | new `fuzz/`, `crates/earph-media/src/correction_text.rs`, `src/dsd.rs`, `crates/earph-network/src/upnp/`, `crates/earph-engine/src/sendspin_runtime.rs` | 500 + 150 |
| 11 | Correct Sendspin drift with the resampler's ratio control. Frame steps landed first, off by default; see U11 of the best-effort plan. | `SRC-03` | `crates/earph-engine/src/sendspin_schedule.rs`, `src/worker/sendspin.rs`, `crates/earph-dsp/src/resample.rs` | 500 + 600 |
| 12 | Report original, received, and output formats apart for every network source. | `SRC-04` | `crates/earph-core/src/sendspin_source.rs`, `src/network_source.rs`, `src/diagnostics.rs` | 200 + 250 |
| 13 | Emit an SBOM and record the dual-license elections. | `REL-01`, `REL-02` | `crates/earph-harness/src/inventory.rs`, `docs/dependency-lock.json`, `docs/adr/` | 250 + 150 |
| 14 | Store capability evidence by device and environment, and invalidate it on change. | `OUT-03`, `OUT-01`, `PROF-02` | `crates/earph-core/src/devices.rs`, `crates/earph-engine/src/devices/`, `crates/earph-alsa/src/native.rs` | 600 + 600 |
| 15 | Complete the diagnostics: node versions, conversion reasons, environment, and a fidelity status that follows saturation. | `OBS-02`, `OBS-04`, `SAFE-02` | `crates/earph-core/src/diagnostics.rs`, `src/diagnostics_artifacts.rs`, `crates/earph-engine/src/render.rs` | 400 + 450 |
| 16 | Add a binding version call and cancellation, and one cross-surface equivalence run. | `CTL-05`, `ARCH-02` | `crates/earph-ffi/src/lib.rs`, `crates/earph-ffi/tests/foreign/`, `scripts/check-ffi` | 250 + 400 |
| 17 | Bind the latency modes to declared limits. | `DSP-08` | `crates/earph-core/src/profiles.rs`, `crates/earph-engine/src/profiles.rs` | 150 + 200 |
| 18 | Close the small safety and ownership gaps: peer credentials, one owner per output, the manual policy, recovery choices, and worker allocation. | `SAFE-05`, `ARCH-03`, `OUT-06`, `OUT-05`, `ARCH-05`, `ARCH-07` | `crates/earph-engine/src/ipc.rs`, `src/runtime.rs`, `src/worker.rs`, `crates/earph-core/src/safety.rs` | 900 + 1200 |
| 19 | Implement hardware volume and Core Audio DoP output. Their verification waits on hardware. | `SAFE-03`, `PLAY-07` | `crates/earph-alsa/src/`, `crates/earph-coreaudio/src/`, `crates/earph-core/src/control.rs` | 850 + 800 |

### Catalog notes

The newest Sendspin work has no evidence record. Its runs live in prose in [the runtime notes](../../sendspin-runtime.md), which the catalog now cites.
The same holds for the `earph` player process tests and the Quit regressions.
Most evidence records name no requirement, so each link in the catalog is an editorial reading of a record's scope.
The acceptance scenario statuses were left as they were. Several say `not_run` while a record names them as partial.
The catalog's top-level `status` text and SPEC Appendix B still describe an earlier state.

## Release evidence gate

This section records build-list item 5, done on November 23, 2026.
[The evidence index](../../evidence/index.json) links every requirement and scenario to its records.
Each link names one repository-relative path and a scope: `complete` or `scoped`.
The index also names the gate kinds that block each open requirement: `software_record`, `physical_setup`, `signing`, or `legal`.
The gate kinds come from the gap table above. A scenario inherits the gates of its open requirements.

Run the gate from the repository root:

```sh
cargo run --locked -p earph-harness -- release-gate --catalog docs/requirements.json --index docs/evidence/index.json
```

The command prints a JSON report on standard output and a short summary on standard error.
It exits 0 for a ready release, 1 for an unready release, and 2 for an inconsistent catalog or index.
`scripts/check` runs `evidence-index-check`, which applies the same consistency rules without the verdict.

Read the catalog counts as coverage claimed by the indexed records.
The verified counts include only IDs with at least one complete record whose execution fields and artifact checks pass.
The release requires verified coverage for every in-scope ID. The JSON `evidence_validation` map names the first problem for each unverified complete record.
An older record can remain available alongside another record that verifies the same ID.

Use [the evidence template](../../evidence-template.json) to record a run.
Identify the exact source commit, binary digest, lockfile digest, environment, fixture, graph, command and harness version.
Describe the expected and observed results. Record the start and finish in UTC or explicitly labeled Unix nanoseconds.
For physical output, record `environment.physical_output`, the measurement boundary and the procedure.
Resolve artifact paths relative to the declaring record. Keep them within the repository.
The gate reads each listed artifact and checks its SHA-256 and any declared byte count.
It also checks `linked_evidence` paths and hashes and verifies `Cargo.lock` at the recorded Git revision.
If an execution detail is unavailable, retain the original record and identify what still needs verification.

### Rules

A link counts as a pass only if the index declares `complete` scope and the record agrees.
The record must be JSON, carry `"status": "pass"`, and name the requirement or scenario itself.
A `requirement_status` or `acceptance_status` other than `pass` in the record blocks the pass.
A test source or a document is a reference. It never moves a status off `not_run`.
A status is `pass` with a passing link, `partial` with any other JSON record, and `not_run` otherwise.
The catalog status must equal that derived status. `fail` and `blocked` remain valid for an entry without a pass.
The catalog `evidence` list and the index must name the same files for every entry.
The catalog may spell a path as `evidence/…`, `docs/…`, `crates/…`, or a bare name under `docs/`.

### Maintenance

If you add a path to an `evidence` list in the catalog, add the same link to the index with `scoped` scope.
If the check reports a status difference, change the catalog status to the derived status.
Declare `complete` scope only for a record that names the entry and says `pass` for the whole scenario.
If a requirement passes, remove its entry from `gates`.

### State after this build

`REL-04` is now `in_progress` and `partial`. No stress suite and no hardware matrix exist.
Six scenarios moved from `not_run` to `partial`, because a record names them: AC-03, AC-08, AC-13, AC-14, AC-33, and AC-37.
AC-21 moved from `partial` to `not_run`, because its only link is a document.
See [the gate record](../../evidence/release/gate-linux-20261123.json) for the first run.

### Installer recovery decision, November 24

Doctor Biz approved stopping recovery when package files have changed or ownership records disagree.
Report the affected paths before changing the installation or asking a running owner to quit.
Exercise recovery on disposable package directories. The installed-prefix hold remains in effect.
