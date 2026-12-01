// ABOUTME: Presents artwork for local playback and connection facts for the current Music Assistant session.
// ABOUTME: Embeds the same session-bound signal report used by the compact player's Signal control.
import SwiftUI

struct ListenerInspector<Artwork: View>: View {
    let actions: NativeActions
    @ViewBuilder let artwork: () -> Artwork

    var body: some View {
        GeometryReader { bounds in
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if let snapshot = actions.snapshot, snapshot.hasServerQueue {
                        session(snapshot)
                    } else {
                        artwork()
                    }
                    Divider()
                    ListenerSignal(actions: actions, embedded: true)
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
                if snapshot.flag("connected"), upstream["controller"].bool {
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
