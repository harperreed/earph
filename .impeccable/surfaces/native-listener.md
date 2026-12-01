---
version: 1
slug: "native-listener"
primary_target: "macos/Sources/EarphNative/ListenerView.swift"
related_targets:
  - "macos/Sources/EarphNative/ListenerSignal.swift"
  - "macos/Sources/EarphNative/EarphNativeApp.swift"
---

# Native Mac listener

## Direction contract

Doctor Biz selected the Earph Native redesign handoff. Its five artboards cover local playback, streaming, compact playback, Join states and Join decisions.

**Purpose.** Listen to a local album or a Music Assistant stream. Doctor Biz chose artwork and track information beside the local playlist.

**Appearance.** Use macOS system type, native controls and semantic surfaces in both appearances. The recording supplies the color. A disc symbol stands in for a missing sleeve.

**First window.** Group sources, outputs and profiles in the sidebar. Place the local playlist in the center. Show the current sleeve, title and signal path in the right inspector, including at the default 900 × 580 size. Keep the transport, current track, clock and gain together across the top.

**Compact windows.** Move Output and Signal into the top row. Place a smaller sleeve beside the title and two-line playlist rows below the transport. Put Join or Leave at the foot of the window. Music Assistant gets the full listening area and its own clock.

**Music Assistant artwork.** Let the current cover color the listening pane through a heavy blur. Keep controls on system surfaces around the listening pane. Keep the server clock and cover together as the pane resizes. Under Reduce Transparency, draw the blurred cover on an opaque backing. Use the plain system background for missing art and Increase Contrast.

**Inspection.** Follow the signal from input through processing to the chosen output. Show session details beside a server stream. Use readings tied to the current session. Equal input and output rates alone cannot establish what happened upstream.

**Interaction.** Preserve native list selection, keyboard commands, drag and drop, and the scrubber’s live preview. Window resizing changes the arrangement immediately.
