// ABOUTME: Checks listener output choices through the real native store and a private Engine.
// ABOUTME: Uses only the specified virtual Core Audio device and keeps playback idle and muted.
import AppKit
import CoreAudio
import Foundation
import IOKit.audio
import SwiftUI

private struct LiveSignalPanel: View {
    @ObservedObject var store: ControllerStore

    var body: some View { ListenerSignal(actions: NativeActions(store: store, snapshot: store.snapshot)) }
}

@main
struct ListenerActionsTests {
    static func checkPlaylistProjection() throws {
        let entry: JSONValue = .object(["id": .string("q1"), "path": .string("/music/Original.flac"),
                                        "status": .object(["state": .string("ready"), "total_frames": .uint(144_000),
                                                           "format": .object(["sample_rate_hz": .uint(48_000)])])])
        let tags: JSONValue = .object(["q1": .object(["title": .string("Café"), "artist": .string("Ensemble")])])
        guard let track = QueueRow(entry, statuses: .null, tags: tags) else { throw DraftError.invalid("Missing queue row") }
        try require(track.kind == "FLAC" && track.album.isEmpty && track.durationSeconds == 3, "Use the file kind, known duration and supplied tags.")
        try require(track.matchesPlaylistFilter("ensemble") && track.matchesPlaylistFilter("caf") && !track.matchesPlaylistFilter("absent"),
                    "Filter titles and artists without changing the queue.")
        let pending: JSONValue = .object(["id": .string("q2"), "path": .string("/music/Next.aiff")])
        let album: JSONValue = .object(["q2": .object(["album": .string("At Sea")])])
        guard let next = QueueRow(pending, statuses: .null, tags: album) else { throw DraftError.invalid("Missing pending track") }
        try require(next.name == "Next.aiff" && next.duration == nil && next.album == "At Sea", "Show available tags while preparation is pending.")
        try require(next.matchesPlaylistFilter("sea") && next.matchesPlaylistFilter("AIFF"), "Include the album and file kind in the filter.")
    }

    @MainActor
    static func main() throws {
        guard CommandLine.arguments.count == 3 else {
            throw DraftError.invalid("Pass a fresh runtime and an absolute engine executable.")
        }
        let uid = ProcessInfo.processInfo.environment["EARPH_TEST_VIRTUAL_UID"]
        let runtime = CommandLine.arguments[1], executable = CommandLine.arguments[2]
        guard runtime.hasPrefix("/"), runtime.utf8.count <= 60, !FileManager.default.fileExists(atPath: runtime),
              executable.hasPrefix("/"), FileManager.default.isExecutableFile(atPath: executable) else {
            throw DraftError.invalid("Use a fresh short runtime and an existing engine executable.")
        }
        try checkPlaylistProjection()
        try checkProjection()
        try checkStartupOutput()
        try checkSignalBinding()
        _ = NSApplication.shared
        let store = ControllerStore()
        store.runtime = runtime + "-previous"
        store.requestListenerJoin()
        let originalJoin = store.listenerJoinRequest!
        store.requestListenerJoin()
        try require(store.listenerJoinRequest == originalJoin, "Two clicks must continue the same Join.")
        store.runtime = runtime
        try require(store.listenerJoinRequest == nil, "A Join must stay with its runtime.")
        store.requestListenerJoin()
        store.finishListenerJoin(originalJoin)
        guard let currentJoin = store.listenerJoinRequest, currentJoin != originalJoin else {
            throw DraftError.invalid("A late completion cancelled the next Join.")
        }
        store.finishListenerJoin(currentJoin)
        store.executable = executable
        store.connectAutomatically()
        do {
            try checkDelayedSignalRead(store)
            try checkOutput(store, uid: uid)
            try checkRemoveTrack(store)
            try checkDiagnosticExport(store)
            try checkProfileWindow(store)
            try checkOwnerRecovery(store)
        } catch {
            try close(store)
            throw error
        }
        try close(store)
        print("PASS native launch discovery" + (uid == nil ? " (virtual route check requires EARPH_TEST_VIRTUAL_UID)" : ", silent default selection and restored output settings"))
    }

    @MainActor
    static func checkDiagnosticExport(_ store: ControllerStore) throws {
        let snapshot = try wait(store) { $0.flag("control_edit_available") }
        try require(!snapshot.root["diagnostics"]["include_playback_test"].bool, "A new report must start with no attachment.")
        func select(_ snapshot: NativeSnapshot, path: String? = nil) {
            var fields: [String: JSONValue] = ["enabled": .bool(true), "owner": snapshot.state["owner_id"],
                "selection_revision": snapshot.root["diagnostics"]["selection_revision"]]
            if let path { fields["path"] = .string(path) }
            store.send("diagnostic_playback_test", fields: fields, captured: snapshot)
        }
        let fixture = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("fixtures/playback-test.json")
        let expected = try JSONDecoder().decode(JSONValue.self, from: Data(contentsOf: fixture))
        let destination = URL(fileURLWithPath: store.runtime).deletingLastPathComponent().appendingPathComponent("diagnostic-report")
        store.send("diagnostic_destination", fields: ["directory": .string(destination.path)])
        select(snapshot)
        let enabled = try wait(store) { $0.root["diagnostics"]["include_playback_test"].bool }
        select(enabled, path: fixture.path)
        let loaded = try wait(store) { $0.root["diagnostics"]["playback_test"] == expected && $0.flag("diagnostic_read_available") }
        NativeActions(store: store, snapshot: loaded).command("diagnostic_action", method: "diagnostics.preview",
                                                             fields: ["playback_test": expected])
        let preview = try wait(store) { $0.root["diagnostics"]["preview"] != .null }
        let report = preview.root["diagnostics"]["preview"]["report"]
        guard let bytes = report["bytes"].string.map({ Data($0.utf8) }) else { throw DraftError.invalid("Missing diagnostic preview bytes.") }
        let bundle = try JSONDecoder().decode(JSONValue.self, from: bytes)
        try require(bundle["test_inventory"]["reviewed_offline_render"] == expected, "Preview must show the selected playback result.")
        store.send("review_diagnostic_preview", captured: preview)
        let reviewed = try wait(store) { $0.flag("diagnostic_preview_reviewed") }
        NativeActions(store: store, snapshot: reviewed).command("diagnostic_action", method: "diagnostics.export",
            fields: ["directory": .string(destination.path), "expected_sha256": report["sha256"]])
        let fresh = try wait(store) {
            !$0.root["diagnostics"]["include_playback_test"].bool && $0.root["diagnostics"]["preview_available"].bool
                && FileManager.default.fileExists(atPath: destination.appendingPathComponent("manifest.json").path)
        }
        let saved = try Data(contentsOf: destination.appendingPathComponent("diagnostics.json"))
        try require(saved == bytes && !fresh.flag("diagnostic_preview_reviewed"), "Export must save the exact reviewed bytes and consume the attachment.")
    }

    @MainActor
    static func checkDelayedSignalRead(_ store: ControllerStore) throws {
        let captured = try wait(store) { $0.flag("diagnostic_read_available") }
        guard let generation = captured.root["generation"].uint else { throw DraftError.invalid("Missing render generation.") }
        try require(captured.root["diagnostics"]["signal_path"] == .null, "Start before any Signal read.")
        let deadline = Date().addingTimeInterval(30)
        while (store.value("generation").uint ?? 0) <= generation + 64 && Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.05))
        }
        try require((store.value("generation").uint ?? 0) > generation + 64, "The retained render must expire before opening Signal.")
        // A SwiftUI callback can still hold its original render when its diagnostic context never changed.
        let panel = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 360, height: 280),
                             styleMask: [.titled], backing: .buffered, defer: false)
        panel.contentView = NSHostingView(rootView: ListenerSignal(actions: NativeActions(store: store, snapshot: captured)))
        panel.orderFront(nil)
        defer { panel.orderOut(nil) }
        let result = try wait(store) { current in
            store.error != nil || current.root["diagnostics"]["signal_path"]["binding"]["owner_id"] == captured.state["owner_id"]
        }
        try require(store.error == nil, "The delayed Signal read failed: " + (store.error ?? ""))
        try require(result.state["session_id"] == captured.state["session_id"] && result.state["muted"] == captured.state["muted"],
                    "Reading Signal must preserve the playback session and mute state.")
    }

    @MainActor
    static func checkRemoveTrack(_ store: ControllerStore) throws {
        _ = try wait(store) { $0.flag("queue_edit_available") }
        let file = URL(fileURLWithPath: store.runtime).appendingPathComponent("Remove Me.wav")
        let original = Data([0x52, 0x49, 0x46, 0x46])
        try original.write(to: file, options: .withoutOverwriting)
        let other = URL(fileURLWithPath: store.runtime).appendingPathComponent("Keep Me.wav")
        try original.write(to: other, options: .withoutOverwriting)
        store.appendFiles([other, file])
        _ = try wait(store) { $0.flag("queue_edit_available") && $0.root["queue"]["entries"].array.contains { $0["path"].string == file.path } }
        let hosting = NSHostingView(rootView: ListenerView(store: store).environment(\.accessibilityEnabled, true))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1_280, height: 700),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }
        RunLoop.current.run(until: Date().addingTimeInterval(0.25))
        // NavigationSplitView installs its toolbar after the initial window layout.
        window.setContentSize(NSSize(width: 1_280, height: 700))
        RunLoop.current.run(until: Date().addingTimeInterval(0.15))
        func playlist(in view: NSView) -> NSTableView? {
            if let table = view as? NSTableView, table.tableColumns.contains(where: { $0.title == "Title" }) { return table }
            return view.subviews.lazy.compactMap(playlist).first
        }
        guard let table = playlist(in: hosting), table.numberOfRows == 2 else {
            throw DraftError.invalid("Expected both tracks in the playlist.")
        }
        // The second file becomes the first visible row when filtered.
        func filterField(in view: NSView) -> NSTextField? {
            if let field = view as? NSTextField, field.placeholderString == "Filter" { return field }
            return view.subviews.lazy.compactMap(filterField).first
        }
        guard let field = filterField(in: hosting), window.makeFirstResponder(field), let editor = field.currentEditor() as? NSTextView else {
            throw DraftError.invalid("The playlist filter must accept typing.")
        }
        editor.insertText("Remove Me", replacementRange: editor.selectedRange())
        _ = try wait(store) { _ in playlist(in: hosting)?.numberOfRows == 1 }
        guard let filteredTable = playlist(in: hosting) else { throw DraftError.invalid("No filtered playlist.") }
        filteredTable.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
        _ = try wait(store) { snapshot in
            let id = snapshot.root["queue"]["entries"].array.last?["id"].string
            return id != nil && store.trackSelection?.entryID == id
        }
        RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        try clickOwnedControl("listener-remove-track", in: window)
        _ = try wait(store) { !$0.flag("queue_stale") && !$0.root["queue"]["entries"].array.contains { $0["path"].string == file.path } }
        try require(store.trackSelection?.entryID == nil, "Clear the selection after removing its entry.")
        try require(store.value("queue")["entries"].array.contains { $0["path"].string == other.path }, "Keep the other row.")
        let remaining = try Data(contentsOf: file)
        try require(remaining == original, "Removing the playlist row must leave its file intact.")
        print("PASS selected a visible playlist row and removed it without deleting the file")
    }

    @MainActor
    static func checkProfileWindow(_ store: ControllerStore) throws {
        _ = try wait(store) { $0.flag("control_edit_available") }
        let profileID = "listener-evening"
        store.drafts["profile_fields"] = .object(["id": .string(profileID), "name": .string("Evening")])
        let hosting = NSHostingView(rootView: ListenerView(store: store).environment(\.accessibilityEnabled, true))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 520, height: 560),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }
        RunLoop.current.run(until: Date().addingTimeInterval(0.3))
        try clickOwnedControl("listener-profiles", in: window)
        _ = try wait(store) { $0.root["profiles"]["catalog"] != .null }
        guard let sheet = window.attachedSheet, let editor = sheet.contentView else {
            throw DraftError.invalid("Opening Profiles must present the native editor.")
        }
        try pressVisibleControl("Create Profile", in: editor, window: sheet)
        let saved = try wait(store) { $0.root["profiles"]["record"]["profile"]["id"].string == profileID }
        let selectedOutput = saved.state["output"]
        if selectedOutput != .null {
            let profileOutput = saved.root["profiles"]["record"]["profile"]["output"]
            try require(["backend", "route", "device_id"].allSatisfy { profileOutput[$0] == selectedOutput[$0] },
                        "A new profile must match the output already selected in the listener.")
        }
        try pressVisibleControl("Refresh Profiles", in: editor, window: sheet)
        _ = try wait(store) { snapshot in
            snapshot.root["profiles"]["catalog"]["entries"].array.contains { $0["id"].string == profileID }
        }
        try pressVisibleControl("Done", in: editor, window: sheet)
        _ = try wait(store) { _ in window.attachedSheet == nil }
        print("PASS listener opens Profiles, creates a saved profile, refreshes its catalog and returns to playback")
    }

    @MainActor
    static func checkOwnerRecovery(_ store: ControllerStore) throws {
        let original = try wait(store) { $0.flag("connected") && $0.root["host"]["kind"].string == "owned_running" }
        let hosting = NSHostingView(rootView: ListenerView(store: store).environment(\.accessibilityEnabled, true))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 520, height: 560),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }
        let quit = Process()
        quit.executableURL = URL(fileURLWithPath: store.executable).deletingLastPathComponent().appendingPathComponent("earph")
        quit.arguments = ["--runtime", store.runtime, "quit"]
        quit.standardOutput = FileHandle.nullDevice
        try quit.run()
        _ = try wait(store) { _ in !quit.isRunning }
        try require(quit.terminationStatus == 0, "The test-owned engine must accept Quit.")
        _ = try wait(store) { !$0.flag("connected") && !$0.flag("busy") }
        RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        try pressVisibleControl("Reconnect", in: hosting, window: window)
        let recovered = try wait(store) { $0.flag("queue_edit_available") && $0.state["owner_id"] != original.state["owner_id"] }
        try require(recovered.state["muted"].bool && recovered.state["session_id"] == .null,
                    "Reconnect must restore a silent, idle engine.")
        print("PASS visible listener reconnects its private engine")
    }

    static func checkStartupOutput() throws {
        try require(ListenerOutputStartup.isSpeakerTerminal(kAudioStreamTerminalTypeSpeaker)
                    && ListenerOutputStartup.isSpeakerTerminal(UInt32(OUTPUT_SPEAKER))
                    && !ListenerOutputStartup.isSpeakerTerminal(UInt32(OUTPUT_HEADPHONES)),
                    "Recognize both built-in speaker terminal codes and exclude the headphone terminal.")
        func snapshot(_ devices: [String], complete: Bool = true, edits: [String: JSONValue] = [:]) throws -> NativeSnapshot {
            var state: [String: JSONValue] = ["owner_id": .string("owner"), "transport": .string("idle"), "muted": .bool(true)]
            state.merge(edits) { _, new in new }
            let rows = devices.map { uid in JSONValue.object(["endpoint": .string(uid), "selection": .object([
                "backend": .string("core_audio"), "endpoint": .string(uid)])]) }
            return try NativeSnapshot(json: JSONValue.object(["version": .uint(1), "state": .object(state), "runtime": .string("/private/test"),
                "flags": .object(["connected": .bool(true), "control_edit_available": .bool(true)]),
                "capabilities": .object(["devices": .object(["backends": .array([.string("core_audio")])])]),
                "discovery": .object(["owner_id": .string("owner"), "backend": .string("core_audio"),
                    "observation": .object(["kind": .string("list"), "complete": .bool(complete), "devices": .array(rows)])])]).encoded())
        }
        let savedRoute: JSONValue = .object(["endpoint": .string("Vestri"), "backend": .string("core_audio"),
            "route": .string("system"), "volume_mode": .string("software"), "fidelity": .string("compatible_conversion")])
        let saved = try snapshot(["Vestri"], edits: ["output": savedRoute])
        let unplugged = try snapshot(["headset"], edits: ["output": savedRoute])
        let duplicate = try snapshot(["Vestri", "Vestri"], edits: ["output": savedRoute])
        let faulted = try snapshot(["Vestri"], edits: ["output": savedRoute, "error": .string("OUTPUT_FAULT")])
        try require(saved.namedJoinOutput?.name == "Vestri" && saved.namedJoinOutput?.matches(saved) == true,
                    "Join may name the saved device when the current inventory confirms it.")
        try require(unplugged.namedJoinOutput == nil && duplicate.namedJoinOutput == nil && faulted.namedJoinOutput == nil,
                    "A missing, ambiguous or faulted route requires an output choice.")
        let devices = try snapshot(["speakers", "headset"])
        try require(devices.startupOutput(defaultUID: { "headset" }, isBuiltInSpeaker: { $0.id == "speakers" })?.id == "headset",
                    "Follow the default output, even if speakers are listed first.")
        try require(devices.startupOutput(defaultUID: { "unavailable" }, isBuiltInSpeaker: { _ in true }) == nil,
                    "An absent reported default must not choose a different device.")
        let speakers = try snapshot(["speakers"])
        enum DefaultDeviceError: Error { case unreadable }
        try require(speakers.startupOutput(defaultUID: { throw DefaultDeviceError.unreadable }, isBuiltInSpeaker: { _ in true }) == nil,
                    "A failed default device lookup must leave the sole built-in speakers available for manual selection.")
        try require(speakers.startupOutput(defaultUID: { nil }, isBuiltInSpeaker: { _ in true })?.id == "speakers",
                    "A complete list containing only built-in speakers can supply the missing default.")
        try require(speakers.startupOutput(defaultUID: { nil }, isBuiltInSpeaker: { _ in false }) == nil,
                    "A lone external output still requires a choice.")
        let partial = try snapshot(["speakers"], complete: false)
        try require(partial.startupOutput(defaultUID: { nil }, isBuiltInSpeaker: { _ in true }) == nil,
                    "A partial list cannot establish the sole speaker output.")
        try require(devices.startupOutput(defaultUID: { nil }, isBuiltInSpeaker: { _ in true }) == nil,
                    "An ambiguous list requires a manual choice.")
        for edits: [String: JSONValue] in [["output": .object(["endpoint": .string("saved")])],
            ["session_id": .string("active")], ["source": .string("local_file")], ["transport": .string("preparing")]] {
            let changed = try snapshot(["headset"], edits: edits)
            try require(changed.startupOutput(defaultUID: { "headset" }, isBuiltInSpeaker: { _ in false }) == nil,
                        "An active session or saved output must keep its route.")
        }
    }

    static func checkSignalBinding() throws {
        let binding: [String: JSONValue] = ["owner_id": .string("owner"), "zone_id": .string("zone"),
            "session_id": .string("session"), "epochs": .object(["session": .uint(1), "stream": .uint(2)]),
            "graph_epoch": .uint(3), "device_epoch": .uint(4), "event_sequence": .uint(8)]
        let path = JSONValue.object(["binding": .object(binding), "report": .object(["schema_version": .uint(1)])])
        func snapshot(_ edits: [String: JSONValue] = [:]) throws -> NativeSnapshot {
            var state = binding
            state["active_entry_id"] = .string("song-a")
            state.merge(edits) { _, value in value }
            return try NativeSnapshot(json: JSONValue.object(["version": .uint(1), "state": .object(state),
                "flags": .object(["connected": .bool(true)]), "diagnostics": .object(["signal_path": path])]).encoded())
        }
        let playing = try snapshot()
        guard let context = ListenerSignalContext(playing) else { throw DraftError.invalid("Missing signal context.") }
        try require(context.currentRead(in: playing, since: 8) == path, "The current track must show its measured signal.")
        for key in ["owner_id", "zone_id", "session_id", "epochs", "device_epoch", "graph_epoch", "active_entry_id"] {
            let value: JSONValue = key == "epochs" ? .object(["session": .uint(1), "stream": .uint(9)]) :
                (binding[key]?.uint == nil ? .string("another") : .uint(9))
            let changed = try snapshot([key: value])
            try require(context.currentRead(in: changed, since: 8) == nil, "The previous signal must disappear after \(key) changes.")
        }
        let next = try snapshot(["active_entry_id": .string("song-b"), "event_sequence": .uint(9)])
        try require(ListenerSignalContext(next)?.currentRead(in: next, since: 9) == nil,
                    "A gapless track change must hide the old read even when the stream epochs match.")
        let progress = try snapshot(["event_sequence": .uint(20)])
        try require(ListenerSignalContext(progress) == context && context.currentRead(in: progress, since: 8) == path,
                    "Progress events must preserve the track's valid read.")
        let opening = try snapshot(["source": .string("local_file"), "active_entry_id": .string("song-b"),
                                    "playback": .object(["source_entry_id": .string("song-a")])])
        try require(ListenerSignalContext(opening) == nil, "Wait for the next track's own playback observations.")
    }

    static func checkProjection() throws {
        func row(_ uid: String, selection: String, backend: String = "core_audio") -> JSONValue {
            .object(["endpoint": .string(uid), "display_name": .string("Headphones"),
                     "selection": .object(["endpoint": .string(selection), "backend": .string(backend)])])
        }
        func inventory(owner: String) throws -> NativeSnapshot {
            let snapshot = JSONValue.object([
                "version": .uint(1), "flags": .object(["connected": .bool(true), "control_edit_available": .bool(true)]),
                "state": .object(["owner_id": .string("owner")]),
                "capabilities": .object(["devices": .object(["backends": .array([.string("core_audio")])])]),
                "discovery": .object(["owner_id": .string(owner), "backend": .string("core_audio"),
                    "observation": .object(["kind": .string("list"), "complete": .bool(false), "devices": .array([
                        row("first", selection: "first"), row("second", selection: "second"),
                        row("renamed", selection: "absent"), row("alsa", selection: "alsa", backend: "alsa"),
                        row("Caf\u{e9}", selection: "Cafe\u{301}")])])])])
            return try NativeSnapshot(json: snapshot.encoded())
        }
        let listed = try inventory(owner: "owner")
        try require(listed.listenerOutputs.map(\.id) == ["first", "second"], "Rows with the same display name must preserve their distinct Core Audio UIDs.")
        try require(listed.listenerOutputNotice != nil, "An incomplete inventory must explain why some devices are missing.")
        let stale = try inventory(owner: "previous")
        try require(stale.listenerOutputs.isEmpty, "A different owner's device list must not enable a choice.")
    }

    @MainActor
    static func checkOutput(_ store: ControllerStore, uid: String?) throws {
        _ = try wait(store) { $0.canDiscoverListenerOutputs && $0.root["host"]["kind"].string == "owned_running" }
        var startup = ListenerOutputStartup()
        startup.update(store: store, defaultUID: { uid }, isBuiltInSpeaker: { _ in false })
        let listed = try wait(store) { $0.canDiscoverListenerOutputs && $0.root["discovery"]["observation"]["kind"].string == "list" }
        try require(listed.state["output"] == .null && !listed.state["output_consented"].bool, "Discovery must not authorize audio.")
        try require(listed.listenerOutputs.allSatisfy { $0.ownerID == listed.state["owner_id"].string }, "Each device must belong to the displayed Engine.")
        guard let uid else { return }
        guard let device = listed.listenerOutputs.first(where: { $0.matches(endpoint: uid) }) else {
            throw DraftError.invalid("The Engine did not advertise the test virtual output.")
        }
        guard let virtual = try AudioHardwareSystem.shared.device(forUID: uid),
              device.matches(endpoint: try virtual.uid), try virtual.transportType == kAudioDeviceTransportTypeVirtual else {
            throw DraftError.invalid("The startup choice test requires a virtual Core Audio output.")
        }
        let choice = NativeActions(store: store, snapshot: listed)
        let stale = ListenerOutput(id: uid, name: device.name, ownerID: device.ownerID + "-previous")
        try require(!choice.chooseListenerOutput(stale), "A previous owner's row must be refused.")
        try require(store.error != nil, "An unavailable choice must give the listener a reason.")
        store.dismissError()
        startup.update(store: store, defaultUID: { uid }, isBuiltInSpeaker: { _ in false })
        let chosen = try wait(store) { $0.canDiscoverListenerOutputs && $0.state["output_consented"].bool }
        try require(device.matches(endpoint: chosen.state["output"]["endpoint"].string) && chosen.state["muted"].bool
                    && chosen.state["session_id"] == .null && chosen.root["queue"]["entries"].array.isEmpty,
                    "Startup must select the virtual default before any tracks without starting playback.")
        try require(chosen.root["receipts"].array.contains { $0["method"].string == "output.choose" && $0["presentation"].string == "applied" },
                    "The Engine must confirm output.choose.")
        let panel = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 360, height: 360),
                             styleMask: [.titled], backing: .buffered, defer: false)
        panel.contentView = NSHostingView(rootView: LiveSignalPanel(store: store))
        panel.orderFront(nil)
        defer { panel.orderOut(nil) }
        let observed = try wait(store) { snapshot in
            snapshot.canDiscoverListenerOutputs && snapshot.root["diagnostics"]["signal_path"]["binding"]["device_epoch"] == chosen.state["device_epoch"]
        }
        guard var restored = chosen.state["output"].object else { throw DraftError.invalid("Missing selected output.") }
        restored["profile_id"] = .string("restored-profile")
        restored["period_frames"] = .uint(128)
        restored["fidelity"] = .string("strict_preservation")
        try require(NativeActions(store: store, snapshot: observed).command("control_edit", method: "output.select", fields: ["output": .object(restored)]),
                    "The test must install a different saved geometry.")
        let saved = try wait(store) { snapshot in
            snapshot.canDiscoverListenerOutputs && snapshot.state["output"] == .object(restored) && !snapshot.state["output_consented"].bool
                && snapshot.state["device_epoch"] != chosen.state["device_epoch"]
                && snapshot.root["diagnostics"]["signal_path"]["binding"]["device_epoch"] == snapshot.state["device_epoch"]
        }
        try require(NativeActions(store: store, snapshot: saved).chooseListenerOutput(device), "Clicking the saved device must confirm it.")
        let confirmed = try wait(store) { $0.canDiscoverListenerOutputs && $0.state["output_consented"].bool }
        try require(confirmed.state["output"] == .object(restored) && confirmed.state["session_id"] == .null && confirmed.state["muted"].bool,
                    "Choosing a saved route must preserve its strict fidelity, identity, geometry and silence.")
    }

    @MainActor
    static func wait(_ store: ControllerStore, line: Int = #line, until predicate: (NativeSnapshot) -> Bool) throws -> NativeSnapshot {
        let deadline = Date().addingTimeInterval(15)
        while Date() < deadline {
            if let snapshot = store.snapshot, predicate(snapshot) { return snapshot }
            RunLoop.current.run(until: Date().addingTimeInterval(0.01))
        }
        throw DraftError.invalid("Timed out waiting for the listener at test line \(line). \(store.error ?? store.value("error").text)")
    }

    @MainActor
    static func close(_ store: ControllerStore) throws {
        var closed = false
        store.close { closed = true }
        let deadline = Date().addingTimeInterval(15)
        while !closed && Date() < deadline { RunLoop.current.run(until: Date().addingTimeInterval(0.01)) }
        try require(closed, "The listener must retire its private Engine.")
    }

    static func require(_ value: Bool, _ message: String) throws {
        if !value { throw DraftError.invalid(message) }
    }
}
