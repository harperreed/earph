// ABOUTME: Displays the position published by Music Assistant.
// ABOUTME: Previews a seek locally and submits only the final position on the original track.
import SwiftUI

struct ListenerTimeline: View {
    let actions: NativeActions
    let palette: ListenerPalette
    @State private var hover: Double?
    private struct Drag {
        let target: ListenerSeek?
        var position: Double
    }
    @GestureState private var drag: Drag? = nil
    private var timeline: PlaybackTimeline? { PlaybackTimeline(actions.snapshot) }
    private var seek: ListenerSeek? { ListenerSeek(actions.snapshot) }

    var body: some View {
        GeometryReader { space in
            let width = max(1, space.size.width)
            let draft = drag?.target == seek && seek != nil ? drag?.position : nil
            let position = draft ?? timeline?.fraction ?? 0
            let preview = draft ?? hover
            ZStack(alignment: .topLeading) {
                Capsule().fill(palette.track.color).frame(height: 4)
                Capsule().fill(palette.accent.color).frame(width: width * position, height: 4)
                if timeline?.fraction != nil {
                    let size: CGFloat = preview == nil ? 12 : 16
                    Circle().fill(palette.text.color).frame(width: size, height: size)
                        .position(x: width * position, y: 2)
                }
                if let preview, let time = timeline?.preview(at: preview) {
                    Text(time).padding(.horizontal, 8).padding(.vertical, 4)
                        .background(palette.surface2.color, in: Capsule())
                        .position(x: min(width - 30, max(30, width * preview)), y: -20)
                }
                HStack {
                    Text(timeline?.elapsed ?? "–:––")
                    Spacer()
                    if let remaining = timeline?.remaining { Text("−" + remaining) }
                }.foregroundStyle(palette.tertiary.color).offset(y: 12)
            }
            .font(.system(size: 12, design: .monospaced))
            .frame(width: width, height: 28, alignment: .topLeading)
            .padding(.vertical, 8).contentShape(Rectangle()).offset(y: -8)
            .onContinuousHover { phase in
                if case .active(let point) = phase, seek != nil {
                    hover = fraction(point.x, width)
                } else {
                    hover = nil
                }
            }
            .gesture(
                DragGesture(minimumDistance: 0)
                    .updating($drag) { event, state, _ in
                        let value = fraction(event.location.x, width)
                        if state == nil { state = Drag(target: seek, position: value) } else { state?.position = value }
                    }
                    .onEnded { event in
                        if let target = drag?.target { submit(target, fraction(event.location.x, width)) }
                    })
        }
        .frame(height: 28)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Track progress")
        .accessibilityValue([timeline?.elapsed, timeline?.duration].compactMap { $0 }.joined(separator: " of "))
        .accessibilityAdjustableAction { direction in
            guard let seek, let progress = timeline?.fraction else { return }
            submit(seek, min(1, max(0, progress + (direction == .increment ? 0.05 : -0.05))))
        }
        .onChange(of: seek) { _, _ in hover = nil }
    }

    private func fraction(_ x: CGFloat, _ width: CGFloat) -> Double {
        min(1, max(0, Double(x / width)))
    }

    private func submit(_ drag: ListenerSeek, _ position: Double) {
        guard let current = actions.store.snapshot, let command = drag.command(at: position, in: current) else {
            actions.store.error = "The track or the available seek range changed. Try again."
            return
        }
        NativeActions(store: actions.store, snapshot: current).sendServerCommand(command)
    }
}
