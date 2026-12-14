// ABOUTME: Reads the track position and duration published by the current Music Assistant stream.
// ABOUTME: Keeps receiver progress within the duration reported by the server.
import Foundation

extension NativeSnapshot {
    var listenerServerStreaming: Bool {
        flag("connected") && hasServerQueue && state["session_id"].string != nil
            && state["sendspin_playback"]["phase"].string == "streaming"
    }
}

struct PlaybackTimeline {
    private let position: UInt64
    private let total: UInt64?

    init?(_ snapshot: NativeSnapshot?) {
        guard let snapshot, snapshot.listenerServerStreaming else { return nil }
        let track = snapshot.state["sendspin_now_playing"]
        guard let elapsed = track["position_ms"].uint else { return nil }
        if let duration = track["duration_ms"].uint, duration > 0 {
            total = duration
            position = min(elapsed, duration)
        } else {
            total = nil
            position = elapsed
        }
    }

    var elapsed: String { playbackClock(position / 1000) }
    var duration: String? { total.map { playbackClock($0 / 1000) } }
    var remaining: String? { total.map { playbackClock(($0 - position) / 1000) } }
    var fraction: Double? { total.map { Double(position) / Double($0) } }
    func preview(at fraction: Double) -> String? {
        guard let total, (0...1).contains(fraction) else { return nil }
        return playbackClock(UInt64(Double(total) * fraction / 1000))
    }
}
