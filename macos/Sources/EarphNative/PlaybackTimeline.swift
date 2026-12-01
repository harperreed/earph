// ABOUTME: Shows the audible clock or the current track’s reported source position.
// ABOUTME: Keeps the final seek inside the frame bounds published by the engine.
import Foundation

struct PlaybackTimeline {
    private let total: UInt64
    private let rate: UInt64
    private let position: UInt64?
    let usesSourcePosition: Bool

    init?(_ snapshot: NativeSnapshot?, display: QueuePresentation? = nil) {
        guard let snapshot, snapshot.state["source"].string == "local_file",
              let id = snapshot.state["active_entry_id"].string else { return nil }
        let bounds = snapshot.root["flags"]["seek_bounds"]
        let playback = snapshot.state["playback"]
        let queue = display?.queue ?? snapshot.root["queue"]
        guard playback["source_entry_id"].string == id,
              let entry = queue["entries"].array.first(where: { $0["id"].string == id }),
              let rate = entry["status"]["format"]["sample_rate_hz"].uint, rate > 0 else { return nil }
        let total: UInt64
        if bounds["entry_id"].string == id, let frames = bounds["total_frames"].uint, frames > 0 {
            total = frames
        } else if display != nil, snapshot.flag("queue_stale"), entry["status"]["state"].string == "ready",
                  let frames = entry["status"]["total_frames"].uint, frames > 0 {
            total = frames
        } else {
            return nil
        }
        self.total = total
        self.rate = rate
        let audibleEntry = playback["audible_entry_id"].string
        if audibleEntry == id, let audible = playback["audible_source_position_frames"].uint {
            position = min(audible, total)
            usesSourcePosition = false
        } else if (audibleEntry == nil || audibleEntry == id),
                  ["playing", "paused"].contains(snapshot.state["transport"].string ?? ""),
                  let source = playback["source_position_frames"].uint {
            position = min(source, total)
            usesSourcePosition = true
        } else {
            position = nil
            usesSourcePosition = false
        }
    }

    var fraction: Double? { position.map { Double($0) / Double(total) } }
    var elapsed: String? { position.map(time) }
    var elapsedLabel: String? {
        guard let elapsed else { return nil }
        return usesSourcePosition ? "Source " + elapsed : elapsed
    }
    var duration: String { time(total) }
    var remaining: String? { position.map { time(total - $0) } }

    func time(at fraction: Double) -> String? { frame(at: fraction).map(time) }
    func seekCommand(at fraction: Double) -> JSONValue? { frame(at: fraction).map(LocalSeekUnit.pcmFrames.command) }

    static func seekCommand(at fraction: Double, began: NativeSnapshot, current: NativeSnapshot) -> JSONValue? {
        // Render tokens expire while the thumb is held. Require the same engine context before using a fresh token.
        let context = ["owner_id", "zone_id", "session_id", "revision", "epochs", "output", "device_epoch", "graph_epoch", "active_entry_id"]
        guard began.state["owner_id"].string != nil, began.state["session_id"].string != nil,
              current.flag("control_edit_available"), current.root["basis_token"].string != nil,
              context.allSatisfy({ began.state[$0] == current.state[$0] }),
              let original = PlaybackTimeline(began), let latest = PlaybackTimeline(current),
              original.total == latest.total, original.rate == latest.rate else { return nil }
        return latest.seekCommand(at: fraction)
    }

    private func frame(at fraction: Double) -> UInt64? {
        guard fraction.isFinite, (0...1).contains(fraction) else { return nil }
        let frame = fraction * Double(total)
        if frame >= Double(total - 1) { return total - 1 }
        return UInt64(frame)
    }

    private func time(_ frame: UInt64) -> String {
        playbackClock(frame / rate)
    }
}
