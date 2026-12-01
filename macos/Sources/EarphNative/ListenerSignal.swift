// ABOUTME: Separates observed playback formats from calculated graph steps in the listener.
// ABOUTME: Refreshes the diagnostic read once when playback moves to a different signal path.
import Foundation

struct ListenerSignalSummary {
    let source: String
    let inputFormat: String?
    let original: String?
    let processing: [String]
    let sameRateDSP: Bool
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
        // The DSP timing contract describes Earph's graph. The upstream source and DAC remain separate boundaries.
        if case .array(let steps) = resolved["transformations"] {
            sameRateDSP = active && requested["graph_configured"].bool
                && resolved["timing"]["kind"].string == "same_rate" && !steps.contains(.string("src"))
        } else { sameRateDSP = false }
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
            outputFormat = sendspin.output == "Unknown" ? nil : sendspin.output
            output = outputFormat == nil ? "Output format unknown" : "PCM"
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
    var embedded = false
    @State private var context: ListenerSignalContext?
    @State private var firstEvent: UInt64?
    @State private var requested = false
    @State private var readingHeight: CGFloat = 310

    var body: some View {
        let current = ListenerSignalContext(actions.snapshot)
        let idle = embedded && actions.flag("connected") && actions.snapshot?.state["source"] == .null
        let available = actions.flag("diagnostic_read_available") && current != nil && !idle
        let path = firstEvent.flatMap { context?.currentRead(in: actions.snapshot, since: $0) }
        VStack(alignment: .leading, spacing: embedded ? 12 : 14) {
            HStack {
                Text("Signal path")
                    .font(embedded ? .subheadline.weight(.semibold) : .title3.weight(.semibold))
                    .accessibilityAddTraits(.isHeader)
                Spacer()
                let refresh = Button("Refresh", systemImage: "arrow.clockwise") { read() }
                    .controlSize(.small).disabled(!available)
                    .help("Refresh signal path")
                if !idle {
                    if embedded { refresh.labelStyle(.iconOnly) } else { refresh }
                }
            }
            if idle {
                Text("Play a track to see its signal path.").font(.callout).foregroundStyle(.secondary)
            } else if let path {
                let reading = ListenerSignalReadView(read: path, filename: filename, state: actions.snapshot?.state ?? .null,
                                                    outputName: actions.snapshot?.listenerOutputName, embedded: embedded)
                if embedded {
                    reading
                } else {
                    ScrollView {
                        reading.onGeometryChange(for: CGFloat.self) { ceil($0.size.height) } action: { readingHeight = $0 }
                    }
                    .frame(height: min(readingHeight, 460))
                    .scrollBounceBehavior(.basedOnSize)
                }
            } else {
                Text(notice).font(.callout).foregroundStyle(.secondary)
            }
        }.padding(embedded ? 0 : 18).frame(width: embedded ? nil : 384)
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

    private func read() {
        // A view can outlive its render token. Only renew this read for the very same signal path.
        guard let shown = ListenerSignalContext(actions.snapshot), let latest = actions.store.snapshot,
              latest.flag("diagnostic_read_available"), ListenerSignalContext(latest) == shown else { return }
        requested = NativeActions(store: actions.store, snapshot: latest).command("diagnostic_action", method: "signal_path.get")
    }
}

struct ListenerSignalReadView: View {
    let read: JSONValue
    let filename: String?
    let state: JSONValue

    var outputName: String? = nil
    var embedded = false

    var body: some View {
        let path = ListenerSignalSummary(read: read, filename: filename, state: state)
        let endpoint = outputName ?? state["output"]["endpoint"].string
        VStack(alignment: .leading, spacing: 0) {
            stage("Input", icon: state["source"].string == "sendspin" ? "antenna.radiowaves.left.and.right" : "music.note") {
                reading(path.source, detail: path.inputFormat)
                if let original = path.original { reading("Original recording", detail: original) }
            }
            stage("Processing", icon: "slider.horizontal.3") {
                if embedded && path.sameRateDSP {
                    Label("Same-rate DSP", systemImage: "waveform")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.secondary)
                        .help("Earph’s compiled DSP graph runs at one sample rate.")
                }
                ForEach(path.processing.indices, id: \.self) { index in
                    Text(path.processing[index])
                }
                if let delay = path.processingDelay { detail(delay) }
                let requested = read["report"]["requested"]
                if embedded && requested["output"]["volume_mode"].string == "software" {
                    if requested["software_gain_zero"].bool { detail("Software volume · Silent") }
                    else if let gain = Double(requested["software_gain_db"].text), gain.isFinite {
                        detail("Software gain · " + gain.formatted() + " dB" + (requested["muted"].bool ? " · Muted" : ""))
                    }
                }
                if let level = path.serverLevel { Text("Server volume · \(level)") }
                if path.clipped {
                    Label("Clipping detected", systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.orange)
                }
            }
            stage("Output", icon: "hifispeaker", last: true) {
                reading(path.output, detail: path.outputFormat)
                if let endpoint {
                    reading(endpoint, detail: path.device == "Unknown" ? "Selected output" : path.device)
                } else if path.device != "Unknown" {
                    reading("Device format", detail: path.device)
                }
                if let note = path.outputNote { detail(note) }
            }
            if embedded { Spacer(minLength: 12) }
            Divider().padding(.vertical, 10)
            DisclosureGroup("Technical details") {
                VStack(alignment: .leading, spacing: 8) {
                    Text("This report can include the last formats observed before playback stopped.")
                        .font(.caption).foregroundStyle(.secondary)
                    SignalPathView(read: read, state: state)
                }.padding(.top, 6)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .textSelection(.enabled)
    }

    private func stage<Content: View>(_ title: String, icon: String, last: Bool = false,
                                      @ViewBuilder content: () -> Content) -> some View {
        HStack(alignment: .top, spacing: embedded ? 9 : 12) {
            Image(systemName: icon)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(Color.accentColor)
                .frame(width: 26, height: 26)
                .background(Color.accentColor.opacity(0.1), in: Circle())
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 5) {
                Text(title).font(embedded ? .callout.weight(.semibold) : .headline).accessibilityAddTraits(.isHeader)
                VStack(alignment: .leading, spacing: 4, content: content)
                    .font(embedded ? .caption : .callout).fixedSize(horizontal: false, vertical: true)
            }
            .padding(.top, 3)
            .padding(.bottom, last ? 0 : (embedded ? 12 : 17))
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(alignment: .topLeading) {
            if !last {
                Rectangle().fill(.quaternary)
                    .frame(width: 1)
                    .padding(.leading, 12.5).padding(.top, 28).padding(.bottom, 2)
                    .accessibilityHidden(true)
            }
        }
    }

    private func reading(_ title: String, detail value: String?) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
            if let value { detail(value) }
        }.accessibilityElement(children: .combine)
    }

    private func detail(_ value: String) -> some View {
        Text(value).font(embedded ? .caption : .callout).foregroundStyle(.secondary).monospacedDigit()
    }
}
#endif
