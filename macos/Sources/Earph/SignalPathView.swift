// ABOUTME: Presents an observed signal path and its processing details.
// ABOUTME: Shows the received and output formats for a Sendspin stream.
import SwiftUI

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
