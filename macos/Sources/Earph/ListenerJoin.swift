// ABOUTME: Connects one listener request to the exact server read from its selected Keychain.
// ABOUTME: Launches the paired receiver and confirms the current output before joining Sendspin.
import Foundation

struct ListenerJoinTarget: Equatable {
    let runtime: String
    let keychain: String
    let catalog: String
    let server: String
    let identity: String

    var launchFields: [String: JSONValue] {
        ["runtime": .string(runtime), "keychain": .string(keychain),
         "server": .string(server), "server_key": .string(identity)]
    }

    func matches(_ snapshot: NativeSnapshot) -> Bool {
        let target = snapshot.root["paired_setup"]["owned_target"]
        return snapshot.root["runtime"].string == runtime
            && target["server"] == .string(server) && target["server_key"] == .string(identity)
    }
}

enum ListenerJoinPrompt: Equatable {
    case setup, working(String), output, submitted
}

struct ListenerJoinError: LocalizedError {
    let errorDescription: String?
    init(_ message: String) { errorDescription = message }
}

@MainActor
struct ListenerJoin {
    let store: ControllerStore
    let request: UUID
    let target: ListenerJoinTarget
    let currentTarget: () -> ListenerJoinTarget?
    let present: (ListenerJoinPrompt) -> Void

    private func check() throws {
        try Task.checkCancellation()
        guard store.listenerJoinRequest == request else { throw CancellationError() }
        guard currentTarget() == target else {
            throw ListenerJoinError("The selected server changed. Choose Join to use the current server.")
        }
    }

    private func wait(_ reason: String, forInput: Bool = false,
                      until accepted: (NativeSnapshot) throws -> Bool) async throws -> NativeSnapshot {
        let deadline = ContinuousClock.now + .seconds(16)
        while true {
            try check()
            if let current = store.snapshot, try accepted(current) { return current }
            if !forInput && ContinuousClock.now >= deadline {
                throw ListenerJoinError(store.value("error").string ?? reason)
            }
            try await Task.sleep(for: .milliseconds(100))
        }
    }

    private func owned(_ snapshot: NativeSnapshot, _ owner: JSONValue) throws {
        guard snapshot.flag("connected"), owner.string != nil, snapshot.state["owner_id"] == owner,
              snapshot.root["host"]["kind"].string == "owned_running",
              snapshot.root["host"]["owner_id"] == owner else {
            throw ListenerJoinError("The player changed. Open Music Assistant in the app that started this player.")
        }
    }

    private func configured(_ snapshot: NativeSnapshot, owner: JSONValue) throws {
        try owned(snapshot, owner)
        guard target.matches(snapshot) else { throw ListenerJoinError("This player is using a different server.") }
        guard snapshot.state["source"] == .null, snapshot.state["session_id"] == .null else {
            throw ListenerJoinError("Playback changed. Check the current track and choose Join again.")
        }
    }

    private func submit(_ kind: String, fields: [String: JSONValue] = [:], at basis: NativeSnapshot) async throws {
        try check()
        try await store.sendJoinStep(kind, fields: fields, captured: basis)
        try check()
    }

    private func stopForServerChange(_ start: NativeSnapshot) async throws -> (stopped: NativeSnapshot, idle: NativeSnapshot) {
        let owner = start.state["owner_id"]
        let pid = start.root["host"]["pid"]
        let idle = try await wait("The receiver is busy. Try changing servers again.") { snapshot in
            try owned(snapshot, owner)
            guard pid.uint != nil, snapshot.root["host"]["pid"] == pid, snapshot.root["runtime"].string == target.runtime,
                  snapshot.root["paired_setup"]["configured"].bool, snapshot.state["source"] == .null,
                  snapshot.state["session_id"] == .null, ["idle", "paused"].contains(snapshot.state["transport"].string ?? "") else {
                throw ListenerJoinError("Leave the current session before changing servers.")
            }
            return snapshot.root["paired_setup"]["can_stop"].bool
        }
        present(.working("Switching to the selected server…"))
        // A cancelled Join can retire the old owner before the next request sees its mixer.
        let settings = MusicAssistantSettings()
        if Self.requestedSilence(idle) { settings.setPrefersMute(true, for: target.runtime) }
        if let gain = PlaybackVolume(snapshot: idle).decibels { settings.preserveSwitchGain(gain, runtime: target.runtime) }
        try await submit("stop_idle_for_setup", at: idle)
        let stopped = try await wait("The previous receiver didn’t stop. Check its status and try again.") { snapshot in
            let host = snapshot.root["host"]
            if host["kind"].string == "exited" {
                guard host["pid"] == pid, host["success"].bool else {
                    throw ListenerJoinError("The previous receiver didn’t exit cleanly. Check its status and try again.")
                }
                return !snapshot.flag("attached") && !snapshot.flag("busy")
            }
            guard host["kind"].string == "owned_running", host["owner_id"] == owner else {
                throw ListenerJoinError("The receiver changed while switching servers. Check its status and try again.")
            }
            return false
        }
        return (stopped, idle)
    }

    nonisolated static func requestedSilence(_ receiver: NativeSnapshot) -> Bool {
        receiver.state["listener_muted"].bool || receiver.state["software_gain_zero"].bool
    }

    nonisolated static func exceedsGainCeiling(_ ceiling: Double?, on receiver: NativeSnapshot) -> Bool {
        guard let ceiling, !receiver.state["software_gain_zero"].bool else { return false }
        return PlaybackVolume(snapshot: receiver).decibels.map { $0 > ceiling } ?? true
    }

    nonisolated static func gainToRestore(_ ceiling: Double?, previous: NativeSnapshot?, starting: NativeSnapshot,
                                          current: NativeSnapshot) -> Double? {
        guard let ceiling, let previous, !Self.requestedSilence(current), Self.exceedsGainCeiling(ceiling, on: current),
              PlaybackVolume(snapshot: previous).decibels == ceiling,
              previous.state["output_consented"].bool, current.state["output_consented"].bool, current.state["muted"].bool,
              current.state["output"]["volume_mode"].string == "software",
              Self.sameOutput(previous.state["output"], current.state["output"]),
              previous.state["volume_policy"] == current.state["volume_policy"],
              previous.state["local_volume_policy"] == current.state["local_volume_policy"],
              starting.state["software_gain_db"] == current.state["software_gain_db"],
              let cap = PlaybackVolume(snapshot: starting).maximumDecibels,
              PlaybackVolume(snapshot: starting).decibels == min(-40, cap) else { return nil }
        return ceiling
    }

    private func restoreQuieterGain(_ gain: Double, on current: NativeSnapshot) async throws -> NativeSnapshot {
        present(.working("Restoring your listening volume…"))
        var command = try PlaybackVolume.command(decibels: gain, rampFrames: 0)
        command["method"] = .string("volume.set")
        try await submit("control_edit", fields: ["command": .object(command)], at: current)
        return try await wait("Check the output volume before joining again.") { latest in
            try configured(latest, owner: current.state["owner_id"])
            guard Self.sameOutput(latest.state["output"], current.state["output"]), latest.state["output_consented"].bool,
                  latest.state["muted"].bool, latest.state["volume_policy"] == current.state["volume_policy"],
                  latest.state["local_volume_policy"] == current.state["local_volume_policy"] else {
                throw ListenerJoinError("The output or volume policy changed. Check Volume and choose Join again.")
            }
            return latest.state["revision"] != current.state["revision"] && latest.flag("control_edit_available")
        }
    }

    func run(from start: NativeSnapshot) async throws {
        var basis = start
        var previousReceiver: NativeSnapshot?
        if !basis.flag("connected") {
            basis = try await wait("The receiver is busy. Try connecting again.") { snapshot in
                let host = snapshot.root["host"]["kind"].string
                if snapshot.flag("connected") || (snapshot.flag("attached") && host == "exited") { return true }
                if host == "attached_existing" {
                    throw ListenerJoinError("Another app owns this player. Close it before starting this receiver.")
                }
                return !snapshot.flag("attached") && !snapshot.flag("busy") && host != "starting" && host != "owned_running"
            }
            if !basis.flag("connected"), basis.flag("attached") {
                try await submit("disconnect", at: basis)
                basis = try await wait("The previous receiver is still closing. Try connecting again.") { snapshot in
                    !snapshot.flag("attached") && !snapshot.flag("busy")
                }
            }
        }
        if basis.flag("connected"), !target.matches(basis) {
            (basis, previousReceiver) = try await stopForServerChange(basis)
        }
        if !basis.flag("connected") {
            present(.working("Starting the paired receiver…"))
            try await submit("launch_paired", fields: target.launchFields, at: basis)
            basis = try await wait("The paired receiver didn’t start. Check the connection and try again.") { snapshot in
                let host = snapshot.root["host"]
                if host["kind"].string == "failed" {
                    throw ListenerJoinError(host["detail"].string ?? "The paired receiver failed to start.")
                }
                if host["kind"].string == "attached_existing" {
                    throw ListenerJoinError("Another app owns this player. Close it before starting this receiver.")
                }
                return snapshot.flag("connected") && snapshot.root["capabilities"] != .null
            }
        }
        let owner = basis.state["owner_id"]
        if basis.hasServerQueue {
            try owned(basis, owner)
            guard target.matches(basis) else { throw ListenerJoinError("This receiver is using a different server.") }
            return
        }
        try configured(basis, owner: owner)
        let startingMixer = basis
        basis = try await prepareOutput(on: basis)
        let settings = MusicAssistantSettings()
        let ceiling = settings.switchGainCeiling(for: target.runtime)
        if let gain = Self.gainToRestore(ceiling, previous: previousReceiver, starting: startingMixer, current: basis) {
            basis = try await restoreQuieterGain(gain, on: basis)
        }

        let output = basis.state["output"]
        basis = try await wait("The selected output isn’t ready. Check Output and choose Join again.") { latest in
            try configured(latest, owner: owner)
            guard Self.sameOutput(latest.state["output"], output), latest.state["output_consented"].bool else {
                throw ListenerJoinError("The output changed. Check Output and choose Join again.")
            }
            return latest.flag("join_sendspin_available")
        }
        let previousRequests = Set(basis.root["receipts"].array.compactMap { $0["request_id"].string })
        present(.submitted)
        let louder = Self.exceedsGainCeiling(ceiling, on: basis)
        let keepMuted = louder || Self.requestedSilence(basis) || store.listenerPrefersMute
        try await submit("join_music_assistant", fields: ["keep_muted": .bool(keepMuted)], at: basis)
        _ = try await wait("The server didn’t confirm Join. Check the connection before trying again.") { current in
            try owned(current, owner)
            if current.hasServerQueue { return true }
            if let receipt = current.root["receipts"].array.last(where: {
                $0["method"].string == "sources.sendspin.start" && !previousRequests.contains($0["request_id"].string ?? "")
            }), ["rejected", "uncertain", "cancelled", "failed", "owner_error"].contains(receipt["presentation"].string ?? "") {
                throw ListenerJoinError(current.serverJoinStatus ?? "Join failed. Check the connection and try again.")
            }
            if current.serverPlaybackFailed && current.state["revision"] != basis.state["revision"] {
                throw ListenerJoinError(current.serverJoinStatus ?? "Join failed. Check the selected output.")
            }
            return false
        }
        if louder {
            store.error = "The receiver joined muted because its output level is higher. Set Volume, then unmute."
        } else {
            settings.clearSwitchGain(for: target.runtime)
        }
    }

    nonisolated private static func sameOutput(_ left: JSONValue, _ right: JSONValue) -> Bool {
        left.encoded().utf8.elementsEqual(right.encoded().utf8)
    }

    private func prepareOutput(on start: NativeSnapshot) async throws -> NativeSnapshot {
        let owner = start.state["owner_id"]
        var current = try await wait("The paired player is busy. Choose Join again when it is ready.") { current in
            try configured(current, owner: owner)
            return current.flag("control_edit_available")
        }
        let observed = current.root["discovery"]["completed_monotonic_ns"]
        present(.working("Checking your audio output…"))
        try await submit("discover", fields: ["backend": .string("core_audio"), "endpoint": .null], at: current)
        current = try await wait("Earph couldn’t check the connected outputs. Open Output and try again.") { snapshot in
            try configured(snapshot, owner: owner)
            let read = snapshot.root["discovery"]
            return read["owner_id"] == owner && read["backend"].string == "core_audio"
                && read["completed_monotonic_ns"] != observed
        }
        func available(_ snapshot: NativeSnapshot) -> Bool {
            let read = snapshot.root["discovery"]
            let endpoint = snapshot.state["output"]["endpoint"].string
            return snapshot.state["output"]["backend"].string == "core_audio" && read["owner_id"] == owner
                && read["backend"].string == "core_audio" && read["observation"]["kind"].string == "list"
                && read["observation"]["devices"].array.contains {
                    guard $0["selection"]["backend"].string == "core_audio", let endpoint,
                          let id = $0["selection"]["endpoint"].string, let reported = $0["endpoint"].string else { return false }
                    return endpoint.utf8.elementsEqual(id.utf8) && reported.utf8.elementsEqual(id.utf8)
                }
        }
        let expectedOutput = start.state["output"]
        let outputFailed = start.serverPlaybackFailed && start.state["error"].string == "DEVICE_UNAVAILABLE"
        let mustChoose = outputFailed || (expectedOutput != .null
            && (!Self.sameOutput(expectedOutput, current.state["output"]) || !available(current)))
        if mustChoose || !available(current) || !current.state["output_consented"].bool {
            let currentChoices = Set(current.root["receipts"].array.compactMap { $0["request_id"].string })
            present(.output)
            current = try await wait("Choose a connected output.", forInput: true) { snapshot in
                try configured(snapshot, owner: owner)
                let chosenAgain = snapshot.root["receipts"].array.contains {
                    $0["method"].string == "output.choose" && !currentChoices.contains($0["request_id"].string ?? "")
                        && !$0["owner_changed"].bool && $0["presentation"].string == "applied"
                        && Self.sameOutput($0["command"]["output"], snapshot.state["output"])
                }
                return (!mustChoose || chosenAgain) && available(snapshot) && snapshot.state["output_consented"].bool
                    && snapshot.flag("control_edit_available")
            }
        }
        return current
    }
}
