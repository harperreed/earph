// ABOUTME: Exercises the production Music Assistant form using a test-owned SwiftUI window.
// ABOUTME: Writes a private server address, then checks it after the test process relaunches.
import AppKit
import SwiftUI

@MainActor private final class ObservedRead: ObservableObject {
    @Published var snapshot: NativeSnapshot?
}

private struct PairForm: View {
    @ObservedObject var store: ControllerStore
    @ObservedObject var observedRead: ObservedRead
    var listenerJoin = false
    var inline: ListenerJoinPresentation?
    var body: some View {
        if let inline {
            ListenerJoinSourceRow(actions: NativeActions(store: store, snapshot: store.snapshot), presentation: inline, leave: {})
                .padding(24).background { ListenerMusicAssistant(store: store, presentation: inline) }
        } else { Form {
            PairedServerSetup(store: store, actions: NativeActions(store: store, snapshot: observedRead.snapshot ?? store.snapshot),
                              listenerJoin: listenerJoin)
        }.formStyle(.grouped) }
    }
}

private struct Failure: LocalizedError {
    var errorDescription: String?
    init(_ message: String) { errorDescription = message }
}

@main struct PairedAddressFormTests {
    @MainActor static func main() {
        do {
            try run()
        } catch {
            FileHandle.standardError.write(Data("\(error.localizedDescription) (\(error))\n".utf8))
            exit(1)
        }
    }
    @MainActor private static func switchWhilePolling(store: ControllerStore, hosting: NSHostingView<PairForm>, observedRead: ObservedRead, window: NSWindow, checkConfiguredJoin: () throws -> Void) throws {
        func wait(_ explanation: String, seconds: Double = 12, until condition: () -> Bool) throws {
            let end = Date().addingTimeInterval(seconds)
            while !condition() && Date() < end { RunLoop.current.run(until: Date().addingTimeInterval(0.02)) }
            guard condition() else { throw Failure(explanation + " " + (store.error ?? store.value("action_error").text)) }
        }
        store.connectAutomatically()
        try wait("An idle private owner must allow the switch.") {
            store.value("paired_setup")["can_restart"].bool && store.value("host")["kind"].string == "owned_running"
        }
        guard let initial = store.snapshot, let owner = initial.state["owner_id"].string,
              initial.state["source"] == .null, initial.state["session_id"] == .null,
              initial.state["muted"].bool else { throw Failure("The test owner must be idle and muted.") }
        func clickDuringRead() throws {
            let end = Date().addingTimeInterval(3)
            var busy: NativeSnapshot?
            var quiet: NativeSnapshot?
            while Date() < end && (busy == nil || quiet == nil) {
                if let live = store.snapshot, live.root["paired_setup"]["can_restart"].bool {
                    if live.flag("busy") { busy = live } else { quiet = live }
                }
                RunLoop.current.run(until: Date().addingTimeInterval(0.005))
            }
            guard let quiet else { throw Failure("No quiet eligible owner observation arrived.") }
            // Hold a real eligible background-read observation so OCR latency cannot miss the busy phase.
            guard let busy else { throw Failure("No busy eligible owner observation arrived during ordinary polling.") }
            observedRead.snapshot = quiet
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            observedRead.snapshot = busy
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            try pressVisibleControl("Use paired server", in: hosting, window: window)
        }
        func confirmationButton(_ view: NSView) -> NSButton? {
            if let button = view as? NSButton, button.title == "Switch to Music Assistant" { return button }
            return view.subviews.lazy.compactMap(confirmationButton).first
        }
        func confirm() -> NSButton? {
            if let sheet = window.attachedSheet?.contentView, let button = confirmationButton(sheet) { return button }
            return NSApp.windows.filter(\.isVisible).compactMap(\.contentView).lazy.compactMap(confirmationButton).first
        }
        try clickDuringRead()
        try wait("One click during a background read must open the switch confirmation.", seconds: 3) { confirm() != nil }
        observedRead.snapshot = nil
        let file = URL(fileURLWithPath: store.runtime).appendingPathComponent("private-edit.wav")
        // A one-frame silent WAV adds one real playlist item without starting a source.
        let wave = "UklGRiYAAABXQVZFZm10IBAAAAABAAEAgLsAAAB3AQACABAAZGF0YQIAAAAAAA=="
        guard let silence = Data(base64Encoded: wave) else { throw Failure("Invalid silent test track.") }
        try silence.write(to: file, options: .withoutOverwriting)
        store.appendFiles([file])
        try wait("An independent edit must advance the owner's revision.") {
            store.snapshot?.state["revision"] != initial.state["revision"] && store.value("paired_setup")["can_restart"].bool
        }
        // A stale approval can be dismissed by the system or declined when the operator confirms it.
        if let outdated = confirm() {
            outdated.performClick(nil)
            try wait("A confirmation for a different revision must be declined.") { store.error?.contains("changed") == true }
        }
        guard store.snapshot?.state["owner_id"].string == owner, !store.value("paired_setup")["configured"].bool else {
            throw Failure("A stale confirmation switched to a different Engine.")
        }
        store.dismissError()
        try wait("The stale dialog must close.") { confirm() == nil }
        try clickDuringRead()
        try wait("The current revision must open the switch confirmation on the first click.", seconds: 3) { confirm() != nil }
        // Let the native controller rotate its 64 retained render tokens before accepting the open confirmation.
        observedRead.snapshot = nil
        var tokens = Set<String>()
        try wait("The owner must keep polling while the switch confirmation is open.", seconds: 27) {
            if let token = store.snapshot?.root["basis_token"].string { tokens.insert(token) }
            return tokens.count >= 65
        }
        guard let button = confirm() else { throw Failure("Background reads dismissed the switch confirmation.") }
        button.performClick(nil)
        try wait("Confirming the saved pairing must start the configured owner.") {
            store.value("paired_setup")["configured"].bool && store.value("host")["kind"].string == "owned_running"
                && store.snapshot?.state["owner_id"].string != owner
        }
        guard store.snapshot?.state["source"] == .null, store.snapshot?.state["muted"].bool == true else {
            throw Failure("Switching the private owner must keep the output silent.")
        }
        try checkConfiguredJoin()
        var closed = false
        store.close { closed = true }
        try wait("The switched test owner must quit cleanly.") { closed }
        print("PASS one click during a background read opened the switch, a changed revision did not switch the owner, and confirming after 65 more observations used the saved pairing")
    }

    @MainActor static func run() throws {
        guard CommandLine.arguments.count == 3,
              ["empty", "save", "restore", "locked-retry", "change-address", "access-required"].contains(CommandLine.arguments[2]) else {
            throw Failure("Run through scripts/paired-desktop/qualify.mjs --macos-window")
        }
        let fixture = URL(fileURLWithPath: CommandLine.arguments[1])
        let mode = CommandLine.arguments[2]
        let env = ProcessInfo.processInfo.environment
        guard fixture.path.hasPrefix("/private/tmp/earph-paired-"),
              env["CFFIXED_USER_HOME"] == fixture.appendingPathComponent("home").path,
              FileManager.default.homeDirectoryForCurrentUser.standardizedFileURL.path == fixture.appendingPathComponent("home").standardizedFileURL.path,
              env["EARPH_RUNTIME"] == fixture.appendingPathComponent("rt").path else { throw Failure("Sandbox mismatch") }
        let keychain = fixture.appendingPathComponent("earph-fixture.keychain-db").path
        let runtime = fixture.appendingPathComponent("rt").path
        let settings = MusicAssistantSettings()
        if mode == "empty" { settings.useKeychain(keychain, runtime: runtime) }
        guard settings.keychain(for: runtime) == keychain else { throw Failure("Keychain selection did not persist") }
        _ = NSApplication.shared
        let store = ControllerStore()
        let observedRead = ObservedRead()
        let hosting = NSHostingView(rootView: PairForm(store: store, observedRead: observedRead, listenerJoin: mode == "locked-retry" || mode == "change-address"))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 700, height: 590),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = hosting
        window.makeKeyAndOrderFront(nil)
        defer {
            window.orderOut(nil)
            var closed = false
            store.close { closed = true }
            let end = Date().addingTimeInterval(6)
            while !closed && Date() < end { RunLoop.current.run(until: Date().addingTimeInterval(0.02)) }
        }
        func drain() { RunLoop.current.run(until: Date().addingTimeInterval(0.05)) }
        func words() throws -> String {
            hosting.layoutSubtreeIfNeeded()
            return try recognizedText(in: hosting).map(\.string).joined(separator: " ")
        }
        func waitForRead() throws {
            let deadline = Date().addingTimeInterval(12)
            while Date() < deadline {
                let setup = store.value("paired_setup")
                if setup["read_id"].string != nil && !setup["reading"].bool {
                    for _ in 0..<4 { drain() }
                    return
                }
                drain()
            }
            throw Failure("The private Keychain read did not finish")
        }
        func checkInlineJoin(_ mode: String) throws {
            let inline = ListenerJoinPresentation()
            hosting.rootView = PairForm(store: store, observedRead: observedRead, inline: inline)
            for _ in 0..<4 { drain() }
            let existingWindows = Set(NSApp.windows.filter(\.isVisible).map(ObjectIdentifier.init))
            store.requestListenerJoin()
            let until = Date().addingTimeInterval(18)
            while Date() < until {
                let present: Bool
                switch mode {
                case "empty": present = inline.step == .setup && window.attachedSheet != nil
                case "access-required": if case .access = inline.step { present = true } else { present = false }
                default: present = inline.step == .output
                }
                if present { break }
                if mode == "restore", window.attachedSheet != nil { throw Failure("A saved pairing unnecessarily opened settings") }
                drain()
            }
            guard store.listenerJoinRequest != nil else { throw Failure("The source row lost the Join request: " + (inline.status ?? store.error ?? store.value("action_error").text)) }
            if mode == "empty" {
                guard let sheet = window.attachedSheet, let content = sheet.contentView,
                      inline.step == .setup else { throw Failure("First use must open a pairing sheet") }
                try pressVisibleControl("Close", in: content, window: sheet)
            } else {
                if mode == "access-required" {
                    guard case .access = inline.step, try words().localizedCaseInsensitiveContains("Allow Access") else {
                        throw Failure("Unreadable pairing showed " + (inline.status ?? "idle") + " in the source row: " + (try words()))
                    }
                } else {
                    guard inline.step == .output else { throw Failure("Expected output choice after a saved Join, found " + (inline.status ?? "idle")) }
                }
                guard !store.musicAssistantPresented else { throw Failure("Routine Join opened the settings sheet") }
                if mode == "access-required" {
                    try pressVisibleControl("Not Now", in: hosting, window: window)
                } else {
                    let deadline = Date().addingTimeInterval(3)
                    var picker: NSWindow?
                    repeat {
                        drain()
                        for candidate in NSApp.windows where candidate.isVisible && !existingWindows.contains(ObjectIdentifier(candidate)) {
                            if let view = candidate.contentView, try recognizedText(in: view).contains(where: { $0.string.contains("Use and Join") }) {
                                picker = candidate
                                break
                            }
                        }
                    } while picker == nil && Date() < deadline
                    guard let picker, let content = picker.contentView else { throw Failure("The output chooser must present Use and Join.") }
                    try pressVisibleControl("Cancel", in: content, window: picker)
                }
            }
            for _ in 0..<5 { drain() }
            guard store.listenerJoinRequest == nil, window.attachedSheet == nil,
                  store.snapshot?.state["source"].string == nil else { throw Failure("Cancel left the source row Join active") }
            print("PASS native Join row handled " + mode + " and canceled without starting playback")
        }
        try waitForRead()
        if mode == "empty" {
            let text = try words()
            guard text.contains("Server IP"), text.contains("Pair with Music Assistant"),
                  !text.contains("Cancel pairing"), !text.contains("Retry"),
                  !text.contains("Choose existing keychain"), !text.contains("ws://") else {
                throw Failure("Empty private Keychain did not offer first-time pairing: " + text)
            }
            hosting.rootView = PairForm(store: store, observedRead: observedRead, listenerJoin: true)
            for _ in 0..<6 { drain() }
            try pressVisibleControl("Join Music Assistant", in: hosting, window: window)
            for _ in 0..<4 { drain() }
            guard store.listenerJoinRequest != nil, try words().contains("Pair and Join"),
                  store.value("host")["kind"].string == "idle" else {
                throw Failure("First-time Join must ask for a server while the player stays idle")
            }
            try pressVisibleControl("Cancel", in: hosting, window: window)
            for _ in 0..<4 { drain() }
            guard store.listenerJoinRequest == nil, !store.flag("attached") else {
                throw Failure("Cancel must finish the first-time Join without launching a player")
            }
            try checkInlineJoin(mode)
            print("PASS empty private Keychain offered pairing and canceling first-time Join kept the player idle")
            return
        }
        if mode == "access-required" {
            let text = try words()
            guard text.contains("Allow Keychain Access"), text.contains("Retry"),
                  text.localizedCaseInsensitiveContains("permission"),
                  !text.contains("Pair with Music Assistant"), !text.contains("Server IP") else {
                throw Failure("Unreadable pairing did not offer access to the existing Keychain item: " + text)
            }
            try checkInlineJoin(mode)
            print("PASS a changed helper showed permission guidance and an explicit access button")
            return
        }
        if mode == "locked-retry" {
            let text = try words()
            guard text.localizedCaseInsensitiveContains("unlock"), text.contains("Retry"),
                  !text.contains("Server IP"), !text.contains("Pair with Music Assistant"),
                  !text.contains("Allow Keychain Access") else {
                throw Failure("Locked private Keychain displayed incorrect setup controls: " + text)
            }
            // Join must survive this private Keychain being locked, then resume after Retry.
            try pressVisibleControl("Join Music Assistant", in: hosting, window: window)
            let unlock = Process()
            unlock.executableURL = fixture.appendingPathComponent("fixture-keychain")
            unlock.arguments = [fixture.path, "unlock"]
            try unlock.run()
            unlock.waitUntilExit()
            guard unlock.terminationStatus == 0 else { throw Failure("Fixture unlock failed") }
            try pressVisibleControl("Retry", in: hosting, window: window)
        }
        let deadline = Date().addingTimeInterval(12)
        let identity = Data(repeating: 1, count: 32).base64EncodedString().replacingOccurrences(of: "=", with: "")
        while !store.value("paired_setup")["servers"].array.compactMap(\.string).contains(identity) && Date() < deadline { drain() }
        guard store.value("paired_setup")["servers"].array.compactMap(\.string) == [identity] else {
            throw Failure("Did not automatically find the synthetic paired server: \(store.error ?? "unknown")")
        }
        for _ in 0..<8 { drain() }
        hosting.layoutSubtreeIfNeeded()
        func editable(_ view: NSView) -> NSTextField? {
            if let f = view as? NSTextField, f.isEditable { return f }
            return view.subviews.lazy.compactMap(editable).first
        }
        let rendered = try words()
        guard rendered.contains("Paired on this Mac"), !rendered.contains("Pair with Music Assistant") else {
            throw Failure("Paired identity did not bypass the pairing prompt: " + rendered)
        }
        guard let field = editable(hosting) else { throw Failure("Could not find the address field") }
        let address = "192.168.80.2:7384"
        if mode == "save" {
            guard field.stringValue.isEmpty, window.makeFirstResponder(field), let editor = field.currentEditor() as? NSTextView else { throw Failure("Could not edit the address") }
            editor.insertText(address, replacementRange: editor.selectedRange())
            _ = window.makeFirstResponder(nil)
            for _ in 0..<4 { drain() }
            try pressVisibleControl("Save server address", in: hosting, window: window)
            guard settings.address(runtime: runtime, keychain: keychain, identity: identity) == address else { throw Failure("Save did not store the entered address") }
            print("PASS already-paired server accepted an address without another pairing")
        } else {
            guard field.stringValue == address else { throw Failure("Relaunch did not fill the saved IP and custom port") }
            print("PASS \(mode) restored the matching paired address without typing")
        }
        guard mode == "locked-retry" || !store.flag("attached") else { throw Failure("Unexpected owner for the address test") }
        if mode == "change-address" {
            func join(_ expected: String) throws -> NativeSnapshot {
                try pressVisibleControl("Join Music Assistant", in: hosting, window: window)
                let until = Date().addingTimeInterval(12)
                while Date() < until {
                    if let snapshot = store.snapshot, snapshot.flag("connected"),
                       snapshot.root["paired_setup"]["owned_target"]["server"].string == expected,
                       snapshot.state["source"] == .null, snapshot.state["session_id"] == .null,
                       try words().contains("Choose connected speakers or headphones") { return snapshot }
                    drain()
                }
                let state = store.snapshot?.state ?? .null
                let host = store.value("host")
                let paired = store.value("paired_setup")
                let details = ["host=" + host["kind"].text, "pid=" + host["pid"].text,
                               "runtimeMatches=\(store.value("runtime").string == runtime)", "transport=" + state["transport"].text,
                               "source=" + state["source"].encoded(), "session=" + state["session_id"].encoded(),
                               "configured=\(paired["configured"].bool)", "canStop=\(paired["can_stop"].bool)"].joined(separator: " ")
                throw Failure("Join didn’t reach the selected server. " + details + " " + (try words()))
            }
            let initial = try join("ws://192.168.80.2:7384/sendspin")
            try pressVisibleControl("Cancel", in: hosting, window: window)
            for _ in 0..<4 { drain() }
            guard store.command("control_edit", method: "volume.set", fields: [
                "millidecibels": .int(-70_000), "ramp_frames": .uint(0)
            ]) else { throw Failure("Cannot lower the silent fixture receiver’s gain.") }
            let levelDeadline = Date().addingTimeInterval(8)
            while PlaybackVolume(snapshot: store.snapshot).decibels != -70 && Date() < levelDeadline { drain() }
            guard PlaybackVolume(snapshot: store.snapshot).decibels == -70 else { throw Failure("Fixture gain stayed unchanged.") }
            guard let field = editable(hosting), window.makeFirstResponder(field), let editor = field.currentEditor() as? NSTextView else {
                throw Failure("Cannot edit the idle receiver’s address.")
            }
            editor.selectAll(nil)
            editor.insertText("192.168.80.2:7385", replacementRange: editor.selectedRange())
            _ = window.makeFirstResponder(nil)
            for _ in 0..<4 { drain() }
            try pressVisibleControl("Save server address", in: hosting, window: window)
            let switched = try join("ws://192.168.80.2:7385/sendspin")
            guard switched.state["owner_id"] != initial.state["owner_id"],
                  switched.root["paired_setup"]["owned_target"]["server_key"] == .string(identity),
                  !switched.state["output_consented"].bool else {
                throw Failure("Changing the address must replace only the idle owned receiver and retain the paired identity.")
            }
            try pressVisibleControl("Cancel", in: hosting, window: window)
            for _ in 0..<4 { drain() }
            let retry = try join("ws://192.168.80.2:7385/sendspin")
            guard settings.switchGainCeiling(for: runtime) == -70,
                  ListenerJoin.exceedsGainCeiling(settings.switchGainCeiling(for: runtime), on: retry),
                  retry.state["owner_id"] == switched.state["owner_id"] else {
                throw Failure("Cancelling the switch at the output picker lost the old receiver’s quieter gain.")
            }
            print("PASS one Join changed the paired address and kept the idle receiver silent")
        }
        if mode == "locked-retry" {
            let end = Date().addingTimeInterval(15)
            while Date() < end {
                if store.value("paired_setup")["configured"].bool,
                   try words().contains("Choose connected speakers or headphones") { break }
                drain()
            }
            guard store.value("paired_setup")["configured"].bool,
                  store.value("host")["kind"].string == "owned_running", store.listenerJoinRequest != nil,
                  try words().contains("Choose connected speakers or headphones"), store.snapshot?.state["source"] == .null else {
                throw Failure("One Join must use the saved server after unlock and wait for an output.")
            }
            try pressVisibleControl("Cancel", in: hosting, window: window)
            for _ in 0..<4 { drain() }
            guard store.listenerJoinRequest == nil, store.snapshot?.state["source"] == .null else {
                throw Failure("Cancel at the output picker must leave the player idle")
            }
            guard let previous = store.snapshot, let pid = previous.root["host"]["pid"].uint, pid > 1,
                  pid <= UInt64(Int32.max), previous.root["host"]["kind"].string == "owned_running",
                  previous.root["host"]["owner_id"] == previous.state["owner_id"],
                  previous.root["paired_setup"]["configured"].bool,
                  previous.root["runtime"].string == runtime else {
                throw Failure("Expected a private paired Engine owned by this test.")
            }
            // Crash the verified fixture child without relying on its signal handling.
            guard kill(Int32(pid), SIGKILL) == 0 else { throw Failure("Unable to terminate the fixture Engine.") }
            let exitedBy = Date().addingTimeInterval(12)
            while (store.value("host")["kind"].string != "exited" || store.flag("connected")) && Date() < exitedBy { drain() }
            guard store.value("host")["kind"].string == "exited", !store.flag("connected") else {
                throw Failure("The controller did not observe its fixture Engine exit. host=\(store.value("host")["kind"].text), connected=\(store.flag("connected")), attached=\(store.flag("attached"))")
            }
            try pressVisibleControl("Join Music Assistant", in: hosting, window: window)
            let recoveredBy = Date().addingTimeInterval(15)
            while Date() < recoveredBy {
                if store.flag("connected"), store.value("paired_setup")["configured"].bool,
                   store.snapshot?.state["owner_id"] != previous.state["owner_id"],
                   try words().contains("Choose connected speakers or headphones") { break }
                drain()
            }
            guard store.flag("connected"), store.value("paired_setup")["owned_target"] == previous.root["paired_setup"]["owned_target"],
                  store.snapshot?.state["owner_id"] != previous.state["owner_id"],
                  store.snapshot?.state["source"] == .null, store.listenerJoinRequest != nil else {
                throw Failure("Retry must recover the same paired receiver after its Engine exits.")
            }
            print("PASS one Join resumed after Keychain unlock, waited for output selection and canceled cleanly")
        }
        if mode == "restore" {
            try switchWhilePolling(store: store, hosting: hosting, observedRead: observedRead, window: window) { try checkInlineJoin(mode) }
        }
    }
}
