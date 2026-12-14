// ABOUTME: Checks the receiver's artwork colors and live presentation without a window server.
// ABOUTME: Exercises the three handoff palettes and stale or missing Sendspin data.
import Foundation

@main
struct ListenerDesignTests {
    static func main() throws {
        let neutral = ListenerPalette.neutral
        precondition(ListenerPalette.extract([]) == neutral)
        precondition(neutral.ground == AlbumColor(0x121214) && neutral.accent == AlbumColor(0xe8a23a))
        for (base, accent, light, mid) in [
            (0x14202c, 0xe8a23a, 0xe9dfc9, 0x5f7c95),
            (0x3a1410, 0xff7a4d, 0xf6d7c3, 0x9c3b2a),
            (0x10291f, 0x9be38a, 0xe6f2da, 0x2f6b4f),
        ] {
            let pixels = [base, base, base, base, accent, light, mid].map(AlbumColor.init)
            let palette = ListenerPalette.extract(pixels)
            precondition(palette == ListenerPalette.extract(pixels.reversed()))
            precondition(palette.accent.contrast(with: AlbumColor(accent)) < 1.25)
            checkContrast(palette)
        }
        for gray in [0, 0x808080, 0xffffff, 0x050007, 0xfaee00] {
            checkContrast(ListenerPalette.extract([AlbumColor(gray)]))
        }

        let bands = Array(repeating: JSONValue.int(-28), count: 40)
        let meter: JSONValue = .object([
            "bands_dbfs": .array(bands), "rms_dbfs": .array([.int(-20), .int(-22)]),
            "peak_dbfs": .array([.int(-8), .uint(0)]),
        ])
        func live(
            _ phase: String = "streaming", entry: String = "Harbour Hours", seek: Bool = true, revision: UInt64 = 1
        ) throws -> NativeSnapshot {
            try NativeSnapshot(
                json: JSONValue.object([
                    "version": .uint(1),
                    "flags": .object(["connected": .bool(true), "control_edit_available": .bool(true)]),
                    "state": .object([
                        "source": .string("sendspin"), "owner_id": .string("one"), "session_id": .string("room"),
                        "revision": .uint(revision),
                        "sendspin_now_playing": .object([
                            "title": .string(entry), "duration_ms": .uint(200000), "position_ms": .uint(15000),
                        ]),
                        "sendspin_playback": .object([
                            "phase": .string(phase), "meter": meter,
                            "received_format": .object([
                                "format": .object([
                                    "representation": .string("signed24"), "sample_rate_hz": .uint(96000),
                                ])
                            ]),
                            "timing": .object([
                                "anchored": .bool(true), "last_error_us": .int(-400), "underruns": .uint(2),
                            ]),
                            "upstream": .object([
                                "controller": .bool(true),
                                "commands": .array(
                                    seek ? [.string("seek"), .string("shuffle"), .string("repeat_one")] : []),
                                "seek_max_ms": .uint(170000),
                            ]),
                        ]),
                    ]),
                ]).encoded())
        }
        let current = try live()
        let status = ListenerReadings(current)
        let fixtures = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("fixtures")
        let source = try Data(contentsOf: fixtures.appendingPathComponent("listener-sendspin-clipping.json"))
        var clipped = try JSONDecoder().decode(JSONValue.self, from: source)["state"].object!
        func withGraph() throws -> ListenerReadings {
            let snapshot = try NativeSnapshot(
                json: JSONValue.object([
                    "version": .uint(1), "flags": .object(["connected": .bool(true)]), "state": .object(clipped),
                ]).encoded())
            return ListenerReadings(snapshot)
        }
        let warning = try withGraph()
        precondition(warning.status == "Clipping")
        clipped["graph_epoch"] = .uint(4)
        let fresh = try withGraph()
        precondition(fresh.status == "Rate match")
        precondition(current.serverQueueCommand(.shuffle)?["command"].string == "shuffle")
        precondition(current.serverQueueCommand(.repeatOne)?["command"].string == "repeat_one")
        precondition(current.serverQueueCommand(.unshuffle) == nil && current.serverQueueCommand(.repeatOff) == nil)
        precondition(status.format == "PCM 24/96" && status.timingError == "−0.4 ms")
        precondition(status.meter?.bands.count == 40 && status.meter?.peak == [-8, 0])
        precondition(status.underruns == 2)
        precondition(status.spokenFormat == "PCM, 24-bit, 96 kilohertz")
        precondition(status.original == nil)
        precondition(status.meter?.rms == [-20, -22])
        precondition(ListenerMeter(.object(["bands_dbfs": .array(bands)])) == nil)
        let closed = ListenerReadings(try live("closed"))
        precondition(closed.meter == nil && closed.timingError == nil && closed.format == nil)
        let seek = ListenerSeek(current)!
        precondition(PlaybackTimeline(current)?.preview(at: 0.5) == "1:40")
        precondition(PlaybackTimeline(current)?.preview(at: .nan) == nil)
        precondition(seek.command(at: 0.5, in: current)?["position_ms"].uint == 100000)
        precondition(seek.command(at: 1, in: current) == nil)
        let changed = try live(entry: "Another song")
        let revoked = try live(seek: false)
        let reconnected = try live(revision: 3)
        precondition(seek.command(at: 0.5, in: reconnected) == nil)
        precondition(seek.command(at: 0.5, in: changed) == nil && seek.command(at: 0.5, in: revoked) == nil)
        precondition(ListenerSeek(revoked) == nil)
        print("PASS cover palettes, legibility, signal readings, server seek and rollover")
    }

    static func checkContrast(_ palette: ListenerPalette) {
        for ink in [palette.text, palette.secondary, palette.tertiary, palette.accent] {
            precondition(ink.contrast(with: palette.ground) >= 4.5)
        }
        precondition(palette.onAccent.contrast(with: palette.accent) >= 4.5)
    }
}
