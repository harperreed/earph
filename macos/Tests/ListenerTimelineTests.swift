// ABOUTME: Checks the clock shown for a live Music Assistant stream.
// ABOUTME: Exercises missing metadata, changed connections, and the end of a track.
import Foundation

@main
struct ListenerTimelineTests {
    static func main() throws {
        func clock(position: UInt64? = 83_500, duration: UInt64? = 241_000,
                   source: String = "sendspin", phase: String = "streaming",
                   connected: Bool = true) throws -> PlaybackTimeline? {
            let snapshot = try NativeSnapshot(json: JSONValue.object([
                "version": .uint(1), "flags": .object(["connected": .bool(connected)]),
                "state": .object([
                    "source": .string(source), "session_id": .string("listening"),
                    "sendspin_playback": .object(["phase": .string(phase)]),
                    "sendspin_now_playing": .object([
                        "position_ms": position.map(JSONValue.uint) ?? .null,
                        "duration_ms": duration.map(JSONValue.uint) ?? .null
                    ])
                ])
            ]).encoded())
            return PlaybackTimeline(snapshot)
        }
        let track = try clock()
        precondition(track?.elapsed == "1:23" && track?.duration == "4:01")
        precondition(track?.fraction == 83_500.0 / 241_000.0)
        let ended = try clock(position: 260_000)
        precondition(ended?.fraction == 1 && ended?.remaining == "0:00")
        for duration in [nil, UInt64(0)] {
            let live = try clock(duration: duration)
            precondition(live?.elapsed == "1:23" && live?.fraction == nil && live?.duration == nil)
        }
        let missing = try clock(position: nil)
        let local = try clock(source: "local_file")
        let waiting = try clock(phase: "awaiting_stream")
        let offline = try clock(connected: false)
        precondition([missing, local, waiting, offline].allSatisfy { $0 == nil })
        print("PASS receiver clock follows current Sendspin metadata")
    }
}
