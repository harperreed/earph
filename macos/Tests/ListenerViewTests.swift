// ABOUTME: Renders the listener with recorded receiver states in a test-owned window.
// ABOUTME: Checks visible music and controls, then saves only the contents of that window.
import AppKit
import SwiftUI

private enum ListenerViewCheck: Error { case usage, missingPixels, closeTimeout, missingLabel(String), wrongBackground(String) }

private struct AccessibleListener: View {
    let actions: NativeActions

    var body: some View {
        ListenerPanel(actions: actions).environment(\.accessibilityEnabled, true)
    }
}

@main
struct ListenerViewTests {
    @MainActor private static func checkCaptureBackground() throws {
        let frame = NSRect(x: 0, y: 0, width: 32, height: 32)
        let window = NSWindow(contentRect: frame, styleMask: [.titled], backing: .buffered, defer: false)
        let panel = NSPanel(contentRect: frame, styleMask: [.borderless], backing: .buffered, defer: false)
        for (surface, background) in [(window, NSColor.systemRed), (panel, .clear)] {
            let view = NSView(frame: frame)
            surface.contentView = view
            surface.isOpaque = background != .clear
            surface.backgroundColor = background
            for appearance in [NSAppearance.Name.aqua, .darkAqua] {
                surface.appearance = NSAppearance(named: appearance)
                let image = NSBitmapImageRep(cgImage: try ownedWindowPixels(in: view))
                var expected: NSColor?
                view.effectiveAppearance.performAsCurrentDrawingAppearance {
                    expected = (background == .clear ? NSColor.windowBackgroundColor : background).usingColorSpace(.sRGB)
                }
                let sample = image.colorAt(x: 16, y: 16)?.usingColorSpace(.sRGB)
                guard let expected, let actual = sample,
                      abs(actual.redComponent - expected.redComponent) < 0.03,
                      abs(actual.greenComponent - expected.greenComponent) < 0.03,
                      abs(actual.blueComponent - expected.blueComponent) < 0.03 else {
                    throw ListenerViewCheck.wrongBackground("\(appearance.rawValue), \(background): expected \(String(describing: expected)), saw \(String(describing: sample))")
                }
            }
        }
    }

    @MainActor private static func checkSignalPopover(
        _ window: NSWindow, capture: (NSView, String) throws -> Void
    ) throws {
        let signal = "listener-signal"
        for (width, height) in [(380, 700), (480, 840), (640, 1000), (640, 700)] {
            window.setContentSize(NSSize(width: width, height: height))
            RunLoop.current.run(until: Date().addingTimeInterval(0.2))
            let format = try ownedControlRect(signal, in: window)
            let play = try ownedControlRect("listener-play", in: window)
            let output = try ownedControlRect("listener-output", in: window)
            let join = try ownedControlRect("listener-music-assistant", in: window)
            guard join.minY > format.maxY, format.minY > play.maxY, play.minY > output.maxY,
                  play.width >= 55, play.height >= 55, abs(play.midX - CGFloat(width) / 2) <= 2 else {
                throw ListenerViewCheck.missingLabel("Portrait controls at \(width): \(join) \(format) \(play) \(output)")
            }
        }
        window.setContentSize(NSSize(width: 480, height: 840))
        RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        try checkInspector(window, streaming: false, capture: capture)
    }

    @MainActor private static func checkInspector(
        _ window: NSWindow, streaming: Bool, capture: (NSView, String) throws -> Void
    ) throws {
        let signal = "listener-signal"
        let expected = streaming ? ["Signal", "Source", "Stream", "This Mac", "Output"] : ["Session", "Sendspin", "Ready", "Signal"]
        let height: CGFloat = streaming ? 562 : 264
        // The popover exposes the native scroll area without SwiftUI's accessibility identifier.
        func scrollArea(in view: NSView) -> NSScrollView? {
            if view.isHiddenOrHasHiddenAncestor { return nil }
            if let scroll = view as? NSScrollView { return scroll }
            for child in view.subviews {
                if let scroll = scrollArea(in: child) { return scroll }
            }
            return nil
        }
        let existing = Set(NSApp.windows.filter(\.isVisible).map(ObjectIdentifier.init))
        try clickOwnedControl(signal, in: window)
        var inspector: NSWindow?
        let deadline = Date().addingTimeInterval(5)
        repeat {
            RunLoop.current.run(until: Date().addingTimeInterval(0.05))
            for panel in NSApp.windows where panel.isVisible && !existing.contains(ObjectIdentifier(panel)) {
                guard let view = panel.contentView else { continue }
                let text = try recognizedText(in: view).map(\.string).joined(separator: " ")
                if expected.allSatisfy(text.contains) {
                    guard let bounds = scrollArea(in: view)?.accessibilityFrame() else {
                        throw ListenerViewCheck.missingLabel("Signal scroll area")
                    }
                    guard abs(bounds.width - 432) < 1, abs(bounds.height - height) < 1 else {
                        throw ListenerViewCheck.missingLabel("Expected 432 by \(height) points of inspector content: \(bounds)")
                    }
                    try capture(view, streaming ? "receiver-signal-live" : "receiver-signal-480")
                    inspector = panel
                    break
                }
            }
        } while inspector == nil && Date() < deadline
        guard let inspector else { throw ListenerViewCheck.missingLabel("Signal inspector with \(expected)") }
        try clickOwnedControl(signal, in: window)
        let closeDeadline = Date().addingTimeInterval(3)
        while inspector.isVisible && Date() < closeDeadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.05))
        }
        // Let the click finish presenting any replacement popover before checking all inspector windows.
        RunLoop.current.run(until: Date().addingTimeInterval(0.25))
        let anotherInspector = NSApp.windows.contains { panel in
            panel.isVisible && !existing.contains(ObjectIdentifier(panel)) &&
                panel.contentView.flatMap { scrollArea(in: $0) } != nil
        }
        guard !inspector.isVisible && !anotherInspector else { throw ListenerViewCheck.closeTimeout }
    }

    @MainActor static func main() throws {
        guard (2...3).contains(CommandLine.arguments.count) else { throw ListenerViewCheck.usage }
        _ = NSApplication.shared
        try checkCaptureBackground()
        let directory = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let fixture = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("fixtures/local-track-display.json")
        let receipt = try JSONDecoder().decode(JSONValue.self, from: Data(contentsOf: fixture))
        let display = receipt["receipt"]["result"]["value"]
        let snapshot = try NativeSnapshot(json: JSONValue.object([
            "version": .uint(1), "queue": display["queue"], "queue_track_labels": display["labels"],
            "state": .object(["source": .string("local_file"), "owner_id": .string("listener"), "zone_id": .string("main"),
                              "active_entry_id": display["queue"]["selected"],
                              "transport": .string("paused")]),
            "flags": .object(["connected": .bool(true)])
        ]).encoded())
        let store = ControllerStore()
        let hosting = NSHostingView(rootView: AccessibleListener(actions: NativeActions(store: store, snapshot: snapshot)))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 480, height: 840),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }
        RunLoop.current.run(until: Date().addingTimeInterval(0.25))
        func capture(_ view: NSView, name: String) throws {
            let bitmap = NSBitmapImageRep(cgImage: try ownedWindowPixels(in: view))
            guard let png = bitmap.representation(using: .png, properties: [:]) else { throw ListenerViewCheck.missingPixels }
            try png.write(to: directory.appendingPathComponent(name + ".png"))
        }
        hosting.sizingOptions = []
        // Old runtimes can still contain a local queue. Launch and Leave must show the receiver.
        for width in [380, 480] {
            window.setContentSize(NSSize(width: width, height: width + 360))
            RunLoop.current.run(until: Date().addingTimeInterval(0.20))
            let text = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
            guard text.localizedCaseInsensitiveContains("Music Assistant"), text.contains("Join"),
                  !text.contains("Night Ferry"), !text.contains("Playlist"), !text.contains("Add files") else {
                throw ListenerViewCheck.missingLabel("Receiver with an old local queue: \(text)")
            }
            try capture(hosting, name: "receiver-ready-\(width)")
        }
        try checkSignalPopover(window, capture: capture)
        if CommandLine.arguments.count == 3 {
            let recorded = try Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[2]))
            var recordedRoot = try JSONDecoder().decode(JSONValue.self, from: recorded).object!
            // A saved snapshot has no live owner to answer the inspector’s automatic signal read.
            var flags = recordedRoot["flags"]?.object ?? [:]
            flags["diagnostic_read_available"] = .bool(false)
            recordedRoot["flags"] = .object(flags)
            let server = try NativeSnapshot(json: JSONValue.object(recordedRoot).encoded())
            guard server.hasServerQueue, let title = server.state["sendspin_now_playing"]["title"].string else {
                throw ListenerViewCheck.missingLabel("A captured Music Assistant track is required")
            }
            for width in [640, 480, 420] {
                for (name, appearance) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
                    window.appearance = NSAppearance(named: appearance)
                    window.setContentSize(NSSize(width: width, height: width + 360))
                    hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: server))
                    RunLoop.current.run(until: Date().addingTimeInterval(0.2))
                    let shown = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
                    try capture(hosting, name: "server-\(width)-\(name)")
                    _ = try ownedControlRect("listener-signal", in: window)
                    guard shown.contains(title), shown.contains("Music Assistant"),
                          !shown.contains("Night Ferry"), !shown.contains("Add files") else {
                        throw ListenerViewCheck.missingLabel("Recorded server track at \(width) points: \(shown)")
                    }
                    if width == 420 { try capture(hosting, name: "server-" + name) }
                }
            }
        }
        window.appearance = NSAppearance(named: .darkAqua)
        window.setContentSize(NSSize(width: 480, height: 840))
        let sendspinFile = fixture.deletingLastPathComponent().appendingPathComponent("listener-sendspin-formats.json")
        let streaming = try JSONDecoder().decode([JSONValue].self, from: Data(contentsOf: sendspinFile))[0]["state"]
        var serverState = streaming.object!
        serverState["output_consented"] = .bool(true)
        serverState["sendspin_now_playing"] = .object(["title": .string("Midnight Tide"), "artist": .string("Luna Quartet"),
                                                      "album": .string("After Hours"), "position_ms": .uint(83_500),
                                                      "duration_ms": .uint(241_000)])
        serverState["sendspin_cover_id"] = .uint(9)
        try checkArtwork(hosting, window: window, store: store, state: serverState)
        let red = Data([240, 12, 12, 255]).base64EncodedString()
        let cover = JSONValue.object(["width": .uint(1), "height": .uint(1), "rgba": .string(red)])
        for (width, muted) in [(480, true), (380, false)] {
            window.setContentSize(NSSize(width: width, height: width + 360))
            serverState["muted"] = .bool(muted)
            let current = try NativeSnapshot(json: JSONValue.object([
                "version": .uint(1), "state": .object(serverState), "queue": display["queue"], "sendspin_cover": cover,
                "flags": .object(["connected": .bool(true), "attached": .bool(true), "control_edit_available": .bool(true)])
            ]).encoded())
            hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: current))
            // Decode and crossfade finish asynchronously. Only sample the artwork, never a tinted control.
            let coverDeadline = Date().addingTimeInterval(3)
            while true {
                RunLoop.current.run(until: Date().addingTimeInterval(0.05))
                let pixels = NSBitmapImageRep(cgImage: try ownedWindowPixels(in: hosting))
                if let rgb = pixels.colorAt(x: pixels.pixelsWide / 2, y: pixels.pixelsHigh / 4)?.usingColorSpace(.sRGB),
                   rgb.redComponent > 0.85, rgb.greenComponent < 0.1, rgb.blueComponent < 0.1 { break }
                guard Date() < coverDeadline else { throw ListenerViewCheck.missingLabel("The server artwork did not render") }
            }
            let labels = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
            for item in ["Midnight Tide", "Luna Quartet", "After Hours", "1:23", "2:37"] {
                guard labels.contains(item) else { throw ListenerViewCheck.missingLabel("Server track field \(item) in \(labels)") }
            }
            let button = muted ? "Unmute" : "Mute"
            _ = try ownedControlRect("listener-mute", in: window, label: button)
            if width == 480 { try checkInspector(window, streaming: true, capture: capture) }
            guard !labels.contains("Pause on server"), !labels.contains("Add files"), !labels.contains("Night Ferry") else {
                throw ListenerViewCheck.missingLabel("Expected local \(button) for player-only session in \(labels)")
            }
        }
        window.setContentSize(NSSize(width: 420, height: 780))
        var longState = serverState
        longState["sendspin_now_playing"] = .object(["title": .string(String(repeating: "Midnight Variations ", count: 8)),
            "artist": .string("Luna Quartet"), "position_ms": .uint(83_500), "duration_ms": .uint(241_000)])
        let longTrack = try NativeSnapshot(json: JSONValue.object(["version": .uint(1), "state": .object(longState),
            "flags": .object(["connected": .bool(true), "attached": .bool(true)])]).encoded())
        hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: longTrack))
        RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        let longText = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        for field in ["Midnight Variations", "Luna Quartet", "1:23", "Music Assistant"] {
            guard longText.contains(field) else { throw ListenerViewCheck.missingLabel("Compact long title: \(field) in \(longText)") }
        }
        var unnamedState = serverState
        unnamedState["muted"] = .bool(false)
        unnamedState["sendspin_now_playing"] = .object(["title": .string(" "), "artist": .string(""), "album": .string("Only album")])
        let unnamed = try NativeSnapshot(json: JSONValue.object(["version": .uint(1), "state": .object(unnamedState),
            "flags": .object(["connected": .bool(true), "attached": .bool(true)])]).encoded())
        hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: unnamed))
        for width in [380, 480] {
            window.setContentSize(NSSize(width: width, height: width + 360))
            RunLoop.current.run(until: Date().addingTimeInterval(0.2))
            let lines = try recognizedText(in: hosting)
            let labels = lines.map(\.string).joined(separator: " ")
            guard labels.contains("Server playback"), labels.contains("Only album"),
                  !labels.contains("Midnight Variations"), !labels.contains("— Only album") else {
                throw ListenerViewCheck.missingLabel("Blank track metadata at \(width) points: \(labels)")
            }
        }
        window.setContentSize(NSSize(width: 480, height: 840))
        for (connected, phase, message) in [
            (false, "streaming", "Player disconnected"), (true, "reconnecting", "Reconnecting to Music Assistant"),
            (true, "preparing", "Connecting to Music Assistant"), (true, "awaiting_stream", "Waiting for music")
        ] {
            var previous = serverState
            previous["sendspin_playback"] = .object(["phase": .string(phase)])
            let current = try NativeSnapshot(json: JSONValue.object([
                "version": .uint(1), "state": .object(previous), "queue": display["queue"], "sendspin_cover": cover,
                "flags": .object(["connected": .bool(connected), "attached": .bool(true)])
            ]).encoded())
            hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: current))
            for size in [NSSize(width: 480, height: 840), NSSize(width: 640, height: 1000)] {
                window.setContentSize(size)
                RunLoop.current.run(until: Date().addingTimeInterval(0.20))
                let labels = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
                if size.width == 480 { try capture(hosting, name: "connection-" + (connected ? phase : "disconnected")) }
                guard labels.contains(message), !labels.contains("Midnight Tide"), !labels.contains("1:23"),
                      !labels.contains("Playlist"), labels.contains("Signal") else {
                    throw ListenerViewCheck.missingLabel("Server \(phase) at \(size.width) points should show \(message) without the previous track: \(labels)")
                }
            }
        }
        window.setContentSize(NSSize(width: 380, height: 700))
        var inactive = snapshot.root.object!
        inactive["flags"] = .object(["connected": .bool(true), "queue_edit_available": .bool(true)])
        var inactiveState = snapshot.state.object!
        inactiveState["source"] = .null
        inactiveState["active_entry_id"] = .null
        inactiveState["transport"] = .string("failed")
        inactiveState["error"] = .string("AUTH_DENIED")
        inactiveState["sendspin_playback"] = .object(["phase": .string("closed"), "last_end": .string("unpaired")])
        inactive["state"] = .object(inactiveState)
        let ended = try NativeSnapshot(json: JSONValue.object(inactive).encoded())
        hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: ended))
        RunLoop.current.run(until: Date().addingTimeInterval(0.15))
        let endedText = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        try capture(hosting, name: "connection-ended")
        for field in ["removed this pairing"] {
            guard endedText.contains(field) else { throw ListenerViewCheck.missingLabel("Ended server session needs \(field): \(endedText)") }
        }
        inactiveState["transport"] = .string("idle")
        inactiveState["revision"] = .uint(7)
        inactiveState["error"] = .null
        inactiveState["sendspin_playback"] = .null
        inactive["state"] = .object(inactiveState)
        inactive["receipts"] = .array([.object(["method": .string("sources.sendspin.start"), "presentation": .string("accepted"),
                                                 "outcome": .object(["revision": .uint(8)])])])
        let joining = try NativeSnapshot(json: JSONValue.object(inactive).encoded())
        hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: joining))
        RunLoop.current.run(until: Date().addingTimeInterval(0.15))
        let pending = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        guard pending.contains("Joining Music Assistant"), !pending.contains("Playlist"), !pending.contains("Review Connection") else {
            throw ListenerViewCheck.missingLabel("Pending server request: \(pending)")
        }
        inactiveState["revision"] = .uint(12)
        for source in [JSONValue.null, .string("local_file")] {
            inactiveState["source"] = source
            inactiveState["transport"] = source == .null ? .string("idle") : .string("playing")
            inactive["state"] = .object(inactiveState)
            let left = try NativeSnapshot(json: JSONValue.object(inactive).encoded())
            hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: left))
            RunLoop.current.run(until: Date().addingTimeInterval(0.15))
            let visible = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
            guard visible.contains("Join"), !visible.contains("Playlist"), !visible.contains("Joining Music Assistant"), !visible.contains("Review Connection") else {
                throw ListenerViewCheck.missingLabel("An older Join should retire after Leave: \(visible)")
            }
        }
        window.setContentSize(NSSize(width: 480, height: 840))
        hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: snapshot))
        RunLoop.current.run(until: Date().addingTimeInterval(0.15))
        let restored = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        guard restored.contains("Join"), !restored.contains("Playlist"), !restored.contains("Night Ferry"), !restored.contains("Midnight Tide") else {
            throw ListenerViewCheck.missingLabel("Receiver after leaving the server in \(restored)")
        }
        let savedOutput = JSONValue.object(["endpoint": .string("Fixture speakers"), "device_id": .string("fixture"),
                                            "profile_id": .string("default")])
        for (state, expected) in [
            (JSONValue.object(["output": savedOutput, "output_consented": .bool(false)]), "Use Fixture speakers"),
            (.object(serverState), "Receiving audio from Music Assistant")
        ] {
            let current = try NativeSnapshot(json: JSONValue.object([
                "version": .uint(1), "state": state, "paired_setup": .object(["configured": .bool(true)]),
                "flags": .object(["connected": .bool(true), "attached": .bool(true), "control_edit_available": .bool(true)])
            ]).encoded())
            let pane = NSHostingView(rootView: Form {
                PairedServerSetup(store: store, actions: NativeActions(store: store, snapshot: current))
            }.formStyle(.grouped))
            window.contentView = pane
            window.setContentSize(NSSize(width: 540, height: 650))
            RunLoop.current.run(until: Date().addingTimeInterval(0.2))
            let words = try recognizedText(in: pane).map(\.string).joined(separator: " ")
            guard words.contains(expected) else { throw ListenerViewCheck.missingLabel("\(expected) in \(words)") }
        }
        let devices: [JSONValue] = ["Studio headphones", "Built-in speakers"].map { name in
            .object(["display_name": .string(name), "endpoint": .string(name),
                     "selection": .object(["backend": .string("core_audio"), "endpoint": .string(name)])])
        }
        let outputs = try NativeSnapshot(json: JSONValue.object([
            "version": .uint(1), "flags": .object(["connected": .bool(true), "control_edit_available": .bool(true)]),
            "state": .object(["owner_id": .string("outputs"), "output_consented": .bool(true), "output": .object([
                "backend": .string("core_audio"), "route": .string("system"),
                "volume_mode": .string("software"), "endpoint": .string("Studio headphones")])]),
            "discovery": .object(["owner_id": .string("outputs"), "backend": .string("core_audio"),
                                  "observation": .object(["kind": .string("list"), "complete": .bool(true), "devices": .array(devices)])])
        ]).encoded())
        let picker = NSHostingView(rootView: ListenerOutputPicker(actions: NativeActions(store: store, snapshot: outputs)))
        window.contentView = picker
        window.setContentSize(picker.fittingSize)
        RunLoop.current.run(until: Date().addingTimeInterval(0.15))
        let deviceLabels = try recognizedText(in: picker).map(\.string).joined(separator: " ")
        for label in ["Audio Output", "Studio headphones", "Built-in speakers"] {
            guard deviceLabels.contains(label) else { throw ListenerViewCheck.missingLabel("Output picker: \(label)") }
        }
        try capture(picker, name: "outputs")
        let signal = NSHostingView(rootView: ListenerSignalReadView(read: .null, filename: nil, state: .null))
        signal.sizingOptions = []
        window.contentView = signal
        let streamFile = fixture.deletingLastPathComponent().appendingPathComponent("listener-sendspin-formats.json")
        let captures = try JSONDecoder().decode([JSONValue].self, from: Data(contentsOf: streamFile))
        window.setContentSize(NSSize(width: 360, height: 390))
        for (index, capture) in captures.enumerated() {
            signal.rootView = ListenerSignalReadView(read: capture["read"], filename: nil, state: capture["state"],
                                                     outputName: index == 0 ? "Studio DAC" : nil)
            if index == 0 { window.appearance = NSAppearance(named: .darkAqua) }
            RunLoop.current.run(until: Date().addingTimeInterval(0.15))
            let rows = try recognizedText(in: signal).map(\.string)
            let formats = rows.filter { $0.contains("48 kHz") }
            if index == 0 {
                guard rows.contains(where: { $0.contains("Studio DAC") }) else { throw ListenerViewCheck.missingLabel("Selected output name") }
                let pixels = try ownedWindowPixels(in: signal)
                let bitmap = NSBitmapImageRep(cgImage: pixels)
                try bitmap.representation(using: .png, properties: [:])?.write(to: directory.appendingPathComponent("sendspin-signal.png"))
            }
            let expected = [2, 1, 0, 0][index]
            guard rows.contains(where: { $0.contains("Technical details") }), formats.count == expected else {
                throw ListenerViewCheck.missingLabel("Expected \(expected) stream format rows, found \(rows)")
            }
        }
        let clippingFile = fixture.deletingLastPathComponent().appendingPathComponent("listener-sendspin-clipping.json")
        let clipping = try JSONDecoder().decode(JSONValue.self, from: Data(contentsOf: clippingFile))
        signal.rootView = ListenerSignalReadView(read: clipping["read"], filename: nil, state: clipping["state"])
        RunLoop.current.run(until: Date().addingTimeInterval(0.15))
        guard try recognizedText(in: signal).contains(where: { $0.string.contains("Clipping detected") }) else {
            throw ListenerViewCheck.missingLabel("Clipping detected in the listener")
        }
        let detail = NSHostingView(rootView: SignalPathView(read: clipping["read"], state: clipping["state"]))
        window.contentView = detail
        RunLoop.current.run(until: Date().addingTimeInterval(0.15))
        guard try recognizedText(in: detail).contains(where: { $0.string.contains("Clipping detected") }) else {
            throw ListenerViewCheck.missingLabel("Clipping detected in the signal report")
        }
        var closed = false
        store.close { closed = true }
        let deadline = Date().addingTimeInterval(5)
        while !closed && Date() < deadline { RunLoop.current.run(until: Date().addingTimeInterval(0.01)) }
        guard closed else { throw ListenerViewCheck.closeTimeout }
        print("PASS receiver shows Join, server metadata, artwork, clock, output and receiver recovery")
    }

    @MainActor private static func checkArtwork(_ hosting: NSHostingView<AccessibleListener>, window: NSWindow,
                                                      store: ControllerStore, state: [String: JSONValue]) throws {
        func render(_ cover: JSONValue, phase: String = "streaming") throws -> NSBitmapImageRep {
            var fields = state
            fields["muted"] = .bool(false)
            fields["sendspin_cover_id"] = cover["rgba"]
            fields["sendspin_playback"] = .object(["phase": .string(phase)])
            let snapshot = try NativeSnapshot(json: JSONValue.object([
                "version": .uint(1), "state": .object(fields), "sendspin_cover": cover,
                "flags": .object(["connected": .bool(true), "attached": .bool(true)])
            ]).encoded())
            hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: snapshot))
            RunLoop.current.run(until: Date().addingTimeInterval(0.8))
            return NSBitmapImageRep(cgImage: try ownedWindowPixels(in: hosting))
        }
        // The two ends of the same image carry different colors. A single average cannot pass.
        for (size, art, appearance) in [
            (NSSize(width: 380, height: 700), NSSize(width: 96, height: 32), NSAppearance.Name.darkAqua),
            (NSSize(width: 420, height: 780), NSSize(width: 32, height: 96), .aqua),
            (NSSize(width: 480, height: 840), NSSize(width: 96, height: 96), .aqua),
            (NSSize(width: 640, height: 700), NSSize(width: 96, height: 96), .darkAqua)
        ] {
            window.setContentSize(size)
            window.appearance = NSAppearance(named: appearance)
            var rgba = Data()
            for _ in 0..<Int(art.height) {
                for x in 0..<Int(art.width) {
                    rgba.append(contentsOf: x < Int(art.width) / 2 ? [255, 0, 0, 255] : [0, 0, 255, 255])
                }
            }
            let cover = JSONValue.object(["width": .uint(UInt64(art.width)), "height": .uint(UInt64(art.height)),
                                          "rgba": .string(rgba.base64EncodedString())])
            func colorDifference(_ pixels: NSBitmapImageRep, x: Double, y: Double = 0.5) throws -> CGFloat {
                guard let color = pixels.colorAt(x: Int(Double(pixels.pixelsWide) * x),
                                                 y: Int(Double(pixels.pixelsHigh) * y))?.usingColorSpace(.sRGB)
                    else { throw ListenerViewCheck.missingPixels }
                return color.redComponent - color.blueComponent
            }
            let image = try render(cover)
            let centerY = 0.5 * min(size.width, size.height - 320) / size.height
            let left = try colorDifference(image, x: size.width == 640 ? 0.03 : 0.4, y: centerY)
            let right = try colorDifference(image, x: size.width == 640 ? 0.97 : 0.6, y: centerY)
            guard left > 0.7, right < -0.7 else {
                throw ListenerViewCheck.missingLabel("Artwork at \(size) lost its left and right colors")
            }
            let waiting = try render(cover, phase: "awaiting_stream")
            let missing = try render(.null)
            for plain in [waiting, missing] {
                guard abs(try colorDifference(plain, x: 0.06, y: centerY)) < 0.05,
                      abs(try colorDifference(plain, x: 0.94, y: centerY)) < 0.05 else {
                    throw ListenerViewCheck.missingLabel("A retired album still colors the player")
                }
            }
        }
    }
}
