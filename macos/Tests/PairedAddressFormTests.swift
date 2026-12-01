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
    var body: some View {
        Form {
            PairedServerSetup(store: store, actions: NativeActions(store: store, snapshot: observedRead.snapshot ?? store.snapshot))
        }.formStyle(.grouped)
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
            FileHandle.standardError.write(Data("\(error.localizedDescription)\n".utf8))
            exit(1)
        }
    }
    @MainActor private static func switchWhilePolling(store: ControllerStore, hosting: NSHostingView<PairForm>, observedRead: ObservedRead, window: NSWindow) throws {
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
        var closed = false
        store.close { closed = true }
        try wait("The switched test owner must quit cleanly.") { closed }
        print("PASS one click during a background read opened the switch, a changed revision did not switch the owner, and confirming after 65 more observations used the saved pairing")
    }

    @MainActor static func run() throws {
        guard CommandLine.arguments.count == 3,
              ["empty", "save", "restore", "locked-retry", "access-required"].contains(CommandLine.arguments[2]) else {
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
        let hosting = NSHostingView(rootView: PairForm(store: store, observedRead: observedRead))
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
        try waitForRead()
        if mode == "empty" {
            let text = try words()
            guard text.contains("Server IP"), text.contains("Pair with Music Assistant"),
                  !text.contains("Cancel pairing"), !text.contains("Retry"),
                  !text.contains("Choose existing keychain"), !text.contains("ws://") else {
                throw Failure("Empty private Keychain did not offer first-time pairing: " + text)
            }
            print("PASS empty private Keychain offered first-time pairing")
            return
        }
        if mode == "access-required" {
            let text = try words()
            guard text.contains("Allow Keychain Access"), text.contains("Retry"),
                  text.localizedCaseInsensitiveContains("permission"),
                  !text.contains("Pair with Music Assistant"), !text.contains("Server IP") else {
                throw Failure("Unreadable pairing did not offer access to the existing Keychain item: " + text)
            }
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
        guard !store.flag("attached") else { throw Failure("Unexpected owner for the address test") }
        if mode == "restore" { try switchWhilePolling(store: store, hosting: hosting, observedRead: observedRead, window: window) }
    }
}
