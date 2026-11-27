// ABOUTME: Shows the signal path measured for the current track, device and processing graph.
// ABOUTME: Refreshes the diagnostic read once when playback moves to a different signal path.
import SwiftUI

struct ListenerSignalContext: Equatable {
    private static let bindingFields = ["owner_id", "zone_id", "session_id", "epochs", "device_epoch", "graph_epoch"]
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
                ScrollView { SignalPathView(read: path) }.frame(maxHeight: 310)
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
