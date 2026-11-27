// ABOUTME: Checks listener output choices through the real native store and a private Engine.
// ABOUTME: Uses only the specified virtual Core Audio device and keeps playback idle and muted.
import AppKit
import Foundation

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
        try checkProjection()
        _ = NSApplication.shared
        let store = ControllerStore()
        store.runtime = runtime
        store.executable = executable
        store.connectAutomatically()
        do {
            try checkOutput(store, uid: uid)
        } catch {
            try close(store)
            throw error
        }
        try close(store)
        print("PASS native output discovery" + (uid == nil ? " (virtual route check requires EARPH_TEST_VIRTUAL_UID)" : ", exact virtual route choice and restored output settings"))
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
        let ready = try wait(store) { $0.canDiscoverListenerOutputs && $0.root["host"]["kind"].string == "owned_running" }
        let actions = NativeActions(store: store, snapshot: ready)
        try require(actions.discoverListenerOutputs(), "Discovery must send a read.")
        let listed = try wait(store) { $0.canDiscoverListenerOutputs && $0.root["discovery"]["observation"]["kind"].string == "list" }
        try require(listed.state["output"] == .null && !listed.state["output_consented"].bool, "Discovery must not authorize audio.")
        try require(listed.listenerOutputs.allSatisfy { $0.ownerID == listed.state["owner_id"].string }, "Each device must belong to the displayed Engine.")
        guard let uid else { return }
        guard let device = listed.listenerOutputs.first(where: { $0.matches(endpoint: uid) }) else {
            throw DraftError.invalid("The Engine did not advertise the test virtual output.")
        }
        let choice = NativeActions(store: store, snapshot: listed)
        let stale = ListenerOutput(id: uid, name: device.name, ownerID: device.ownerID + "-previous")
        try require(!choice.chooseListenerOutput(stale), "A previous owner's row must be refused.")
        try require(store.error != nil, "An unavailable choice must give the listener a reason.")
        store.dismissError()
        try require(choice.chooseListenerOutput(device), "A click on the listed UID must submit a choice.")
        let chosen = try wait(store) { $0.canDiscoverListenerOutputs && $0.state["output_consented"].bool }
        try require(device.matches(endpoint: chosen.state["output"]["endpoint"].string) && chosen.state["muted"].bool && chosen.state["session_id"] == .null,
                    "One choice must approve this exact silent route.")
        try require(chosen.root["receipts"].array.contains { $0["method"].string == "output.choose" && $0["presentation"].string == "applied" },
                    "The Engine must confirm output.choose.")
        guard var restored = chosen.state["output"].object else { throw DraftError.invalid("Missing selected output.") }
        restored["profile_id"] = .string("restored-profile")
        restored["period_frames"] = .uint(128)
        try require(NativeActions(store: store, snapshot: chosen).command("control_edit", method: "output.select", fields: ["output": .object(restored)]),
                    "The test must install a different saved geometry.")
        let saved = try wait(store) { $0.canDiscoverListenerOutputs && $0.state["output"] == .object(restored) && !$0.state["output_consented"].bool }
        try require(NativeActions(store: store, snapshot: saved).chooseListenerOutput(device), "Clicking the saved device must confirm it.")
        let confirmed = try wait(store) { $0.canDiscoverListenerOutputs && $0.state["output_consented"].bool }
        try require(confirmed.state["output"] == .object(restored) && confirmed.state["session_id"] == .null && confirmed.state["muted"].bool,
                    "Choosing a saved route must preserve its identity, geometry and silence.")
    }

    @MainActor
    static func wait(_ store: ControllerStore, until predicate: (NativeSnapshot) -> Bool) throws -> NativeSnapshot {
        let deadline = Date().addingTimeInterval(15)
        while Date() < deadline {
            if let snapshot = store.snapshot, predicate(snapshot) { return snapshot }
            RunLoop.current.run(until: Date().addingTimeInterval(0.01))
        }
        throw DraftError.invalid("Timed out waiting for the listener. \(store.error ?? store.value("error").text)")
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
