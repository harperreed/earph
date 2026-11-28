// ABOUTME: Chooses a public server identity from an explicitly selected local keychain.
// ABOUTME: Keeps the address and choice in the window and separates launch from Join.
import AppKit
import SwiftUI

struct PairedServerSetup: View {
    @ObservedObject var store: ControllerStore
    let actions: NativeActions
    @State private var keychain: URL?
    @State private var address = ""
    @State private var selected: String?
    @State private var listedKeychain: URL?
    @State private var listedRuntime: String?
    @State private var readID: String?
    @State private var session: PairingSession?
    @State private var attemptID: UUID?
    @State private var display: PairingDisplay?
    @State private var expectedKey: String?

    private func dismissPairing() {
        session?.cancel()
        session = nil
        attemptID = nil
        display = nil
        expectedKey = nil
    }
    private func readStoredServers() {
        listedKeychain = keychain
        listedRuntime = store.runtime
        selected = nil
        let id = UUID().uuidString
        readID = id
        guard let keychain else { return }
        actions.send("read_paired", fields: ["read_id": .string(id), "runtime": .string(store.runtime), "keychain": .string(keychain.path)])
    }
    var body: some View {
        Section("Music Assistant") {
            Button("Choose existing keychain…") {
                let panel = NSOpenPanel()
                panel.canChooseDirectories = false
                panel.allowsMultipleSelection = false
                panel.prompt = "Use Keychain"
                panel.directoryURL = FileManager.default.urls(for: .libraryDirectory, in: .userDomainMask)
                    .first?.appendingPathComponent("Keychains", isDirectory: true)
                if panel.runModal() == .OK {
                    keychain = panel.url
                    selected = nil
                    listedKeychain = nil
                }
            }
            if let keychain {
                Text(keychain.lastPathComponent)
            }
            TextField("Server address (ws://IP:PORT/PATH)", text: $address)
            if let display {
                switch display {
                case .waiting:
                    Text("Open Earph’s player setup in Music Assistant to get your code.")
                case .code(let formatted):
                    Text("Enter this one-time code in Music Assistant’s player setup.")
                    Text(verbatim: formatted).font(.title.monospacedDigit()).privacySensitive()
                case .finishing:
                    Text("Saving the paired server…")
                case .paired:
                    if actions.value("paired_setup")["reading"].bool {
                        Text("Checking the saved server identity…")
                    } else if let expectedKey, readID == actions.value("paired_setup")["read_id"].string,
                              actions.value("paired_setup")["servers"].array.compactMap(\.string).contains(expectedKey) {
                        Text("Music Assistant is paired. Start the Engine with this server.")
                    } else {
                        Text("Could not confirm the paired identity in this keychain. Read paired servers again.")
                    }
                case .failed(let message):
                    Text(message)
                case .canceled:
                    EmptyView()
                }
                Button(session == nil ? "Dismiss pairing result" : "Cancel pairing") {
                    if let expectedKey, !actions.value("paired_setup")["servers"].array.compactMap(\.string).contains(expectedKey) {
                        selected = nil
                        readID = nil
                    }
                    dismissPairing()
                }
            } else {
                Button("Pair with Music Assistant") {
                    guard let keychain, !address.isEmpty else { return }
                    selected = nil
                    readID = nil
                    expectedKey = nil
                    session = PairingSession.start(runtime: store.runtime, keychain: keychain.path, server: address)
                    display = .waiting
                    attemptID = UUID()
                }
                .disabled(keychain == nil || address.isEmpty || actions.value("paired_setup")["reading"].bool)
                Button("Read paired servers") { readStoredServers() }
                    .disabled(keychain == nil || actions.value("paired_setup")["reading"].bool)
            }
            let keys = readID != nil && actions.value("paired_setup")["read_id"].string == readID && listedKeychain == keychain && listedRuntime == store.runtime
                ? actions.value("paired_setup")["servers"].array.compactMap(\.string) : []
            let choice = expectedKey.map { key in keys.contains(key) ? key : nil }
                ?? (keys.count == 1 ? keys.first : selected.flatMap { keys.contains($0) ? $0 : nil })
            if keys.count == 1, let choice {
                Text("One paired server found.")
                DisclosureGroup("Public server identity") {
                    Text(choice).font(.system(.body, design: .monospaced)).textSelection(.enabled)
                }
            } else if keys.count > 1 && expectedKey == nil {
                Picker("Paired server", selection: $selected) {
                    Text("Choose a stored identity").tag(Optional<String>.none)
                    ForEach(keys, id: \.self) { Text($0).tag(Optional($0)) }
                }
            }
            if actions.value("paired_setup")["can_stop"].bool {
                Button("Stop this idle Engine for setup") {
                    actions.send("stop_idle_for_setup")
                }
            } else if actions.flag("attached") {
                Text("An Engine is running. Starting with a different server requires a new Engine.")
            }
            Button("Start Engine with paired server") {
                guard let keychain, let choice else { return }
                actions.send("launch_paired", fields: ["runtime": .string(store.runtime), "keychain": .string(keychain.path),
                    "server": .string(address), "server_key": .string(choice)])
            }.disabled(choice == nil || address.isEmpty || actions.flag("attached") || actions.flag("busy"))
            if actions.value("paired_setup")["configured"].bool {
                Text("The Engine is configured. Choose an output and use Join configured Sendspin server to connect.")
            }
            Button("Join configured Sendspin server") { actions.send("join_sendspin") }
                .disabled(!actions.flag("join_sendspin_available"))
        }
        .task(id: attemptID) {
            guard let id = attemptID, let session else { return }
            while !Task.isCancelled && id == attemptID {
                let next = session.poll()
                if display != next { display = next }
                switch next {
                case .paired(let key):
                    expectedKey = key
                    readStoredServers()
                    selected = key
                    self.session = nil
                    return
                case .failed, .canceled:
                    self.session = nil
                    return
                default:
                    try? await Task.sleep(for: .milliseconds(100))
                }
            }
        }
        .onChange(of: address) { _, _ in dismissPairing(); selected = nil; readID = nil }
        .onChange(of: keychain) { _, _ in dismissPairing(); selected = nil; readID = nil }
        .onChange(of: store.runtime) { _, _ in dismissPairing(); selected = nil; readID = nil }
        .onChange(of: actions.snapshot?.state["owner_id"]) { _, _ in if session != nil { dismissPairing() } }
        .onChange(of: actions.flag("connected")) { _, _ in if session != nil { dismissPairing() } }
        .onDisappear { dismissPairing() }
    }
}
