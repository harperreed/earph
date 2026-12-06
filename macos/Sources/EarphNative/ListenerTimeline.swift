// ABOUTME: Displays the position published by Music Assistant.
// ABOUTME: Shows duration and progress when the server provides a track length.
import SwiftUI

struct ListenerTimeline: View {
    let timeline: PlaybackTimeline

    var body: some View {
        HStack {
            Text(timeline.elapsed).accessibilityLabel("Elapsed \(timeline.elapsed)")
            if let fraction = timeline.fraction, let duration = timeline.duration {
                ProgressView(value: fraction).progressViewStyle(.linear).accessibilityLabel("Track progress")
                Text(duration).accessibilityLabel("Duration \(duration)")
            }
        }.font(.caption.monospacedDigit()).foregroundStyle(.secondary).padding(.top, 6)
    }
}
