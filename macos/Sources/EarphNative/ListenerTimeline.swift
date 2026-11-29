// ABOUTME: Shows the song position and labels the source clock when the output omits audible timing.
// ABOUTME: Submits one seek when the engine still owns the track that the listener began scrubbing.
import SwiftUI

struct ListenerTimeline: View {
    @ObservedObject var store: ControllerStore
    @State private var captured: NativeSnapshot?
    @State private var draft: Double?

    var body: some View {
        let timeline = PlaybackTimeline(store.snapshot, display: store.displayedQueue)
        let preview = draft.flatMap { timeline?.time(at: $0) }
        HStack {
            Text(preview ?? timeline?.elapsedLabel ?? "–:––")
                .help(timeline?.usesSourcePosition == true ? "Position read from the track. This output does not report audible time." : "Playback position")
            Slider(value: Binding(get: { draft ?? timeline?.fraction ?? 0 }, set: { draft = $0 }),
                   in: 0...1, onEditingChanged: edit) {
                Text("Playback position")
            }
            .labelsHidden()
            .accessibilityValue(preview ?? timeline?.elapsedLabel ?? "Position unavailable")
            .disabled(store.snapshot?.localSeekUnit != .pcmFrames || timeline == nil || !store.flag("control_edit_available"))
            Text(timeline?.duration ?? "–:––")
        }
        .font(.caption.monospacedDigit())
        .foregroundStyle(.secondary)
    }

    private func edit(_ began: Bool) {
        if began {
            captured = store.snapshot
            return
        }
        defer { captured = nil; draft = nil }
        guard let captured, let draft, let current = store.snapshot else { return }
        guard let command = PlaybackTimeline.seekCommand(at: draft, began: captured, current: current) else {
            store.error = "Playback changed while you were seeking. Choose the position again."
            return
        }
        store.send("control_edit", fields: ["command": command], captured: current)
    }
}
