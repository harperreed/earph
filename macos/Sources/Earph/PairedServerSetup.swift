// ABOUTME: Connects to a saved Music Assistant server or pairs with a new one.
// ABOUTME: Confirms each public identity against the current keychain before using its address.
import AppKit
import SwiftUI

struct PairedServerSetup: View {
    @ObservedObject var store: ControllerStore
    let actions: NativeActions
    var settings = MusicAssistantSettings()
    var outputSelection: AnyView?
    @State private var keychain = ""
    @State private var address = ""
    @State private var storedAddress: String?
    @State private var selected: String?
    @State private var addingServer = false
    @State private var requestedRead: (id: String, runtime: String, keychain: String)?
    @State private var session: PairingSession?
    @State private var attemptID: UUID?
    @State private var display: PairingDisplay?
    @State private var expectedKey: String?
    @State private var confirmRestart = false
    @State private var requestedSwitch: ServerSwitch?

    private struct ServerSwitch: Equatable {
        let owner: String
        let sessionID: JSONValue
        let revision: UInt64
        let runtime: String
        let keychain: String
        let server: String
        let identity: String
    }

    private var setup: JSONValue { actions.value("paired_setup") }
    private func readStatus(in catalog: JSONValue) -> String? {
        guard let requestedRead, requestedRead.id == catalog["read_id"].string,
              requestedRead.runtime == store.runtime, requestedRead.keychain == keychain else { return nil }
        return catalog["read_status"].string
    }
    private var readStatus: String? { readStatus(in: setup) }
    private func pairedKeys(in catalog: JSONValue) -> [String] {
        guard readStatus(in: catalog) == "ready" else { return [] }
        return catalog["servers"].array.compactMap(\.string)
    }
    private var keys: [String] { pairedKeys(in: setup) }
    private func choice(from keys: [String]) -> String? {
        guard !addingServer else { return nil }
        if let expectedKey { return keys.contains(expectedKey) ? expectedKey : nil }
        if keys.count == 1 { return keys.first }
        return selected.flatMap { keys.contains($0) ? $0 : nil }
    }
    private var choice: String? { choice(from: keys) }
    private var endpoint: ServerAddress? { ServerAddress(address) }

    private func serverSwitch(in snapshot: NativeSnapshot?) -> ServerSwitch? {
        guard let snapshot, snapshot.root["paired_setup"]["can_restart"].bool,
              session == nil, let choice = choice(from: pairedKeys(in: snapshot.root["paired_setup"])), let endpoint,
              let owner = snapshot.state["owner_id"].string,
              let revision = snapshot.state["revision"].uint else { return nil }
        return ServerSwitch(owner: owner, sessionID: snapshot.state["session_id"], revision: revision,
                            runtime: store.runtime, keychain: keychain, server: endpoint.endpoint, identity: choice)
    }

    private func dismissPairing() {
        session?.cancel()
        session = nil
        attemptID = nil
        display = nil
        expectedKey = nil
    }
    private func readStoredServers(authorizing: Bool = false) {
        guard !keychain.isEmpty else { return }
        let id = UUID().uuidString
        var fields: [String: JSONValue] = ["read_id": .string(id), "runtime": .string(store.runtime), "keychain": .string(keychain)]
        if authorizing {
            guard readStatus == "failed", setup["can_authorize"].bool, let previous = requestedRead?.id else { return }
            fields["previous_read_id"] = .string(previous)
        }
        if actions.send(authorizing ? "authorize_paired" : "read_paired", fields: fields) {
            requestedRead = (id, store.runtime, keychain)
        }
    }
    private func loadKeychain(_ path: String) {
        dismissPairing()
        keychain = path
        address = ""
        selected = nil
        addingServer = false
        readStoredServers()
    }
    private func savedAddress(_ key: String) -> String? {
        settings.address(runtime: store.runtime, keychain: keychain, identity: key)
    }
    private func saveAddress() {
        guard let choice, let endpoint else { return }
        settings.save(endpoint, runtime: store.runtime, keychain: keychain, identity: choice)
        storedAddress = endpoint.input
    }
    private func pair() {
        guard let endpoint else { return }
        dismissPairing()
        session = PairingSession.start(runtime: store.runtime, keychain: keychain, server: endpoint.endpoint)
        display = .waiting
        attemptID = UUID()
    }
    private func launch(_ kind: String, identity: String, endpoint: ServerAddress, captured: NativeSnapshot?) {
        settings.save(endpoint, runtime: store.runtime, keychain: keychain, identity: identity)
        storedAddress = endpoint.input
        store.send(kind, fields: ["runtime": .string(store.runtime), "keychain": .string(keychain),
                                  "server": .string(endpoint.endpoint), "server_key": .string(identity)],
                   captured: captured)
    }

    @ViewBuilder private var serverFields: some View {
        if !addingServer && keys.count > 1 {
            Picker("Paired server", selection: $selected) {
                Text("Choose a server").tag(Optional<String>.none)
                ForEach(keys, id: \.self) { Text(savedAddress($0) ?? $0).tag(Optional($0)) }
            }.disabled(session != nil)
        }
        if choice != nil { Label("Paired on this Mac", systemImage: "checkmark.circle").foregroundStyle(.secondary) }
        TextField("Server IP", text: $address, prompt: Text("IP or IP:port"))
            .disabled(session != nil)
            .onSubmit { saveAddress() }
        if !address.isEmpty && endpoint == nil {
            Text("Enter an IP such as 192.168.1.20, optionally followed by a port.")
        }
        if choice != nil, let endpoint, storedAddress != endpoint.input {
            Button("Save server address") { saveAddress() }
        }
        if let display {
            switch display {
            case .waiting: Text("Open the Sendspin player setup in Music Assistant to start pairing.")
            case .code(let formatted):
                Text("Enter this one-time code in Music Assistant.")
                Text(verbatim: formatted).font(.title.monospacedDigit()).privacySensitive()
            case .finishing: Text("Saving the pairing…")
            case .paired: Text("Music Assistant confirmed the pairing.")
            case .failed(let message): Text(message)
            case .canceled: EmptyView()
            }
        }
        if session != nil {
            Button("Cancel pairing") { dismissPairing() }
        } else if choice == nil && (keys.isEmpty || addingServer) {
            Button("Pair with Music Assistant") { pair() }
                .disabled(endpoint == nil || expectedKey != nil)
        }
        if addingServer {
            Button("Back to paired servers") { dismissPairing(); addingServer = false; address = "" }
        }

        if !setup["configured"].bool && choice != nil {
            if setup["can_restart"].bool {
                let target = serverSwitch(in: actions.snapshot)
                Button("Use paired server") {
                    requestedSwitch = target
                    confirmRestart = true
                }
                .disabled(target == nil)
            } else if actions.value("host")["kind"].string == "attached_existing" {
                Text("Another app started this Engine. Stop it from that app before switching servers.")
            } else if actions.flag("attached") {
                Text("Pause local playback to switch to Music Assistant.")
            } else {
                Button("Start Engine with paired server") {
                    if let choice, let endpoint { launch("launch_paired", identity: choice, endpoint: endpoint, captured: actions.snapshot) }
                }
                    .disabled(endpoint == nil || session != nil || actions.flag("busy"))
            }
        }
    }

    var body: some View {
        playbackSection
        Section("Server") {
            switch readStatus {
            case "ready":
                serverFields
            case "failed":
                VStack(alignment: .leading, spacing: 8) {
                    Label(setup["read_error"].string ?? "Earph couldn’t read the paired servers from this Keychain.",
                          systemImage: "key").textSelection(.enabled)
                    HStack {
                        if setup["can_authorize"].bool {
                            Button("Allow Keychain Access…") { readStoredServers(authorizing: true) }
                                .buttonStyle(.borderedProminent)
                        }
                        Button("Retry") { readStoredServers() }
                    }
                }
            default:
                if setup["reading"].bool || keychain.isEmpty {
                    Text("Checking Keychain for paired servers…")
                } else {
                    Text("Waiting for the paired server list.")
                    Button("Retry") { readStoredServers() }
                }
            }
            Menu("More options") {
                if choice != nil && session == nil {
                    Button("Pair again with this server") { pair() }.disabled(endpoint == nil)
                }
                if !keys.isEmpty && !addingServer && session == nil {
                    Button("Pair another server") { dismissPairing(); addingServer = true; address = "" }
                }
                if readStatus == "ready" {
                    Divider()
                    Button("Refresh paired servers") { dismissPairing(); readStoredServers() }.disabled(session != nil)
                }
                Button("Use another keychain…") {
                    let panel = NSOpenPanel()
                    panel.directoryURL = URL(fileURLWithPath: keychain).deletingLastPathComponent()
                    if panel.runModal() == .OK, let path = panel.url?.path {
                        settings.useKeychain(path, runtime: store.runtime)
                        loadKeychain(path)
                    }
                }.disabled(session != nil || setup["reading"].bool)
            }.menuStyle(.borderlessButton).fixedSize()
        }
        .confirmationDialog("Switch to Music Assistant?", isPresented: $confirmRestart, presenting: requestedSwitch) { target in
            Button("Switch to Music Assistant") {
                // Reading status rotates render tokens, even while the approved player and server stay the same.
                guard let latest = store.snapshot, let endpoint, serverSwitch(in: latest) == target else {
                    store.error = "The player or server selection changed. Check the current selection and try again."
                    return
                }
                launch("restart_paired", identity: target.identity, endpoint: endpoint, captured: latest)
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("Earph will stop local playback and restart its Engine to use this server.")
        }
        .task(id: store.runtime) {
            while store.value("paired_setup")["reading"].bool {
                do { try await Task.sleep(for: .milliseconds(100)) } catch { return }
            }
            if !Task.isCancelled { loadKeychain(settings.keychain(for: store.runtime)) }
        }
        .onChange(of: choice) { previous, key in
            storedAddress = key.flatMap(savedAddress)
            if let storedAddress { address = storedAddress }
            else if previous != nil { address = "" }
        }
        .task(id: attemptID) {
            guard let id = attemptID, let session else { return }
            while !Task.isCancelled && id == attemptID {
                let next = session.poll()
                if display != next { display = next }
                switch next {
                case .paired(let key):
                    if let endpoint { settings.save(endpoint, runtime: store.runtime, keychain: keychain, identity: key) }
                    addingServer = false
                    selected = key
                    expectedKey = key
                    readStoredServers()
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
        .onChange(of: store.runtime) { _, _ in dismissPairing(); requestedRead = nil }
        .onChange(of: actions.snapshot?.state["owner_id"]) { _, _ in if session != nil { dismissPairing() } }
        .onChange(of: actions.flag("connected")) { _, _ in if session != nil { dismissPairing() } }
        .onDisappear { dismissPairing() }
    }

    @ViewBuilder private var playbackSection: some View {
        if setup["configured"].bool {
            Section("Playback") {
                let state = actions.snapshot?.state ?? .null
                let failed = actions.snapshot?.serverPlaybackFailed == true
                if failed, let status = actions.snapshot?.serverJoinStatus {
                    Label(status, systemImage: "info.circle").textSelection(.enabled)
                }
                if actions.flag("connected"), state["source"] == .null, state["session_id"] == .null {
                    outputSelection
                }
                if !actions.flag("connected") {
                    Text("Waiting for the player to connect…")
                } else if state["source"].string == "sendspin" {
                    switch state["sendspin_playback"]["phase"].string {
                    case "streaming": Text("Receiving audio from Music Assistant")
                    case "awaiting_stream": Text("Select Earph in Music Assistant and play a track.")
                    case "reconnecting": Text("Reconnecting to Music Assistant…")
                    case "closed": Text("The connection to Music Assistant has closed.")
                    default: Text("Connecting to Music Assistant…")
                    }
                    EarphMuteButton(actions: actions)
                } else if state["source"] != .null || state["session_id"] != .null {
                    Text("Click Stop in the player to finish the current session before joining Music Assistant.")
                } else if state["output"] == .null {
                    if outputSelection == nil { Text("Open Output in the player and choose your speakers or headphones.") }
                } else if !state["output_consented"].bool {
                    let output = state["output"]
                    let name = actions.value("discovery")["observation"]["devices"].array
                        .first { $0["endpoint"] == output["endpoint"] }?["display_name"].string
                    Button("Use \(name ?? output["endpoint"].string ?? "selected output")") {
                        actions.command("control_edit", method: "output.consent", fields: [
                            "device_id": output["device_id"], "profile_id": output["profile_id"]
                        ])
                    }.disabled(!actions.flag("control_edit_available"))
                } else {
                    Button(failed ? "Retry Connection" : "Join Music Assistant") { actions.send("join_sendspin") }
                        .buttonStyle(.borderedProminent)
                        .disabled(!actions.flag("join_sendspin_available"))
                    if !failed, let status = actions.snapshot?.serverJoinStatus { Text(status) }
                }
            }
        }
    }
}
