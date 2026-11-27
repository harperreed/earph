// ABOUTME: Renders only the owned SwiftUI view in a standard in-process AppKit window.
// ABOUTME: Retains native screenshots without screen capture, accessibility grants, or general clipboard access.
import AppKit
import SwiftUI

@main
struct ViewPresentationTests {
    @MainActor
    static func main() throws {
        guard CommandLine.arguments.count == 3 else { throw ViewCheckFailure.message("usage: view-presentation-tests NEW_ABSOLUTE_PNG_PATH CAPTURED_SIGNAL_PATHS") }
        let path = CommandLine.arguments[1]
        guard path.hasPrefix("/"), !FileManager.default.fileExists(atPath: path) else { throw ViewCheckFailure.message("Use a new absolute PNG path") }
        _ = NSApplication.shared
        try readCompiledPaths(at: URL(fileURLWithPath: CommandLine.arguments[2]))
        try changeProfileSelection()
        try pressPreparedProfile()
        try readFirstPairingGuide()
        try pressServerJoin()
        try pressServerQueueControls()
        try pressServerPlaybackControls()
        let store = ControllerStore()
        let deadline = Date().addingTimeInterval(5)
        while store.snapshot == nil && Date() < deadline { RunLoop.current.run(until: Date().addingTimeInterval(0.01)) }
        guard store.snapshot != nil else { throw ViewCheckFailure.message("No actual Rust snapshot") }
        guard !store.flag("attached"), store.value("queue") == .null,
              store.error == nil, store.value("error") == .null else {
            throw ViewCheckFailure.message("The presentation fixture must contain no connected owner, queue, or private error")
        }
        let hosting = NSHostingView(rootView: ContentView(store: store))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1040, height: 760), styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        window.title = "Earph Native Presentation Test"
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        RunLoop.current.run(until: Date().addingTimeInterval(0.25))
        hosting.layoutSubtreeIfNeeded()
        guard let bitmap = hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds) else { throw ViewCheckFailure.message("Owned SwiftUI view cannot cache its display") }
        hosting.cacheDisplay(in: hosting.bounds, to: bitmap)
        guard let png = bitmap.representation(using: .png, properties: [:]) else { throw ViewCheckFailure.message("Owned view PNG encoding failed") }
        try png.write(to: URL(fileURLWithPath: path), options: .withoutOverwriting)
        var closed = false
        store.close { closed = true }
        let closeDeadline = Date().addingTimeInterval(5)
        while !closed && Date() < closeDeadline { RunLoop.current.run(until: Date().addingTimeInterval(0.01)) }
        guard closed else { throw ViewCheckFailure.message("Owned view controller cleanup timed out") }
        window.orderOut(nil)
        print("PASS owned ContentView construction and controller cleanup; diagnostic PNG: \(path)")
    }
    @MainActor
    static func readFirstPairingGuide() throws {
        let view = FirstPairingInstructions(
            client: URL(fileURLWithPath: "/Test/Earph.app/Contents/MacOS/earph"),
            runtime: "/Test/Music Room", keychain: URL(fileURLWithPath: "/Test/Music.keychain-db")
        )
        let hosting = NSHostingView(rootView: view.padding())
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 800, height: 600),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }
        RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        let text = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        for word in ["sendspin init", "sendspin token", "sendspin pair", "Music.keychain-db",
                     "Music Room", "8927/sendspin", "permanent secret", "Read paired servers"]
            where !text.localizedCaseInsensitiveContains(word) {
            throw ViewCheckFailure.message("Missing \(word) in first-pair instructions: \(text)")
        }
        print("PASS first-time pairing instructions show the packaged CLI, current store and return to the desktop")
    }

    @MainActor
    static func readCompiledPaths(at url: URL) throws {
        let evidence = try JSONDecoder().decode(JSONValue.self, from: Data(contentsOf: url))
        let expectations = [
            "fixed_rate_eq": ["Compiled nodes", "Linear gain: 0.5", "Bypass: on", "Path latency: 3 frames", "Integer native output"],
            "resampling_and_eq": [
                "Compiled nodes", "Not observed", "Authored graph node", "None by quantization policy",
                "Stage 1 processes 48000 Hz", "Stage 2 resamples 48000 Hz", "Stage 3 resamples 44100 Hz",
                "Stage 4 processes 48000 Hz", "Float64", "Converter delay 117 output frames",
                "Converter delay 139 output frames", "Tail 293 frames"
            ]
        ]
        for (graph, labels) in expectations {
            guard let resolved = evidence["cases"].array.first(where: { $0["graph"].string == graph })?["resolved"] else {
                throw ViewCheckFailure.message("Missing recorded path for \(graph)")
            }
            let read = JSONValue.object(["report": .object(["resolved": resolved])])
            let hosting = NSHostingView(rootView: SignalPathView(read: read).padding())
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1000, height: 690),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            window.contentView = hosting
            window.makeKeyAndOrderFront(nil)
            defer { window.orderOut(nil) }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            let text = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
            for label in labels where !text.localizedCaseInsensitiveContains(label) {
                throw ViewCheckFailure.message("Missing \(label) in \(graph) inspector: \(text)")
            }
        }
        print("PASS compiled path details and unavailable reasons rendered from both recorded owner paths")
    }

    @MainActor
    static func changeProfileSelection() throws {
        var selected: String? = "phones"
        let original = JSONValue.object(["id": .string("phones")])
        var loaded = original
        var admitted = false
        var calls = 0
        let binding = profileSelection(Binding(get: { selected }, set: { selected = $0 }),
                                       loaded: Binding(get: { loaded }, set: { loaded = $0 })) {
            calls += 1
            return admitted
        }
        binding.wrappedValue = "speakers"
        guard selected == "phones", loaded == original, calls == 1 else {
            throw ViewCheckFailure.message("A refused discard changed the selected profile or loaded draft")
        }
        admitted = true
        binding.wrappedValue = "speakers"
        binding.wrappedValue = "speakers"
        binding.wrappedValue = "phones"
        guard selected == "phones", loaded == .null, calls == 3 else {
            throw ViewCheckFailure.message("Every row change must discard its preparation once")
        }
        print("PASS profile selection changes only after its discard is admitted")
    }

    @MainActor
    static func pressPreparedProfile() throws {
        func reference(_ id: String, revision: UInt64 = 1, digest: String = "a") -> JSONValue {
            .object(["id": .string(id), "revision": .uint(revision),
                     "profile_sha256": .string(String(repeating: digest, count: 64))])
        }
        let saved = reference("phones")
        let prepared: JSONValue = .object(["token": .string("prepared-1"), "preview": .object([
            "graph_hash": .string("graph-1"), "profile_application": .object(["profile": saved])])])
        let selections: [JSONValue] = [saved, reference("speakers"), reference("phones", revision: 2),
                                       reference("phones", digest: "b"), .null]
        for selected in selections {
            var sent = [[String: JSONValue]]()
            let button = ApplyPreparedProfileButton(prepared: prepared, selected: selected) { sent.append($0) }
            let hosting = NSHostingView(rootView: button.fixedSize())
            let window = NSWindow(contentRect: NSRect(origin: .zero, size: hosting.fittingSize),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            window.contentView = hosting
            window.makeKeyAndOrderFront(nil)
            defer { window.orderOut(nil) }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            let rect = hosting.convert(hosting.bounds, to: nil)
            try clickOwnedWindow(window, at: NSPoint(x: rect.midX, y: rect.midY))
            let expected: [[String: JSONValue]] = selected == saved ? [
                ["id": saved["id"], "expected_profile_revision": saved["revision"],
                 "profile_sha256": saved["profile_sha256"], "token": .string("prepared-1"),
                 "graph_hash": .string("graph-1")]
            ] : []
            guard sent == expected else {
                throw ViewCheckFailure.message("Apply sent an unexpected profile command for selection " + selected.text)
            }
        }
        print("PASS native Apply requires the selected profile ID, revision and digest")
    }

    @MainActor
    static func pressServerJoin() throws {
        for available in [true, false] {
            let snapshot = try NativeSnapshot(json: """
            {"version":1,"basis_token":"displayed-owner","flags":{"join_sendspin_available":\(available)}}
            """)
            var sent = [JSONValue]()
            let button = ServerJoinButton(snapshot: snapshot) { kind in sent.append(snapshot.action(kind)) }
            let hosting = NSHostingView(rootView: button.fixedSize())
            let window = NSWindow(contentRect: NSRect(origin: .zero, size: hosting.fittingSize),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            window.contentView = hosting
            window.makeKeyAndOrderFront(nil)
            defer { window.orderOut(nil) }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            hosting.layoutSubtreeIfNeeded()
            guard sent.isEmpty else { throw ViewCheckFailure.message("Rendering sent a Join request") }
            let rect = hosting.convert(hosting.bounds, to: nil)
            try clickOwnedWindow(window, at: NSPoint(x: rect.midX, y: rect.midY))
            let expected: [JSONValue] = available ? [
                .object(["version": .uint(1), "kind": .string("join_sendspin"), "basis_token": .string("displayed-owner")])
            ] : []
            guard sent == expected else { throw ViewCheckFailure.message("Unexpected Join request: \(sent)") }
        }
        print("PASS native Join clicks use the displayed eligibility and owner basis")
    }

    @MainActor
    static func pressServerQueueControls() throws {
        let snapshot = try NativeSnapshot(json: """
        {"version":1,"flags":{"control_edit_available":true},"basis_token":"visible-owner",
         "state":{"source":"sendspin","session_id":"current","sendspin_playback":{
         "upstream":{"controller":true,"commands":["next","seek"],"seek_max_ms":1000}}}}
        """)
        var sent = [JSONValue]()
        let view = ServerQueueControls(snapshot: snapshot) { sent.append($0) }
        let hosting = NSHostingView(rootView: view)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 520, height: 140),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }
        RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        hosting.layoutSubtreeIfNeeded()

        func positionField(in view: NSView) -> NSTextField? {
            if let field = view as? NSTextField, field.isEditable { return field }
            return view.subviews.lazy.compactMap { positionField(in: $0) }.first
        }
        guard let field = positionField(in: hosting) else {
            throw ViewCheckFailure.message("The server position field did not render")
        }
        let fieldRect = field.convert(field.bounds, to: nil)
        let row = hosting.convert(hosting.bounds, to: nil)
        for x in [(row.minX + fieldRect.minX) / 2, (fieldRect.maxX + row.maxX) / 2] {
            try clickOwnedWindow(window, at: NSPoint(x: x, y: fieldRect.midY))
        }
        guard sent == [
            .object(["method": .string("sources.sendspin.command"), "command": .string("next")]),
            .object(["method": .string("sources.sendspin.command"), "command": .string("seek"), "position_ms": .uint(0)])
        ] else { throw ViewCheckFailure.message("The server queue buttons sent unexpected commands: \(sent)") }
        print("PASS owned SwiftUI Next and Seek clicks submit only server controls")
    }

    @MainActor
    static func pressServerPlaybackControls() throws {
        for (phase, offers, editable, expected) in [
            ("streaming", #"["play","pause"]"#, true, ["play", "pause"]),
            ("awaiting_stream", #"["play"]"#, true, ["play"]),
            ("reconnecting", "[]", true, []),
            ("streaming", #"["play","pause"]"#, false, [])
        ] {
            let snapshot = try NativeSnapshot(json: """
            {"version":1,"flags":{"control_edit_available":\(editable)},"state":{"source":"sendspin",
             "session_id":"owned","sendspin_playback":{"phase":"\(phase)","upstream":{
             "controller":true,"commands":\(offers),"seek_max_ms":null}}}}
            """)
            var sent = [JSONValue]()
            let buttons = HStack(spacing: 0) {
                ServerPlaybackButton(snapshot: snapshot, pause: false) { sent.append($0) }.frame(width: 160)
                ServerPlaybackButton(snapshot: snapshot, pause: true) { sent.append($0) }.frame(width: 160)
            }.fixedSize()
            let hosting = NSHostingView(rootView: buttons)
            let window = NSWindow(contentRect: NSRect(origin: .zero, size: hosting.fittingSize),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            window.contentView = hosting
            window.makeKeyAndOrderFront(nil)
            defer { window.orderOut(nil) }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            hosting.layoutSubtreeIfNeeded()
            let row = hosting.convert(hosting.bounds, to: nil)
            for x in [row.width / 4, 3 * row.width / 4] {
                try clickOwnedWindow(window, at: NSPoint(x: row.minX + x, y: row.midY))
            }
            guard sent == expected.map({ .object(["method": .string("sources.sendspin.command"), "command": .string($0)]) }) else {
                throw ViewCheckFailure.message("Unexpected server playback commands for \(phase): \(sent)")
            }
        }
        print("PASS native server Play and Pause clicks follow the offer through hold and disconnect")
    }
}

enum ViewCheckFailure: Error { case message(String) }
