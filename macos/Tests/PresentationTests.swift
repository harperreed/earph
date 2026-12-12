// ABOUTME: Checks native presentation parsing and action construction at the Rust boundary.
// ABOUTME: Keeps integer identities exact and separates drafts from explicit owner actions.
import Foundation

@main
struct PresentationTests {
    static func coverReads() throws {
        var reads = [UInt64]()
        var cached: NativeCoverDetail?
        func display(_ source: String, _ id: UInt64?, closing: Bool = false) throws -> JSONValue {
            let key = source == "sendspin" ? "sendspin_cover" : "queue_cover"
            let root: JSONValue = .object([
                "version": .uint(1), "flags": .object(["connected": .bool(true), "ready_to_close": .bool(closing)]),
                "state": .object(["source": .string(source)]), key: .object(["detail_id": id.map(JSONValue.uint) ?? .null])
            ])
            var snapshot = try NativeSnapshot(json: root.encoded())
            snapshot.resolveCover(&cached) { id in
                reads.append(id)
                return id == 3 ? nil : "cover-\(id)"
            }
            return snapshot.root[key]["detail_png"]
        }
        let first = try display("local_file", 1)
        let repeated = try display("local_file", 1)
        let server = try display("sendspin", 2)
        let retired = try display("sendspin", 3)
        let missing = try display("sendspin", nil)
        precondition(first == .string("cover-1") && repeated == first && server == .string("cover-2"))
        precondition(retired == .null && missing == .null && cached == nil && reads == [1, 2, 3])
        _ = try display("local_file", 4)
        let closed = try display("local_file", 4, closing: true)
        precondition(closed == .null && cached == nil && reads == [1, 2, 3, 4])
    }

    static func signalPathFormats() throws {
        let read = try JSONDecoder().decode(JSONValue.self, from: Data("""
        {"report":{
          "resolved":{"native_output_format":{"sample_rate_hz":96000,"channels":"stereo","representation":"signed24"}},
          "observed":{"playback_format":{"sample_rate_hz":44100,"channels":"mono","representation":"signed16"},
            "backend":{"client_format":{"sample_rate_hz":96000,"channels":2,"representation":"float32"},"device_format":null}}
        }}
        """.utf8))
        let formats = SignalPathFormats(read)
        precondition(formats.source == "44100 Hz · Mono · Signed 16-bit")
        precondition(formats.destination == "96000 Hz · Stereo · Signed 24-bit")
        precondition(formats.client == "96000 Hz · Stereo · Float32")
        precondition(formats.device == "Unknown")
        let multichannel = SignalPathFormats(.object(["report": .object(["observed": .object([
            "backend": .object(["device_format": .object(["sample_rate_hz": .double(47999.5), "channels": .uint(8), "representation": .string("signed32")])])
        ])])]))
        precondition(multichannel.device == "47999.5 Hz · 8 channels · Signed 32-bit")
        precondition(multichannel.client == "Unknown")
    }

    static func compiledSignalPath() throws {
        let resolved = try JSONDecoder().decode(JSONValue.self, from: Data("""
        {"compiled_nodes":[{"alias":1,"kind":"gain","format":{"channels":"stereo","representation":"float64","sample_rate_hz":48000},
          "gain_linear":0.5,"bypass":false,"path_latency_frames":3,"implementation_version":"earph-structural-f64-v1"},
          {"alias":2,"kind":"bypass","format":{"channels":"stereo","representation":"float64","sample_rate_hz":48000},
           "gain_linear":null,"bypass":true,"path_latency_frames":3,"implementation_unavailable_reason":"not_observed"}],
         "conversions":[{"kind":"sample_format","reason":"integer_native_output","dither":"none_by_quantization_policy"}]}
        """.utf8))
        let path = CompiledSignalPath(resolved)
        precondition(path.nodes.map(\.title) == ["1 · Gain", "2 · Bypass"])
        precondition(path.nodes[0].details == [
            "48000 Hz · Stereo · Float64", "Path latency: 3 frames", "Bypass: off", "Linear gain: 0.5",
            "Implementation: earph-structural-f64-v1"
        ])
        precondition(path.nodes[1].details.contains("Bypass: on"))
        precondition(path.nodes[1].details.contains("Implementation: Not observed"))
        precondition(path.conversions == ["Sample format · Integer native output · Dither: None by quantization policy"])
        let streaming = CompiledSignalPath(.object(["nodes_unavailable_reason": .string("not_observed"), "conversions": .array([])]))
        precondition(streaming.nodeStatus == "Not observed" && streaming.conversionStatus == "No conversions")
        let input: JSONValue = .object(["sample_rate_hz": .uint(48000), "channels": .string("stereo"), "representation": .string("float64")])
        let output: JSONValue = .object(["sample_rate_hz": .uint(44100), "channels": .string("stereo"), "representation": .string("float64")])
        func stage(delay: JSONValue) -> String {
            let src: JSONValue = .object(["alias": .uint(2), "kind": .string("src"), "input_format": input, "output_format": output, "truncated_library_output_delay_frames": delay])
            let timing: JSONValue = .object(["kind": .string("streaming"), "stages": .array([src])])
            return CompiledSignalPath(.object(["timing": timing])).rateStages[0]
        }
        precondition(stage(delay: .uint(117)).contains("Converter delay 117 output frames (truncated)"), "Missing converter delay in output frames")
        precondition(stage(delay: .null).contains("Converter delay unknown"), "Missing delay must stay unknown")

        let capturedTiming = try JSONDecoder().decode(JSONValue.self, from: Data(contentsOf:
            URL(fileURLWithPath: "fixtures/contracts/mixed-rate-inspector-timing.json")))
        let mixed = CompiledSignalPath(.object(["timing": capturedTiming]))
        precondition(mixed.nodeStatus == nil && mixed.nodes.count == 6)
        precondition(mixed.nodes[1].title == "Stage 1 · Node 2 · Bypass" && mixed.nodes[1].details.contains("Bypass: on"))
        precondition(mixed.nodes[2].title == "Stage 4 · Node 1 · PEQ")
        precondition(mixed.nodes[4].title == "Stage 4 · Node 3 · Gain")
        precondition(mixed.nodes[4].details.contains("Linear gain: 0.5"))
        precondition(mixed.nodes[4].details.contains("Latency from stage input: 3 frames at 48000 Hz"))
        precondition(mixed.rateStages[1].contains("Algorithm version: earph-rubato-5.1.0-guarded-sinc-v1"))

        let unresolved = CompiledSignalPath(.null)
        precondition(unresolved.nodeStatus == "Unknown" && unresolved.conversionStatus == "Unknown")
    }

    static func main() throws {
        try coverReads()
        for (mode, sample, expected) in [
            ("fixed", "armed", "The owner last reported this fixed output as armed."),
            ("fixed", "unarmed", "The owner last reported this fixed output as unarmed."),
            ("fixed", "", "Fixed output arming is unknown."),
            ("software", "armed", nil)
        ] {
            let snapshot = try NativeSnapshot(json: """
            {"version":1,"flags":{},"state":{"output":{"volume_mode":"\(mode)"}},"diagnostics":{"fixed_arming":"\(sample)"}}
            """)
            precondition(snapshot.fixedOutputArming == expected)
        }
        try compiledSignalPath()
        try signalPathFormats()
        try serverJoinFeedback()
        try serverQueueControls()
        try localSeekControls()
        let snapshot = try NativeSnapshot(json: """
        {"version":1,"generation":9007199254740993,"basis_token":"captured-a","queue_basis_token":"captured-q","flags":{"connected":true,"control_edit_available":false},"state":{"revision":18446744073709551615},"receipts":[]}
        """)
        precondition(snapshot.root["generation"].uint == 9007199254740993)
        precondition(snapshot.state["revision"].uint == UInt64.max)
        precondition(snapshot.flag("connected"))
        precondition(!snapshot.flag("control_edit_available"))
        precondition(!snapshot.flag("missing"))
        let action = snapshot.action("queue_edit", fields: ["command": .object([
            "method": .string("queue.select"), "id": .string("owned-entry")
        ])])
        precondition(action["basis_token"].string == "captured-q")
        precondition(action["command"]["method"].string == "queue.select")
        let control = snapshot.action("control_edit", fields: ["command": .object([
            "method": .string("sessions.seek"), "position_frames": .uint(UInt64.max)
        ])])
        let decoded = try JSONDecoder().decode(JSONValue.self, from: Data(control.encoded().utf8))
        precondition(decoded["basis_token"].string == "captured-a")
        precondition(decoded["command"]["position_frames"].uint == UInt64.max)
        precondition(snapshot.action("join_sendspin") == .object([
            "version": .uint(1), "kind": .string("join_sendspin"), "basis_token": .string("captured-a")
        ]), "Join must carry only the displayed owner basis")
        precondition(snapshot.action("mute")["basis_token"] == .null)
        precondition(snapshot.action("shutdown_and_quit")["basis_token"].string == "captured-a")
        precondition(snapshot.action("play_local", fields: ["takeover": .bool(false)])["basis_token"].string == "captured-a",
                     "Play must retain the exact visible owner basis")
        precondition(snapshot.action("play_local", fields: ["takeover": .bool(false), "entry_id": .string("local-42")])["entry_id"].string == "local-42")
        let playing = try NativeSnapshot(json: """
        {"version":1,"flags":{"connected":true,"busy":true},"state":{"owner_id":"owner-a","transport":"playing","muted":false,"active_entry_id":"track-a"}}
        """)
        precondition(!playing.showsPlaybackProgress, "A background refresh must not animate steady playback")
        let connecting = try NativeSnapshot(json: """
        {"version":1,"flags":{"busy":true,"connected":false},"state":null}
        """)
        precondition(connecting.showsPlaybackProgress, "An actual connection attempt still shows progress")
        let preparing = try NativeSnapshot(json: """
        {"version":1,"flags":{"connected":true,"busy":false},"state":{"transport":"preparing"}}
        """)
        precondition(preparing.showsPlaybackProgress, "Native source preparation still shows progress")
        let buffering = try NativeSnapshot(json: """
        {"version":1,"flags":{"connected":true},"state":{"transport":"buffering"}}
        """)
        precondition(buffering.showsPlaybackProgress, "Actual buffering still shows progress")
        let disconnected = try NativeSnapshot(json: """
        {"version":1,"flags":{"connected":false,"busy":false},"state":{"transport":"preparing"}}
        """)
        precondition(!disconnected.showsPlaybackProgress, "Disconnected observations must not imply active preparation")
        let starting = try NativeSnapshot(json: """
        {"version":1,"flags":{"connected":true,"busy":true,"play_local_pending":true},"state":{"transport":"playing"}}
        """)
        precondition(starting.showsPlaybackProgress, "A requested track change still shows progress")
        precondition(playing.pausesPlayback(selectedEntry: .string("track-a"), selectionOwner: .string("owner-a")))
        precondition(!playing.pausesPlayback(selectedEntry: .string("track-b"), selectionOwner: .string("owner-a")),
                     "Selecting another track must offer Play without first pausing the active track")
        precondition(!playing.pausesPlayback(selectedEntry: .string("track-a"), selectionOwner: .string("owner-b")))
        precondition(playing.pausesPlayback(selectedEntry: .null, selectionOwner: .null))
        let paused = try NativeSnapshot(json: """
        {"version":1,"flags":{"connected":true,"busy":true},"state":{"owner_id":"owner-a","transport":"paused","muted":false,"active_entry_id":"track-a"}}
        """)
        precondition(!paused.showsPlaybackProgress, "A background refresh must not animate paused playback")
        precondition(!paused.pausesPlayback(selectedEntry: .string("track-a"), selectionOwner: .string("owner-a")))
        let muted = try NativeSnapshot(json: """
        {"version":1,"flags":{},"state":{"owner_id":"owner-a","transport":"playing","muted":true,"active_entry_id":"track-a"}}
        """)
        precondition(!muted.pausesPlayback(selectedEntry: .string("track-a"), selectionOwner: .string("owner-a")))
        let serverPlaying = try NativeSnapshot(json: """
        {"version":1,"flags":{"connected":true,"control_edit_available":true},"state":{
         "source":"sendspin","session_id":"owned","transport":"playing","muted":false}}
        """)
        precondition(!serverPlaying.pausesPlayback(selectedEntry: .null, selectionOwner: .null),
                     "A server stream must never select sessions.pause in the native toolbar")
        let firstPlay = UUID(uuidString: "00000000-0000-0000-0000-000000000001")!
        let secondPlay = UUID(uuidString: "00000000-0000-0000-0000-000000000002")!
        let queuedSelection = PlaybackSelection(entryID: "track-a", owner: .string("owner-a"), phase: .queued(firstPlay))
        precondition(queuedSelection.observing(playing)?.phase == .queued(firstPlay),
                     "An older background read cannot consume an enqueued selection")
        let preparingSnapshot = try NativeSnapshot(json: """
        {"version":1,"flags":{"play_local_pending":true},"state":{"owner_id":"owner-a"},"error":null}
        """)
        let preparingSelection = queuedSelection.observing(preparingSnapshot, completionID: firstPlay)
        precondition(preparingSelection?.phase == .preparing(firstPlay))
        precondition(preparingSelection?.observing(playing) == nil,
                     "A completed Play consumes its selection even if the queue has already advanced")
        let refreshingQueue = try NativeSnapshot(json: """
        {"version":1,"flags":{"play_local_pending":false,"queue_stale":true},"state":{"owner_id":"owner-a"},"error":"Queue changed during read","action_error":null,"observation_error":"Queue changed during read"}
        """)
        precondition(preparingSelection?.observing(refreshingQueue) == nil,
                     "A queue refresh warning must not turn completed playback into a refusal")
        let refusedPlay = try NativeSnapshot(json: """
        {"version":1,"flags":{"play_local_pending":false},"state":{"owner_id":"owner-a"},"error":"Output changed","action_error":"Output changed","observation_error":null}
        """)
        precondition(queuedSelection.observing(refusedPlay, completionID: firstPlay)?.phase == .selected,
                     "A refused Play must preserve the chosen track for retry")
        let nextSelection = PlaybackSelection(entryID: "track-b", owner: .string("owner-a"))
        precondition(nextSelection.observing(playing, completionID: firstPlay)?.entryID == "track-b",
                     "An older Play completion cannot consume a later selection")
        let queuedNext = PlaybackSelection(entryID: "track-b", owner: .string("owner-a"), phase: .queued(secondPlay))
        let afterOldRefusal = queuedNext.observing(refusedPlay, completionID: firstPlay)
        precondition(afterOldRefusal?.phase == .queued(secondPlay), "An old refusal cannot reset a newer queued Play")
        precondition(afterOldRefusal?.failed(completionID: firstPlay).phase == .queued(secondPlay),
                     "An old driver failure cannot reset a newer queued Play")
        let preparingNext = afterOldRefusal?.observing(preparingSnapshot, completionID: secondPlay)
        precondition(preparingNext?.phase == .preparing(secondPlay))
        precondition(preparingNext?.observing(playing) == nil)
        let quiet = try NativeSnapshot(json: """
        {"version":1,"flags":{"connected":true},"state":{"software_gain_db":-30,"software_gain_zero":false,"volume_policy":{"software_cap_db":-20}}}
        """)
        precondition(PlaybackVolume(snapshot: quiet).decibels == -30)
        precondition(PlaybackVolume(snapshot: quiet).maximumDecibels == -20)
        let volumeCommand = try PlaybackVolume.command(decibels: -29.5, rampFrames: 256)
        precondition(volumeCommand["millidecibels"] == .int(-29500))
        precondition(volumeCommand["ramp_frames"] == .uint(256))
        precondition(snapshot.action("set_volume", fields: volumeCommand)["basis_token"].string == "captured-a")
        let gesture = snapshot.action("begin_volume_gesture", fields: ["gesture_id": .string("drag")])
        precondition(gesture["basis_token"].string == "captured-a" && gesture["gesture_id"].string == "drag")
        let capped = try NativeSnapshot(json: """
        {"version":1,"flags":{},"state":{"software_gain_db":-30,"volume_policy":{"software_cap_db":-20.0004}}}
        """)
        precondition(PlaybackVolume(snapshot: capped).maximumDecibels == -20.001)
        let fractionalVolume = try PlaybackVolume.command(decibels: -20.0004, rampFrames: 64)
        precondition(fractionalVolume["millidecibels"] == .int(-20001), "Volume quantization must stay below its cap")
        do {
            _ = try PlaybackVolume.command(decibels: .nan, rampFrames: 64)
            preconditionFailure("Nonfinite volume must not construct an action")
        } catch {}
        do {
            _ = try NativeSnapshot(json: "{\"version\":2,\"flags\":{}}")
            preconditionFailure("Unsupported presentation versions must fail")
        } catch {}
        do {
            _ = try NativeSnapshot(json: "{\"version\":1,\"flags\":false}")
            preconditionFailure("Malformed availability must fail closed")
        } catch {}
        var geometry = OutputGeometryDraft()
        let outputAction = snapshot.action("control_edit", fields: ["command": .object([
            "method": .string("output.select"), "output": .object(try geometry.fields())
        ])])
        let output = try JSONDecoder().decode(JSONValue.self, from: Data(outputAction.encoded().utf8))
        precondition(output["basis_token"].string == "captured-a")
        precondition(output["command"]["output"]["period_frames"].uint == 64)
        precondition(output["command"]["output"]["buffer_frames"].uint == 4096, "Mac output defaults must provide the measured 4096-frame headroom")
        geometry.buffer = "256"
        let explicit = try geometry.fields()
        precondition(explicit["buffer_frames"]?.uint == 256, "Explicit buffer choices must remain unchanged")
        geometry.buffer = "-1"
        do {
            _ = try geometry.fields()
            preconditionFailure("Invalid geometry must fail before constructing an action")
        } catch {}
        print("PASS exact counters, captured actions, output geometry, availability, and malformed snapshots")
    }

    static func serverJoinFeedback() throws {
        for (inFlight, changedOwner, pending) in [(true, false, true), (false, false, false), (true, true, false)] {
            let queued = try NativeSnapshot(json: """
            {"version":1,"flags":{"connected":true},"state":{"revision":4},"receipts":[
             {"method":"sources.sendspin.start","presentation":"queued","owner_changed":\(changedOwner),"in_flight":\(inFlight)}]}
            """)
            precondition(queued.serverJoinPending == pending)
        }
        for (status, changedOwner, connected, expected): (String, Bool, Bool, String?) in [
            ("accepted", false, true, "Join request pending"),
            ("failed", false, true, "Join failed: Server unavailable"),
            ("uncertain", false, true, "Join outcome unknown. Check Requests."),
            ("applied", false, true, nil),
            ("accepted", true, true, nil),
            ("accepted", false, false, nil)
        ] {
            let snapshot = try NativeSnapshot(json: """
            {"version":1,"flags":{"connected":\(connected)},"receipts":[
             {"method":"sources.sendspin.start","presentation":"\(status)","owner_changed":\(changedOwner),
              "outcome":{"error":{"message":"Server unavailable"}}}]}
            """)
            precondition(snapshot.serverJoinStatus == expected)
        }
        func closed(_ code: String, end: String = "null", number: String = "null", stage: String = "null") throws -> NativeSnapshot {
            try NativeSnapshot(json: """
            {"version":1,"flags":{"connected":true},"state":{"transport":"failed","error":"\(code)",
             "sendspin_playback":{"phase":"closed","last_end":\(end),"last_end_code":\(number),"failure_stage":\(stage)}}}
            """)
        }
        let device = try closed("DEVICE_UNAVAILABLE")
        precondition(device.serverJoinStatus?.contains("DEVICE_UNAVAILABLE") == true)
        precondition(device.serverJoinStatus?.contains("Output") == true)
        precondition(device.serverOutputFailed)
        let refusal = try closed("AUTH_DENIED", end: "\"upgrade_refused\"", number: "403")
        precondition(refusal.serverJoinStatus?.contains("HTTP 403") == true)
        let output = try closed("DEVICE_UNAVAILABLE", stage: "\"output_prepare\"")
        precondition(output.serverJoinStatus?.contains("Reconnect it or choose a different output") == true)
        precondition(output.serverOutputFailed)
        let timeout = try closed("DEVICE_UNAVAILABLE", stage: "\"credential_load_timeout\"")
        precondition(timeout.serverJoinStatus?.contains("Reading the saved pairing timed out") == true)
        precondition(!timeout.serverOutputFailed)
        let replaced = try NativeSnapshot(json: """
        {"version":1,"flags":{"connected":true},"state":{"transport":"failed","sendspin_retry_ready":true}}
        """)
        precondition(replaced.serverPlaybackFailed && replaced.serverJoinStatus == "Ready to retry with the selected output.")
        let unrelated = try NativeSnapshot(json: """
        {"version":1,"flags":{"connected":true},"state":{"transport":"failed","error":"DEVICE_UNAVAILABLE"}}
        """)
        precondition(unrelated.serverJoinStatus == nil && !unrelated.serverOutputFailed)
    }
    static func localSeekControls() throws {
        func snapshot(_ bounds: String) throws -> NativeSnapshot {
            try NativeSnapshot(json: """
            {"version":1,"basis_token":"track-a","flags":{"seek_bounds":\(bounds)}}
            """)
        }
        let pcm = try snapshot(#"{"entry_id":"entry-a","total_frames":48000}"#)
        let dsd = try snapshot(#"{"entry_id":"entry-a","total_source_bits":2822400}"#)
        precondition(pcm.localSeekUnit?.label == "Source frame")
        precondition(dsd.localSeekUnit?.label == "Source bits per channel")
        let action = dsd.action("control_edit", fields: ["command": dsd.localSeekUnit!.command(16)])
        precondition(action["basis_token"] == .string("track-a"))
        precondition(action["command"] == .object(["method": .string("transport.seek_dsd"), "position_bits": .uint(16)]))
        precondition(pcm.localSeekUnit!.command(128) == .object(["method": .string("sessions.seek"), "position_frames": .uint(128)]))
        let idle = try snapshot("null")
        precondition(idle.localSeekUnit == nil)
    }
    static func serverQueueControls() throws {
        func snapshot(source: String = "sendspin", controller: Bool = true,
                      commands: String = #"["next","seek"]"#, maximum: String = "12000",
                      editable: Bool = true) throws -> NativeSnapshot {
            try NativeSnapshot(json: """
            {"version":1,"flags":{"control_edit_available":\(editable)},"basis_token":"current-session",
             "queue":{"selected":"local-2","entries":[{"id":"local-1"},{"id":"local-2"}]},
             "state":{"source":"\(source)","session_id":"owned-session","sendspin_playback":{
             "upstream":{"controller":\(controller),"commands":\(commands),"seek_max_ms":\(maximum)}}}}
            """)
        }
        let active = try snapshot()
        let next = active.serverQueueCommand(.next)
        precondition(next == .object(["method": .string("sources.sendspin.command"), "command": .string("next")]))
        let transport = try snapshot(commands: #"["previous","stop"]"#)
        for (command, name) in [(ServerQueueCommand.previous, "previous"), (.stop, "stop")] {
            precondition(transport.serverQueueCommand(command) == .object(["method": .string("sources.sendspin.command"), "command": .string(name)]))
            precondition(active.serverQueueCommand(command) == nil)
        }
        let seek = active.serverQueueCommand(.seek(12000))
        precondition(seek == .object(["method": .string("sources.sendspin.command"), "command": .string("seek"), "position_ms": .uint(12000)]))
        precondition(active.action("control_edit", fields: ["command": seek!])["basis_token"] == .string("current-session"))
        precondition(active.serverQueueCommand(.seek(12001)) == nil)
        let playOnly = try snapshot(commands: #"["play"]"#)
        precondition(playOnly.hasServerQueue && playOnly.serverQueueCommand(.pause) == nil)
        precondition(playOnly.serverQueueCommand(.play) == .object(["method": .string("sources.sendspin.command"), "command": .string("play")]))
        let pauseOnly = try snapshot(commands: #"["pause"]"#)
        precondition(pauseOnly.serverQueueCommand(.play) == nil)
        precondition(pauseOnly.serverQueueCommand(.pause) == .object(["method": .string("sources.sendspin.command"), "command": .string("pause")]))
        let held = try snapshot(commands: "[]")
        precondition(held.hasServerQueue && held.serverQueueCommand(.play) == nil && held.serverQueueCommand(.pause) == nil)
        let disconnected = try snapshot(commands: #"["play","pause"]"#, editable: false)
        precondition(disconnected.hasServerQueue && disconnected.serverQueueCommand(.play) == nil && disconnected.serverQueueCommand(.pause) == nil)
        let withoutRange = try snapshot(maximum: "null")
        precondition(withoutRange.serverQueueCommand(.seek(0)) == nil)
        precondition(withoutRange.serverQueueCommand(.next) != nil)
        let nextOnly = try snapshot(commands: #"["next"]"#)
        precondition(nextOnly.serverQueueCommand(.seek(0)) == nil)
        for revoked in [try snapshot(commands: "[]"), try snapshot(controller: false),
                        try snapshot(source: "local_file"), try snapshot(editable: false)] {
            precondition(revoked.serverQueueCommand(.next) == nil && revoked.serverQueueCommand(.seek(0)) == nil)
        }
        print("PASS server queue Next and bounded millisecond Seek use the offered connection and captured basis")
    }
}
