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
        precondition(summary.source.contains("Night Ferry.wav") && summary.inputFormat?.contains("48 kHz") == true)
        precondition(summary.processing.contains("Equalizer") && summary.processingDelay == "Calculated delay: 3 frames")
        precondition(summary.output.contains("ALSA") && summary.outputFormat?.contains("Signed 16-bit") == true)
        precondition(summary.device == "Unknown")
        precondition(summary.sameRateDSP, "The compiled same-rate graph establishes the DSP boundary.")

        var unitRead = read.object!
        var unitReport = read["report"].object!
        var unitObserved = read["report"]["observed"].object!
        var unitBackend = read["report"]["observed"]["backend"].object!
        unitBackend["backend"] = .string("core_audio")
        unitBackend["measurement_boundary"] = .string("audio_unit_client_and_observed_device_formats")
        unitObserved["backend"] = .object(unitBackend)
        unitReport["observed"] = .object(unitObserved)
        unitRead["report"] = .object(unitReport)
        let unit = ListenerSignalSummary(read: .object(unitRead), filename: nil, state: state)
        precondition(unit.output.contains("Core Audio client") && unit.outputNote?.contains("output callback") == true)
        let streamFile = fixture.deletingLastPathComponent().appendingPathComponent("listener-sendspin-formats.json")
        let captures = try JSONDecoder().decode([JSONValue].self, from: Data(contentsOf: streamFile))
        let streams = captures.map { ListenerSignalSummary(read: $0["read"], filename: nil, state: $0["state"]) }
        precondition(streams[0].inputFormat?.contains("48 kHz") == true && streams[0].inputFormat?.contains("Signed 16-bit") == true, "Show received Sendspin PCM")
        precondition(streams[0].original == nil)
        precondition(!streams[0].sameRateDSP, "Matching received and output rates alone cannot prove the processing path.")
        var noOutput = captures[0]["state"].object!
        var awaitingOutput = noOutput["sendspin_playback"]!.object!
        awaitingOutput["output_format"] = .object(["format": .null])
        noOutput["sendspin_playback"] = .object(awaitingOutput)
        let unopened = ListenerSignalSummary(read: captures[0]["read"], filename: nil, state: .object(noOutput))
        precondition(unopened.output == "Output format unknown" && unopened.outputFormat == nil,
                     "The output stage must not claim PCM before the owner reports an output format.")
        precondition(streams[0].outputFormat?.contains("48 kHz") == true && streams[0].device == "Unknown")
        let clippingFile = fixture.deletingLastPathComponent().appendingPathComponent("listener-sendspin-clipping.json")
        let clipping = try JSONDecoder().decode(JSONValue.self, from: Data(contentsOf: clippingFile))
        let clippedRead = clipping["read"]
        let clippedState = clipping["state"]
        func showsClipping(_ state: JSONValue) -> Bool {
            ListenerSignalSummary(read: clippedRead, filename: nil, state: state).clipped
        }
        precondition(SignalPathFormats.reportsClipping(clippedRead) && showsClipping(clippedState))
        var refreshed = clippedState.object!
        refreshed["graph_epoch"] = .uint((clippedState["graph_epoch"].uint ?? 0) + 1)
        precondition(!showsClipping(.object(refreshed)), "An earlier graph cannot own the new graph's warning")
        precondition(!SignalPathFormats.reportsClipping(read) && !summary.clipped)
        var nextState = clippedState.object!
        var stream = clippedState["sendspin_playback"].object!
        stream["processing"] = .object(["graph_epoch": clippedState["graph_epoch"], "saturation_count": .uint(0)])
        nextState["sendspin_playback"] = .object(stream)
        precondition(!showsClipping(.object(nextState)), "A new stream with zero clips must clear the old warning")
        stream["processing"] = clippedState["sendspin_playback"]["processing"]
        stream["phase"] = .string("awaiting_stream")
        nextState["sendspin_playback"] = .object(stream)
        precondition(!showsClipping(.object(nextState)), "An ended stream cannot own a clipping warning")
        nextState["sendspin_playback"] = clippedState["sendspin_playback"]
        nextState["session_id"] = .string("replacement")
        precondition(!showsClipping(.object(nextState)), "Another session cannot own a clipping warning")
        // The server ended the stream while Earph still held its open output.
        precondition(streams[1].inputFormat == nil && streams[1].outputFormat?.contains("48 kHz") == true)
        for stopped in streams.suffix(2) {
            precondition(stopped.inputFormat == nil && stopped.outputFormat == nil)
        }
        var replacement = captures[0]["state"].object!
        replacement["session_id"] = .string("replacement")
        let superseded = ListenerSignalSummary(read: captures[0]["read"], filename: nil, state: .object(replacement))
        precondition(superseded.inputFormat == nil && superseded.outputFormat == nil)
        for transport in ["failed", "suspended", "reconfiguring"] {
            var failed = state.object!
            failed["transport"] = .string(transport)
            let terminal = ListenerSignalSummary(read: read, filename: "Night Ferry.wav", state: .object(failed))
            precondition(terminal.output == "No active output reading" && terminal.device == "Unknown")
            precondition(!terminal.sameRateDSP, "A retained graph cannot establish a current processing path.")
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
