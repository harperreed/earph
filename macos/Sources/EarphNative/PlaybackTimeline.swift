// ABOUTME: Maps the audible source clock to the current local track.
// ABOUTME: Keeps the final seek inside the frame bounds published by the engine.
import Foundation

struct PlaybackTimeline {
    private let total: UInt64
    private let rate: UInt64
    private let position: UInt64?

    init?(_ snapshot: NativeSnapshot?) {
        guard let snapshot, snapshot.state["source"].string == "local_file",
              let id = snapshot.state["active_entry_id"].string else { return nil }
        let bounds = snapshot.root["flags"]["seek_bounds"]
        let playback = snapshot.state["playback"]
        guard bounds["entry_id"].string == id, playback["source_entry_id"].string == id,
              let total = bounds["total_frames"].uint, total > 0,
              let entry = snapshot.root["queue"]["entries"].array.first(where: { $0["id"].string == id }),
              let rate = entry["status"]["format"]["sample_rate_hz"].uint, rate > 0 else { return nil }
        self.total = total
        self.rate = rate
        position = playback["audible_entry_id"].string == id
            ? playback["audible_source_position_frames"].uint.map { min($0, total) } : nil
    }

    var fraction: Double? { position.map { Double($0) / Double(total) } }
    var elapsed: String? { position.map(time) }
    var duration: String { time(total) }

    func time(at fraction: Double) -> String? { frame(at: fraction).map(time) }
    func seekCommand(at fraction: Double) -> JSONValue? { frame(at: fraction).map(LocalSeekUnit.pcmFrames.command) }

    private func frame(at fraction: Double) -> UInt64? {
        guard fraction.isFinite, (0...1).contains(fraction) else { return nil }
        let frame = fraction * Double(total)
        if frame >= Double(total - 1) { return total - 1 }
        return UInt64(frame)
    }

    private func time(_ frame: UInt64) -> String {
        let seconds = frame / rate
        let remainder = String(format: "%02llu", seconds % 60)
        return "\(seconds / 60):\(remainder)"
    }
}
