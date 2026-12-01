// ABOUTME: Checks the listener clock against source frames and the owner's active queue entry.
// ABOUTME: Exercises seek boundaries and unknown positions at a gapless track change.
import Foundation

@main
struct ListenerTimelineTests {
    static func main() throws {
        func observation(source: String = "local_file", boundsID: String = "track",
                         audibleID: String? = "track", sourceFrame: UInt64 = 288_000,
                         transport: String = "playing", total: UInt64 = 960_000,
                         token: String = "first", stream: UInt64 = 2) throws -> NativeSnapshot {
            let status: JSONValue = .object(["format": .object(["sample_rate_hz": .uint(48_000)])])
            return try NativeSnapshot(json: JSONValue.object([
                "version": .uint(1), "basis_token": .string(token),
                "flags": .object(["control_edit_available": .bool(true),
                                  "seek_bounds": .object(["entry_id": .string(boundsID), "total_frames": .uint(total)])]),
                "state": .object(["owner_id": .string("owner"), "zone_id": .string("zone"), "session_id": .string("session"),
                                  "epochs": .object(["session": .uint(1), "stream": .uint(stream)]),
                                  "revision": .uint(27), "device_epoch": .uint(4), "graph_epoch": .uint(1), "source": .string(source),
                                  "transport": .string(transport), "active_entry_id": .string("track"),
                                  "playback": .object(["source_entry_id": .string("track"),
                                                       "source_position_frames": .uint(sourceFrame),
                                                       "audible_entry_id": audibleID.map(JSONValue.string) ?? .null,
                                                       "audible_source_position_frames": audibleID == nil ? .null : .uint(240_000)])]),
                "queue": .object(["entries": .array([.object(["id": .string("track"), "status": status])])])
            ]).encoded())
        }

        try queueRefreshKeepsTheDisplay()
        let initial = try observation()
        let refreshed = try observation(token: "fresh-500")
        let replaced = try observation(token: "fresh-501", stream: 3)
        precondition(PlaybackTimeline.seekCommand(at: 0.25, began: initial, current: refreshed) == LocalSeekUnit.pcmFrames.command(240_000))
        precondition(PlaybackTimeline.seekCommand(at: 0.25, began: initial, current: replaced) == nil)
        let timeline = PlaybackTimeline(initial)!
        precondition(timeline.elapsed == "0:05" && timeline.remaining == "0:15" && timeline.duration == "0:20")
        precondition(timeline.fraction == 0.25 && timeline.elapsedLabel == "0:05")
        precondition(timeline.seekCommand(at: 0.25) == LocalSeekUnit.pcmFrames.command(240_000))
        precondition(timeline.seekCommand(at: 1) == LocalSeekUnit.pcmFrames.command(959_999))
        precondition(timeline.seekCommand(at: .nan) == nil)
        let playing = try PlaybackTimeline(observation(audibleID: nil))!
        precondition(playing.elapsed == "0:06" && playing.fraction == 0.3 && playing.elapsedLabel == "Source 0:06",
                     "A playing track with a source clock must advance when the output omits its clock.")
        let paused = try PlaybackTimeline(observation(audibleID: nil, sourceFrame: 0, transport: "paused"))!
        precondition(paused.elapsed == "0:00")
        let preparing = try PlaybackTimeline(observation(audibleID: nil, transport: "preparing"))!
        precondition(preparing.elapsed == nil && preparing.remaining == nil)
        let boundary = try PlaybackTimeline(observation(audibleID: "previous"))!
        precondition(boundary.fraction == nil && boundary.elapsed == nil)
        let longMix = try PlaybackTimeline(observation(total: 3_723 * 48_000))!
        precondition(longMix.duration == "1:02:03")
        let huge = try PlaybackTimeline(observation(total: UInt64.max))!
        precondition(huge.seekCommand(at: 1) == LocalSeekUnit.pcmFrames.command(UInt64.max - 1))
        let stale = try observation(boundsID: "previous")
        let network = try observation(source: "sendspin")
        let empty = try observation(total: 0)
        precondition([stale, network, empty].allSatisfy { PlaybackTimeline($0) == nil })
        print("PASS listener timeline uses the audible source clock and bounds seeks to the active local track")
    }

    static func queueRefreshKeepsTheDisplay() throws {
        let row: JSONValue = .object(["id": .string("song"), "path": .string("/music/one.wav"),
            "status": .object(["state": .string("ready"), "total_frames": .uint(96_000),
                               "format": .object(["sample_rate_hz": .uint(48_000)])])])
        let queue: JSONValue = .object(["entries": .array([row]), "selected": .string("song")])
        let labels: JSONValue = .object(["song": .object(["title": .string("Night Ferry")])])
        func read(stale: Bool, owner: String = "first", connected: Bool = true, empty: Bool = false) throws -> NativeSnapshot {
            try NativeSnapshot(json: JSONValue.object([
                "version": .uint(1), "queue": empty ? .object(["entries": .array([])]) : queue,
                "queue_track_labels": stale ? .null : labels,
                "flags": .object(["connected": .bool(connected), "queue_stale": .bool(stale)]),
                "state": .object(["zone_id": .string("main"), "owner_id": .string(owner),
                                  "active_entry_id": .string("song"), "source": .string("local_file"),
                                  "playback": .object(["source_entry_id": .string("song")])])
            ]).encoded())
        }
        let fresh = try read(stale: false)
        let display = fresh.queueForDisplay(previous: nil)
        let busy = try read(stale: true)
        let during = busy.queueForDisplay(previous: display)
        precondition(during?.queue == queue && during?.trackLabels == labels)
        precondition(PlaybackTimeline(busy, display: during)?.duration == "0:02")
        precondition(PlaybackTimeline(busy) == nil, "A visible duration must not authorize a seek.")
        let replacement = try read(stale: true, owner: "second")
        let disconnected = try read(stale: true, connected: false)
        let emptied = try read(stale: false, empty: true)
        precondition(replacement.queueForDisplay(previous: display) == nil)
        precondition(disconnected.queueForDisplay(previous: display) == nil)
        precondition(emptied.queueForDisplay(previous: display)?.queue["entries"].array.isEmpty == true)
    }
}
