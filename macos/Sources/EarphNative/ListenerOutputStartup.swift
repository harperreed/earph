// ABOUTME: Suggests the saved output or the system default in the receiver’s output picker.
// ABOUTME: Reads Core Audio properties without granting consent or opening a stream.
import CoreAudio
import IOKit.audio

extension NativeSnapshot {
    var suggestedJoinOutput: ListenerOutput? {
        let output = state["output"]
        if output == .null {
            return startupOutput(defaultUID: ListenerOutputStartup.systemDefaultUID,
                                 isBuiltInSpeaker: ListenerOutputStartup.isSystemSpeaker)
        }
        guard state["error"] == .null, output["backend"].string == "core_audio",
              output["route"].string == "system", output["volume_mode"].string == "software" else { return nil }
        let matches = listenerOutputs.filter { $0.matches(endpoint: output["endpoint"].string) }
        return matches.count == 1 ? matches.first : nil
    }
}

enum ListenerOutputStartup {
    static func systemDefaultUID() throws -> String? {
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
