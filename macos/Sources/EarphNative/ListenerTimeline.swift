// ABOUTME: Shows the song position and labels the source clock when the output omits audible timing.
// ABOUTME: Submits one seek when the engine still owns the track that the listener began scrubbing.
import AppKit
import SwiftUI

struct ListenerTimeline: View {
    @ObservedObject var store: ControllerStore
    var inToolbar = false
    @State private var draft: Double?

    var body: some View {
        let timeline = PlaybackTimeline(store.snapshot, display: store.displayedQueue)
        let preview = draft.flatMap { timeline?.time(at: $0) }
        VStack(spacing: 2) {
            TimelineSlider(store: store, compact: inToolbar, position: draft ?? timeline?.fraction ?? 0,
                           available: store.snapshot?.localSeekUnit == .pcmFrames
                               && timeline != nil && store.flag("control_edit_available"),
                           valueDescription: preview ?? timeline?.elapsedLabel ?? "Position unavailable",
                           preview: { draft = $0 })
                .frame(maxWidth: .infinity)
            // Clock text can change width during a drag. Keep it off the slider's horizontal axis.
            if !inToolbar { HStack {
                Text(preview ?? timeline?.elapsedLabel ?? "–:––")
                    .help(timeline?.usesSourcePosition == true ? "Position read from the track. This output does not report audible time." : "Playback position")
                Spacer()
                Text(timeline?.duration ?? "–:––")
            } }
        }
        .font(.caption.monospacedDigit())
        .foregroundStyle(.secondary)
    }
}

private struct TimelineSlider: NSViewRepresentable {
    let store: ControllerStore
    let compact: Bool
    let position: Double
    let available: Bool
    let valueDescription: String
    let preview: (Double?) -> Void

    func makeNSView(context: Context) -> TrackPositionSlider {
        let slider = TrackPositionSlider()
        slider.minValue = 0
        slider.maxValue = 1
        slider.isContinuous = true
        slider.target = slider
        slider.action = #selector(TrackPositionSlider.positionChanged)
        slider.setAccessibilityLabel("Playback position")
        slider.setContentHuggingPriority(.defaultLow, for: .horizontal)
        return slider
    }

    func updateNSView(_ slider: TrackPositionSlider, context: Context) {
        slider.controlSize = compact ? .mini : .regular
        slider.store = store
        slider.preview = preview
        slider.setAccessibilityValueDescription(valueDescription)
        // The native control owns its thumb until mouseUp, including during owner polls.
        guard !slider.trackingThumb else { return }
        slider.isEnabled = available
        slider.doubleValue = position
    }
}

private final class TrackPositionSlider: NSSlider {
    weak var store: ControllerStore?
    var preview: ((Double?) -> Void)?
    private(set) var trackingThumb = false

    override func mouseDown(with event: NSEvent) {
        guard isEnabled, let began = store?.snapshot else { return }
        let initial = doubleValue
        trackingThumb = true
        super.mouseDown(with: event)
        let destination = doubleValue
        trackingThumb = false
        preview?(nil)
        if window != nil && destination != initial { seek(to: destination, from: began) }
    }

    @objc func positionChanged() {
        if trackingThumb { preview?(doubleValue) }
        else if let began = store?.snapshot { seek(to: doubleValue, from: began) }
    }

    private func seek(to position: Double, from began: NativeSnapshot) {
        guard let store, let current = store.snapshot else { return }
        guard let command = PlaybackTimeline.seekCommand(at: position, began: began, current: current) else {
            store.error = "Playback changed while you were seeking. Choose the position again."
            return
        }
        store.send("control_edit", fields: ["command": command], captured: current)
    }
}
