// ABOUTME: Presents actual signal paths, recovery events, and explicitly reviewed diagnostic artifacts.
// ABOUTME: Keeps exact request reconciliation separate from refreshed observations and export actions.
import SwiftUI

struct DiagnosticsView: View {
    @ObservedObject var store: ControllerStore
    let actions: NativeActions
    @State private var cursor = ""
    var diagnostic: JSONValue { actions.value("diagnostics") }
    var body: some View {
        ScrollView {
            VStack(alignment: .leading) {
                HStack {
                    Button("Refresh State") { actions.send("refresh") }.disabled(!actions.flag("attached"))
                    Button("Inspect Actual Graph") { actions.command("profile_action", method: "graph.inspect") }.disabled(!actions.flag("control_edit_available"))
                }
                ExactObservation("Actual State and Playback Observations", value: actions.snapshot?.state ?? .null)
                ExactObservation("Actual Graph and Recovery State", value: actions.value("profiles")["graph_inspection"])
                HStack {
                    Button("Read Signal Path") { read("signal_path.get") }
                    Button("Read Metrics") { read("metrics.get") }
                    Button("Read Recovery Events") { read("events.get", fields: ["cursor": .null]) }
                }.disabled(!actions.flag("diagnostic_read_available"))
                if diagnostic["signal_path"] != .null {
                    SignalPathView(read: diagnostic["signal_path"], state: actions.flag("connected") ? actions.snapshot?.state ?? .null : .null)
                    ExactObservation("Full signal path report", value: diagnostic["signal_path"])
                }
                ExactObservation("Metrics", value: diagnostic["metrics"])
                ExactObservation("Recovery Events", value: diagnostic["events"])
                HStack {
                    TextField("Event cursor (after sequence)", text: $cursor)
                    Button("Read Event Page") {
                        store.perform {
                            read("events.get", fields: ["cursor": .object(["owner_id": actions.snapshot?.state["owner_id"] ?? .null, "after_sequence": .uint(try wholeNumber(cursor, name: "Event cursor"))])])
                        }
                    }
                    Button("Next Event Page") {
                        read("events.get", fields: ["cursor": .object(["owner_id": diagnostic["events"]["binding"]["owner_id"], "after_sequence": diagnostic["events"]["report"]["next_sequence"]])])
                    }.disabled(diagnostic["events"] == .null)
                }.disabled(!actions.flag("diagnostic_read_available"))
                DiagnosticExportView(store: store, actions: actions)
                ReceiptsView(store: store, actions: actions, embedded: true)
            }.padding()
        }
        .onAppear {
            cursor = store.drafts["diagnostic_cursor"]?.string ?? ""
        }
        .onDisappear {
            store.drafts["diagnostic_cursor"] = .string(cursor)
        }
    }
    func read(_ method: String, fields: [String: JSONValue] = [:]) { actions.command("diagnostic_action", method: method, fields: fields) }
}

struct DiagnosticExportView: View {
    @ObservedObject var store: ControllerStore
    let actions: NativeActions
    @State private var directory = ""
    @State private var digest = ""
    private var diagnostic: JSONValue { actions.value("diagnostics") }
    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 8) {
                Label("Report preview", systemImage: "doc.text.magnifyingglass").font(.headline)
                Toggle("Include a playback test result", isOn: Binding(
                    get: { diagnostic["include_playback_test"].bool },
                    set: { selectPlaybackTest(enabled: $0) }
                )).disabled(!actions.flag("connected"))
                if diagnostic["include_playback_test"].bool {
                    Button("Choose playback-test.json…") {
                        store.choosePath(directory: false) { path in
                            selectPlaybackTest(enabled: true, path: path)
                        }
                    }.disabled(!actions.flag("diagnostic_read_available"))
                    let result = diagnostic["playback_test"]
                    if let frames = result["output_frames"].uint, let total = result["fixture_frames"].uint {
                        let outcome = result["outcome"].string == "passed" ? "Passed" : "Failed"
                        if result["fixture"].string == "branch_impulse_v1" {
                            Text("Public graph test · \(outcome) · \(total) input frames · \(frames) output frames")
                        } else {
                            Text("\(outcome) · \(frames) of \(total) frames at the engine output")
                        }
                        ExactObservation("Selected playback test result", value: result)
                    }
                }
                Button("Capture Redacted Preview") {
                    let result = diagnostic["playback_test"]
                    read("diagnostics.preview", fields: result == .null ? [:] : ["playback_test": result])
                }.disabled(!actions.flag("diagnostic_read_available") || !diagnostic["preview_available"].bool)
                if let bytes = diagnostic["preview"]["report"]["bytes"].string {
                    NativeTextEditor(text: .constant(bytes), editable: false, label: "Exact redacted diagnostic preview").frame(minHeight: 220)
                    ExactObservation("Preview Binding and Digest", value: diagnostic["preview"])
                }
            }
            Divider()
            VStack(alignment: .leading, spacing: 8) {
                Label("Export", systemImage: "square.and.arrow.up").font(.headline)
                HStack {
                    TextField("Destination Directory", text: $directory)
                    Button("Choose Parent…") { store.choosePath(directory: true) { directory = $0 + "/Earph Diagnostics" } }
                }
                HStack {
                    Button("Mark Preview Reviewed") { actions.send("review_diagnostic_preview") }
                    Button("Export Reviewed Preview") {
                        read("diagnostics.export", fields: ["directory": .string(directory), "expected_sha256": diagnostic["preview"]["report"]["sha256"]])
                    }.disabled(!actions.flag("diagnostic_preview_reviewed"))
                }.disabled(!actions.flag("control_edit_available") || diagnostic["preview"] == .null)
            }
            Divider()
            VStack(alignment: .leading, spacing: 8) {
                Label("Inspect a saved report", systemImage: "doc.viewfinder").font(.headline)
                TextField("Inspection SHA-256", text: $digest).font(.body.monospaced())
                Button("Inspect Diagnostic Artifact") { read("diagnostics.inspect", fields: ["directory": .string(directory), "expected_sha256": .string(digest)]) }
                    .disabled(!actions.flag("diagnostic_read_available"))
                Text("Inspection does not repair files. Cancellation does not prove worker retirement or absence of filesystem effects.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
        .onAppear {
            directory = diagnostic["directory"].string ?? ""
            digest = store.drafts["diagnostic_digest"]?.string ?? ""
        }
        .onDisappear { store.drafts["diagnostic_digest"] = .string(digest) }
        .onChange(of: directory) { _, value in actions.send("diagnostic_destination", fields: ["directory": .string(value)]) }
    }
    private func selectPlaybackTest(enabled: Bool, path: String? = nil) {
        var fields: [String: JSONValue] = ["enabled": .bool(enabled), "owner": actions.snapshot?.state["owner_id"] ?? .null,
                                         "selection_revision": diagnostic["selection_revision"]]
        if let path { fields["path"] = .string(path) }
        actions.send("diagnostic_playback_test", fields: fields)
    }
    func read(_ method: String, fields: [String: JSONValue] = [:]) { actions.command("diagnostic_action", method: method, fields: fields) }
}

struct SignalPathView: View {
    let read: JSONValue
    var state: JSONValue = .null

    var body: some View {
        let formats = SignalPathFormats(read)
        let compiled = CompiledSignalPath(read["report"]["resolved"])
        GroupBox("Signal Path") {
            VStack(alignment: .leading, spacing: 8) {
                if let stream = SendspinSignalFormats(state: state, read: read) {
                    LabeledContent("Original recording", value: stream.original)
                    LabeledContent("Received stream", value: stream.received)
                    LabeledContent("Output stream", value: stream.output)
                } else {
                    LabeledContent("Source PCM", value: formats.source)
                }
                LabeledContent("Graph destination", value: formats.destination)
                LabeledContent("Observed output client", value: formats.client)
                LabeledContent("Observed device", value: formats.device)
                if SignalPathFormats.reportsClipping(read) {
                    Label("Clipping detected in this reading", systemImage: "exclamationmark.triangle")
                }
                Divider()
                Text("Conversion reasons").font(.headline)
                if let status = compiled.conversionStatus { Text(status) }
                ForEach(compiled.conversions.indices, id: \.self) { index in
                    Text(compiled.conversions[index])
                }
                if !compiled.rateStages.isEmpty {
                    Divider()
                    Text("Formats and timing by stage").font(.headline)
                    ForEach(compiled.rateStages, id: \.self) { Text($0) }
                }
                Divider()
                Text("Compiled nodes").font(.headline)
                if let status = compiled.nodeStatus { Text(status) }
                ForEach(compiled.nodes, id: \.title) { node in
                    VStack(alignment: .leading) {
                        Text(node.title).fontWeight(.semibold)
                        Text(node.details.joined(separator: " · ")).foregroundStyle(.secondary)
                    }
                }
            }
            .textSelection(.enabled)
        }
    }
}

struct ReceiptsView: View {
    @ObservedObject var store: ControllerStore
    let actions: NativeActions
    var embedded = false
    var body: some View {
        if embedded { receiptList }
        else { ScrollView { receiptList.padding() } }
    }
    var receiptList: some View {
        VStack(alignment: .leading) {
            Text("Accepted means pending Engine work. Applied describes the operation and does not prove physical audio presentation.")
            ForEach(actions.value("receipts").array, id: \.self) { receipt in
                DisclosureGroup("\(receipt["method"].text) · \(receipt["presentation"].text)") {
                    VStack(alignment: .leading) {
                        Text("Request: \(receipt["request_id"].text)").textSelection(.enabled)
                        if receipt["owner_changed"].bool { Text("The Engine owner changed. Reconciliation of the old target is blocked.") }
                        ExactObservation("Outcome", value: receipt["outcome"])
                        ExactObservation("Client or Protocol Failure", value: receipt["failure"])
                        Button("Reconcile Exact Request") { actions.send("reconcile", fields: ["request_id": receipt["request_id"]]) }
                            .disabled(!actions.flag("attached") || receipt["in_flight"].bool || receipt["owner_changed"].bool || !["accepted", "uncertain"].contains(receipt["presentation"].string?.lowercased() ?? ""))
                        capturedArtifactActions(receipt)
                        NativeTextEditor(text: .constant(receipt["request_json"].string ?? "No exact request retained."), editable: false, label: "Exact local request").frame(minHeight: 130)
                        NativeTextEditor(text: .constant(receipt["reply_json"].string ?? "No exact reply received."), editable: false, label: "Exact local reply").frame(minHeight: 130)
                    }
                }
            }
            if actions.value("receipts").array.isEmpty { Text("No retained requests yet.").foregroundStyle(.secondary) }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
    @ViewBuilder
    func capturedArtifactActions(_ receipt: JSONValue) -> some View {
        let command = receipt["command"]
        if ["diagnostics.export", "diagnostics.inspect"].contains(receipt["method"].string ?? "") {
            HStack {
                Button("Inspect Captured Destination") {
                    actions.command("diagnostic_action", method: "diagnostics.inspect", fields: ["directory": command["directory"], "expected_sha256": command["expected_sha256"]])
                }
                Button("Request Diagnostic Cancellation") {
                    actions.command("diagnostic_action", method: "diagnostics.cancel", fields: ["request_id": receipt["request_id"]])
                }
            }.disabled(!actions.flag("diagnostic_read_available") || receipt["owner_changed"].bool)
        }
        if receipt["method"].string == "profiles.export" {
            Button("Inspect Captured Export Destination") {
                actions.command("profile_action", method: "profiles.package_inspect", fields: ["directory": command["directory"]])
            }.disabled(!actions.flag("control_edit_available") || receipt["owner_changed"].bool || ["accepted", "uncertain", "queued"].contains(receipt["presentation"].string?.lowercased() ?? ""))
        }
    }
}
