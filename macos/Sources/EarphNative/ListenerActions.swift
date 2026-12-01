// ABOUTME: Presents selectable Core Audio outputs from the connected Engine's device inventory.
// ABOUTME: Binds manual and first-launch output choices to the displayed Engine.
import Foundation

struct ListenerOutput {
    let id: String
    let name: String
    let ownerID: String

    // The Engine compares UID bytes. Swift String equality also accepts canonically equivalent text.
    var identity: Data { Data(id.utf8) }
    func matches(endpoint: String?) -> Bool { endpoint?.utf8.elementsEqual(id.utf8) == true }
}

extension NativeSnapshot {
    private var listenerBackendAvailable: Bool {
        root["capabilities"]["devices"]["backends"].array.contains(.string("core_audio"))
    }

    var canDiscoverListenerOutputs: Bool {
        flag("connected") && flag("control_edit_available") && listenerBackendAvailable
    }

    private var listenerInventory: JSONValue {
        let discovery = root["discovery"]
        guard flag("connected"), let owner = state["owner_id"].string,
              discovery["owner_id"].string == owner, discovery["backend"].string == "core_audio" else { return .null }
        return discovery["observation"]
    }

    var listenerOutputName: String? {
        let endpoint = state["output"]["endpoint"].string
        return listenerOutputs.first { $0.matches(endpoint: endpoint) }?.name ?? endpoint
    }

    func isSelectedListenerOutput(_ device: ListenerOutput) -> Bool {
        let output = state["output"]
        return state["output_consented"].bool && output["backend"].string == "core_audio"
            && output["route"].string == "system" && output["volume_mode"].string == "software"
            && device.matches(endpoint: output["endpoint"].string)
    }

    var listenerOutputs: [ListenerOutput] {
        let inventory = listenerInventory
        guard inventory["kind"].string == "list", let owner = state["owner_id"].string else { return [] }
        return inventory["devices"].array.compactMap { device in
            let selection = device["selection"]
            guard selection["backend"].string == "core_audio", let uid = selection["endpoint"].string,
                  !uid.isEmpty, device["endpoint"].string?.utf8.elementsEqual(uid.utf8) == true else { return nil }
            let label = device["display_name"].string?.trimmingCharacters(in: .whitespacesAndNewlines)
            return ListenerOutput(id: uid, name: label.flatMap { $0.isEmpty ? nil : $0 } ?? uid, ownerID: owner)
        }
    }

    var namedJoinOutput: ListenerJoinOutputApproval? {
        let output = state["output"]
        guard !state["output_consented"].bool, output["backend"].string == "core_audio",
              output["route"].string == "system", output["volume_mode"].string == "software",
              output["fidelity"].string == "compatible_conversion", listenerInventory["complete"].bool,
              let runtime = root["runtime"].string, let owner = state["owner_id"].string else { return nil }
        let devices = listenerOutputs
        guard let device = devices.first(where: { $0.matches(endpoint: output["endpoint"].string) }),
              devices.filter({ $0.name == device.name }).count == 1 else { return nil }
        let approval = ListenerJoinOutputApproval(name: device.name, runtime: runtime, owner: owner,
            output: output, policy: state["volume_policy"], localPolicy: state["local_volume_policy"],
            deviceEpoch: state["device_epoch"])
        return approval.matches(self) ? approval : nil
    }

    var canSetInitialListenerOutput: Bool {
        state["output"] == .null && state["session_id"] == .null && state["source"] == .null
            && state["muted"].bool && ["idle", "paused"].contains(state["transport"].string ?? "")
    }

    func startupOutput(defaultUID: () throws -> String?, isBuiltInSpeaker: (ListenerOutput) -> Bool) -> ListenerOutput? {
        guard canDiscoverListenerOutputs, canSetInitialListenerOutput else { return nil }
        let outputs = listenerOutputs
        do {
            if let uid = try defaultUID() { return outputs.first { $0.matches(endpoint: uid) } }
        } catch { return nil }
        guard listenerInventory["complete"].bool, outputs.count == 1, let speaker = outputs.first,
              isBuiltInSpeaker(speaker) else { return nil }
        return speaker
    }

    var listenerOutputNotice: String? {
        guard flag("connected") else { return "Connecting to the audio engine…" }
        let inventory = listenerInventory
        switch inventory["kind"].string {
        case "failed": return inventory["error"]["message"].string ?? "Couldn’t list audio outputs. Refresh to try again."
        case "list":
            if !inventory["complete"].bool { return "Some outputs could not be listed. Refresh to try again." }
            return listenerOutputs.isEmpty ? "No outputs found. Connect speakers or headphones and refresh." : nil
        default:
            if root["capabilities"] != .null && !listenerBackendAvailable { return "This engine cannot list Core Audio outputs." }
            return nil
        }
    }

    func listenerOutputConfiguration(for device: ListenerOutput) -> JSONValue? {
        guard canDiscoverListenerOutputs, listenerOutputs.contains(where: { $0.matches(endpoint: device.id) && $0.ownerID == device.ownerID }) else { return nil }
        let selected = state["output"]
        if selected["backend"].string == "core_audio", selected["route"].string == "system",
           device.matches(endpoint: selected["endpoint"].string), selected["volume_mode"].string == "software" {
            return selected
        }
        return .object(["backend": .string("core_audio"), "route": .string("system"),
                        "endpoint": .string(device.id), "device_id": .string("player-output"), "profile_id": .string("listening"),
                        "period_frames": .uint(64), "buffer_frames": .uint(4096),
                        "volume_mode": .string("software"), "fidelity": .string("compatible_conversion")])
    }
}

extension NativeActions {
    @discardableResult
    func discoverListenerOutputs() -> Bool {
        guard let snapshot, let latest = store.snapshot, snapshot.canDiscoverListenerOutputs, latest.canDiscoverListenerOutputs,
              snapshot.state["owner_id"] == latest.state["owner_id"] else { return false }
        return send("discover", fields: ["backend": .string("core_audio"), "endpoint": .null])
    }

    func verifiedListenerOutput(_ device: ListenerOutput) -> JSONValue? {
        guard let output = snapshot?.listenerOutputConfiguration(for: device),
              store.snapshot?.listenerOutputConfiguration(for: device) == output else {
            store.error = "The audio output changed. Refresh the output list and choose the device again."
            return nil
        }
        return output
    }

    @discardableResult
    func chooseListenerOutput(_ device: ListenerOutput) -> Bool {
        guard let output = verifiedListenerOutput(device) else { return false }
        return command("control_edit", method: "output.choose", fields: ["output": output])
    }
}
