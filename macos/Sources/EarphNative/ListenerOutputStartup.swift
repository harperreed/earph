// ABOUTME: Discovers outputs once during launch and selects the default for a fresh, silent listener.
// ABOUTME: Reads Core Audio device properties without opening a stream or changing system settings.
import CoreAudio
import IOKit.audio

struct ListenerOutputStartup {
    private var ownerID: String?
    private var previousRead: JSONValue?
    private var maySelect = true
    private(set) var finished = false

    @MainActor
    mutating func update(store: ControllerStore, defaultUID: () throws -> String? = systemDefaultUID,
                         isBuiltInSpeaker: (ListenerOutput) -> Bool = isSystemSpeaker) {
        guard !finished, let snapshot = store.snapshot, snapshot.flag("connected"),
              let owner = snapshot.state["owner_id"].string else { return }
        if let ownerID, ownerID != owner {
            finished = true
            return
        }
        ownerID = owner
        if !snapshot.canSetInitialListenerOutput { maySelect = false }
        guard snapshot.canDiscoverListenerOutputs else { return }
        let actions = NativeActions(store: store, snapshot: snapshot)
        let discovery = snapshot.root["discovery"]
        if previousRead == nil {
            if actions.discoverListenerOutputs() {
                previousRead = discovery["completed_monotonic_ns"]
                finished = !maySelect
            }
            return
        }
        guard maySelect else { finished = true; return }
        guard discovery["owner_id"].string == owner, discovery["backend"].string == "core_audio",
              discovery["completed_monotonic_ns"] != previousRead else { return }
        finished = true
        if let device = snapshot.startupOutput(defaultUID: defaultUID, isBuiltInSpeaker: isBuiltInSpeaker) {
            actions.chooseListenerOutput(device)
        }
    }

    private static func systemDefaultUID() throws -> String? {
        try AudioHardwareSystem.shared.defaultOutputDevice?.uid
    }

    static func isSystemSpeaker(_ output: ListenerOutput) -> Bool {
        guard let device = try? AudioHardwareSystem.shared.device(forUID: output.id),
              output.matches(endpoint: try? device.uid),
              (try? device.transportType) == kAudioDeviceTransportTypeBuiltIn else { return false }
        return (try? device.streams.contains { stream in
            try stream.direction == .output && isSpeakerTerminal(stream.terminalType)
        }) == true
    }

    static func isSpeakerTerminal(_ terminal: UInt32) -> Bool {
        terminal == kAudioStreamTerminalTypeSpeaker || terminal == UInt32(OUTPUT_SPEAKER)
    }
}
