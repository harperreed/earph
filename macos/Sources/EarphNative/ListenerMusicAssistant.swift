// ABOUTME: Anchors the Music Assistant decisions to the listener’s source row.
// ABOUTME: Keeps one pairing and Join task alive when the window changes size.
import SwiftUI

struct ListenerMusicAssistant: View {
    @ObservedObject var store: ControllerStore
    @ObservedObject var presentation: ListenerJoinPresentation

    var body: some View {
        let actions = NativeActions(store: store, snapshot: store.snapshot)
        PairedServerSetup(store: store, actions: actions, outputSelection: AnyView(ListenerOutputPicker(actions: actions)),
                          listenerJoin: true, presentation: presentation)
    }
}

struct ListenerJoinSourceRow: View {
    let actions: NativeActions
    @ObservedObject var presentation: ListenerJoinPresentation
    let leave: () -> Void
    @State private var choosingOutput = false

    var body: some View {
        let store = actions.store
        let request = store.listenerJoinRequest
        let joined = actions.flag("connected") && actions.snapshot?.hasServerQueue == true
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 4) {
                Label("Music Assistant", systemImage: "dot.radiowaves.left.and.right").lineLimit(1)
                    .minimumScaleFactor(0.9)
                Spacer(minLength: 2)
                if joined {
                    Button("Leave", action: leave)
                        .accessibilityIdentifier("listener-stop")
                } else if let request {
                    if presentation.step != .submitted {
                        Button { store.finishListenerJoin(request) } label: {
                            if case .access = presentation.step { Text("Not Now") } else { Text("Cancel") }
                        }.accessibilityIdentifier("listener-join-cancel")
                    }
                } else if actions.snapshot?.serverJoinPending != true {
                    joinButton
                }
            }
            if joined {
                Text(actions.snapshot?.listenerConnectionLabel ?? "Disconnected").font(.caption).foregroundStyle(.secondary)
            } else if let request {
                if case .access(let message) = presentation.step {
                    Text(message).font(.caption).foregroundStyle(.secondary)
                    Button("Allow Access…") { presentation.authorizeRequest = request }.buttonStyle(.borderedProminent)
                } else if presentation.step == .output {
                    Button("Choose output…") { choosingOutput = true }.buttonStyle(.borderedProminent)
                } else if presentation.step == .setup {
                    Button("Set up Music Assistant…") { store.musicAssistantPresented = true }
                } else {
                    HStack(spacing: 5) {
                        ProgressView().controlSize(.mini)
                        Text(presentation.status ?? "Joining…").lineLimit(3)
                    }.font(.caption).foregroundStyle(.secondary)
                }
            } else if case .failed(let message) = presentation.step {
                Text(message).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }.controlSize(.small)
            .onChange(of: request != nil && presentation.step == .output, initial: true) { _, needed in choosingOutput = needed }
            .popover(isPresented: $choosingOutput) {
                if let request { ListenerJoinOutputPicker(actions: actions, request: request) }
            }
    }

    private var joinButton: some View {
        let retry: Bool
        if case .failed = presentation.step {
            retry = true
        } else {
            retry = actions.snapshot?.serverPlaybackFailed == true || actions.snapshot?.hasServerQueue == true
        }
        return Button(retry ? "Retry" : "Join") { actions.store.requestListenerJoin() }
            .buttonStyle(.borderedProminent).accessibilityLabel(retry ? "Retry Music Assistant" : "Join Music Assistant")
            .accessibilityIdentifier("listener-music-assistant")
    }
}

private struct ListenerJoinOutputPicker: View {
    let actions: NativeActions
    let request: UUID
    @State private var selected: Data?
    @State private var submitted: (output: JSONValue, basis: NativeSnapshot)?
    @State private var previousReceipts: Set<String> = []
    @State private var submissionError: String?

    private var currentReceipt: JSONValue? {
        guard let submitted else { return nil }
        return actions.value("receipts").array.last { receipt in
            receipt["request_id"].string.map { !previousReceipts.contains($0) } == true
                && receipt["method"].string == "output.choose" && receipt["command"]["output"] == submitted.output
        }
    }

    var body: some View {
        let devices = actions.snapshot?.listenerOutputs ?? []
        let choice = devices.first { $0.identity == selected }
        VStack(alignment: .leading, spacing: 12) {
            Text("Choose an output").font(.headline)
            if devices.isEmpty {
                Text(actions.snapshot?.listenerOutputNotice ?? "Connect speakers or headphones, then refresh.")
                    .font(.callout).foregroundStyle(.secondary)
            } else {
                Picker("Audio output", selection: $selected) {
                    ForEach(devices, id: \.identity) { device in
                        Text(device.name).tag(Optional(device.identity))
                    }
                }.pickerStyle(.radioGroup).labelsHidden().disabled(submitted != nil)
            }
            if let message = submissionError ?? actions.store.error ?? actions.value("action_error").string {
                Text(message).font(.caption).foregroundStyle(.secondary)
            }
            HStack {
                Button("Refresh") { actions.discoverListenerOutputs() }
                    .disabled(actions.snapshot?.canDiscoverListenerOutputs != true)
                Spacer()
                Button("Cancel", role: .cancel) {
                    actions.store.finishListenerJoin(request)
                }.keyboardShortcut(.cancelAction)
                Button("Use and Join") {
                    guard actions.store.listenerJoinRequest == request, let choice, let captured = actions.snapshot,
                          let output = actions.verifiedListenerOutput(choice) else { return }
                    previousReceipts = Set(actions.value("receipts").array.compactMap { $0["request_id"].string })
                    submissionError = nil
                    submitted = (output, captured)
                }.buttonStyle(.borderedProminent)
                    .disabled(choice == nil || submitted != nil || actions.snapshot?.canChooseListenerOutput != true)
            }
        }.padding(14).frame(width: 286)
            .onChange(of: devices.map(\.identity), initial: true) { _, ids in
                if !ids.contains(where: { $0 == selected }) { selected = actions.snapshot?.suggestedJoinOutput?.identity }
            }
            .task(id: submitted?.output) {
                guard let submitted, actions.store.listenerJoinRequest == request else { return }
                do {
                    try await actions.store.sendJoinStep("control_edit", fields: [
                        "command": .object(["method": .string("output.choose"), "output": submitted.output])
                    ], captured: submitted.basis)
                } catch {
                    if !Task.isCancelled {
                        submissionError = error.localizedDescription
                        self.submitted = nil
                    }
                }
            }
            .onChange(of: currentReceipt) { _, receipt in
                guard let receipt else { return }
                if receipt["owner_changed"].bool || ["rejected", "failed", "cancelled", "owner_error", "uncertain"].contains(receipt["presentation"].string ?? "") {
                    submissionError = receipt["outcome"]["error"]["message"].string ?? receipt["failure"]["detail"].string
                        ?? "Earph couldn’t confirm this output. Check the selected device and try again."
                    self.submitted = nil
                } else if receipt["presentation"].string == "applied" {
                    self.submitted = nil
                }
            }
    }
}
