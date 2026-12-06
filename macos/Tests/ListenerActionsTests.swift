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
        try checkJoinTarget()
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
        } catch {
            try close(store)
            throw error
        }
        try close(store)
        print("PASS receiver output discovery" + (uid == nil ? " (virtual route check requires EARPH_TEST_VIRTUAL_UID)" : ", silent explicit output selection and restored output settings"))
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

    static func checkStartupOutput() throws {
        try require(ListenerOutputStartup.isSpeakerTerminal(kAudioStreamTerminalTypeSpeaker)
                    && ListenerOutputStartup.isSpeakerTerminal(UInt32(OUTPUT_SPEAKER))
                    && !ListenerOutputStartup.isSpeakerTerminal(UInt32(OUTPUT_HEADPHONES)),
                    "Recognize both built-in speaker terminal codes and exclude the headphone terminal.")
        func snapshot(_ devices: [String], complete: Bool = true, editable: Bool = true, edits: [String: JSONValue] = [:]) throws -> NativeSnapshot {
            var state: [String: JSONValue] = ["owner_id": .string("owner"), "transport": .string("idle"), "muted": .bool(true)]
            state.merge(edits) { _, new in new }
            let rows = devices.map { uid in JSONValue.object(["endpoint": .string(uid), "selection": .object([
                "backend": .string("core_audio"), "endpoint": .string(uid)])]) }
            return try NativeSnapshot(json: JSONValue.object(["version": .uint(1), "state": .object(state), "runtime": .string("/private/test"),
                "flags": .object(["connected": .bool(true), "control_edit_available": .bool(editable)]),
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
        try require(saved.suggestedJoinOutput?.id == "Vestri", "Suggest the saved connected output before the system default.")
        try require(unplugged.suggestedJoinOutput == nil && duplicate.suggestedJoinOutput == nil && faulted.suggestedJoinOutput == nil,
                    "A missing, ambiguous or faulted saved route requires an output choice.")
        for source in ["sendspin", "local_file"] {
            let active = try snapshot(["speakers"], edits: ["source": .string(source), "session_id": .string("active")])
            let device = active.listenerOutputs[0]
            try require(active.canDiscoverListenerOutputs && !active.canChooseListenerOutput
                        && active.listenerOutputConfiguration(for: device) == nil,
                        "Discovery may continue during playback, but changing the output requires leaving the session.")
        }
        let retry = try snapshot(["speakers"], edits: ["transport": .string("failed")])
        try require(retry.canChooseListenerOutput && retry.listenerOutputConfiguration(for: retry.listenerOutputs[0]) != nil,
                    "An idle receiver must allow output repair after a failed stream.")
        let refreshing = try snapshot(["headset"], editable: false)
        try require(refreshing.startupOutput(defaultUID: { "headset" }, isBuiltInSpeaker: { _ in false })?.id == "headset"
                    && !refreshing.canChooseListenerOutput, "Background reads must preserve the suggested output.")
        let previous = try snapshot([], edits: ["software_gain_db": .int(-70)])
        let reset = try snapshot([], edits: ["software_gain_db": .int(-40)])
        let quieter = try snapshot([], edits: ["software_gain_db": .int(-80)])
        try require(ListenerJoin.exceedsGainCeiling(-70, on: reset), "Keep a louder replacement muted until its gain is safe.")
        try require(!ListenerJoin.exceedsGainCeiling(-70, on: quieter), "Keep a newer, quieter mixer choice.")
        try require(!ListenerJoin.exceedsGainCeiling(-70, on: previous), "Confirm the previous gain at an unchanged level.")
        func mixer(_ gain: Int64, output: JSONValue = .null) throws -> NativeSnapshot {
            try snapshot(["Vestri"], edits: ["software_gain_db": .int(gain), "output": output, "output_consented": .bool(true),
                "volume_policy": .object(["software_cap_db": .int(-10)])])
        }
        let oldMixer = try mixer(-70, output: savedRoute)
        let resetMixer = try mixer(-40, output: savedRoute)
        let quieterMixer = try mixer(-80, output: savedRoute)
        try require(ListenerJoin.gainToRestore(-70, previous: oldMixer, starting: resetMixer, current: resetMixer) == -70,
                    "Restore the quieter previous level on the same confirmed output.")
        try require(ListenerJoin.gainToRestore(-70, previous: oldMixer, starting: resetMixer, current: quieterMixer) == nil,
                    "Preserve a newer quieter gain instead of raising it.")
        try require(ListenerJoin.gainToRestore(-70, previous: oldMixer, starting: resetMixer, current: try mixer(-40)) == nil,
                    "A changed output requires muted review instead of a mixer edit.")
        let muted = try snapshot([], edits: ["listener_muted": .bool(true)])
        let silent = try snapshot([], edits: ["software_gain_zero": .bool(true)])
        try require(ListenerJoin.requestedSilence(muted) && ListenerJoin.requestedSilence(silent)
                    && !ListenerJoin.requestedSilence(reset), "Carry both mute and exact zero across the switch.")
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

    static func checkJoinTarget() throws {
        let server = "ws://127.0.0.1:8927/sendspin"
        let target = ListenerJoinTarget(runtime: "/receiver", keychain: "/private-fixture", catalog: "read",
                                        server: server, identity: "first")
        func snapshot(runtime: String, serverKey: String) throws -> NativeSnapshot {
            try NativeSnapshot(json: JSONValue.object(["version": .uint(1), "flags": .object([:]),
                "runtime": .string(runtime), "paired_setup": .object(["owned_target": .object([
                    "server": .string(server), "server_key": .string(serverKey)])])]).encoded())
        }
        try require(target.matches(snapshot(runtime: "/receiver", serverKey: "first")), "Recognize the paired receiver.")
        try require(!target.matches(snapshot(runtime: "/other", serverKey: "first")), "Reject a different receiver runtime.")
        try require(!target.matches(snapshot(runtime: "/receiver", serverKey: "second")), "Reject a different server identity.")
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
        let actions = NativeActions(store: store, snapshot: store.snapshot)
        try require(actions.discoverListenerOutputs(), "The output picker must discover available devices.")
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
        try require(choice.chooseListenerOutput(device), "An explicit device choice must select the virtual output.")
        let chosen = try wait(store) { $0.canDiscoverListenerOutputs && $0.state["output_consented"].bool }
        try require(device.matches(endpoint: chosen.state["output"]["endpoint"].string) && chosen.state["muted"].bool
                    && chosen.state["session_id"] == .null && chosen.root["queue"]["entries"].array.isEmpty,
                    "Selecting a virtual output must preserve silence and leave the session idle.")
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
