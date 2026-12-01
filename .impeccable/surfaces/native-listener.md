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

Seed: none (pinned). Doctor Biz specified the native controls and the artwork-led layout.

**Purpose.** Listen to a local album or a Music Assistant stream. Doctor Biz chose artwork and track information beside the local playlist.

**Appearance.** Use macOS system type, native controls and semantic surfaces in both appearances. The recording supplies the color. A disc symbol stands in for a missing sleeve.

**First window.** Put the cover above the track title on the left. Keep playback position and transport together beneath them. Show the selectable playlist on the right, with a count and explicit editing actions.

**Compact windows.** Place a smaller sleeve beside the title and the list below the transport. Music Assistant gets the full listening area and its own clock.

**Music Assistant artwork.** Let the current cover color the listening pane through a heavy blur. Keep the footer on its own system surface. Fit the artwork around the transport so the volume thumb has clearance above the footer. Under Reduce Transparency, draw the blurred cover on an opaque backing. Use the plain system background for missing art and Increase Contrast.

**Inspection.** Follow the signal from input through processing to the chosen output. Reserve the detailed report for listeners who open it.

**Interaction.** Preserve native list selection, keyboard commands, drag and drop, and the scrubber’s live preview. Window resizing changes the arrangement immediately.
