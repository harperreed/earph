// ABOUTME: Drives the listener window through local album intake, playback and track changes.
// ABOUTME: Uses generated silence and requires an idle, explicitly named virtual Core Audio device.
import AppKit
import Combine
import CoreAudio
import SwiftUI

@main
struct ListenerPlaybackTests {
    static func verifyVirtual(_ uid: String) throws {
        var address = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyTranslateUIDToDevice,
                                                 mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
        let name = uid as CFString
        var pointer = Unmanaged.passUnretained(name).toOpaque()
        var id = AudioDeviceID(0)
        var size = UInt32(MemoryLayout.size(ofValue: id))
        let err = withExtendedLifetime(name) {
            AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &address,
                                       UInt32(MemoryLayout.size(ofValue: pointer)), &pointer, &size, &id)
        }
        guard err == noErr, id != kAudioObjectUnknown else { throw DraftError.invalid("Unknown virtual output.") }
        func property(_ selector: AudioObjectPropertySelector) throws -> UInt32 {
            address.mSelector = selector
            var value: UInt32 = 0
            size = UInt32(MemoryLayout.size(ofValue: value))
            guard AudioObjectGetPropertyData(id, &address, 0, nil, &size, &value) == noErr else {
                throw DraftError.invalid("Unable to inspect the virtual output.")
            }
            return value
        }
        guard try property(kAudioDevicePropertyTransportType) == kAudioDeviceTransportTypeVirtual,
              try property(kAudioDevicePropertyDeviceIsAlive) == 1,
              try property(kAudioDevicePropertyDeviceIsRunningSomewhere) == 0 else {
            throw DraftError.invalid("Playback requires an idle, live virtual output.")
        }
    }

    static func writeSilence(to url: URL) throws {
        let bytes: UInt32 = 48_000 * 4 * 32
        var wav = Data("RIFF".utf8)
        func append<T: FixedWidthInteger>(_ value: T) {
            withUnsafeBytes(of: value.littleEndian) { wav.append(contentsOf: $0) }
        }
        var tags = Data("INFO".utf8)
        let title = String(url.deletingPathExtension().lastPathComponent.dropFirst(3))
        for (key, value) in [("INAM", title), ("IART", "Harbor Trio")] {
            let field = Data((value + "\0").utf8)
            tags.append(Data(key.utf8))
            withUnsafeBytes(of: UInt32(field.count).littleEndian) { tags.append(contentsOf: $0) }
            tags.append(field)
            if !field.count.isMultiple(of: 2) { tags.append(0) }
        }
        append(44 + bytes + UInt32(tags.count)); wav.append(Data("WAVEfmt ".utf8))
        append(UInt32(16)); append(UInt16(1)); append(UInt16(2)); append(UInt32(48_000))
        append(UInt32(192_000)); append(UInt16(4)); append(UInt16(16))
        wav.append(Data("LIST".utf8)); append(UInt32(tags.count)); wav.append(tags)
        wav.append(Data("data".utf8)); append(bytes)
        wav.append(Data(count: Int(bytes)))
        try wav.write(to: url, options: .withoutOverwriting)
    }

    @MainActor static func wait(_ store: ControllerStore, _ label: String,
                                _ predicate: (NativeSnapshot) -> Bool) throws -> NativeSnapshot {
        let deadline = Date().addingTimeInterval(12)
        while Date() < deadline {
            if let snapshot = store.snapshot, predicate(snapshot) { return snapshot }
            RunLoop.current.run(until: Date().addingTimeInterval(0.02))
        }
        throw DraftError.invalid("Waiting for \(label): \(store.error ?? store.value("action_error").text), \(store.value("playback_action_status").text)")
    }

    @MainActor static func press(_ label: String, in window: NSWindow, nextToLabel: Bool = false) throws {
        guard let view = window.contentView else { throw DraftError.invalid("The listener has no content.") }
        let lines = try recognizedText(in: view)
        for line in lines {
            guard let range = line.string.range(of: "\\b" + label + "\\b", options: [.regularExpression, .caseInsensitive]),
                  let box = try line.boundingBox(for: range)?.boundingBox else { continue }
            // Next is the icon button immediately beside the visible Play/Pause button in this test window.
            let footer = ["Output", "Signal", "Check Pause"].contains(label)
            guard footer ? box.midY < 0.22 : (0.55...0.85).contains(box.midY) else { continue }
            let x = box.midX * view.bounds.width + (nextToLabel ? 60 : 0)
            let y = (view.isFlipped ? 1 - box.midY : box.midY) * view.bounds.height
            try clickOwnedWindow(window, at: view.convert(NSPoint(x: x, y: y), to: nil))
            return
        }
        throw DraftError.invalid("Missing visible control \(label) in \(lines.map(\.string)).")
    }

    @MainActor static func adjustCompactVolume(in window: NSWindow, store: ControllerStore) throws -> NativeSnapshot {
        guard let view = window.contentView, let original = PlaybackVolume(snapshot: store.snapshot).decibels else {
            throw DraftError.invalid("The live volume must be available.")
        }
        let labels = try recognizedText(in: view)
        guard let pause = labels.first(where: { $0.string.contains("Pause") }),
              let range = pause.string.range(of: "Pause"), let box = try pause.boundingBox(for: range)?.boundingBox else {
            throw DraftError.invalid("Missing Pause in the compact transport")
        }
        // Test the live gain slider at the trailing end of the same row as Pause.
        let y = (view.isFlipped ? 1 - box.midY : box.midY) * view.bounds.height
        let point = view.convert(NSPoint(x: view.bounds.maxX - 46, y: y), to: nil)
        try clickOwnedWindow(window, at: point)
        return try wait(store, "compact volume next to Pause") {
            guard let level = PlaybackVolume(snapshot: $0).decibels else { return false }
            return $0.state["transport"].string == "playing" && level != original
        }
    }

    @MainActor static func scrub(_ window: NSWindow, store: ControllerStore, entry: JSONValue,
                                 to fraction: CGFloat, drag: Bool) throws {
        guard let view = window.contentView, let snapshot = store.snapshot,
              let total = snapshot.root["flags"]["seek_bounds"]["total_frames"].uint else {
            throw DraftError.invalid("The playing track must expose seek bounds.")
        }
        func findSlider(in view: NSView) -> NSSlider? {
            if let slider = view as? NSSlider, slider.accessibilityLabel() == "Playback position" { return slider }
            return view.subviews.lazy.compactMap(findSlider).first
        }
        guard let slider = findSlider(in: view), slider.isEnabled, let cell = slider.cell as? NSSliderCell else {
            throw DraftError.invalid("The track position slider is unavailable.")
        }
        let knob = cell.knobRect(flipped: slider.isFlipped)
        let bar = cell.barRect(flipped: slider.isFlipped)
        let x = bar.minX + knob.width / 2 + (bar.width - knob.width) * fraction
        let target = slider.convert(NSPoint(x: x, y: knob.midY), to: nil)
        func event(_ type: NSEvent.EventType, at point: NSPoint) throws -> NSEvent {
            guard let event = NSEvent.mouseEvent(with: type, location: point, modifierFlags: [],
                                                 timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                                                 context: nil, eventNumber: 1, clickCount: 1, pressure: type == .leftMouseUp ? 0 : 1) else {
                throw DraftError.invalid("Could not create the playback slider gesture.")
            }
            return event
        }
        let up = try event(.leftMouseUp, at: target)
        let timer: Timer?
        if drag {
            let release: @MainActor @Sendable () -> Void = { NSApp.postEvent(up, atStart: false) }
            let delayedRelease = Timer(timeInterval: 0.9, repeats: false) { _ in
                MainActor.assumeIsolated { release() }
            }
            timer = delayedRelease
            RunLoop.current.add(delayedRelease, forMode: .eventTracking)
            NSApp.postEvent(try event(.leftMouseDragged, at: target), atStart: true)
        } else {
            timer = nil
            NSApp.postEvent(up, atStart: true)
        }
        defer { timer?.invalidate() }
        // Dequeuing mouseDown sets NSApp.currentEvent, which NSSlider needs to track the drag.
        let start = drag ? slider.convert(NSPoint(x: knob.midX, y: knob.midY), to: nil) : target
        NSApp.postEvent(try event(.leftMouseDown, at: start), atStart: true)
        guard let down = NSApp.nextEvent(matching: .leftMouseDown, until: .distantPast, inMode: .default, dequeue: true),
              down.windowNumber == window.windowNumber else { throw DraftError.invalid("Missing test-window mouseDown") }
        // AppKit keeps the pointer's offset in the knob. The playing knob may move before mouseDown arrives.
        let downX = slider.convert(down.locationInWindow, from: nil).x
        let travel = max(1, bar.width - knob.width)
        let knobCenter = bar.minX + knob.width / 2 + travel * slider.doubleValue
        let grabOffset = drag ? knobCenter - downX : 0
        guard abs(grabOffset) <= knob.width / 2 + 1 else { throw DraftError.invalid("The test missed the moving track thumb.") }
        NSApp.sendEvent(down)
        if timer?.isValid == true { throw DraftError.invalid("Native slider tracking ended before release.") }
        let released = slider.doubleValue
        let landingError = abs((released - fraction) * travel - grabOffset)
        guard landingError <= 2 else {
            throw DraftError.invalid("Released track thumb missed its target by \(landingError) points (grab offset \(grabOffset)).")
        }
        // The receipt must match the position the native control actually submitted, to frame precision.
        let expected = UInt64(Double(total) * released)
        func near(_ frames: UInt64?, tolerance: UInt64) -> Bool {
            guard let frames else { return false }
            return (frames > expected ? frames - expected : expected - frames) <= tolerance
        }
        let after = try wait(store, "seek to \(Int(fraction * 100))% by \(drag ? "drag" : "click")") { current in
            !current.flag("queue_stale") && current.flag("control_edit_available")
                && current.state["session_id"] == snapshot.state["session_id"]
                && current.state["transport"] == snapshot.state["transport"]
                && near(current.state["playback"]["source_position_frames"].uint, tolerance: total / 9)
                && current.root["receipts"].array.contains {
                    $0["method"].string == "transport.seek_entry" && $0["presentation"].string == "applied"
                        && $0["command"]["entry_id"] == entry && near($0["command"]["position"]["pcm_frames"].uint, tolerance: 1)
                }
        }
        guard let position = PlaybackTimeline(after, display: store.displayedQueue)?.elapsed else {
            throw DraftError.invalid("The elapsed time stayed unavailable after scrubbing.")
        }
        let visible = try recognizedText(in: view).map(\.string)
        guard visible.contains(where: { $0.contains(position) }) else {
            throw DraftError.invalid("The native playback slider did not show its new position.")
        }
    }

    @MainActor static func saveImage(of view: NSView, to url: URL) throws {
        let pixels = try ownedWindowPixels(in: view)
        guard let png = NSBitmapImageRep(cgImage: pixels).representation(using: .png, properties: [:]) else {
            throw DraftError.invalid("Could not save the window image.")
        }
        try png.write(to: url, options: .withoutOverwriting)
    }

    @MainActor static func checkLiveSignal(_ store: ControllerStore, in window: NSWindow,
                                           session: JSONValue, entry: JSONValue, capture: URL) throws {
        let openWindows = Set(NSApp.windows.filter(\.isVisible).map(ObjectIdentifier.init))
        try press("Signal", in: window)
        let snapshot = try wait(store, "live signal path on the first track") { snapshot in
            let path = snapshot.root["diagnostics"]["signal_path"]
            let observed = path["report"]["observed"]
            return path["binding"]["session_id"] == session
                && snapshot.state["active_entry_id"] == entry
                && observed["playback_format"]["sample_rate_hz"].uint == 48_000
                && observed["backend"]["backend"].string == "core_audio"
        }
        let deadline = Date().addingTimeInterval(5)
        let client = snapshot.root["diagnostics"]["signal_path"]["report"]["observed"]["backend"]["client_format"]
        let clientFormat = SignalPathFormats.describe(client, compact: true)
        guard clientFormat != "Unknown" else { throw DraftError.invalid("The open Core Audio client has no format.") }
        let observed = snapshot.root["diagnostics"]["signal_path"]["report"]["observed"]["backend"]
        var labels = ["Night Ferry.wav", "48 kHz", "Signed 16-bit", "Core Audio client"] + clientFormat.components(separatedBy: " · ")
        if observed["measurement_boundary"].string == "audio_unit_client_and_observed_device_formats" {
            labels.append("output callback")
        }
        var signalText = ""
        repeat {
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            for panel in NSApp.windows where panel.isVisible && !openWindows.contains(ObjectIdentifier(panel)) {
                guard let view = panel.contentView else { continue }
                signalText = try recognizedText(in: view).map(\.string).joined(separator: " ")
                if labels.allSatisfy(signalText.contains) {
                    try saveImage(of: view, to: capture)
                    try press("Signal", in: window)
                    return
                }
            }
        } while Date() < deadline
        throw DraftError.invalid("Missing live signal reading in \(signalText)")
    }

    @MainActor static func main() throws {
        let attaching = CommandLine.arguments.last == "--attach-only"
        guard CommandLine.arguments.count == (attaching ? 5 : 4) else { throw DraftError.invalid("Pass a fresh directory, engine and virtual output UID.") }
        let parent = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
        let runtime = parent.appendingPathComponent("playback").path
        let engine = CommandLine.arguments[2], uid = CommandLine.arguments[3]
        guard parent.path.hasPrefix("/"), runtime.utf8.count <= 60, FileManager.default.fileExists(atPath: runtime) == attaching,
              engine.hasPrefix("/"), FileManager.default.isExecutableFile(atPath: engine) else { throw DraftError.invalid("Use a fresh short runtime and an absolute engine.") }
        try verifyVirtual(uid)
        let album = parent.appendingPathComponent("album", isDirectory: true)
        try FileManager.default.createDirectory(at: album, withIntermediateDirectories: false)
        for title in ["01 Night Ferry", "02 Morning Tide"] { try writeSilence(to: album.appendingPathComponent(title + ".wav")) }
        _ = NSApplication.shared
        let store = ControllerStore()
        store.runtime = runtime
        store.executable = engine
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 420, height: 560),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = NSHostingView(rootView: ListenerView(store: store))
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }
        store.connectAutomatically()
        var closed = false
        func close() throws {
            store.close { closed = true }
            let end = Date().addingTimeInterval(12)
            while !closed && Date() < end { RunLoop.current.run(until: Date().addingTimeInterval(0.02)) }
            guard closed else { throw DraftError.invalid("The virtual playback owner did not quit.") }
        }
        do {
            _ = try wait(store, "owner") { $0.flag("queue_edit_available") }
            store.appendFiles([album])
            let loaded = try wait(store, "album") { $0.root["queue"]["entries"].array.count == 2 && $0.flag("queue_edit_available") }
            let entries = loaded.root["queue"]["entries"].array.map { $0["id"] }
            try press("Output", in: window)
            let listed = try wait(store, "output discovery") { $0.canDiscoverListenerOutputs && $0.listenerOutputs.contains { $0.matches(endpoint: uid) } }
            guard let device = listed.listenerOutputs.first(where: { $0.matches(endpoint: uid) }),
                  NativeActions(store: store, snapshot: listed).chooseListenerOutput(device) else {
                throw DraftError.invalid("Could not choose the verified virtual device.")
            }
            try press("Output", in: window)
            let chosen = try wait(store, "one output choice") { $0.state["output_consented"].bool && $0.flag("play_local_available") }
            guard chosen.state["output"]["endpoint"].string?.utf8.elementsEqual(uid.utf8) == true,
                  chosen.state["muted"].bool, chosen.state["session_id"] == .null else { throw DraftError.invalid("Choosing an output must stay silent.") }
            try press("Play", in: window)
            let playing = try wait(store, "first track") {
                $0.state["active_entry_id"] == entries[0] && $0.state["transport"].string == "playing"
                    && !$0.state["muted"].bool && $0.flag("control_edit_available") && PlaybackTimeline($0) != nil
            }
            var lostPlaylist = false
            let visibleQueue = store.$snapshot.sink { next in
                guard next?.flag("connected") == true else { return }
                if store.displayedQueue?.queue["entries"].array.map({ $0["id"] }) != entries {
                    lostPlaylist = true
                }
            }
            defer { visibleQueue.cancel() }
            let adjusted = try adjustCompactVolume(in: window, store: store)
            let gesture = UUID().uuidString
            guard let ramp = adjusted.state["gain_ramp_frames"].uint,
                  store.send("begin_volume_gesture", fields: ["gesture_id": .string(gesture)], captured: adjusted),
                  store.send("finish_volume_gesture", fields: ["gesture_id": .string(gesture), "millidecibels": .int(-42500),
                                                              "ramp_frames": .uint(ramp)]) else {
                throw DraftError.invalid("Could not adjust the virtual output volume.")
            }
            _ = try wait(store, "volume") { snapshot in
                PlaybackVolume(snapshot: snapshot).decibels == -42.5 && !snapshot.flag("queue_stale")
                    && snapshot.flag("control_edit_available") && PlaybackTimeline(snapshot) != nil
            }
            let volumeLabels = try recognizedText(in: window.contentView!).map {
                $0.string.replacingOccurrences(of: " ", with: "").replacingOccurrences(of: "−", with: "-")
            }
            guard volumeLabels.contains(where: { $0.contains("-42.5dB") }) else {
                throw DraftError.invalid("The compact listener did not show the applied -42.5 dB gain: \(volumeLabels)")
            }
            try scrub(window, store: store, entry: entries[0], to: 0.26, drag: false)
            try scrub(window, store: store, entry: entries[0], to: 0.46, drag: true)
            _ = try wait(store, "refreshed playing playlist") {
                !$0.flag("queue_stale") && $0.root["queue"]["entries"].array.count == 2
                    && $0.flag("play_local_available") && PlaybackTimeline($0) != nil
            }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            try saveImage(of: window.contentView!, to: parent.appendingPathComponent("listener-playing.png"))
            try checkLiveSignal(store, in: window, session: playing.state["session_id"], entry: entries[0],
                                capture: parent.appendingPathComponent("listener-signal.png"))
            try press("Pause", in: window)
            let paused = try wait(store, "Pause") {
                ($0.flag("connected") && $0.unconfirmedPause != nil) || ($0.state["transport"].string == "paused" && $0.flag("play_local_available"))
            }
            if paused.unconfirmedPause != nil {
                try press("Check Pause", in: window)
                _ = try wait(store, "confirmed Pause") {
                    $0.unconfirmedPause == nil && $0.state["transport"].string == "paused" && $0.flag("play_local_available")
                }
            }
            try scrub(window, store: store, entry: entries[0], to: 0.70, drag: true)
            try press("Play", in: window)
            _ = try wait(store, "resume") { $0.state["transport"].string == "playing" && !$0.state["muted"].bool && $0.flag("play_local_available") && !$0.flag("queue_stale") }
            try press("Pause", in: window, nextToLabel: true)
            _ = try wait(store, "Next") { $0.state["active_entry_id"] == entries[1] && $0.state["transport"].string == "playing" && !$0.state["muted"].bool }
            try press("Stop", in: window)
            let stopped = try wait(store, "Stop") {
                $0.state["muted"].bool && $0.state["source"] == .null && $0.flag("queue_edit_available")
            }
            visibleQueue.cancel()
            guard !lostPlaylist else { throw DraftError.invalid("A playback control cleared the visible playlist.") }
            NativeActions(store: store, snapshot: stopped).command("queue_edit", method: "queue.remove", fields: ["id": entries[0]])
            _ = try wait(store, "playlist removal") {
                !$0.flag("queue_stale") && $0.root["queue"]["entries"].array.map { $0["id"] } == [entries[1]]
            }
            guard try FileManager.default.contentsOfDirectory(atPath: album.path).count == 2 else {
                throw DraftError.invalid("Removing a playlist row must preserve both audio files.")
            }
            try close()
        } catch {
            try close()
            throw error
        }
        print("PASS listener loaded an album, chose the virtual output, played, sought, paused, resumed, advanced, stopped, removed a playlist row and quit")
    }
}
