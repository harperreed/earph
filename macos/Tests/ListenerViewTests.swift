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

    @MainActor private static func checkInspectorAtLayoutBoundary(
        _ window: NSWindow, capture: (NSView, String) throws -> Void
    ) throws {
        func resize(_ width: CGFloat, showing identifier: String, hiding other: String) throws {
            window.setContentSize(NSSize(width: width, height: 580))
            let deadline = Date().addingTimeInterval(3)
            repeat {
                RunLoop.current.run(until: Date().addingTimeInterval(0.05))
                if window.contentView?.bounds.width == width,
                   (try? ownedControlRect(identifier, in: window)) != nil,
                   (try? ownedControlRect(other, in: window)) == nil { return }
            } while Date() < deadline
            throw ListenerViewCheck.missingLabel("Expected \(identifier) at \(width) points without \(other)")
        }

        let signal = "listener-signal"
        let toggle = "listener-inspector-toggle"
        try resize(739, showing: signal, hiding: toggle)
        let existing = Set(NSApp.windows.filter(\.isVisible).map(ObjectIdentifier.init))
        try clickOwnedControl(signal, in: window)
        var inspector: NSWindow?
        let deadline = Date().addingTimeInterval(5)
        repeat {
            RunLoop.current.run(until: Date().addingTimeInterval(0.05))
            for panel in NSApp.windows where panel.isVisible && !existing.contains(ObjectIdentifier(panel)) {
                guard let view = panel.contentView else { continue }
                let text = try recognizedText(in: view).map(\.string).joined(separator: " ")
                if ["Session", "Sendspin", "Ready", "Signal path"].allSatisfy(text.contains) {
                    let bounds = try ownedControlRect("listener-inspector", in: panel)
                    guard abs(bounds.width - 330) < 1, abs(bounds.height - 360) < 1 else {
                        throw ListenerViewCheck.missingLabel("Expected 330 by 360 points of inspector content: \(bounds)")
                    }
                    try capture(view, "receiver-signal-739")
                    inspector = panel
                    break
                }
            }
        } while inspector == nil && Date() < deadline
        guard let inspector else { throw ListenerViewCheck.missingLabel("Compact Signal session inspector") }
        try clickOwnedControl(signal, in: window)
        let closeDeadline = Date().addingTimeInterval(3)
        while inspector.isVisible && Date() < closeDeadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.05))
        }
        // Let the click finish presenting any replacement popover before checking all inspector windows.
        RunLoop.current.run(until: Date().addingTimeInterval(0.25))
        let anotherInspector = NSApp.windows.contains { panel in
            panel.isVisible && !existing.contains(ObjectIdentifier(panel)) &&
                (try? ownedControlRect("listener-inspector", in: panel)) != nil
        }
        guard !inspector.isVisible && !anotherInspector else { throw ListenerViewCheck.closeTimeout }
        try resize(740, showing: toggle, hiding: signal)
        guard let content = window.contentView else { throw ListenerViewCheck.missingPixels }
        let wideText = try recognizedText(in: content).map(\.string).joined(separator: " ")
        guard ["Session", "Sendspin", "Ready"].allSatisfy(wideText.contains) else {
            throw ListenerViewCheck.missingLabel("Wide session inspector: \(wideText)")
        }
        let wideJoin = try ownedControlRect("listener-music-assistant", in: window)
        let sidebarOutput = try ownedControlRect("listener-output", in: window)
        let firstTransport = try ownedControlRect("listener-previous", in: window)
        guard wideJoin.minY > sidebarOutput.maxY, wideJoin.maxX < firstTransport.minX else {
            throw ListenerViewCheck.missingLabel("Source in sidebar")
        }
        try capture(content, "receiver-inspector-740")
        try resize(739, showing: signal, hiding: toggle)
        let compactJoin = try ownedControlRect("listener-music-assistant", in: window)
        let compactMute = try ownedControlRect("listener-mute", in: window)
        guard compactJoin.maxY < compactMute.minY else {
            throw ListenerViewCheck.missingLabel("Source below listening view")
        }
        try capture(content, "receiver-compact-739")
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
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 520, height: 560),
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
        for width in [420, 900] {
            window.setContentSize(NSSize(width: width, height: 580))
            RunLoop.current.run(until: Date().addingTimeInterval(0.20))
            let text = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
            guard text.localizedCaseInsensitiveContains("Music Assistant"), text.contains("Join"),
                  !text.contains("Night Ferry"), !text.contains("Playlist"), !text.contains("Add files") else {
                throw ListenerViewCheck.missingLabel("Receiver with an old local queue: \(text)")
            }
            try capture(hosting, name: "receiver-ready-\(width)")
        }
        try checkInspectorAtLayoutBoundary(window, capture: capture)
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
            for width in [1280, 900, 420] {
                for (name, appearance) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
                    window.appearance = NSAppearance(named: appearance)
                    window.setContentSize(NSSize(width: width, height: width == 1280 ? 800 : (width == 900 ? 580 : 380)))
                    hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: server))
                    RunLoop.current.run(until: Date().addingTimeInterval(0.2))
                    let shown = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
                    try capture(hosting, name: "server-\(width)-\(name)")
                    if width == 420 { _ = try ownedControlRect("listener-signal", in: window) }
                    guard shown.contains(title), shown.contains("Leave"), width == 420 || shown.contains("Signal"),
                          !shown.contains("Night Ferry"), !shown.contains("Add files") else {
                        throw ListenerViewCheck.missingLabel("Recorded server track at \(width) points: \(shown)")
                    }
                    if width == 1280 {
                        for fact in ["Session", "Protocol", "Sendspin", "Signal path"] where !shown.localizedCaseInsensitiveContains(fact) {
                            throw ListenerViewCheck.missingLabel("Missing server inspector field \(fact): \(shown)")
                        }
                    }
                    if width == 420 { try capture(hosting, name: "server-" + name) }
                }
            }
        }
        window.appearance = NSAppearance(named: .darkAqua)
        window.setContentSize(NSSize(width: 520, height: 560))
        let sendspinFile = fixture.deletingLastPathComponent().appendingPathComponent("listener-sendspin-formats.json")
        let streaming = try JSONDecoder().decode([JSONValue].self, from: Data(contentsOf: sendspinFile))[0]["state"]
        var serverState = streaming.object!
        serverState["output_consented"] = .bool(true)
        serverState["sendspin_now_playing"] = .object(["title": .string("Midnight Tide"), "artist": .string("Luna Quartet"),
                                                      "album": .string("After Hours"), "position_ms": .uint(83_500),
                                                      "duration_ms": .uint(241_000)])
        serverState["sendspin_cover_id"] = .uint(9)
        try checkServerBackdrop(hosting, window: window, store: store, state: serverState)
        let red = Data([240, 12, 12, 255]).base64EncodedString()
        let cover = JSONValue.object(["width": .uint(1), "height": .uint(1), "rgba": .string(red)])
        for (width, muted) in [(900, true), (520, false)] {
            window.setContentSize(NSSize(width: width, height: width == 900 ? 580 : 560))
            serverState["muted"] = .bool(muted)
            let current = try NativeSnapshot(json: JSONValue.object([
                "version": .uint(1), "state": .object(serverState), "queue": display["queue"], "sendspin_cover": cover,
                "flags": .object(["connected": .bool(true), "attached": .bool(true), "control_edit_available": .bool(true)])
            ]).encoded())
            hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: current))
            RunLoop.current.run(until: Date().addingTimeInterval(0.15))
            let labels = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
            for item in ["Midnight Tide", "Luna Quartet", "After Hours", "1:23", "4:01"] {
                guard labels.contains(item) else { throw ListenerViewCheck.missingLabel("Server track field \(item) in \(labels)") }
            }
            let pixels = NSBitmapImageRep(cgImage: try ownedWindowPixels(in: hosting))
            let hasCover = stride(from: 0, to: pixels.pixelsHigh, by: 8).contains { y in
                stride(from: 0, to: pixels.pixelsWide, by: 8).contains { x in
                    guard let rgb = pixels.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { return false }
                    return rgb.redComponent > 0.85 && rgb.greenComponent < 0.1 && rgb.blueComponent < 0.1
                }
            }
            guard hasCover else { throw ListenerViewCheck.missingLabel("The server artwork did not render") }
            let button = muted ? "Unmute" : "Mute"
            _ = try ownedControlRect("listener-mute", in: window, label: button)
            guard !labels.contains("Pause on server"), !labels.contains("Add files"), !labels.contains("Night Ferry") else {
                throw ListenerViewCheck.missingLabel("Expected local \(button) for player-only session in \(labels)")
            }
        }
        window.setContentSize(NSSize(width: 420, height: 380))
        var longState = serverState
        longState["sendspin_now_playing"] = .object(["title": .string(String(repeating: "Midnight Variations ", count: 8)),
            "artist": .string("Luna Quartet"), "position_ms": .uint(83_500), "duration_ms": .uint(241_000)])
        let longTrack = try NativeSnapshot(json: JSONValue.object(["version": .uint(1), "state": .object(longState),
            "flags": .object(["connected": .bool(true), "attached": .bool(true)])]).encoded())
        hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: longTrack))
        RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        let longText = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        for field in ["Midnight Variations", "Luna Quartet", "1:23", "Leave", "Signal"] {
            guard longText.contains(field) else { throw ListenerViewCheck.missingLabel("Compact long title: \(field) in \(longText)") }
        }
        var unnamedState = serverState
        unnamedState["muted"] = .bool(false)
        unnamedState["sendspin_now_playing"] = .object(["title": .string(" "), "artist": .string(""), "album": .string("Only album")])
        let unnamed = try NativeSnapshot(json: JSONValue.object(["version": .uint(1), "state": .object(unnamedState),
            "flags": .object(["connected": .bool(true), "attached": .bool(true)])]).encoded())
        hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: unnamed))
        for width in [520, 1280] {
            window.setContentSize(NSSize(width: width, height: 620))
            RunLoop.current.run(until: Date().addingTimeInterval(0.2))
            let lines = try recognizedText(in: hosting)
            if width == 1280 {
                let header = try ownedControlRect("listener-inspector-toggle", in: window)
                let headerLabels = try lines.compactMap { line -> String? in
                    guard let box = try line.boundingBox(for: line.string.startIndex..<line.string.endIndex)?.boundingBox else { return nil }
                    let y = (hosting.isFlipped ? 1 - box.midY : box.midY) * hosting.bounds.height
                    let point = hosting.convert(NSPoint(x: 0, y: y), to: nil)
                    return abs(point.y - header.midY) < 26.5 ? line.string : nil
                }.joined(separator: " ")
                guard headerLabels.contains("Streaming"), headerLabels.contains("Only album"),
                      !headerLabels.contains("— Only album") else {
                    throw ListenerViewCheck.missingLabel("Blank track metadata in header: \(headerLabels)")
                }
            }
            let labels = lines.map(\.string).joined(separator: " ")
            guard labels.contains("Server playback"), labels.contains("Only album"),
                  !labels.contains("Midnight Variations"), !labels.contains("— Only album") else {
                throw ListenerViewCheck.missingLabel("Blank track metadata at \(width) points: \(labels)")
            }
        }
        window.setContentSize(NSSize(width: 520, height: 560))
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
            for size in [NSSize(width: 520, height: 560), NSSize(width: 1280, height: 800)] {
                window.setContentSize(size)
                RunLoop.current.run(until: Date().addingTimeInterval(0.20))
                let labels = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
                if size.width == 520 { try capture(hosting, name: "connection-" + (connected ? phase : "disconnected")) }
                guard labels.contains(message), !labels.contains("Midnight Tide"), !labels.contains("1:23"),
                      !labels.contains("Playlist"), labels.contains("Signal") else {
                    throw ListenerViewCheck.missingLabel("Server \(phase) at \(size.width) points should show \(message) without the previous track: \(labels)")
                }
            }
        }
        window.setContentSize(NSSize(width: 420, height: 420))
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
        window.setContentSize(NSSize(width: 520, height: 560))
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

    @MainActor private static func checkServerBackdrop(_ hosting: NSHostingView<AccessibleListener>, window: NSWindow,
                                                      store: ControllerStore, state: [String: JSONValue]) throws {
        func render(_ cover: JSONValue, phase: String = "streaming") throws -> NSBitmapImageRep {
            var fields = state
            fields["muted"] = .bool(false)
            fields["sendspin_playback"] = .object(["phase": .string(phase)])
            let snapshot = try NativeSnapshot(json: JSONValue.object([
                "version": .uint(1), "state": .object(fields), "sendspin_cover": cover,
                "flags": .object(["connected": .bool(true), "attached": .bool(true)])
            ]).encoded())
            hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: snapshot))
            RunLoop.current.run(until: Date().addingTimeInterval(0.18))
            return NSBitmapImageRep(cgImage: try ownedWindowPixels(in: hosting))
        }
        // The two ends of the same image carry different colors. A single average cannot pass.
        for (size, art, appearance) in [
            (NSSize(width: 530, height: 465), NSSize(width: 96, height: 32), NSAppearance.Name.darkAqua),
            (NSSize(width: 420, height: 380), NSSize(width: 32, height: 96), .aqua),
            (NSSize(width: 900, height: 580), NSSize(width: 96, height: 96), .aqua)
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
            let centerY = 0.5
            // The album backdrop occupies only the center pane whenever the sidebar and inspector are visible.
            let leftX = size.width >= 740 ? 0.30 : 0.02
            let rightX = size.width >= 740 ? 0.72 : 0.98
            let left = try colorDifference(image, x: leftX, y: centerY)
            let right = try colorDifference(image, x: rightX, y: centerY)
            guard left > 0.075, right < -0.075 else {
                throw ListenerViewCheck.missingLabel("Album colors should reach both sides of the listening pane at \(size): \(left), \(right)")
            }
            let mute = try ownedControlRect("listener-mute", in: window)
            if size.width < 740 {
                let leave = try ownedControlRect("listener-stop", in: window)
                guard mute.minY > leave.maxY else { throw ListenerViewCheck.missingLabel("The compact transport must clear the source bar") }
            }
            let waiting = try render(cover, phase: "awaiting_stream")
            let missing = try render(.null)
            for plain in [waiting, missing] {
                guard abs(try colorDifference(plain, x: leftX)) < 0.05, abs(try colorDifference(plain, x: rightX)) < 0.05 else {
                    throw ListenerViewCheck.missingLabel("Waiting and missing-art panes should show the window surface")
                }
            }
            let backdrop = NSHostingView(rootView: ListenerArtworkBackdrop(cover: cover, reduceTransparency: false, contrast: .standard))
            backdrop.sizingOptions = []
            window.contentView = backdrop
            defer { window.contentView = hosting }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            let blurred = NSBitmapImageRep(cgImage: try ownedWindowPixels(in: backdrop))
            guard abs(try colorDifference(blurred, x: 0.48)) < left * 0.65 else {
                throw ListenerViewCheck.missingLabel("The sharp center seam of the cover should be diffuse")
            }
            backdrop.rootView = ListenerArtworkBackdrop(cover: cover, reduceTransparency: true, contrast: .standard)
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            let reduced = NSBitmapImageRep(cgImage: try ownedWindowPixels(in: backdrop))
            guard try colorDifference(reduced, x: 0.02) > 0.075,
                  try colorDifference(reduced, x: 0.98) < -0.075,
                  abs(try colorDifference(reduced, x: 0.48)) < left * 0.65 else {
                throw ListenerViewCheck.missingLabel("Reduce Transparency should keep the blurred album colors")
            }
            let previousBackground = window.backgroundColor
            for background in [NSColor.magenta, .green] {
                window.backgroundColor = background
                let pixels = NSBitmapImageRep(cgImage: try ownedWindowPixels(in: backdrop))
                for x in [0.02, 0.48, 0.98] {
                    guard let before = reduced.colorAt(x: Int(Double(reduced.pixelsWide) * x), y: reduced.pixelsHigh / 2),
                          let after = pixels.colorAt(x: Int(Double(pixels.pixelsWide) * x), y: pixels.pixelsHigh / 2),
                          before == after else {
                        throw ListenerViewCheck.missingLabel("The reduced-transparency artwork must hide the window behind it")
                    }
                }
            }
            window.backgroundColor = previousBackground
            for reducedTransparency in [true, false] {
                backdrop.rootView = ListenerArtworkBackdrop(cover: cover, reduceTransparency: reducedTransparency, contrast: .increased)
                RunLoop.current.run(until: Date().addingTimeInterval(0.1))
                let plain = NSBitmapImageRep(cgImage: try ownedWindowPixels(in: backdrop))
                guard abs(try colorDifference(plain, x: 0.02)) < 0.05, abs(try colorDifference(plain, x: 0.98)) < 0.05 else {
                    throw ListenerViewCheck.missingLabel("Accessible appearances should retain a solid surface")
                }
            }
        }
    }
}
