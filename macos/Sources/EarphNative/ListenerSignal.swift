// ABOUTME: Separates observed playback formats from calculated graph steps in the listener.
// ABOUTME: Refreshes the diagnostic read once when playback moves to a different signal path.
import Foundation

struct ListenerSignalSummary {
    let source: String
    let processing: String
    let output: String
    let device: String

    init(read: JSONValue, filename: String?, state: JSONValue) {
        let report = read["report"]
        let requested = report["requested"]
        let resolved = report["resolved"]
        let kind = requested["source"].string
        let active = kind != nil && state["source"].string == kind
            && state["owner_id"].string != nil && state["owner_id"] == read["binding"]["owner_id"]
            && state["session_id"].string != nil && state["session_id"] == read["binding"]["session_id"]
            && ["playing", "buffering", "draining"].contains(state["transport"].string ?? "")
        let hasLiveObservation: Bool
        switch kind {
        case "local_file": hasLiveObservation = state["active_entry_id"].string != nil
            && state["playback"]["source_entry_id"] == state["active_entry_id"]
        case "http_flac": hasLiveObservation = state["network_playback"] != .null
        default: hasLiveObservation = false
        }
        // The owner can retain observed formats after Stop. A current report alone does not open an output.
        let observed = active && hasLiveObservation ? report["observed"] : .null
        let backend = observed["backend"]
        let sendspin = SendspinSignalFormats(state: state, read: read)
        switch kind {
        case "local_file": source = [filename ?? "Local file", SignalPathFormats.describe(observed["playback_format"])].joined(separator: " · ")
        case "http_flac": source = "Network stream · " + SignalPathFormats.describe(observed["playback_format"])
        case "sendspin":
            if let sendspin {
                source = "Sendspin · Received: \(sendspin.received)\nOriginal recording: \(sendspin.original)"
            } else { source = "Sendspin · No current stream reading" }
        case nil: source = "No active source"
        default: source = "Unknown source"
        }
        let stepsDescription: String
        if !active { stepsDescription = "No active processing reading" }
        else if resolved != .null {
            let names = ["peq": "Equalizer", "convolution": "FIR filter", "src": "Sample-rate conversion",
                         "delay": "Delay", "gain": "Gain", "matrix": "Channel mix", "sum": "Mix",
                         "integer_to_float64": "Float conversion", "software_volume": "Software volume",
                         "quantization": "Quantization", "compensation": "Delay compensation",
                         "bounded_iir_truncation": "Bounded filter tail", "backend_adapter_conversion": "Output conversion"]
            let steps = resolved["transformations"].array.compactMap { $0.string }.map { names[$0] ?? "Other processing" }
            let timing = resolved["timing"]
            let delay = timing["kind"].string == "same_rate" ? timing["latency_frames"].uint : nil
            let timingText = delay.map { "Calculated delay: \($0) frames" } ?? "Total graph delay unknown"
            stepsDescription = [steps.isEmpty ? "No graph transformations listed" : steps.joined(separator: " → "), timingText].joined(separator: "\n")
        } else {
            stepsDescription = requested["graph_configured"] == .bool(false) ? "No DSP graph configured" : "Compiled processing unknown"
        }
        let clipped: Bool
        if kind == "sendspin" {
            let stream = state["sendspin_playback"]
            let filter = stream["processing"]
            clipped = sendspin != nil && stream["phase"].string == "streaming"
                && filter["graph_epoch"].uint != nil && filter["graph_epoch"] == state["graph_epoch"]
                && (filter["saturation_count"].uint ?? 0) > 0
        } else {
            let sample = kind == "http_flac" ? state["network_playback"] : state["playback"]
            clipped = active && hasLiveObservation && (sample["processing"]["saturation_count"].uint.map { $0 > 0 }
                ?? SignalPathFormats.reportsClipping(read))
        }
        processing = clipped ? stepsDescription + "\nClipping detected" : stepsDescription
        if !active { output = "No active output reading" }
        else if let sendspin { output = "Output stream · \(sendspin.output)" }
        else if let name = backend["backend"].string {
            let api = ["alsa": "ALSA", "core_audio": "Core Audio"][name] ?? "Audio backend"
            let format = "\(api) client · \(SignalPathFormats.describe(backend["client_format"]))"
            output = backend["measurement_boundary"].string == "audio_unit_client_and_observed_device_formats"
                ? format + "\nDelivery is counted at the output callback." : format
        } else { output = "Output format unknown" }
        device = SignalPathFormats.describe(backend["device_format"])
    }
}

#if canImport(SwiftUI)
import SwiftUI

struct ListenerSignalContext: Equatable {
    private static let bindingFields = ["owner_id", "zone_id", "session_id", "epochs", "device_epoch", "graph_epoch", "revision"]
    private let binding: [JSONValue]
    private let entry: JSONValue
    private let format: JSONValue
    private let hasBackend: Bool

    init?(_ snapshot: NativeSnapshot?) {
        guard let snapshot, snapshot.flag("connected"), snapshot.state["owner_id"].string != nil else { return nil }
        let state = snapshot.state
        entry = state["active_entry_id"]
        let playback = state["playback"]
        if state["source"].string == "local_file", playback != .null, playback["source_entry_id"] != entry { return nil }
        binding = Self.bindingFields.map { state[$0] }
        format = playback["format"]
        hasBackend = playback["backend"] != .null
    }

    func currentRead(in snapshot: NativeSnapshot?, since firstEvent: UInt64) -> JSONValue? {
        guard let snapshot, ListenerSignalContext(snapshot) == self else { return nil }
        let path = snapshot.root["diagnostics"]["signal_path"]
        let observed = path["binding"]
        // A gapless track boundary can keep both stream epochs. Its event sequence still advances.
        guard Self.bindingFields.map({ observed[$0] }) == binding,
              let event = observed["event_sequence"].uint, let current = snapshot.state["event_sequence"].uint,
              firstEvent <= event, event <= current else { return nil }
        return path
    }
}

struct ListenerSignal: View {
    let actions: NativeActions
    @State private var context: ListenerSignalContext?
    @State private var firstEvent: UInt64?
    @State private var requested = false

    var body: some View {
        let current = ListenerSignalContext(actions.snapshot)
        let available = actions.flag("diagnostic_read_available") && current != nil
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Signal").font(.headline)
                Spacer()
                Button("Refresh", systemImage: "arrow.clockwise") { read() }.disabled(!available)
            }
            if let firstEvent, let path = context?.currentRead(in: actions.snapshot, since: firstEvent) {
                ScrollView {
                    ListenerSignalReadView(read: path, filename: filename, state: actions.snapshot?.state ?? .null)
                }.frame(minHeight: 240, idealHeight: 300, maxHeight: 390)
            } else {
                Text(notice).font(.callout).foregroundStyle(.secondary)
            }
        }.padding(16).frame(width: 360)
        .onChange(of: current, initial: true) {
            context = current
            firstEvent = actions.snapshot?.state["event_sequence"].uint
            requested = false
            if available { read() }
        }
        .onChange(of: available) {
            if available && context == current && !requested { read() }
        }
    }


    private var filename: String? {
        guard let snapshot = actions.snapshot, !snapshot.flag("queue_stale"),
              snapshot.state["source"].string == "local_file",
              let id = snapshot.state["active_entry_id"].string,
              let path = snapshot.root["queue"]["entries"].array.first(where: { $0["id"].string == id })?["path"].string else { return nil }
        return URL(fileURLWithPath: path).lastPathComponent
    }

    private var notice: String {
        if !actions.flag("connected") { return "Connecting to the audio engine…" }
        if let error = actions.value("action_error").string { return error }
        if actions.value("diagnostics")["signal_path"] != .null {
            return "The signal path changed. Waiting for a current reading."
        }
        return "Waiting for a signal path reading."
    }

    private func read() { requested = actions.command("diagnostic_action", method: "signal_path.get") }
}

struct ListenerSignalReadView: View {
    let read: JSONValue
    let filename: String?
    let state: JSONValue

    var body: some View {
        let path = ListenerSignalSummary(read: read, filename: filename, state: state)
        VStack(alignment: .leading, spacing: 10) {
            item("Source", path.source)
            item("Processing", path.processing)
            item("Output", path.output)
            item("Device format", path.device)
            DisclosureGroup("Technical details") {
                Text("The full report can retain the last observed formats after playback stops.")
                    .font(.caption).foregroundStyle(.secondary)
                SignalPathView(read: read, state: state)
            }
        }.frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
    }

    private func item(_ title: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            Text(value).fixedSize(horizontal: false, vertical: true)
        }
    }
}
#endif
