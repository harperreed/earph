// ABOUTME: Tests native queue, profile, and server controls against a real standalone Engine.
// ABOUTME: Uses actual Store publications and native field editing without output, mocks, or global clipboard access.
import AppKit
import Combine
import CryptoKit
import Darwin
import SwiftUI
import Vision

@main
struct BatchIntegrationTests {
    @MainActor
    static func main() throws {
        guard (4...5).contains(CommandLine.arguments.count) else { throw RegressionFailure.message("usage: batch-integration-tests FRESH_RUNTIME ABSOLUTE_ENGINE NEW_ARTIFACT_DIRECTORY [batch|drop|profile|join|control-timing|diagnostics|fixed-arming|output-recovery|all]") }
        let runtime = CommandLine.arguments[1]
        let executable = CommandLine.arguments[2]
        let directory = URL(fileURLWithPath: CommandLine.arguments[3], isDirectory: true)
        let mode = CommandLine.arguments.count == 5 ? CommandLine.arguments[4] : "all"
        try require(["batch", "drop", "profile", "join", "missing-track", "control-timing", "diagnostics", "fixed-arming", "output-recovery", "all"].contains(mode), "Unknown regression mode")
        try require(runtime.hasPrefix("/") && runtime.utf8.count <= 60 && !FileManager.default.fileExists(atPath: runtime), "Use a fresh short absolute runtime")
        try require(executable.hasPrefix("/") && FileManager.default.isExecutableFile(atPath: executable), "Use the actual absolute Engine executable")
        try require(!FileManager.default.fileExists(atPath: directory.path), "Use a new artifact directory")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        _ = NSApplication.shared
        let store = ControllerStore()
        store.runtime = runtime
        store.executable = executable
        var launched = false
        var owner: JSONValue = .null
        var ownedPID: UInt64?
        defer {
            if launched {
                do {
                    let cleanup = NativeController()
                    _ = try cleanup.send(actionJson: action("attach", fields: ["runtime": .string(runtime)]).encoded())
                    let observed = try waitNative(cleanup) { $0.flag("control_edit_available") }
                    if owner != .null { try require(observed.state["owner_id"] == owner, "Cleanup must retain the exact owned identity") }
                    _ = try cleanup.send(actionJson: observed.action("shutdown_and_quit").encoded())
                    let retired = try waitNative(cleanup) { $0.flag("ready_to_close") }
                    try write(retired.root, to: directory.appendingPathComponent("cleanup.json"))
                } catch {
                    try? Data(String(describing: error).utf8).write(to: directory.appendingPathComponent("cleanup-error.txt"))
                }
            }
            var closed = false
            store.close { closed = true }
            let closeDeadline = Date().addingTimeInterval(5)
            while !closed && Date() < closeDeadline { RunLoop.current.run(until: Date().addingTimeInterval(0.01)) }
        }
        do {
            launched = true
            store.connectAutomatically()
            try waitStore(store) { store.flag("queue_edit_available") && store.value("host")["kind"].string == "owned_running" }
            owner = store.snapshot?.state["owner_id"] ?? .null
            ownedPID = store.value("host")["pid"].uint
            try require(owner != .null && ownedPID != nil, "Launch must expose the real owner and PID")
            store.connectAutomatically()
            try require(store.snapshot?.state["owner_id"] == owner, "Automatic connection must keep an attached owner")
            try write(.object(["owner_id": owner, "pid": ownedPID.map(JSONValue.uint) ?? .null, "runtime": .string(runtime)]), to: directory.appendingPathComponent("owned-process.json"))
            try silent(store)
            if mode == "drop" {
                try musicDrop(store, directory: directory)
            } else if mode == "output-recovery" {
                try outputRecoveryWindow(store, directory: directory)
            } else if mode == "fixed-arming" {
                try fixedArmingControls(store, directory: directory)
            } else if mode == "diagnostics" {
                try diagnosticControls(store, directory: directory)
            } else if mode == "control-timing" {
                try controlTiming(store, runtime: runtime, engine: executable, directory: directory)
            } else if mode == "missing-track" {
                try missingTrack(store, directory: directory)
            } else if mode == "join" {
                try joinRegression(store, directory: directory)
            } else {
                if mode == "all" { try diagnosticControls(store, directory: directory) }
                if mode != "profile" { try batchRegression(store, runtime: runtime, directory: directory) }
                if mode != "batch" {
                    try profileRegression(store, directory: directory)
                    try correctionDraftRegression(store, directory: directory)
                }
                if mode == "all" { try musicDrop(store, directory: directory) }
                try silent(store)
            }
            let cleanup = NativeController()
            _ = try cleanup.send(actionJson: action("attach", fields: ["runtime": .string(runtime)]).encoded())
            let observed = try waitNative(cleanup) { $0.flag("control_edit_available") }
            try require(observed.state["owner_id"] == owner, "Successful cleanup must retain the exact owned identity")
            _ = try cleanup.send(actionJson: observed.action("shutdown_and_quit").encoded())
            _ = try waitNative(cleanup) { $0.flag("ready_to_close") }
            try waitStore(store) { store.value("host")["kind"].string == "exited" }
            try require(store.value("host")["pid"].uint == ownedPID && store.value("host")["success"].bool, "Explicit shutdown must retire the successful owned process")
            launched = false
            var result: [String: JSONValue] = ["status": .string("pass"), "mode": .string(mode), "owner_id": owner,
                "pid": ownedPID.map(JSONValue.uint) ?? .null, "output_selected": .bool(observed.state["output"] != .null)]
            if mode == "output-recovery" { result["start_failed_before_open"] = .bool(true) }
            else { result["source_started"] = .bool(false) }
            try write(.object(result), to: directory.appendingPathComponent("result.json"))
            print("PASS real native \(mode) regression; retained: \(directory.path)")
        } catch {
            if let snapshot = store.snapshot { try? write(snapshot.root, to: directory.appendingPathComponent("failure-snapshot.json")) }
            try? Data(String(describing: error).utf8).write(to: directory.appendingPathComponent("failure.txt"))
            throw error
        }
    }

    @MainActor
    static func pressVisibleControl(_ label: String, in hosting: NSView, window: NSWindow) throws {
        let lines = try recognizedText(in: hosting)
        for line in lines {
            guard let range = line.string.range(of: label, options: .caseInsensitive),
                  let bounds = try line.boundingBox(for: range)?.boundingBox else { continue }
            let point = NSPoint(x: bounds.midX * hosting.bounds.width,
                                y: (hosting.isFlipped ? 1 - bounds.midY : bounds.midY) * hosting.bounds.height)
            try clickOwnedWindow(window, at: hosting.convert(point, to: nil))
            return
        }
        throw RegressionFailure.message("Missing visible control \(label) among \(lines.map(\.string))")
    }

    @MainActor
    static func outputRecoveryWindow(_ store: ControllerStore, directory: URL) throws {
        let file = directory.appendingPathComponent("recovery.wav")
        try silentWAV().write(to: file, options: .withoutOverwriting)
        store.appendFiles([file])
        try waitStore(store) { store.flag("queue_edit_available") && store.value("queue")["entries"].array.count == 1 }
        let entry = store.value("queue")["entries"].array[0]["id"]
        if store.value("queue")["selected"] != entry {
            try require(store.command("queue_edit", method: "queue.select", fields: ["id": entry]), "Select the generated track")
            try waitStore(store) { store.value("queue")["selected"] == entry && store.flag("queue_edit_available") }
        }
        // The system route with strict preservation fails in coreaudio::request before the SDK opener.
        let output = JSONValue.object([
            "backend": .string("core_audio"), "route": .string("system"),
            "endpoint": .string("unopened-recovery-fixture"), "device_id": .string("window-fixture"),
            "profile_id": .string("strict"), "period_frames": .uint(64), "buffer_frames": .uint(256),
            "volume_mode": .string("software"), "fidelity": .string("strict_preservation")
        ])
        try require(store.command("control_edit", method: "output.select", fields: ["output": output]), "Select synthetic output")
        try waitStore(store) { store.snapshot?.state["output"] == output && store.flag("control_edit_available") }
        try require(store.command("control_edit", method: "output.consent", fields: [
            "device_id": output["device_id"], "profile_id": output["profile_id"]]), "Approve this private selection")
        try waitStore(store) { store.snapshot?.state["output_consented"].bool == true && store.value("queue")["selected"] == entry && store.flag("queue_edit_available") }
        guard let approved = store.snapshot else { throw RegressionFailure.message("Missing approved selection") }
        try require(approved.state["muted"].bool, "Preparation must start muted")
        try require(store.send("start_local", fields: ["takeover": .bool(false)], captured: approved), "Start muted local preparation")
        try waitStore(store) { store.snapshot?.state["transport"].string == "failed" && store.value("output_recovery").string != nil }
        guard let failed = store.snapshot else { throw RegressionFailure.message("Missing failed owner state") }
        let state = failed.state
        try require(state["error"].string == "FIDELITY_POLICY_CONFLICT", "The strict system route must fail before opening the SDK")
        try require(state["output"] == output && state["muted"].bool && !state["output_consented"].bool, "Failure must retain the selected output, mute and revoke consent")
        try require(state["session_id"] != .null && state["software_gain_db"] == approved.state["software_gain_db"], "Retain the failed session without raising gain")
        try require(state["playback"] == .null || state["playback"]["submitted_frames"].uint == 0, "No native submission")
        let hosting = NSHostingView(rootView: ContentView(store: store))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1180, height: 680), styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }
        RunLoop.current.run(until: Date().addingTimeInterval(0.25))
        let labels = try recognizedText(in: hosting).map(\.string)
        let visible = labels.joined(separator: " ")
        for phrase in ["settings prevent playback", "Press Stop", "approve the output", "Review Output"] {
            try require(visible.localizedCaseInsensitiveContains(phrase), "Missing visible recovery text: \(phrase). Observed \(visible)")
        }
        try require(store.value("discovery") == .null, "This fixture must never enumerate audio devices")
        func startReceipt() -> JSONValue? {
            store.value("receipts").array.first { $0["method"].string == "sessions.start" }
        }
        guard let request = startReceipt() else { throw RegressionFailure.message("Missing original local Start receipt") }
        if request["outcome"]["status"].string != "failed" {
            try require(store.send("reconcile", fields: ["request_id": request["request_id"]]), "Read the original Start result")
            try waitStore(store) { startReceipt()?["outcome"]["status"].string == "failed" }
        }
        let error = startReceipt()?["outcome"]["error"] ?? .null
        try require(error["code"].string == "FIDELITY_POLICY_CONFLICT" &&
                    error["message"].string == "strict preservation rejects the float32 compatibility route",
                    "Expected the Core Audio request constructor to refuse the system route")
        try require(store.send("stop", captured: failed), "Use the normal Stop action on the failed session")
        try waitStore(store) { store.snapshot?.state["session_id"] == .null && store.snapshot?.state["transport"].string == "idle" }
        guard let idle = store.snapshot else { throw RegressionFailure.message("Missing idle state") }
        try require(idle.state["output"] == output && idle.state["muted"].bool && !idle.state["output_consented"].bool, "Stop must preserve the selection and leave output muted and unapproved")
        try require(idle.state["software_gain_db"] == state["software_gain_db"] && idle.root["output_recovery"] == .null, "Stop must not raise gain, and must clear the failure guidance")
        try write(.object(["visible_text": .array(labels.map(JSONValue.string)), "failed_state": state,
                           "idle_state": idle.state, "start_error": error, "owner_guidance": failed.root["output_recovery"]]),
                  to: directory.appendingPathComponent("output-recovery.json"))
    }

    @MainActor
    static func fixedArmingControls(_ store: ControllerStore, directory: URL) throws {
        let output = JSONValue.object([
            "backend": .string("core_audio"), "route": .string("system"), "endpoint": .string("unopened-test-output"),
            "device_id": .string("test-dac"), "profile_id": .string("test-fixed"), "period_frames": .uint(64),
            "buffer_frames": .uint(256), "volume_mode": .string("fixed"), "fidelity": .string("strict_preservation")
        ])
        try require(store.command("control_edit", method: "output.select", fields: ["output": output]), "Select the private fixed output")
        try waitStore(store) { store.snapshot?.state["output"]["profile_id"].string == "test-fixed" && store.flag("control_edit_available") }
        let hosting = NSHostingView(rootView: FixedArmingRegressionHost(store: store))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1040, height: 1020),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }
        RunLoop.current.run(until: Date().addingTimeInterval(0.15))
        func press(_ label: String) throws {
            try pressVisibleControl(label, in: hosting, window: window)
        }
        func readLabel(_ label: String) throws {
            let text = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
            try require(text.localizedCaseInsensitiveContains(label), "Missing visible arming state \(label): \(text)")
        }
        try waitStore(store) {
            store.flag("control_edit_available") && store.value("receipts").array.contains {
                $0["method"].string == "devices.list" && $0["presentation"].string == "applied"
            }
        }
        try press("Approve Audio Output")
        try waitStore(store) { store.snapshot?.state["output_consented"].bool == true && store.flag("control_edit_available") }
        let disclosure = "Advanced Output and Safety"
        let rows = try recognizedText(in: hosting)
        guard let title = rows.first(where: { $0.string.contains(disclosure) }),
              let range = title.string.range(of: disclosure),
              let chevron = title.string.rangeOfCharacter(from: CharacterSet(charactersIn: ">›"), range: title.string.startIndex..<range.lowerBound),
              let mark = try title.boundingBox(for: chevron)?.boundingBox else {
            throw RegressionFailure.message("Missing advanced output disclosure")
        }
        // The native disclosure toggles at its chevron. The label itself leaves it collapsed.
        let toggle = NSPoint(x: mark.midX * hosting.bounds.width,
                             y: (hosting.isFlipped ? 1 - mark.midY : mark.midY) * hosting.bounds.height)
        try clickOwnedWindow(window, at: hosting.convert(toggle, to: nil))
        RunLoop.current.run(until: Date().addingTimeInterval(0.35))
        try readLabel("Fixed output arming is unknown")
        try press("Read Fixed Arming")
        try waitStore(store) { store.value("diagnostics")["fixed_arming"].string == "unarmed" }
        try readLabel("reported this fixed output as unarmed")
        let before = store.value("diagnostics")["fixed_arming"]
        let prior = store.snapshot?.state["revision"].uint
        try press("Arm Current Fixed Output")
        try waitStore(store) { store.snapshot?.state["revision"].uint != prior && store.flag("diagnostic_read_available") }
        try readLabel("Fixed output arming is unknown")
        try press("Read Fixed Arming")
        try waitStore(store) { store.value("diagnostics")["fixed_arming"].string == "armed" }
        try readLabel("reported this fixed output as armed")
        guard let state = store.snapshot?.state else { throw RegressionFailure.message("Missing owner state") }
        try require(state["muted"].bool && state["transport"].string == "idle" && state["source"] == .null && state["playback"] == .null,
                    "Reading and arming must leave the owner idle and muted")
        try write(.object(["before": before, "after": store.value("diagnostics")["fixed_arming"], "transport": state["transport"],
                           "muted": state["muted"], "revision_before": prior.map(JSONValue.uint) ?? .null,
                           "revision_after": state["revision"]]), to: directory.appendingPathComponent("fixed-arming.json"))
    }

    @MainActor
    static func diagnosticControls(_ store: ControllerStore, directory: URL) throws {
        let hosting = NSHostingView(rootView: DiagnosticRegressionHost(store: store))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1040, height: 980),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }

        func press(_ label: String) throws {
            try pressVisibleControl(label, in: hosting, window: window)
        }
        func enter(_ text: String, placeholder: String) throws {
            guard let field = textFields(hosting).first(where: { $0.placeholderString == placeholder }),
                  window.makeFirstResponder(field),
                  let editor = window.fieldEditor(true, for: field) as? NSTextView else {
                throw RegressionFailure.message("Missing editable field \(placeholder)")
            }
            editor.selectAll(nil)
            editor.insertText(text, replacementRange: editor.selectedRange())
            try require(window.makeFirstResponder(nil), "Commit \(placeholder)")
        }
        func receipt(_ method: String, expected: String) -> JSONValue? {
            store.value("receipts").array.last {
                $0["method"].string == method && $0["presentation"].string?.lowercased() == "applied"
                    && $0["outcome"]["result"]["value"]["expected_sha256"].string == expected
            }?["outcome"]["result"]["value"]
        }
        func sha256(_ bytes: Data) -> String {
            SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
        }

        try waitStore(store) { store.flag("diagnostic_read_available") && !textFields(hosting).isEmpty }
        try press("Capture Redacted Preview")
        try waitStore(store) { store.value("diagnostics")["preview"]["report"]["bytes"].string != nil }
        let preview = store.value("diagnostics")["preview"]["report"]
        guard let previewText = preview["bytes"].string, let digest = preview["sha256"].string else {
            throw RegressionFailure.message("Missing preview bytes or digest")
        }
        func previewEditor(_ view: NSView) -> NSTextView? {
            if let editor = view as? NSTextView, editor.accessibilityLabel() == "Exact redacted diagnostic preview" {
                return editor
            }
            return view.subviews.lazy.compactMap(previewEditor).first
        }
        try waitStore(store) { previewEditor(hosting)?.string == previewText }
        let bytes = Data(previewText.utf8)
        let bundle = try JSONDecoder().decode(JSONValue.self, from: bytes)
        let omissions = Set(bundle["omitted_categories"].array.compactMap(\.string))
        try require(bundle["policy_version"].uint == 1 && omissions.isSuperset(of: ["credentials", "private_paths", "audio"]),
                    "The preview must describe the redaction policy used")
        try require(sha256(bytes) == digest, "Digest must match the exact preview bytes")
        try require(!previewText.contains(directory.path) && !previewText.contains(store.runtime), "Preview leaked a private path")
        let destination = directory.appendingPathComponent("export")
        try enter(destination.path, placeholder: "Destination Directory")
        try waitStore(store) { store.value("diagnostics")["directory"].string == destination.path }
        try require(!store.flag("diagnostic_preview_reviewed"), "A fresh preview needs explicit review")
        try press("Export Reviewed Preview")
        try require(!FileManager.default.fileExists(atPath: destination.path)
                    && !store.value("receipts").array.contains { $0["method"].string == "diagnostics.export" },
                    "The disabled export control must not send an operation")
        try press("Mark Preview Reviewed")
        try waitStore(store) { store.flag("diagnostic_preview_reviewed") }
        try press("Export Reviewed Preview")
        try waitStore(store) { receipt("diagnostics.export", expected: digest) != nil }
        let exported = receipt("diagnostics.export", expected: digest)!
        try require(exported["effect"].string == "installed_verified" && exported["observed_bundle_sha256"].string == digest,
                    "Export must report installed bytes and digest")
        let file = destination.appendingPathComponent("diagnostics.json")
        let manifest = destination.appendingPathComponent("manifest.json")
        let installed = try Data(contentsOf: file)
        let manifestBytes = try Data(contentsOf: manifest)
        let manifestValue = try JSONDecoder().decode(JSONValue.self, from: manifestBytes)
        try require(installed == bytes && manifestValue["diagnostics_sha256"].string == digest, "Export must preserve the exact preview")
        let wrong = String(repeating: digest.first == "0" ? "1" : "0", count: 64)
        for (expected, result) in [(digest, "matching"), (wrong, "conflicting")] {
            try enter(expected, placeholder: "Inspection SHA-256")
            try waitStore(store) { store.flag("diagnostic_read_available") }
            try press("Inspect Diagnostic Artifact")
            try waitStore(store) { receipt("diagnostics.inspect", expected: expected) != nil }
            let inspected = receipt("diagnostics.inspect", expected: expected)!
            try require(inspected["effect"].string == "unchanged" && inspected["inspection"].string == result,
                        "Inspection must report \(result) with unchanged files")
            if result == "matching" {
                try require(inspected["observed_bundle_sha256"].string == digest, "Inspection must return the exact installed digest")
            } else {
                try require(inspected["reason"].string == "invalid_object" && inspected["observed_bundle_sha256"] == .null,
                            "A wrong digest must leave the artifact unverified")
            }
        }
        let finalBytes = try Data(contentsOf: file)
        let finalManifest = try Data(contentsOf: manifest)
        try require(finalBytes == bytes && finalManifest == manifestBytes, "Inspections must preserve both files")
        try silent(store)
        try write(.object(["preview_sha256": .string(digest), "bytes": .uint(UInt64(bytes.count)),
                           "manifest_sha256": .string(sha256(manifestBytes)), "export": .string("installed_verified"),
                           "matching_inspection": .string("matching"), "wrong_digest_inspection": .string("conflicting")]),
                  to: directory.appendingPathComponent("diagnostics-controls.json"))
    }

    @MainActor
    static func controlTiming(_ store: ControllerStore, runtime: String, engine: String, directory: URL) throws {
        let fixture = directory.appendingPathComponent("silence.wav")
        try silentWAV().write(to: fixture, options: .withoutOverwriting)
        var rows: [JSONValue] = []
        for trial in 0..<24 {
            RunLoop.current.run(until: Date().addingTimeInterval(Double((trial * 73) % 451) / 1000))
            guard let basis = store.snapshot, let rev = basis.state["revision"].uint else {
                throw RegressionFailure.message("Missing owner basis")
            }
            let envelope = JSONValue.object(["schema_version": .uint(1), "request_id": .string("delay-\(trial)"),
                "zone_id": basis.state["zone_id"], "owner_id": basis.state["owner_id"], "session_id": .null,
                "expected_revision": .uint(rev), "payload": .object(["method": .string("queue.append"),
                "path": .string(fixture.path)])])
            let reply = Pipe(), input = Pipe()
            let process = Process()
            process.executableURL = URL(fileURLWithPath: engine)
            process.arguments = ["request", "--runtime", runtime]
            process.standardInput = input
            process.standardOutput = reply
            let start = DispatchTime.now().uptimeNanoseconds
            try process.run()
            try input.fileHandleForWriting.write(contentsOf: Data((envelope.encoded() + "\n").utf8))
            try input.fileHandleForWriting.close()
            var acknowledged: UInt64?, observed: UInt64?, rowVisible: UInt64?
            while acknowledged == nil || observed == nil || rowVisible == nil {
                let elapsed = DispatchTime.now().uptimeNanoseconds - start
                if !process.isRunning && acknowledged == nil {
                    acknowledged = elapsed
                    let raw = reply.fileHandleForReading.readDataToEndOfFile()
                    let receipt = try JSONDecoder().decode(JSONValue.self, from: raw)["receipt"]
                    try require(process.terminationStatus == 0 && receipt["status"] == .string("applied")
                        && receipt["revision"] == .uint(rev + 1) && receipt["request_id"] == .string("delay-\(trial)"),
                        "A matching applied receipt must precede the next trial")
                }
                if observed == nil && store.snapshot?.state["revision"] == .uint(rev + 1) { observed = elapsed }
                if rowVisible == nil && !store.flag("queue_stale") && store.value("queue")["entries"].array.count == trial + 1 {
                    rowVisible = elapsed
                }
                try require(elapsed < 10_000_000_000, "Owner or desktop did not publish the queue edit")
                RunLoop.current.run(until: Date().addingTimeInterval(0.002))
            }
            try silent(store)
            rows.append(.object(["revision": .uint(rev + 1), "command_ns": .uint(acknowledged!),
                "state_ns": .uint(observed!), "queue_ns": .uint(rowVisible!)]))
        }
        try write(.array(rows), to: directory.appendingPathComponent("observations.json"))
        // The 23rd ordered observation is nearest-rank p95 across these 24 edits.
        for (key, limit) in [("command_ns", UInt64(100_000_000)), ("state_ns", 250_000_000), ("queue_ns", 250_000_000)] {
            let times = rows.compactMap { $0[key].uint }.sorted()
            try require(times.count == 24 && times[22] < limit, "Observed p95 for \(key) exceeds its reference budget")
        }
    }

    @MainActor
    @discardableResult
    static func approveUnopenedOutput(_ store: ControllerStore) throws -> JSONValue {
        try require(!store.flag("join_sendspin_available"), "Join requires an approved output")
        let device = JSONValue.string("join-test-device")
        let profile = JSONValue.string("join-test-profile")
        _ = store.command("control_edit", method: "output.select", fields: ["output": .object([
            "backend": .string("core_audio"), "route": .string("system"), "endpoint": .string("unopened-join-fixture"),
            "device_id": device, "profile_id": profile, "period_frames": .uint(64), "buffer_frames": .uint(256),
            "volume_mode": .string("software"), "fidelity": .string("compatible_conversion")
        ])])
        try waitStore(store) { store.snapshot?.state["output"]["device_id"] == device && store.flag("control_edit_available") }
        try require(!store.flag("join_sendspin_available"), "Selecting the fixture must not grant consent")
        _ = store.command("control_edit", method: "output.consent", fields: ["device_id": device, "profile_id": profile])
        try waitStore(store) { store.flag("join_sendspin_available") }
        return device
    }

    @MainActor
    static func missingTrack(_ store: ControllerStore, directory: URL) throws {
        let file = directory.appendingPathComponent("missing.wav")
        try silentWAV().write(to: file, options: .withoutOverwriting)
        store.appendFiles([file])
        try waitStore(store) { store.flag("queue_edit_available") && store.value("queue")["entries"].array.count == 1 }
        try FileManager.default.removeItem(at: file)
        try approveUnopenedOutput(store)
        try waitStore(store) { store.flag("play_local_available") }
        let entry = store.value("queue")["entries"].array[0]
        store.selectTrack(entry["id"].string, owner: store.snapshot?.state["owner_id"] ?? .null)
        store.play(captured: store.snapshot)
        try waitStore(store) { store.value("queue")["entries"].array.first?["status"]["code"].string == "ASSET_INVALID" }
        try require(store.snapshot?.state["muted"].bool == true, "The unreadable track must stay muted")
        let view = QueueView(store: store, actions: NativeActions(store: store, snapshot: store.snapshot))
        let hosting = NSHostingView(rootView: view)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 960, height: 780),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }
        RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        let text = try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        try require(!text.contains("1 tracks"), "The queue contains one track")
        try require(text.contains("missing.wav") && text.contains("read this file"), "Missing track reason in Music: \(text)")
    }

    @MainActor
    static func joinRegression(_ store: ControllerStore, directory: URL) throws {
        let device = try approveUnopenedOutput(store)
        _ = store.send("set_volume", fields: ["millidecibels": .int(-23000), "ramp_frames": .uint(0)])
        try waitStore(store) { PlaybackVolume(snapshot: store.snapshot).decibels == -23 && store.flag("join_sendspin_available") }
        guard let before = store.snapshot else { throw RegressionFailure.message("Missing approved output basis") }
        let actions = NativeActions(store: store, snapshot: before)
        var admitted = false
        let button = ServerJoinButton(snapshot: before) { kind in admitted = actions.send(kind) }
        let hosting = NSHostingView(rootView: button.fixedSize())
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: hosting.fittingSize),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }
        RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        hosting.layoutSubtreeIfNeeded()
        let rect = hosting.convert(hosting.bounds, to: nil)
        try clickOwnedWindow(window, at: NSPoint(x: rect.midX, y: rect.midY))
        try waitStore(store) { admitted }
        try waitStore(store) {
            store.value("receipts").array.contains { $0["method"].string == "sources.sendspin.start"
                && $0["outcome"]["error"]["code"].string == "CAPABILITY_UNSUPPORTED" }
        }
        guard let after = store.snapshot else { throw RegressionFailure.message("Missing Join refusal") }
        let joins = after.root["receipts"].array.filter { $0["method"].string == "sources.sendspin.start" }
        try require(joins.count == 1, "A single click must submit one Join")
        let command = joins[0]["command"]
        try require(command["device_id"] == device && ["takeover", "controller", "drift_correction"].allSatisfy {
            command[$0] == .bool(false)
        }, "Join must use only the selected player output")
        let reason = joins[0]["outcome"]["error"]["message"].string
        try require(reason.map { after.serverJoinStatus?.contains($0) == true } == true, "Show the unconfigured owner's exact refusal")
        try require(after.state["source"] == .null && after.state["session_id"] == .null && after.state["muted"].bool,
                    "The unconfigured owner must remain idle and muted")
        try require(after.state["output"] == before.state["output"] && after.state["output_consented"].bool
                    && PlaybackVolume(snapshot: after).decibels == -23, "Join must preserve approved output and volume")
        try write(after.root, to: directory.appendingPathComponent("join-refused.json"))
    }

    @MainActor
    static func musicDrop(_ store: ControllerStore, directory: URL) throws {
        try waitStore(store) { store.flag("queue_edit_available") }
        let music = QueueView(store: store, actions: NativeActions(store: store, snapshot: store.snapshot))
        let host = NSHostingView(rootView: music)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 900, height: 700),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = host
        window.displayIfNeeded()
        host.layoutSubtreeIfNeeded()
        func registeredTypes(_ view: NSView) -> [String] {
            view.registeredDraggedTypes.map(\.rawValue) + view.subviews.flatMap(registeredTypes)
        }
        try require(registeredTypes(host).contains("public.item"), "The Music view must register a native drop destination")
        let oldPaths = store.value("queue")["entries"].array.compactMap { $0["path"].string }
        let first = directory.appendingPathComponent("drop-first.wav")
        let folder = directory.appendingPathComponent("drop-folder", isDirectory: true)
        let middle = folder.appendingPathComponent("drop-middle.wav")
        let last = directory.appendingPathComponent("drop-last.wav")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
        for file in [first, middle, last] { try silentWAV().write(to: file, options: .withoutOverwriting) }

        for address in ["https://example.invalid/music.wav", "file://remote.invalid/music.wav"] {
            store.appendFiles([first, URL(string: address)!])
            try require(store.error?.contains("local") == true, "Refuse the entire mixed drop before appending a file")
            store.dismissError()
        }
        store.appendFiles(Array(repeating: first, count: 1025))
        try require(store.error?.contains("1024") == true, "The drop must respect the pending limit")
        store.dismissError()
        store.appendFiles([first, URL(fileURLWithPath: folder.path, isDirectory: false), last])
        let expected = oldPaths + [first.path, middle.path, last.path]
        try waitStore(store) {
            store.flag("queue_edit_available") &&
                store.value("queue")["entries"].array.compactMap { $0["path"].string } == expected
        }
        let methods = store.value("receipts").array.filter {
            $0["presentation"].string == "applied" && [first.path, folder.path, last.path].contains($0["command"]["path"].string ?? "")
        }.compactMap { $0["method"].string }
        try require(methods == ["queue.append", "queue.append_directory", "queue.append"], "Dropped files and folder need ordered owner receipts")
        try silent(store)
    }

    @MainActor
    static func recordedTrackLabels(_ store: ControllerStore, directory: URL) throws {
        let receiptURL = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("fixtures/local-track-display.json")
        let recorded = try JSONDecoder().decode(JSONValue.self, from: Data(contentsOf: receiptURL))
        let display = recorded["receipt"]["result"]["value"]
        let snapshot = try NativeSnapshot(json: JSONValue.object([
            "version": .uint(1), "flags": .object([:]), "queue": display["queue"],
            "queue_track_labels": display["labels"]
        ]).encoded())
        let music = QueueView(store: store, actions: NativeActions(store: store, snapshot: snapshot))
        try require(music.rows.contains { $0.name == "Night Ferry" && $0.artist == "Harbor Trio" },
                    "The native Track and Artist columns must show the recorded tags")
        let hosting = NSHostingView(rootView: music.padding())
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 840, height: 560),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = hosting
        window.orderFront(nil)
        RunLoop.current.run(until: Date().addingTimeInterval(0.25))
        defer { window.orderOut(nil) }
        guard let bitmap = hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds) else {
            throw RegressionFailure.message("Cannot capture the native music table")
        }
        hosting.cacheDisplay(in: hosting.bounds, to: bitmap)
        guard let png = bitmap.representation(using: .png, properties: [:]) else {
            throw RegressionFailure.message("Cannot encode the native music table")
        }
        try png.write(to: directory.appendingPathComponent("tagged-queue.png"), options: .withoutOverwriting)
        let entry = display["queue"]["selected"]
        let colors: [UInt8] = [255, 0, 0, 255, 0, 255, 0, 255,
                               0, 0, 255, 255, 255, 255, 0, 255]
        func cover(width: UInt64 = 2, rgba: String? = nil) -> JSONValue {
            .object(["entry_id": entry, "width": .uint(width), "height": .uint(2), "rgba": .string(rgba ?? Data(colors).base64EncodedString())])
        }
        func renderCover(_ image: JSONValue, active: JSONValue) throws -> NSBitmapImageRep {
            var fields = snapshot.root.object!
            fields["queue_cover"] = image
            fields["state"] = .object(["active_entry_id": active, "source": .string("local_file")])
            let observed = try NativeSnapshot(json: JSONValue.object(fields).encoded())
            hosting.rootView = QueueView(store: store, actions: NativeActions(store: store, snapshot: observed)).padding()
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            hosting.layoutSubtreeIfNeeded()
            guard let pixels = hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds) else {
                throw RegressionFailure.message("Cannot capture the Music window with a track cover")
            }
            hosting.cacheDisplay(in: hosting.bounds, to: pixels)
            return pixels
        }
        let playing = try renderCover(cover(), active: entry)
        guard let raster = playing.representation(using: .png, properties: [:]) else {
            throw RegressionFailure.message("Cannot encode the active cover window")
        }
        try raster.write(to: directory.appendingPathComponent("track-cover.png"), options: .withoutOverwriting)
        try require(hasCoverColors(playing), "Music must paint the four colors of the active track’s album cover")
        let switched = try renderCover(cover(), active: .string("local-2"))
        try require(!hasCoverColors(switched), "A different active track must clear the old cover")
        let absent = try renderCover(.null, active: entry)
        try require(!hasCoverColors(absent), "A missing cover must leave the Music view clear")
        for invalid in [cover(width: 97), cover(rgba: "!!!!"), cover(rgba: "AA==")] {
            let unreadable = try renderCover(invalid, active: entry)
            try require(!hasCoverColors(unreadable), "An invalid thumbnail must leave the Music view clear")
        }
    }

    static func hasCoverColors(_ bitmap: NSBitmapImageRep) -> Bool {
        // Window color management can change exact channel values. Match the four quadrant hues in order.
        func hue(_ x: Int, _ y: Int) -> Int? {
            guard let color = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB),
                  color.alphaComponent > 0.9 else { return nil }
            let r = color.redComponent, g = color.greenComponent, b = color.blueComponent
            if r > 0.75 && g < 0.55 && b < 0.55 { return 0 }
            if g > 0.75 && r < 0.55 && b < 0.55 { return 1 }
            if b > 0.75 && r < 0.55 && g < 0.55 { return 2 }
            if r > 0.75 && g > 0.75 && b < 0.55 { return 3 }
            return nil
        }
        let span = max(1, bitmap.pixelsWide / 24)
        for y in stride(from: 0, to: bitmap.pixelsHigh - span, by: 5) {
            for x in stride(from: 0, to: bitmap.pixelsWide - span, by: 5) {
                if hue(x, y) == 0, hue(x + span, y) == 1,
                   hue(x, y + span) == 2, hue(x + span, y + span) == 3 { return true }
            }
        }
        return false
    }

    @MainActor
    static func batchRegression(_ store: ControllerStore, runtime: String, directory: URL) throws {
        try recordedTrackLabels(store, directory: directory)
        let first = directory.appendingPathComponent("first.wav")
        let second = directory.appendingPathComponent("second.wav")
        let external = directory.appendingPathComponent("external.wav")
        for file in [first, second, external] { try silentWAV().write(to: file, options: .withoutOverwriting) }
        store.appendFiles([first, second])
        try waitStore(store) { store.value("queue")["entries"].array.count == 2 && store.flag("queue_edit_available") }
        let rows = QueueView(store: store, actions: NativeActions(store: store, snapshot: store.snapshot)).rows
        try require(rows.count == 2 && rows.allSatisfy { $0.status == "Queued" }, "Fresh audio files must appear as queued music")
        let owner = store.snapshot?.state["owner_id"] ?? .null
        var selectionPublished = false
        let selectionObservation = store.objectWillChange.sink { selectionPublished = true }
        store.selectTrack(rows[1].id, owner: owner)
        selectionObservation.cancel()
        try require(selectionPublished, "Selecting another track must update the toolbar before the next Engine observation")
        store.play(captured: store.snapshot)
        try waitStore(store) { store.value("error") != .null && !store.flag("play_local_pending") }
        try require(store.trackSelection?.entryID == rows[1].id && store.trackSelection?.phase == .selected,
                    "Refused playback must preserve the selected track for retry")
        try silent(store)
        store.dismissError()
        try waitStore(store) { store.value("error") == .null && store.flag("queue_edit_available") }
        try require(store.value("receipts").array.filter { $0["method"].string == "queue.append" && $0["presentation"].string == "applied" }.count == 2, "Both successful batch files need real Applied receipts")
        let staleGeneration = store.snapshot?.root["generation"]
        let retainedIDs = Set(store.value("receipts").array.compactMap { $0["request_id"].string })
        let externalController = NativeController()
        _ = try externalController.send(actionJson: action("attach", fields: ["runtime": .string(runtime)]).encoded())
        var state = try waitNative(externalController) { $0.flag("queue_edit_available") }
        try require(state.root["queue"]["selected"] == .null, "Selecting a row must remain a draft until approved playback can proceed")
        // Keep MainActor publication blocked until the external mutations finish.
        for entry in state.root["queue"]["entries"].array {
            _ = try externalController.send(actionJson: state.action("queue_edit", fields: ["command": .object(["method": .string("queue.remove"), "id": entry["id"]])]).encoded())
            state = try waitNative(externalController) { snapshot in snapshot.flag("queue_edit_available") && !snapshot.root["queue"]["entries"].array.contains { $0["id"] == entry["id"] } }
        }
        _ = try externalController.send(actionJson: state.action("queue_edit", fields: ["command": .object(["method": .string("queue.append"), "path": .string(external.path)])]).encoded())
        state = try waitNative(externalController) { $0.flag("queue_edit_available") && $0.root["queue"]["entries"].array.count == 1 }
        try require(store.snapshot?.root["generation"] == staleGeneration, "The Store must retain the deliberately stale published basis")
        store.appendFiles([first, second])
        try waitStore(store) { store.value("error") != .null || store.error != nil || store.value("queue")["entries"].array.count > 1 }
        let settled = Date().addingTimeInterval(1)
        while Date() < settled { RunLoop.current.run(until: Date().addingTimeInterval(0.01)) }
        let verifier = NativeController()
        _ = try verifier.send(actionJson: action("attach", fields: ["runtime": .string(runtime)]).encoded())
        state = try waitNative(verifier) { $0.flag("queue_edit_available") && $0.root["queue"]["entries"].array.contains { $0["path"].string == external.path } }
        let paths = state.root["queue"]["entries"].array.compactMap { $0["path"].string }
        try write(store.snapshot?.root ?? .null, to: directory.appendingPathComponent("stale-batch-store.json"))
        try write(state.root, to: directory.appendingPathComponent("stale-batch-owner.json"))
        try require(paths == [external.path], "A stale batch must stop before adding or skipping either selected file")
        try require(store.error != nil || store.value("error") != .null, "A refused batch must preserve a visible error")
        let unexpected = store.value("receipts").array.filter { !retainedIDs.contains($0["request_id"].string ?? "") && $0["method"].string == "queue.append" }
        try require(unexpected.isEmpty, "Stale preflight must not submit the next file or reuse an old Applied receipt")
        _ = try verifier.send(actionJson: state.action("close_controller").encoded())
        _ = try waitNative(verifier) { $0.flag("ready_to_close") }
        _ = try externalController.send(actionJson: action("close_controller").encoded())
        _ = try waitNative(externalController) { $0.flag("ready_to_close") }
    }

    @MainActor
    static func correctionDraftRegression(_ store: ControllerStore, directory: URL) throws {
        try waitStore(store) { store.flag("control_edit_available") }
        let displayed = NativeActions(store: store, snapshot: store.snapshot)
        func correctionForm(_ actions: NativeActions) -> CorrectionView {
            CorrectionView(store: store, actions: actions, profileDraft: {
                try profileDraftDocument(["name": "Edited correction", "backend": "core_audio", "route": "system",
                                          "device": "offline", "mode": "software", "fidelity": "compatible_conversion",
                                          "software_cap": "-20000", "latency": "balanced",
                                          "resident": "268435456", "preparation": "268435456"])
            }, profileID: "draft-review", loadedReference: .null)
        }
        let form = correctionForm(displayed)
        let first = "Preamp: -6 dB\nFilter 1: ON PK Fc 100 Hz Gain 2 dB Q 1\n"
        let second = "Preamp: -9 dB\nFilter 1: ON PK Fc 200 Hz Gain 1 dB Q 1\n"
        func request(_ text: String) -> JSONValue {
            .object(["source": .object(["kind": .string("text"), "format": .string("autoeq"), "text": .string(text)]),
                     "context": .object(["sample_rate_hz": .uint(48000), "channels": .string("stereo"), "quantum_frames": .uint(256)]),
                     "metadata": .object([:]), "fir_preamp": .null])
        }
        try require(displayed.value("local_review")["correction_preview"] == .null, "Start from a form without a visible preview")
        let firstDraft: JSONValue = .object(["text": .string(first)])
        let secondDraft: JSONValue = .object(["text": .string(second)])
        form.saveDraft(firstDraft)
        try require(store.submitCorrectionPreview(request(first), draft: firstDraft, captured: displayed.snapshot), "Submit the first correction")
        try waitStore(store) { store.flag("correction_preview_current") }
        // The edit originates from the displayed form, before it receives the completed preview.
        form.saveDraft(firstDraft)
        try require(store.correctionPreviewDraft == firstDraft, "Redisplaying the same draft must keep its review")
        form.saveDraft(secondDraft)
        try require(store.correctionPreviewDraft == nil, "An edit must immediately disable import")
        try waitStore(store) { !store.flag("correction_preview_current") && store.value("local_review")["correction_preview"] == .null }
        try require(store.submitCorrectionPreview(request(second), draft: secondDraft, captured: store.snapshot), "Review the edited correction")
        try waitStore(store) {
            store.flag("correction_preview_current") && store.value("local_review")["correction_preview"]["input"]["source_text"].string == second
        }
        let preview = store.value("local_review")["correction_preview"]
        try write(preview, to: directory.appendingPathComponent("edited-correction-preview.json"))
        let reviewed = NativeActions(store: store, snapshot: store.snapshot)
        try require(store.canUseCorrectionPreview(secondDraft, displayed: reviewed.snapshot), "The completed edited preview must enable import")
        let invalid: JSONValue = .object(["source": request(first)["source"],
                                         "context": .object(["sample_rate_hz": .uint(4_294_967_296), "channels": .string("stereo"), "quantum_frames": .uint(256)]),
                                         "metadata": .object([:]), "fir_preamp": .null])
        let valid = correctionForm(NativeActions(store: store, snapshot: store.snapshot))
        try require(store.submitCorrectionPreview(invalid, draft: firstDraft, captured: store.snapshot), "Queue the out-of-range preview")
        try require(!store.canUseCorrectionPreview(firstDraft, displayed: reviewed.snapshot), "Local admission cannot authorize the earlier capture")
        try require(!valid.importCorrection(update: false, draft: firstDraft), "A stale form cannot dispatch an import")
        try waitStore(store) { store.correctionPreviewDraft == nil && store.error != nil }
        try require(!store.canUseCorrectionPreview(firstDraft, displayed: reviewed.snapshot), "A rejected preview must keep the earlier capture unusable")
        try require(!valid.importCorrection(update: false, draft: firstDraft), "A stale form cannot dispatch an import")
        try require(store.flag("correction_preview_current") && store.value("local_review")["correction_preview"] == preview,
                    "The native rejection must leave the old capture present for this regression")
        store.dismissError()
        try require(store.submitCorrectionPreview(request(second), draft: secondDraft, captured: store.snapshot), "Retry the valid preview")
        try waitStore(store) { store.canUseCorrectionPreview(secondDraft, displayed: store.snapshot) }
        let reviewedForm = correctionForm(NativeActions(store: store, snapshot: store.snapshot))
        try require(reviewedForm.importCorrection(update: false, draft: secondDraft), "The fresh reviewed import must dispatch")
        try waitStore(store) { store.value("profiles")["record"]["profile"]["id"].string == "draft-review" }
        let saved = store.value("profiles")["record"]["corrections"].array
        try require(saved.count == 1, "The owner must save exactly one correction")
        let text = saved[0]["document_json"].string ?? ""
        let document = try JSONDecoder().decode(JSONValue.self, from: Data(text.utf8))
        try require(document == preview["report"], "The owner must save the edited source's reviewed report")
        try write(document, to: directory.appendingPathComponent("saved-correction.json"))

        guard let savedRevision = store.value("receipts").array.last(where: {
            $0["method"].string == "profiles.import_correction" && $0["presentation"].string?.lowercased() == "applied"
        })?["outcome"]["revision"].uint else { throw RegressionFailure.message("Missing the import's owner revision") }
        try require(store.send("refresh"), "Read the committed owner revision before the next preview")
        try waitStore(store) { store.snapshot?.state["revision"].uint == savedRevision && store.flag("control_edit_available") }
        let impulse = directory.appendingPathComponent("owned-impulse.wav")
        // A mono IEEE float32 impulse of 0.5 in little-endian WAV order.
        try monoWAV(format: 3, bits: 32, samples: Data([0, 0, 0, 0x3f])).write(to: impulse, options: .withoutOverwriting)
        let fir: JSONValue = .object(["source": .object(["kind": .string("fir"), "path": .string(impulse.path), "purpose": .string("correction")]),
                                      "context": .object(["sample_rate_hz": .uint(48000), "channels": .string("mono"), "quantum_frames": .uint(256)]),
                                      "metadata": .object([:]), "fir_preamp": .int(-6)])
        try require(store.submitCorrectionPreview(fir, draft: fir, captured: store.snapshot), "Submit the generated FIR")
        try waitStore(store) { store.canUseCorrectionPreview(fir, displayed: store.snapshot) }
        let firForm = correctionForm(NativeActions(store: store, snapshot: store.snapshot))
        try require(firForm.preview["kind"].string == "fir", "The displayed capture must permit FIR verification")
        try require(store.submitCorrectionPreview(invalid, draft: firstDraft, captured: store.snapshot), "Queue the rejected FIR replacement")
        try require(!firForm.verifyFIR(draft: firstDraft), "Pending admission must not verify a stale FIR")
        try waitStore(store) { store.correctionPreviewDraft == nil && store.error != nil }
        try require(!firForm.verifyFIR(draft: firstDraft), "Native rejection must not verify a stale FIR")
        try require(store.value("local_review")["fir_asset"] == .null, "The owner must not publish the stale asset")
        store.dismissError()
        try require(store.submitCorrectionPreview(fir, draft: fir, captured: store.snapshot), "Review the FIR again")
        try waitStore(store) { store.canUseCorrectionPreview(fir, displayed: store.snapshot) }
        try require(correctionForm(NativeActions(store: store, snapshot: store.snapshot)).verifyFIR(draft: fir), "Verify the freshly reviewed FIR")
        try waitStore(store) { store.value("local_review")["fir_asset"] != .null }
        try write(store.value("local_review")["fir_asset"], to: directory.appendingPathComponent("verified-correction-fir.json"))

        try silent(store)
    }

    @MainActor
    static func profileRegression(_ store: ControllerStore, directory: URL) throws {
        store.dismissError()
        try waitStore(store) { store.flag("control_edit_available") && store.error == nil && store.value("error") == .null }
        let savedName = "Saved native reload intent"
        let targetFields = ["backend": "core_audio", "route": "system", "device": "offline",
                            "pcm_rate": "96000", "pcm_channels": "mono", "pcm_representation": "float64"]
        let output = try profileOutputSelector(targetFields)
        var emptyRate = targetFields
        emptyRate["pcm_rate"] = ""
        let withoutTarget = try profileOutputSelector(emptyRate)
        try require(withoutTarget.object?["exact_pcm_target"] == nil, "Clearing the rate must omit the target")
        var invalidRate = targetFields
        invalidRate["pcm_rate"] = "4294967296"
        try require((try? profileOutputSelector(invalidRate)) == nil, "An out-of-range PCM rate must refuse the draft")
        store.command("profile_action", method: "profiles.create", fields: ["id": .string("native-reload"), "draft": .object([
            "name": .string(savedName), "source_policy": .string("sendspin"), "fidelity": .string("compatible_conversion"),
            "output": output,
            "volume": .object(["mode": .string("software"), "software_cap_millidecibels": .int(-20000), "hardware_cap_millidecibels": .null]),
            "latency": .object(["mode": .string("low_latency"), "max_resident_bytes": .uint(268435456), "max_preparation_bytes": .uint(268435456), "max_latency_frames": .null]), "corrections": .array([])
        ]), "graph": store.value("local_draft")["graph"]])
        try waitStore(store) { store.flag("control_edit_available") && store.value("profiles")["record"]["profile"]["id"].string == "native-reload" }
        func reviewedReference() -> JSONValue {
            ProfilesView(store: store, actions: NativeActions(store: store, snapshot: store.snapshot))
                .reviewedProfileReference("native-reload")
        }
        func refreshRow(_ revision: UInt64) throws {
            store.command("profile_action", method: "profiles.list", fields: ["offset": .uint(0), "limit": .uint(16)])
            try waitStore(store) {
                store.flag("control_edit_available") && store.value("profiles")["catalog"]["entries"].array.contains {
                    $0["id"].string == "native-reload" && $0["revision"].uint == revision
                }
            }
        }
        try refreshRow(1)
        try require(reviewedReference()["profile_sha256"] == store.value("profiles")["record"]["profile_sha256"],
                    "The saved profile and listed revision must identify the same object")
        let latency = store.value("profiles")["record"]["profile"]["latency"]
        try require(latency["mode"].string == "low_latency" && latency["max_latency_frames"] == .null,
                    "A Low Latency draft must stay editable without an automatic frame limit")
        let hosting = NSHostingView(rootView: ProfileRegressionHost(store: store))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1040, height: 760), styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: false)
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }
        RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        try require(store.send("profile_draft_load"), "First profile load was not admitted")
        try waitStore(store) { textFields(hosting).contains { $0.stringValue == savedName } }
        let reference = store.value("local_draft")["profile_loaded"]
        guard let field = textFields(hosting).first(where: { $0.stringValue == savedName }) else { throw RegressionFailure.message("Missing actual native Name field") }
        try require(window.makeFirstResponder(field), "The native Name field must accept focus")
        guard let editor = window.fieldEditor(true, for: field) as? NSTextView else { throw RegressionFailure.message("The native Name field must provide its standard field editor") }
        let edited = "Unsaved native edit"
        editor.setSelectedRange(NSRange(location: 0, length: (editor.string as NSString).length))
        editor.insertText(edited, replacementRange: editor.selectedRange())
        try require(window.makeFirstResponder(nil), "The native Name edit must commit")
        try waitStore(store) { textFields(hosting).contains { $0.stringValue == edited } && store.flag("control_edit_available") }
        RunLoop.current.run(until: Date().addingTimeInterval(0.3))
        try require(textFields(hosting).contains { $0.stringValue == edited }, "Background ticks must preserve unsaved native fields")
        try require(store.send("profile_draft_load"), "Repeated profile load was not admitted")
        let deadline = Date().addingTimeInterval(2)
        while !textFields(hosting).contains(where: { $0.stringValue == savedName }) && Date() < deadline { RunLoop.current.run(until: Date().addingTimeInterval(0.01)) }
        try write(store.snapshot?.root ?? .null, to: directory.appendingPathComponent("reloaded-profile.json"))
        try require(store.value("local_draft")["profile_loaded"] == reference, "The test must reload the exact same saved reference")
        try require(textFields(hosting).contains { $0.stringValue == savedName } && !textFields(hosting).contains { $0.stringValue == edited }, "Reloading the same saved profile must restore the actual native draft field")
        hosting.rootView = ProfileRegressionHost(store: store, visible: false)
        try waitStore(store) { store.drafts["profile_fields"]?["name"].string == savedName }
        var reloaded = store.drafts["profile_fields"]?.object?.compactMapValues(\.string) ?? [:]
        let reloadedOutput = try profileOutputSelector(reloaded)
        try require(reloadedOutput == output && store.value("profiles")["record"]["profile"]["output"] == output,
                    "The native editor must retain every exact PCM target field from the saved owner profile")
        try require(reloaded["latency_frames"] == "", "An absent frame limit must remain empty after editing")
        try write(reloadedOutput, to: directory.appendingPathComponent("editor-output.json"))
        reloaded["name"] = "Renamed native target"
        let renamed = try profileDraftDocument(reloaded)
        try require(renamed["source_policy"].string == "sendspin",
                    "Editing a saved Sendspin profile must retain its playback source")
        store.command("profile_action", method: "profiles.update", fields: [
            "id": reference["id"], "expected_profile_revision": reference["revision"],
            "draft": renamed, "graph": store.value("local_draft")["graph"]
        ])
        try waitStore(store) { store.flag("control_edit_available") && store.value("profiles")["record"]["profile"]["name"] == renamed["name"] }
        let updated = store.value("profiles")["record"]["profile"]
        try require(updated["revision"].uint == (reference["revision"].uint ?? 0) + 1 && updated["output"] == output,
                    "Renaming the loaded native profile must preserve its exact Float64 target")
        try silent(store)
        try require(reviewedReference() == .null, "The previous catalog row cannot authorize the updated profile")
        try refreshRow(2)
        try require(reviewedReference()["revision"].uint == 2 &&
                    reviewedReference()["profile_sha256"] == store.value("profiles")["record"]["profile_sha256"],
                    "Refreshing the selected row must restore the exact reviewed revision")
        try write(updated, to: directory.appendingPathComponent("renamed-profile.json"))
        guard let savedRevision = store.value("receipts").array.last(where: {
            $0["method"].string == "profiles.update" && $0["presentation"].string == "applied"
        })?["outcome"]["revision"].uint else { throw RegressionFailure.message("Missing owner revision for the saved profile") }
        _ = store.send("refresh")
        try waitStore(store) { store.snapshot?.state["revision"].uint == savedRevision && store.flag("control_edit_available") }
        let savedGraph = store.value("profiles")["record"]["graph"]
        try require(savedGraph["processing"].object?["output_representation"] == nil,
                    "Saving a profile target must leave the graph destination absent")
        var editedGraph = savedGraph.object ?? [:]
        let processing = JSONValue.object(["kind": .string("float64"),
                                           "quantization": .string("round_ties_away_saturate_no_dither"),
                                           "output_representation": .string("signed24")])
        var topology = savedGraph["graph"].object ?? [:]
        topology["nodes"] = .array(savedGraph["graph"]["nodes"].array.map { node in
            var fields = node.object ?? [:]
            var format = node["format"].object ?? [:]
            format["precision"] = .string("float64")
            fields["format"] = .object(format)
            return .object(fields)
        })
        editedGraph["graph"] = .object(topology)
        editedGraph["processing"] = processing
        try require(store.send("graph_accept_json", fields: ["text": .string(JSONValue.object(editedGraph).encoded())]),
                    "The native graph editor must accept the explicit quantizer destination for review")
        try waitStore(store) {
            store.value("local_draft")["graph"]["processing"] == processing || store.value("local_draft")["graph_error"] != .null
        }
        try require(store.value("local_draft")["graph"]["processing"] == processing,
                    "The native graph editor must retain the explicitly authored output_representation")
        store.command("profile_action", method: "profiles.update", fields: [
            "id": reference["id"], "expected_profile_revision": updated["revision"],
            "draft": renamed, "graph": store.value("local_draft")["graph"]
        ])
        try waitStore(store) {
            store.flag("control_edit_available") && store.value("profiles")["record"]["profile"]["revision"].uint == 3
        }
        let withGraph = store.value("profiles")["record"]
        try require(withGraph["profile"]["output"] == output && withGraph["graph"]["processing"] == processing,
                    "The owner must preserve profile target and graph quantization as independent choices")
        try silent(store)
        try write(withGraph, to: directory.appendingPathComponent("independent-graph.json"))
        try require(store.command("diagnostic_action", method: "signal_path.get"), "Read the signal path from the same owner")
        try waitStore(store) { store.value("diagnostics")["signal_path"]["report"]["schema_version"].uint == 1 }
        let read = store.value("diagnostics")["signal_path"]
        let formats = SignalPathFormats(read)
        try require([formats.source, formats.destination, formats.client, formats.device].allSatisfy { $0 == "Unknown" },
                    "A saved, inactive profile cannot establish an observed or resolved PCM format")
        let compiled = CompiledSignalPath(read["report"]["resolved"])
        try require(compiled.nodeStatus == "Unknown" && compiled.conversionStatus == "Unknown",
                    "An inactive profile has no resolved node or conversion facts")
        try write(read, to: directory.appendingPathComponent("inactive-signal-path.json"))
    }

    @MainActor
    static func textFields(_ view: NSView) -> [NSTextField] { (view as? NSTextField).map { [$0] } ?? view.subviews.flatMap(textFields) }
    @MainActor
    static func waitStore(_ store: ControllerStore, predicate: () -> Bool) throws {
        let deadline = Date().addingTimeInterval(15)
        while !predicate() {
            if Date() >= deadline { throw RegressionFailure.message("Store timed out: \(store.snapshot?.root.encoded() ?? "no snapshot"); \(store.error ?? "no local error")") }
            RunLoop.current.run(until: Date().addingTimeInterval(0.01))
        }
    }
    static func waitNative(_ controller: NativeController, predicate: (NativeSnapshot) -> Bool) throws -> NativeSnapshot {
        let deadline = Date().addingTimeInterval(15)
        while true {
            let snapshot = try NativeSnapshot(json: controller.tick())
            if predicate(snapshot) { return snapshot }
            if Date() >= deadline { throw RegressionFailure.message("Native controller timed out: \(snapshot.root.encoded())") }
            Thread.sleep(forTimeInterval: 0.005)
        }
    }
    static func action(_ kind: String, fields: [String: JSONValue] = [:]) -> JSONValue { .object(fields.merging(["version": .uint(1), "kind": .string(kind)]) { _, value in value }) }
    static func require(_ value: @autoclosure () -> Bool, _ message: String) throws { if !value() { throw RegressionFailure.message(message) } }
    @MainActor
    static func silent(_ store: ControllerStore) throws {
        try require(store.snapshot?.state["muted"].bool == true && store.snapshot?.state["source"] == .null && store.snapshot?.state["output"] == .null, "Native regressions must remain muted without a source or output")
    }
    static func write(_ value: JSONValue, to file: URL) throws { try Data(value.encoded(pretty: true).utf8).write(to: file, options: .withoutOverwriting) }
    static func silentWAV() -> Data {
        monoWAV(format: 1, bits: 16, samples: Data(repeating: 0, count: 16))
    }
    static func monoWAV(format: UInt16, bits: UInt16, samples: Data) -> Data {
        var data = Data("RIFF".utf8)
        func u16(_ value: UInt16) { data.append(UInt8(value & 255)); data.append(UInt8(value >> 8)) }
        func u32(_ value: UInt32) { for shift in stride(from: 0, to: 32, by: 8) { data.append(UInt8((value >> shift) & 255)) } }
        u32(36 + UInt32(samples.count)); data.append(Data("WAVEfmt ".utf8)); u32(16); u16(format); u16(1)
        u32(48000); u32(48000 * UInt32(bits / 8)); u16(bits / 8); u16(bits); data.append(Data("data".utf8))
        u32(UInt32(samples.count)); data.append(samples)
        return data
    }
}

private struct ProfileRegressionHost: View {
    @ObservedObject var store: ControllerStore
    var visible = true
    var body: some View {
        if visible { ProfilesView(store: store, actions: NativeActions(store: store, snapshot: store.snapshot)) }
    }
}
private enum RegressionFailure: Error { case message(String) }

private struct DiagnosticRegressionHost: View {
    @ObservedObject var store: ControllerStore
    var body: some View {
        DiagnosticsView(store: store, actions: NativeActions(store: store, snapshot: store.snapshot))
    }
}

private struct FixedArmingRegressionHost: View {
    @ObservedObject var store: ControllerStore
    var body: some View {
        OutputView(store: store, actions: NativeActions(store: store, snapshot: store.snapshot))
    }
}
