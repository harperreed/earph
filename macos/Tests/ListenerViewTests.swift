// ABOUTME: Renders the listener with the recorded public queue fixture in a test-owned window.
// ABOUTME: Checks visible music and controls, then saves only the contents of that window.
import AppKit
import SwiftUI

private enum ListenerViewCheck: Error { case usage, missingPixels, closeTimeout, missingLabel(String), wrongBackground(String) }

private struct AccessibleListener: View {
    let actions: NativeActions
    var retainedQueue: QueuePresentation?

    var body: some View {
        ListenerPanel(actions: actions, retainedQueue: retainedQueue).environment(\.accessibilityEnabled, true)
    }
}

@main
struct ListenerViewTests {
    @MainActor private static func checkCoverResolution() throws {
        func png(width: Int) throws -> Data {
            guard let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: 2,
                    bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                    colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0),
                  let pixels = bitmap.bitmapData else { throw ListenerViewCheck.missingPixels }
            for y in 0..<2 {
                for x in 0..<width {
                    let offset = y * bitmap.bytesPerRow + x * 4
                    let value: UInt8 = x.isMultiple(of: 2) ? 0 : 255
                    for channel in 0..<3 { pixels[offset + channel] = value }
                    pixels[offset + 3] = 255
                }
            }
            guard let data = bitmap.representation(using: .png, properties: [:]) else { throw ListenerViewCheck.missingPixels }
            return data
        }
        func cover(_ detail: Data) -> JSONValue {
            .object(["width": .uint(1), "height": .uint(1), "rgba": .string("/////w=="),
                     "detail_png": .string(detail.base64EncodedString())])
        }
        let detail = try png(width: 680)
        guard let image = localCoverImage(cover(detail)), image.width == 680, image.height == 2 else {
            throw ListenerViewCheck.missingLabel("The foreground should retain the full 680-pixel album art")
        }
        let bitmap = NSBitmapImageRep(cgImage: image)
        guard let black = bitmap.colorAt(x: 334, y: 0)?.usingColorSpace(.sRGB),
              let white = bitmap.colorAt(x: 335, y: 0)?.usingColorSpace(.sRGB),
              black.redComponent < 0.05, white.redComponent > 0.95 else {
            throw ListenerViewCheck.missingLabel("The album cover should preserve adjacent fine detail")
        }
        for invalid in [try png(width: 681), Data("not a PNG".utf8), detail + Data(count: 256 * 1024)] {
            guard localCoverImage(cover(invalid))?.width == 1 else {
                throw ListenerViewCheck.missingLabel("Unusable detail should retain the thumbnail")
            }
        }
    }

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

    @MainActor private static func checkListeningLayout(_ hosting: NSHostingView<AccessibleListener>, window: NSWindow,
                                                       store: ControllerStore, fixture: URL, directory: URL) throws {
        let root = fixture.deletingLastPathComponent().appendingPathComponent("../../..")
        let asset = root.appendingPathComponent("crates/earph-media/tests/fixtures/front-cover-800.jpg")
        guard let bitmap = NSBitmapImageRep(data: try Data(contentsOf: asset)) else { throw ListenerViewCheck.missingPixels }
        var rgba = Data()
        for y in 0..<96 {
            for x in 0..<96 {
                guard let color = bitmap.colorAt(x: x * bitmap.pixelsWide / 96, y: y * bitmap.pixelsHigh / 96)?.usingColorSpace(.sRGB) else {
                    throw ListenerViewCheck.missingPixels
                }
                rgba.append(contentsOf: [color.redComponent, color.greenComponent, color.blueComponent, 1].map { UInt8(($0 * 255).rounded()) })
            }
        }
        let titles = ["Night Ferry", "Low Water", "Soft Signal", "After the Crossing", "Daybreak"]
        let labels = Dictionary(uniqueKeysWithValues: titles.prefix(3).enumerated().map { index, title in
            (String(index), JSONValue.object(["title": .string(title), "artist": .string("Harbor Trio"), "album": .string("Harbor Lights")]))
        })
        let entries = titles.indices.map { index in
            JSONValue.object(["id": .string(String(index)), "path": .string("/fixture/" + titles[index] + ".wav"),
                              "status": .object(["state": .string("ready"), "total_frames": .uint(UInt64(10_080_000 + 144_000 * index)),
                                                 "format": .object(["sample_rate_hz": .uint(48000)])])])
        }
        let thumbnail: JSONValue = .object(["entry_id": .string("0"), "width": .uint(96), "height": .uint(96), "rgba": .string(rgba.base64EncodedString())])
        let snapshot = try NativeSnapshot(json: JSONValue.object([
            "version": .uint(1), "queue": .object(["entries": .array(entries), "selected": .string("0"), "total": .uint(UInt64(entries.count))]),
            "queue_track_labels": .object(labels), "queue_cover": thumbnail,
            "state": .object(["owner_id": .string("fixture"), "zone_id": .string("main"), "transport": .string("paused"),
                              "source": .string("local_file"), "active_entry_id": .string("0"), "output_consented": .bool(true),
                              "output": .object(["endpoint": .string("Studio Speakers")])]),
            "flags": .object(["connected": .bool(true), "queue_edit_available": .bool(true), "play_local_available": .bool(true),
                              "control_edit_available": .bool(true)])]).encoded())
        hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: snapshot))
        for size in [NSSize(width: 1280, height: 800), NSSize(width: 900, height: 580), NSSize(width: 520, height: 560), NSSize(width: 420, height: 560)] {
            for (name, mode) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
                window.appearance = NSAppearance(named: mode)
                window.setContentSize(size)
                RunLoop.current.run(until: Date().addingTimeInterval(0.20))
                // NavigationSplitView installs its title-bar items during the first layout pass.
                if hosting.bounds.size != size {
                    window.setContentSize(size)
                    RunLoop.current.run(until: Date().addingTimeInterval(0.10))
                }
                guard hosting.bounds.size == size else { throw ListenerViewCheck.missingLabel("Wrong window size: \(hosting.bounds.size), expected \(size)") }
                let lines = try recognizedText(in: hosting)
                let words = lines.map(\.string).joined(separator: " | ")
                func boxes(_ label: String) -> [CGRect] {
                    lines.compactMap { line in
                        guard let range = line.string.range(of: label, options: .caseInsensitive) else { return nil }
                        return try? line.boundingBox(for: range)?.boundingBox
                    }
                }
                func playlist(in view: NSView) -> NSTableView? {
                    if let table = view as? NSTableView, table.numberOfRows == titles.count { return table }
                    return view.subviews.lazy.compactMap(playlist).first
                }
                guard let table = playlist(in: hosting), table.numberOfRows == titles.count else {
                    throw ListenerViewCheck.missingLabel("Missing native playlist rows at \(size): \(words)")
                }
                let heights = (0..<table.numberOfRows).map { table.rect(ofRow: $0).height }
                guard let shortest = heights.min(), let tallest = heights.max(), tallest - shortest <= 1 else {
                    throw ListenerViewCheck.missingLabel("Tagged and filename-only tracks have inconsistent row heights: \(heights)")
                }
                let pixels = NSBitmapImageRep(cgImage: try ownedWindowPixels(in: hosting))
                guard let png = pixels.representation(using: .png, properties: [:]) else { throw ListenerViewCheck.missingPixels }
                try png.write(to: directory.appendingPathComponent("local-\(Int(size.width))-\(name).png"))
                guard let row = boxes("Low Water").first else {
                    throw ListenerViewCheck.missingLabel("Missing playlist track at \(size.width): \(words)")
                }
                if size.width >= 900 {
                    guard let source = boxes("This Mac").first, source.maxX < row.minX,
                          let inspector = boxes("Signal").last, row.maxX < inspector.minX else {
                        throw ListenerViewCheck.missingLabel("Wide playlist needs a source sidebar and a signal inspector: \(words)")
                    }
                    let headers = table.tableColumns.filter { !$0.isHidden }.map { $0.headerCell.stringValue }
                    for column in (size.width == 1280 ? ["Title", "Artist", "Album", "Kind", "Time"] : ["Title", "Time"])
                        where !headers.contains(column) {
                        throw ListenerViewCheck.missingLabel("Missing native playlist column \(column): \(headers)")
                    }
                    guard boxes("Night Ferry").contains(where: { $0.midY > row.maxY && $0.minX > source.maxX }),
                          boxes("Join").contains(where: { $0.midX < row.midX }) else {
                        throw ListenerViewCheck.missingLabel("Wide window needs the current track above the playlist and Join in the sidebar: \(words)")
                    }
                } else {
                    guard boxes("This Mac").isEmpty, boxes("Night Ferry").contains(where: { $0.minY > row.maxY }),
                          let join = boxes("Join").last, join.maxY < row.minY else {
                        throw ListenerViewCheck.missingLabel("Compact window needs the track above the playlist and Join below it: \(words)")
                    }
                }
                if size.width == 1280 && name == "light" {
                    try clickOwnedControl("listener-inspector-toggle", in: window)
                    guard !((try recognizedText(in: hosting)).contains { $0.string.contains("Signal path") }) else {
                        throw ListenerViewCheck.missingLabel("The inspector remained visible after closing it")
                    }
                    try clickOwnedControl("listener-inspector-toggle", in: window)
                    guard (try recognizedText(in: hosting)).contains(where: { $0.string.contains("Signal path") }) else {
                        throw ListenerViewCheck.missingLabel("The inspector did not return")
                    }
                    try pressVisibleControl("Filter", in: hosting, window: window)
                    guard let editor = window.firstResponder as? NSTextView else {
                        throw ListenerViewCheck.missingLabel("The playlist filter did not receive text focus")
                    }
                    editor.insertText("Low Water", replacementRange: editor.selectedRange())
                    RunLoop.current.run(until: Date().addingTimeInterval(0.15))
                    let filtered = try recognizedText(in: hosting).map(\.string)
                    guard filtered.contains(where: { $0.contains("Low Water") }),
                          !filtered.contains(where: { $0.contains("Soft Signal") }) else {
                        throw ListenerViewCheck.missingLabel("The visible playlist did not filter: \(filtered)")
                    }
                    editor.selectAll(nil)
                    editor.deleteBackward(nil)
                    RunLoop.current.run(until: Date().addingTimeInterval(0.15))
                    guard (try recognizedText(in: hosting)).contains(where: { $0.string.contains("Soft Signal") }) else {
                        throw ListenerViewCheck.missingLabel("Clearing the filter did not restore the playlist")
                    }
                }
                // Count a known quadrant of the supplied album image, excluding untinted window chrome.
                var painted = 0
                for y in stride(from: 0, to: pixels.pixelsHigh, by: 4) {
                    for x in stride(from: 0, to: pixels.pixelsWide, by: 4) {
                        if let color = pixels.colorAt(x: x, y: y)?.usingColorSpace(.sRGB),
                           (0.28...0.47).contains(color.redComponent), (0.64...0.81).contains(color.greenComponent),
                           (0.60...0.79).contains(color.blueComponent) { painted += 1 }
                    }
                }
                let scale = CGFloat(pixels.pixelsWide) / size.width
                let quadrantArea = CGFloat(painted * 16) / (scale * scale)
                let minimum: CGFloat = size.width >= 900 ? 150 : 48
                guard quadrantArea > minimum * minimum / 4 else {
                    throw ListenerViewCheck.missingLabel("Artwork is too small at \(size.width) points: \(quadrantArea)")
                }
            }
        }
    }

    @MainActor static func main() throws {
        guard (2...3).contains(CommandLine.arguments.count) else { throw ListenerViewCheck.usage }
        _ = NSApplication.shared
        try checkCoverResolution()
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
        let ids = ["first", "playing", "third"]
        let entries = ids.map { JSONValue.object(["id": .string($0), "path": .string("/fixture/\($0).wav")]) }
        let advanced = try NativeSnapshot(json: JSONValue.object([
            "version": .uint(1), "flags": .object(["connected": .bool(true), "play_local_available": .bool(true)]),
            "state": .object(["owner_id": .string("fixture"), "source": .string("local_file"),
                              "active_entry_id": .string("playing"), "transport": .string("playing")]),
            "queue": .object(["entries": .array(entries), "selected": .string("first")])
        ]).encoded())
        let navigation = ListenerPanel(actions: NativeActions(store: store, snapshot: advanced))
        precondition(navigation.neighbor(-1)?.id == "first" && navigation.neighbor(1)?.id == "third",
                     "Skip must follow the active track after gapless advancement")
        store.selectTrack("third", owner: advanced.state["owner_id"])
        precondition(navigation.neighbor(-1)?.id == "first" && navigation.neighbor(1)?.id == "third",
                     "Selecting a different playlist row must not change the playing track’s neighbors")
        let hosting = NSHostingView(rootView: AccessibleListener(actions: NativeActions(store: store, snapshot: snapshot)))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 520, height: 560),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }
        RunLoop.current.run(until: Date().addingTimeInterval(0.25))
        let text = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        for label in ["Night Ferry", "Harbor Trio", "Playlist", "Signal"] {
            guard text.localizedCaseInsensitiveContains(label) else { throw ListenerViewCheck.missingLabel("\(label) in \(text)") }
        }
        let bitmap = NSBitmapImageRep(cgImage: try ownedWindowPixels(in: hosting))
        guard let png = bitmap.representation(using: .png, properties: [:]) else { throw ListenerViewCheck.missingPixels }
        try png.write(to: directory.appendingPathComponent("listener.png"), options: .atomic)
        func capture(_ view: NSView, name: String) throws {
            let bitmap = NSBitmapImageRep(cgImage: try ownedWindowPixels(in: view))
            guard let png = bitmap.representation(using: .png, properties: [:]) else { throw ListenerViewCheck.missingPixels }
            try png.write(to: directory.appendingPathComponent(name + ".png"))
        }
        hosting.sizingOptions = []
        try checkListeningLayout(hosting, window: window, store: store, fixture: fixture, directory: directory)
        let empty = try NativeSnapshot(json: JSONValue.object([
            "version": .uint(1), "state": .object(["transport": .string("idle")]),
            "flags": .object(["connected": .bool(true), "queue_edit_available": .bool(true)]),
            "queue": .object(["entries": .array([])])
        ]).encoded())
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            window.appearance = NSAppearance(named: appearance)
            window.setContentSize(NSSize(width: 420, height: 380))
            hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: empty))
            RunLoop.current.run(until: Date().addingTimeInterval(0.2))
            let text = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
            try capture(hosting, name: appearance == .aqua ? "empty-light" : "empty-dark")
            for label in ["Add music", "Add files", "Add folder", "Signal"] {
                guard text.contains(label) else { throw ListenerViewCheck.missingLabel("Empty compact window: \(label) in \(text)") }
            }
            guard !text.contains("Nothing playing"), !text.contains("Remove track") else {
                throw ListenerViewCheck.missingLabel("Empty window presented redundant track controls")
            }
        }
        window.setContentSize(NSSize(width: 520, height: 560))
        window.appearance = NSAppearance(named: .aqua)
        hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: snapshot))
        RunLoop.current.run(until: Date().addingTimeInterval(0.15))
        try capture(hosting, name: "playlist-light")
        for (status, changedOwner, shouldOfferCheck) in [
            ("uncertain", false, true), ("applied", false, false), ("uncertain", true, false)
        ] {
            var fields = snapshot.root.object!
            fields["receipts"] = .array([.object([
                "method": .string("sessions.pause"), "request_id": .string("pause-under-review"),
                "presentation": .string(status), "owner_changed": .bool(changedOwner), "in_flight": .bool(false)
            ])])
            fields["flags"] = .object(["connected": .bool(true), "attached": .bool(true)])
            fields["action_error"] = .string("Output is busy")
            let current = try NativeSnapshot(json: JSONValue.object(fields).encoded())
            fields["flags"] = .object(["connected": .bool(false), "attached": .bool(true)])
            let checking = try NativeSnapshot(json: JSONValue.object(fields).encoded())
            let cached = snapshot.queueForDisplay(previous: nil)
            let kept = checking.queueForDisplay(previous: cached)?.queue == display["queue"]
            guard kept == shouldOfferCheck else { throw ListenerViewCheck.missingLabel("Playlist during uncertain Pause") }
            hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: current))
            RunLoop.current.run(until: Date().addingTimeInterval(0.15))
            let labels = try recognizedText(in: hosting).map(\.string)
            guard labels.contains(where: { $0.contains("Output is busy") }), labels.contains(where: { $0.contains("Dismiss") }) else {
                throw ListenerViewCheck.missingLabel("Independent output error during Pause recovery")
            }
            let visible = labels.contains { $0.contains("Check Pause") }
            guard visible == shouldOfferCheck else { throw ListenerViewCheck.missingLabel("Check Pause for \(status), owner changed \(changedOwner)") }
        }
        let reading = try NativeSnapshot(json: JSONValue.object([
            "version": .uint(1), "state": snapshot.state, "queue": display["queue"],
            "flags": .object(["connected": .bool(true), "queue_stale": .bool(true)])
        ]).encoded())
        hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: reading),
                                         retainedQueue: snapshot.queueForDisplay(previous: nil))
        RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        let refreshing = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        guard refreshing.contains("Night Ferry"), refreshing.contains("Harbor Trio"), !refreshing.contains("Refreshing") else {
            throw ListenerViewCheck.missingLabel("The playing song and playlist during a control update: \(refreshing)")
        }
        let failedEntry = JSONValue.object(["id": .string("missing"), "path": .string("/fixture/missing.wav"),
                                            "status": .object(["state": .string("failed"), "code": .string("ASSET_INVALID")])])
        let failed = try NativeSnapshot(json: JSONValue.object([
            "version": .uint(1), "flags": .object(["connected": .bool(true), "attached": .bool(true)]),
            "state": .object(["source": .string("local_file"), "session_id": .string("fixture-session"),
                              "transport": .string("failed")]),
            "output_recovery": .string("Reconnect the headphones and choose an output."),
            "queue": .object(["entries": .array([failedEntry])]),
            "queue_status_labels": .object(["missing": .string("Couldn’t read this file")])
        ]).encoded())
        hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: failed))
        RunLoop.current.run(until: Date().addingTimeInterval(0.25))
        let failedText = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        _ = try ownedControlRect("listener-stop", in: window)
        for label in ["read this file", "Reconnect the headphones"] {
            guard failedText.contains(label) else { throw ListenerViewCheck.missingLabel("\(label) in \(failedText)") }
        }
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
        for field in ["playback unavailable", "removed this pairing", "Review Connection", "Playlist", "Signal"] {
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
        guard pending.contains("Joining Music Assistant"), pending.contains("Playlist"), !pending.contains("Review Connection") else {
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
            guard visible.contains("Playlist"), !visible.contains("Joining Music Assistant"), !visible.contains("Review Connection") else {
                throw ListenerViewCheck.missingLabel("An older Join should retire after Leave: \(visible)")
            }
        }
        window.setContentSize(NSSize(width: 520, height: 560))
        hosting.rootView = AccessibleListener(actions: NativeActions(store: store, snapshot: snapshot))
        RunLoop.current.run(until: Date().addingTimeInterval(0.15))
        let restored = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        guard restored.contains("Playlist"), restored.contains("Night Ferry"), !restored.contains("Midnight Tide") else {
            throw ListenerViewCheck.missingLabel("Local playlist after leaving the server in \(restored)")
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
        let signalFixture = fixture.deletingLastPathComponent().appendingPathComponent("listener-signal-path.json")
        let read = try JSONDecoder().decode(JSONValue.self, from: Data(contentsOf: signalFixture))
        let stateFixture = fixture.deletingLastPathComponent().appendingPathComponent("listener-signal-state.json")
        let signalState = try JSONDecoder().decode(JSONValue.self, from: Data(contentsOf: stateFixture))
        let signal = NSHostingView(rootView: ListenerSignalReadView(read: read, filename: "Night Ferry.wav", state: signalState))
        signal.sizingOptions = []
        window.contentView = signal
        window.setContentSize(NSSize(width: 360, height: 590))
        RunLoop.current.run(until: Date().addingTimeInterval(0.25))
        let signalLines = try recognizedText(in: signal).map(\.string)
        let signalText = signalLines.joined(separator: " ")
        for name in ["Equalizer", "Software volume"] {
            guard signalLines.contains(where: { $0.hasSuffix(name) && !$0.contains("→") }) else {
                throw ListenerViewCheck.missingLabel("Separate processing step for \(name) in \(signalLines)")
            }
        }
        guard signalLines.contains(where: { $0.contains("Calculated") && $0.contains("3 frames") }) else {
            throw ListenerViewCheck.missingLabel("Calculated processing delay in \(signalText)")
        }
        for label in ["INPUT", "PROCESSING", "OUTPUT", "Night Ferry.wav", "Equalizer", "ALSA client", "Technical details"] {
            guard signalText.localizedCaseInsensitiveContains(label) else { throw ListenerViewCheck.missingLabel("\(label) in \(signalText)") }
        }
        guard !signalText.localizedCaseInsensitiveContains("Compiled nodes") else {
            throw DraftError.invalid("Technical graph details should start collapsed.")
        }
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
        try verifyPlaybackTestControls(store: store, window: window)
        try capture(window.contentView!, name: "diagnostics")
        var closed = false
        store.close { closed = true }
        let deadline = Date().addingTimeInterval(5)
        while !closed && Date() < deadline { RunLoop.current.run(until: Date().addingTimeInterval(0.01)) }
        guard closed else { throw ListenerViewCheck.closeTimeout }
        print("PASS listener shows the recorded track, native controls and a failed file’s reason")
    }

    @MainActor
    private static func verifyPlaybackTestControls(store: ControllerStore, window: NSWindow) throws {
        func view(result: JSONValue?) throws -> some View {
            let snapshot = try NativeSnapshot(json: JSONValue.object([
                "version": .uint(1), "state": .object(["owner_id": .string("view-owner")]),
                "flags": .object(["connected": .bool(true), "diagnostic_read_available": .bool(true)]),
                "diagnostics": .object(["include_playback_test": .bool(result != nil),
                                        "playback_test": result ?? .null, "preview_available": .bool(true)])
            ]).encoded())
            return ScrollView {
                DiagnosticExportView(store: store, actions: NativeActions(store: store, snapshot: snapshot)).padding()
            }
        }
        let hosting = NSHostingView(rootView: try view(result: nil))
        hosting.sizingOptions = []
        window.contentMinSize = .zero
        window.contentView = hosting
        window.setContentSize(NSSize(width: 680, height: 540))
        RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        let empty = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        guard empty.contains("Include a playback test result"), !empty.contains("Choose playback-test") else {
            throw ListenerViewCheck.missingLabel("Optional playback test controls: \(empty)")
        }
        hosting.rootView = try view(result: .object(["outcome": .object(["failed": .string("OUTPUT_FAULT")]),
            "output_frames": .uint(17), "fixture_frames": .uint(32)]))
        RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        let loaded = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        guard loaded.contains("Choose playback-test"), loaded.contains("Failed"), loaded.contains("17 of 32 frames") else {
            throw ListenerViewCheck.missingLabel("Selected test result and frame counts: \(loaded)")
        }
        hosting.rootView = try view(result: .object(["fixture": .string("branch_impulse_v1"), "outcome": .string("passed"),
            "output_frames": .uint(11), "fixture_frames": .uint(8)]))
        RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        let graph = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        guard graph.contains("Public graph test"), graph.contains("8 input frames"), graph.contains("11 output frames") else {
            throw ListenerViewCheck.missingLabel("Public graph input and output: \(graph)")
        }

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
