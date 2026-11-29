// ABOUTME: Separates observed playback formats from calculated graph steps in the listener.
// ABOUTME: Refreshes the diagnostic read once when playback moves to a different signal path.
import Foundation

struct ListenerSignalSummary {
    let source: String
    let inputFormat: String?
    let original: String?
    let processing: [String]
    let processingDelay: String?
    let clipped: Bool
    let serverLevel: String?
    let output: String
    let outputFormat: String?
    let outputNote: String?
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
        let sendspin = SendspinSignalFormats(state: state, read: read, compact: true)
        original = sendspin.flatMap { $0.original == "Unknown" ? nil : $0.original }
        switch kind {
        case "local_file", "http_flac":
            source = kind == "local_file" ? filename ?? "Local file" : "Network stream"
            inputFormat = SignalPathFormats.describe(observed["playback_format"], compact: true)
        case "sendspin":
            source = "Sendspin"
            inputFormat = sendspin.flatMap { $0.received == "Unknown" ? nil : $0.received }
        default:
            source = kind == nil ? "No active source" : "Unknown source"
            inputFormat = nil
        }
        let server = state["sendspin_playback"]
        if sendspin != nil, server["server_muted"].bool {
            serverLevel = "Muted"
        } else if sendspin != nil, let volume = server["server_volume"].uint, volume < 100 {
            serverLevel = "\(volume)%"
        } else { serverLevel = nil }
        if !active {
            processing = ["No active processing reading"]
            processingDelay = nil
        }
        else if resolved != .null {
            let names = ["peq": "Equalizer", "convolution": "FIR filter", "src": "Sample-rate conversion",
                         "delay": "Delay", "gain": "Gain", "matrix": "Channel mix", "sum": "Mix",
                         "integer_to_float64": "Float conversion", "software_volume": "Software volume",
                         "quantization": "Quantization", "compensation": "Delay compensation",
                         "bounded_iir_truncation": "Bounded filter tail", "backend_adapter_conversion": "Output conversion"]
            let steps = resolved["transformations"].array.compactMap { $0.string }.map { names[$0] ?? "Other processing" }
            let timing = resolved["timing"]
            let delay = timing["kind"].string == "same_rate" ? timing["latency_frames"].uint : nil
            processingDelay = delay.map { "Calculated delay: \($0) frames" } ?? "Total graph delay unknown"
            processing = steps.isEmpty ? ["No graph transformations listed"] : steps
        } else {
            processing = [requested["graph_configured"] == .bool(false) ? "No DSP graph configured" : "Compiled processing unknown"]
            processingDelay = nil
        }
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
        outputNote = backend["measurement_boundary"].string == "audio_unit_client_and_observed_device_formats"
            ? "Delivery is counted at the output callback." : nil
        if !active {
            output = "No active output reading"
            outputFormat = nil
        } else if let sendspin {
            output = "PCM"
            outputFormat = sendspin.output == "Unknown" ? nil : sendspin.output
        } else if let name = backend["backend"].string {
            let api = ["alsa": "ALSA", "core_audio": "Core Audio"][name] ?? "Audio backend"
            output = "\(api) client"
            outputFormat = SignalPathFormats.describe(backend["client_format"], compact: true)
        } else {
            output = "Output format unknown"
            outputFormat = nil
        }
        device = SignalPathFormats.describe(backend["device_format"], compact: true)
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
                    ListenerSignalReadView(read: path, filename: filename, state: actions.snapshot?.state ?? .null,
                                           outputName: actions.snapshot?.listenerOutputName)
                }.frame(minHeight: 310, idealHeight: 390, maxHeight: 480)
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

    var outputName: String? = nil

    var body: some View {
        let path = ListenerSignalSummary(read: read, filename: filename, state: state)
        VStack(alignment: .leading, spacing: 0) {
            section("INPUT", color: path.inputFormat == nil || path.inputFormat == "Unknown" ? .secondary : .cyan, first: true)
            step(path.source, icon: state["source"].string == "sendspin" ? "antenna.radiowaves.left.and.right" : "music.note",
                 detail: path.inputFormat)
            if let original = path.original { step("Original recording", icon: "opticaldisc", detail: original) }
            section("PROCESSING", color: .secondary)
            ForEach(path.processing.indices, id: \.self) { index in
                step(path.processing[index], icon: "slider.horizontal.3",
                     detail: index == path.processing.indices.last ? path.processingDelay : nil)
            }
            if let level = path.serverLevel { step("Server volume", icon: "speaker.wave.2", detail: level) }
            if path.clipped { step("Clipping detected", icon: "exclamationmark.triangle", detail: nil) }
            section("OUTPUT", color: path.outputFormat == nil || path.outputFormat == "Unknown" ? .secondary : .green)
            let endpoint = outputName ?? state["output"]["endpoint"].string
            step(path.output, icon: "waveform", detail: [path.outputFormat, path.outputNote].compactMap { $0 }.joined(separator: "\n"),
                 last: endpoint == nil && path.device == "Unknown")
            if let endpoint {
                step(endpoint, icon: "hifispeaker", detail: path.device == "Unknown" ? "Selected output" : path.device, last: true)
            } else if path.device != "Unknown" {
                step("Device format", icon: "hifispeaker", detail: path.device, last: true)
            }
            Divider().padding(.vertical, 8)
            DisclosureGroup("Technical details") {
                Text("The full report can retain the last observed formats after playback stops.")
                    .font(.caption).foregroundStyle(.secondary)
                SignalPathView(read: read, state: state)
            }
        }.frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
    }

    private func section(_ title: String, color: Color, first: Bool = false) -> some View {
        HStack(spacing: 10) {
            Text(title).font(.caption.weight(.bold)).tracking(0.8)
            Rectangle().fill(.quaternary).frame(height: 1)
        }
        .padding(.leading, 23).padding(.top, first ? 0 : 12).padding(.bottom, 5)
        .background { rail(color: color, diameter: 8, center: first ? 7 : 19, first: first) }
        .accessibilityAddTraits(.isHeader)
    }

    private func step(_ title: String, icon: String, detail: String?, last: Bool = false) -> some View {
        HStack(alignment: .top, spacing: 9) {
            Image(systemName: icon).frame(width: 18).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                Text(title).fontWeight(.medium)
                if let detail, !detail.isEmpty {
                    Text(detail).font(.callout).foregroundStyle(.secondary)
                }
            }.fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.leading, 23).padding(.vertical, 5)
        .background { rail(color: .secondary, diameter: 5, center: 13, last: last) }
        .accessibilityElement(children: .combine)
    }

    private func rail(color: Color, diameter: CGFloat, center: CGFloat, first: Bool = false, last: Bool = false) -> some View {
        Canvas { context, size in
            var line = Path()
            line.move(to: CGPoint(x: 7, y: first ? center : 0))
            line.addLine(to: CGPoint(x: 7, y: last ? center : size.height))
            context.stroke(line, with: .color(.secondary.opacity(0.45)), lineWidth: 1)
            context.fill(Path(ellipseIn: CGRect(x: 7 - diameter / 2, y: center - diameter / 2,
                                                width: diameter, height: diameter)), with: .color(color))
        }.accessibilityHidden(true)
    }
}
#endif
