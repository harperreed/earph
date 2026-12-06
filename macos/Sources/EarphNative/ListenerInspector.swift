// ABOUTME: Presents connection facts and signal information for the current Music Assistant session.
// ABOUTME: Embeds the same session-bound signal report used by the compact player's Signal control.
import SwiftUI

struct ListenerInspector: View {
    let actions: NativeActions

    var body: some View {
        GeometryReader { bounds in
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if let snapshot = actions.snapshot { session(snapshot) }
                    Divider()
                    if actions.snapshot?.hasServerQueue == true && actions.flag("connected") {
                        ListenerSignal(actions: actions, embedded: true)
                    } else {
                        Text("Signal path").font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
                        Text("Play a track in Music Assistant to see its signal path.")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                }
                .padding(14)
                .frame(maxWidth: .infinity, minHeight: bounds.size.height, alignment: .topLeading)
            }
        }
        .accessibilityIdentifier("listener-inspector")
    }

    private func session(_ snapshot: NativeSnapshot) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Session").font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
            Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 6) {
                fact("Source", "Music Assistant")
                if let server = snapshot.root["paired_setup"]["owned_target"]["server"].string,
                   let host = URLComponents(string: server)?.host {
                    fact("Server", host)
                }
                fact("Protocol", "Sendspin")
                fact("State", snapshot.listenerConnectionLabel)
                let upstream = snapshot.state["sendspin_playback"]["upstream"]
                if snapshot.flag("connected"), snapshot.hasServerQueue, upstream["controller"].bool {
                    let commands = upstream["commands"].array.compactMap { $0.string?.capitalized }
                    if !commands.isEmpty { fact("Controls", commands.joined(separator: " · ")) }
                }
            }
            .font(.callout)
        }
        .textSelection(.enabled)
    }

    private func fact(_ name: String, _ value: String) -> some View {
        GridRow {
            Text(name).foregroundStyle(.secondary)
            Text(value).fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }
}
