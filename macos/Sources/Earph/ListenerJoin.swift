// ABOUTME: Connects one listener request to the exact server read from its selected Keychain.
// ABOUTME: Preserves explicit output, volume, and local playback decisions across an owned Engine restart.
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
        return target["server"] == .string(server) && target["server_key"] == .string(identity)
    }
}

enum ListenerJoinPrompt: Equatable {
    case setup, working(String), confirmLocal, output, submitted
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
    let localConfirmed: () -> Bool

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

    private func edit(_ method: String, fields: [String: JSONValue] = [:], at basis: NativeSnapshot) async throws {
        var command = fields
        command["method"] = .string(method)
        try await submit("control_edit", fields: ["command": .object(command)], at: basis)
    }

    func run(from start: NativeSnapshot) async throws {
        var volumeNotice: String?
        var basis = start
        let previousOwner = start.flag("connected") ? start.state["owner_id"] : .null
        let previous = start.state
        let restart = !target.matches(start)
        let requestedOutput = store.listenerJoinOutput
        if let requestedOutput, !requestedOutput.matches(start) {
            throw ListenerJoinError("The output changed after you chose Join. Check Output and choose Join again.")
        }
        var keepMuted = previous["listener_muted"].bool || previous["software_gain_zero"].bool
        if start.flag("connected") {
            try owned(start, previousOwner)
            if start.root["paired_setup"]["configured"].bool && restart {
                throw ListenerJoinError("This player is configured for a different server. Close its Engine before switching servers.")
            }
            if previous["source"].string == "sendspin", !restart { return }
            if previous["source"] != .null || previous["session_id"] != .null {
                guard previous["source"].string == "local_file", previous["session_id"] != .null else {
                    throw ListenerJoinError("Finish the current playback session before joining Music Assistant.")
                }
                present(.confirmLocal)
                basis = try await wait("Waiting for your choice.", forInput: true) { snapshot in
                    try owned(snapshot, previousOwner)
                    guard snapshot.state["session_id"] == previous["session_id"],
                          snapshot.state["revision"] == previous["revision"] else {
                        throw ListenerJoinError("Local playback changed. Choose Join again to switch.")
                    }
                    return localConfirmed()
                }
                present(.working("Finishing local playback…"))
                try await submit("stop_local_for_join", at: basis)
                basis = try await wait("Local playback hasn’t stopped. Check the player before trying again.") { snapshot in
                    try owned(snapshot, previousOwner)
                    if snapshot.state["source"] == .null && snapshot.state["session_id"] == .null { return true }
                    guard snapshot.state["source"] == previous["source"], snapshot.state["session_id"] == previous["session_id"] else {
                        throw ListenerJoinError("The track changed while Earph was stopping playback. Choose Join again.")
                    }
                    return false
                }
            }
        } else if start.flag("attached") || start.root["host"]["kind"].string == "attached_existing" {
            throw ListenerJoinError("Wait for the current player to connect, then choose Join.")
        }

        if restart {
            present(.working("Connecting to the paired server…"))
            if previousOwner.string != nil {
                basis = try await wait("The player is busy. Finish the current action and choose Join again.") { current in
                    try owned(current, previousOwner)
                    guard current.state["source"] == .null, current.state["session_id"] == .null else {
                        throw ListenerJoinError("Playback changed. Choose Join again to switch.")
                    }
                    return current.root["paired_setup"]["can_restart"].bool
                }
                // The local Stop and any concurrent mixer edit have settled at this exact restart basis.
                keepMuted = keepMuted || basis.state["listener_muted"].bool || basis.state["software_gain_zero"].bool
            }
            let switchBasis = basis
            if let requestedOutput, !requestedOutput.matches(switchBasis) {
                throw ListenerJoinError("The output changed before switching players. Check Output and choose Join again.")
            }
            try await submit(previousOwner.string == nil ? "launch_paired" : "restart_paired",
                             fields: target.launchFields, at: basis)
            var replacement: NativeSnapshot?
            basis = try await wait("The paired player didn’t start. Check its status and choose Join again.") { current in
                if current.root["host"]["kind"].string == "attached_existing" {
                    throw ListenerJoinError("Another app owns this player. Open Music Assistant in that app.")
                }
                guard current.flag("connected"), current.state["owner_id"] != previousOwner else { return false }
                try owned(current, current.state["owner_id"])
                if replacement == nil { replacement = current }
                guard replacement?.state["owner_id"] == current.state["owner_id"] else {
                    throw ListenerJoinError("The paired player changed during startup. Choose Join again.")
                }
                guard current.root["capabilities"] != .null else { return false }
                guard target.matches(current) else {
                    throw ListenerJoinError("The new player did not confirm the selected server.")
                }
                return true
            }
            let grant = requestedOutput == nil ? nil : switchBasis
            (basis, volumeNotice) = try await prepareOutput(on: basis, previous: previousOwner.string == nil ? nil : switchBasis,
                                                            grant: grant, startingMixer: replacement ?? basis)
        } else {
            if let requestedOutput, !requestedOutput.matches(basis) {
                throw ListenerJoinError("The output changed before joining. Check Output and choose Join again.")
            }
            let grant = requestedOutput == nil ? nil : basis
            (basis, volumeNotice) = try await prepareOutput(on: basis, previous: nil, grant: grant, startingMixer: basis)
        }

        let owner = basis.state["owner_id"]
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
        try await submit("join_music_assistant", fields: ["keep_muted": .bool(keepMuted || basis.state["listener_muted"].bool || store.listenerPrefersMute || volumeNotice != nil)], at: basis)
        _ = try await wait("The server didn’t confirm Join. Check the connection before trying again.") { current in
            try owned(current, owner)
            if current.hasServerQueue { return true }
            if let receipt = current.root["receipts"].array.last(where: {
                $0["method"].string == "sources.sendspin.start" && !previousRequests.contains($0["request_id"].string ?? "")
            }), ["rejected", "uncertain"].contains(receipt["presentation"].string ?? "") {
                throw ListenerJoinError(current.serverJoinStatus ?? "Join failed. Check the connection and try again.")
            }
            if current.serverPlaybackFailed && current.state["revision"] != basis.state["revision"] {
                throw ListenerJoinError(current.serverJoinStatus ?? "Join failed. Check the selected output.")
            }
            return false
        }
        if let volumeNotice { store.error = volumeNotice }
    }

    private static func sameOutput(_ left: JSONValue, _ right: JSONValue) -> Bool {
        left.encoded().utf8.elementsEqual(right.encoded().utf8)
    }

    static func canRestorePriorMixer(starting: NativeSnapshot, current: NativeSnapshot) -> Bool {
        let initial = starting.state
        let latest = current.state
        // A mixer edit can precede even the first observation of the replacement owner.
        let startingVolume = PlaybackVolume(snapshot: starting)
        guard let cap = startingVolume.maximumDecibels, startingVolume.decibels == min(-40, cap),
              !initial["listener_muted"].bool else { return false }
        return initial["owner_id"] == latest["owner_id"] && !initial["software_gain_zero"].bool
            && !latest["software_gain_zero"].bool && initial["software_gain_db"] == latest["software_gain_db"]
            && !latest["listener_muted"].bool
    }

    private func prepareOutput(on start: NativeSnapshot, previous: NativeSnapshot?, grant: NativeSnapshot?,
                               startingMixer: NativeSnapshot) async throws -> (NativeSnapshot, String?) {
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
        let prior = (previous ?? grant)?.state
        let output = current.state["output"]
        func sameRoute(_ state: JSONValue) -> Bool {
            guard let prior, Self.sameOutput(prior["output"], state["output"]) else { return false }
            return state["output"]["volume_mode"].string == "software"
                && prior["volume_policy"] == state["volume_policy"] && prior["local_volume_policy"] == state["local_volume_policy"]
        }
        let approved = prior?["output_consented"].bool == true || grant != nil
        if approved, sameRoute(current.state), available(current), !current.state["output_consented"].bool {
            try await edit("output.consent", fields: ["device_id": output["device_id"], "profile_id": output["profile_id"]], at: current)
            current = try await wait("Earph couldn’t restore your selected output.") { snapshot in
                try configured(snapshot, owner: owner)
                guard Self.sameOutput(snapshot.state["output"], output), sameRoute(snapshot.state) else { throw ListenerJoinError("The selected output changed.") }
                return snapshot.state["output_consented"].bool && snapshot.flag("control_edit_available")
            }
        }
        let outputFailed = start.serverPlaybackFailed && start.state["error"].string == "DEVICE_UNAVAILABLE"
        let expectedOutput = (previous ?? grant ?? start).state["output"]
        let changedOutput = expectedOutput != .null && !Self.sameOutput(expectedOutput, current.state["output"])
        let mustChoose = outputFailed || changedOutput || (expectedOutput != .null && !available(current))
            || (grant != nil && !sameRoute(current.state))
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
        guard let previous else { return (current, nil) }
        let wasSilent = previous.state["software_gain_zero"].bool
        guard approved || wasSilent else { return (current, nil) }
        guard sameRoute(current.state) else {
            return (current, "Music Assistant joined muted because the output or volume policy changed. Check Volume, then unmute.")
        }
        // An edit on the replacement owner takes precedence, including a quieter level or exact zero.
        guard Self.canRestorePriorMixer(starting: startingMixer, current: current) else { return (current, nil) }
        let restoredOutput = current.state["output"]
        guard let gain = PlaybackVolume(snapshot: previous).decibels else {
            throw ListenerJoinError("Earph couldn’t restore your listening volume. Check Volume before joining.")
        }
        func verifyRoute(_ snapshot: NativeSnapshot) throws {
            try configured(snapshot, owner: owner)
            guard Self.sameOutput(snapshot.state["output"], restoredOutput), sameRoute(snapshot.state), snapshot.state["output_consented"].bool,
                  snapshot.state["muted"].bool else {
                throw ListenerJoinError("Your output or volume policy changed. Check Volume before joining.")
            }
        }
        try verifyRoute(current)
        if approved && PlaybackVolume(snapshot: current).decibels != gain {
            present(.working("Restoring your listening volume…"))
            let fields = try PlaybackVolume.command(decibels: gain, rampFrames: 0)
            guard case .int(let millidecibels)? = fields["millidecibels"] else {
                throw ListenerJoinError("Earph couldn’t restore your listening volume. Check Volume before joining.")
            }
            let revision = current.state["revision"]
            let restoredLevel = Double(millidecibels) / 1000
            try await edit("volume.set", fields: fields, at: current)
            current = try await wait("Earph couldn’t restore your listening volume. Check Volume before joining.") { snapshot in
                try verifyRoute(snapshot)
                return snapshot.state["revision"] != revision && snapshot.flag("control_edit_available")
            }
            // A concurrent edit can settle after our revision-fenced write. Keep the latest mixer setting.
            if PlaybackVolume(snapshot: current).decibels != restoredLevel || current.state["software_gain_zero"].bool {
                return (current, nil)
            }
        }
        if wasSilent, !current.state["software_gain_zero"].bool {
            try await edit("volume.silence", at: current)
            current = try await wait("Earph couldn’t restore silent volume. Check Volume before joining.") { snapshot in
                try verifyRoute(snapshot)
                return snapshot.state["software_gain_zero"].bool && snapshot.flag("control_edit_available")
            }
        }
        return (current, nil)
    }
}
