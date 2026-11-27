// ABOUTME: Checks the listener summary against a captured owner signal_path.get reply.
// ABOUTME: Exercises a retained observation after close and an unavailable backend.
import Foundation

@main
struct ListenerSignalTests {
    static func main() throws {
        let fixture = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("fixtures/listener-signal-path.json")
        let read = try JSONDecoder().decode(JSONValue.self, from: Data(contentsOf: fixture))
        let state = try JSONDecoder().decode(JSONValue.self, from: Data(contentsOf: fixture.deletingLastPathComponent().appendingPathComponent("listener-signal-state.json")))
        let summary = ListenerSignalSummary(read: read, filename: "Night Ferry.wav", state: state)
        precondition(summary.source.contains("Night Ferry.wav") && summary.source.contains("48000 Hz"))
        precondition(summary.processing.contains("Equalizer") && summary.processing.split(separator: "\n").contains("Calculated delay: 3 frames"))
        precondition(summary.output.contains("ALSA") && summary.output.contains("Signed 16-bit"))
        precondition(summary.device == "Unknown")
        for transport in ["failed", "suspended", "reconfiguring"] {
            var failed = state.object!
            failed["transport"] = .string(transport)
            let terminal = ListenerSignalSummary(read: read, filename: "Night Ferry.wav", state: .object(failed))
            precondition(terminal.output == "No active output reading" && terminal.device == "Unknown")
        }
        var report = read["report"].object!
        var requested = read["report"]["requested"].object!
        requested["source"] = .null
        report["requested"] = .object(requested)
        let closed = ListenerSignalSummary(read: .object(["report": .object(report)]), filename: nil, state: state)
        precondition(closed.source == "No active source" && closed.output == "No active output reading")
        print("PASS real owner signal path and closed-source presentation")
    }
}
