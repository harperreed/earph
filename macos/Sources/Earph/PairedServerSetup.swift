// ABOUTME: Connects to a saved Music Assistant server or pairs with a new one.
// ABOUTME: Confirms each public identity against the current keychain before using its address.
import AppKit
import SwiftUI

@MainActor
final class ListenerJoinPresentation: ObservableObject {
    enum Step: Equatable {
        case ready, working(String), setup, access(String), output, confirmLocal, submitted, failed(String)
    }
    @Published var step: Step = .ready
    @Published var authorizeRequest: UUID?
    var status: String? {
        switch step {
        case .ready: nil
        case .working(let message), .failed(let message), .access(let message): message
        case .setup: "Set up Music Assistant"
        case .output: "Choose an output"
        case .confirmLocal: "Local playback is active"
        case .submitted: "Joining Music Assistant…"
        }
    }
}

struct PairedServerSetup: View {
    @ObservedObject var store: ControllerStore
    let actions: NativeActions
    var settings = MusicAssistantSettings()
    var outputSelection: AnyView?
    var listenerJoin = false
    var presentation: ListenerJoinPresentation?
    @State private var confirmLocalAlert = false
    @State private var promptRequest: UUID?
    @State private var joinPrompt: ListenerJoinPrompt = .setup
    @State private var joinError: String?
    @State private var localConfirmed = false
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
            .onSubmit {
                if listenerJoin, choice == nil, endpoint != nil, keys.isEmpty || addingServer {
                    startListenerPairing()
                } else { saveAddress() }
            }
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
            Button("Cancel pairing") { cancelJoin(); dismissPairing() }
        } else if choice == nil && (keys.isEmpty || addingServer) {
            Button(listenerJoin ? "Pair and Join" : "Pair with Music Assistant") {
                if listenerJoin { startListenerPairing() } else { pair() }
            }
                .disabled(endpoint == nil || expectedKey != nil)
        }
        if addingServer {
            Button("Back to paired servers") { dismissPairing(); addingServer = false; address = "" }
        }

        if !listenerJoin && !setup["configured"].bool && choice != nil {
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

    @ViewBuilder private var playback: some View {
        if listenerJoin && !((actions.snapshot?.hasServerQueue ?? false) && store.listenerJoinRequest == nil) {
            listenerPlaybackSection
        } else {
            playbackSection
        }
    }

    var body: some View {
        if let presentation {
            lifecycle(listenerHost(presentation))
        } else {
            playback
            lifecycle(serverSection)
        }
    }

    private var serverSection: some View {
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
    }

    private var listenerStep: ListenerJoinPresentation.Step {
        guard store.listenerJoinRequest != nil else {
            return joinError.map(ListenerJoinPresentation.Step.failed) ?? .ready
        }
        guard promptRequest == store.listenerJoinRequest else { return .working("Checking your paired server…") }
        switch joinPrompt {
        case .working(let message): return .working(message)
        case .submitted: return .submitted
        case .output: return .output
        case .confirmLocal: return .confirmLocal
        case .setup:
            if readStatus == "failed" {
                return setup["can_authorize"].bool ? .access("Allow Earph to read your saved pairing.") : .setup
            }
            if readStatus == "ready", target(in: actions.snapshot) == nil {
                // A new catalog choice restores its saved address on the next view update.
                if address.isEmpty, let choice, let saved = savedAddress(choice), ServerAddress(saved) != nil {
                    return .working("Checking your paired server…")
                }
                return .setup
            }
            return .working("Checking your paired server…")
        }
    }

    private func listenerHost(_ presentation: ListenerJoinPresentation) -> some View {
        Color.clear.frame(width: 0, height: 0)
            .onChange(of: listenerStep, initial: true) { _, step in
                presentation.step = step
                if step == .setup { store.musicAssistantPresented = true }
                if store.listenerJoinRequest != nil && step != .setup {
                    // A verified target can continue in the source row after pairing.
                    if case .working = step, readStatus == "ready", target(in: actions.snapshot) != nil {
                        store.musicAssistantPresented = false
                    }
                    if step == .confirmLocal || step == .output {
                        store.musicAssistantPresented = false
                    }
                }
                confirmLocalAlert = step == .confirmLocal
            }
            .onChange(of: presentation.authorizeRequest) { _, request in
                if let request, request == store.listenerJoinRequest, case .access = listenerStep {
                    readStoredServers(authorizing: true)
                }
                if request != nil { presentation.authorizeRequest = nil }
            }
            .alert("Switch to Music Assistant?", isPresented: $confirmLocalAlert, presenting: store.listenerJoinRequest) { request in
                Button("Switch and Join") {
                    if request == store.listenerJoinRequest, joinPrompt == .confirmLocal { localConfirmed = true }
                }.keyboardShortcut(.defaultAction)
                Button("Keep Playing Locally", role: .cancel) {
                    if request == store.listenerJoinRequest { cancelJoin() }
                }
            } message: { _ in Text("Earph will stop the current track and keep your local playlist.") }
            .sheet(isPresented: $store.musicAssistantPresented) {
                VStack(spacing: 0) {
                    HStack {
                        Label("Music Assistant", systemImage: "dot.radiowaves.left.and.right").font(.headline)
                        Spacer()
                        Button("Close") {
                            cancelJoin()
                            dismissPairing()
                            store.musicAssistantPresented = false
                        }.keyboardShortcut(.cancelAction)
                    }.padding(.horizontal, 18).padding(.vertical, 12)
                    Divider()
                    Form {
                        if store.listenerJoinRequest == nil { playback }
                        serverSection
                        if let error = store.error ?? actions.value("action_error").string,
                           error != setup["read_error"].string {
                            Label(error, systemImage: "exclamationmark.triangle").textSelection(.enabled)
                        }
                    }.formStyle(.grouped)
                }.frame(minWidth: 380, idealWidth: 420, minHeight: 330, idealHeight: 400)
                    .interactiveDismissDisabled(store.listenerJoinRequest != nil || session != nil)
            }
    }

    private var readRuntime: String? {
        presentation == nil || store.listenerJoinRequest != nil || store.musicAssistantPresented ? store.runtime : nil
    }

    private func lifecycle(_ content: some View) -> some View {
        content
        .task(id: readRuntime) {
            guard readRuntime != nil else { requestedRead = nil; return }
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
        .task(id: listenerJoin ? store.listenerJoinRequest : nil) {
            guard listenerJoin, let request = store.listenerJoinRequest else { return }
            await join(request)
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
                case .failed(let message):
                    if store.listenerJoinRequest != nil { joinError = message }
                    cancelJoin()
                    self.session = nil
                    return
                case .canceled:
                    cancelJoin()
                    self.session = nil
                    return
                default:
                    try? await Task.sleep(for: .milliseconds(100))
                }
            }
        }
        .onChange(of: store.listenerJoinRequest) { previous, current in
            if presentation != nil, previous != nil, current == nil { dismissPairing() }
        }
        .onChange(of: store.runtime) { _, _ in dismissPairing(); requestedRead = nil }
        .onChange(of: actions.snapshot?.state["owner_id"]) { _, _ in if session != nil { cancelJoin(); dismissPairing() } }
        .onChange(of: actions.flag("connected")) { _, _ in if session != nil { cancelJoin(); dismissPairing() } }
        .onDisappear { cancelJoin(); dismissPairing() }
    }

    private func startListenerPairing() {
        guard session == nil, endpoint != nil else { return }
        store.requestListenerJoin()
        pair()
    }

    private func cancelJoin() {
        guard listenerJoin, let request = store.listenerJoinRequest else { return }
        store.finishListenerJoin(request)
    }

    private func target(in snapshot: NativeSnapshot?) -> ListenerJoinTarget? {
        guard let snapshot, let read = requestedRead,
              let identity = choice(from: pairedKeys(in: snapshot.root["paired_setup"])),
              let endpoint, let saved = savedAddress(identity), ServerAddress(saved)?.endpoint == endpoint.endpoint else { return nil }
        return ListenerJoinTarget(runtime: read.runtime, keychain: read.keychain, catalog: read.id,
                                  server: endpoint.endpoint, identity: identity)
    }

    @MainActor private func join(_ request: UUID) async {
        joinPrompt = .setup
        promptRequest = request
        joinError = nil
        localConfirmed = false
        let runtime = store.runtime
        let initialOwner = store.snapshot?.state["owner_id"].string
        let initialKeychain = keychain.isEmpty ? settings.keychain(for: runtime) : keychain
        defer { store.finishListenerJoin(request) }
        do {
            var checkingSince: ContinuousClock.Instant?
            var startingSince: ContinuousClock.Instant?
            // Pairing and Keychain authorization pause here until the listener finishes or cancels.
            while !Task.isCancelled, store.listenerJoinRequest == request {
                guard store.runtime == runtime, keychain.isEmpty || keychain == initialKeychain,
                      initialOwner == nil || store.snapshot?.state["owner_id"].string == initialOwner else {
                    throw ListenerJoinError("The player or Keychain changed. Choose Join again.")
                }
                let current = store.snapshot
                let catalog = current?.root["paired_setup"] ?? .null
                // The credential helper bounds its own macOS permission dialog.
                let reading = catalog["reading"].bool && requestedRead?.id == catalog["read_id"].string
                if readStatus(in: catalog) == nil && !reading {
                    if checkingSince == nil { checkingSince = .now }
                    if let checkingSince, ContinuousClock.now - checkingSince > .seconds(16) {
                        throw ListenerJoinError("The Keychain check hasn’t finished. Refresh the paired servers and try again.")
                    }
                } else { checkingSince = nil }
                if let current, let target = target(in: current) {
                    if !current.flag("connected"), current.flag("busy") || current.flag("attached") ||
                        ["starting", "owned_running", "attached_existing"].contains(current.root["host"]["kind"].string ?? "") {
                        if startingSince == nil { startingSince = .now }
                        if let startingSince, ContinuousClock.now - startingSince > .seconds(16) {
                            throw ListenerJoinError("Earph couldn’t connect to the starting player. Check its status and try again.")
                        }
                        joinPrompt = .working("Waiting for the player to start…")
                        try await Task.sleep(for: .milliseconds(100))
                        continue
                    }
                    let connection = ListenerJoin(store: store, request: request, target: target,
                                                  currentTarget: { self.target(in: store.snapshot) },
                                                  present: { joinPrompt = $0 }, localConfirmed: { localConfirmed })
                    try await connection.run(from: current)
                    if presentation != nil, store.listenerJoinRequest == request, !Task.isCancelled { store.musicAssistantPresented = false }
                    return
                }
                if let expectedKey, readStatus(in: catalog) == "ready", !pairedKeys(in: catalog).contains(expectedKey) {
                    throw ListenerJoinError("The Keychain didn’t confirm this server. Refresh the paired servers and try again.")
                }
                try await Task.sleep(for: .milliseconds(100))
            }
        } catch is CancellationError {
            return
        } catch {
            if store.listenerJoinRequest == request { joinError = error.localizedDescription }
        }
    }

    @ViewBuilder private var listenerPlaybackSection: some View {
        Section("Playback") {
            if store.listenerJoinRequest != nil {
                switch joinPrompt {
                case .setup:
                    if readStatus == "ready" && choice == nil {
                        Text(keys.count > 1 && !addingServer ? "Choose a paired server to continue." : "Pair your server below to join.")
                    } else if readStatus == "ready" && target(in: actions.snapshot) == nil {
                        Text("Enter and save the IP for this paired server to continue.")
                    } else if readStatus == "failed" {
                        Text("Join will continue when Earph can read your paired server.")
                    } else { Text("Checking your paired server…") }
                case .working(let message): Text(message)
                case .confirmLocal:
                    Text("Switching will stop the current track. Your local playlist will stay here.")
                    Button("Switch to Music Assistant") { localConfirmed = true }
                        .buttonStyle(.borderedProminent).disabled(localConfirmed)
                case .output:
                    Text("Choose connected speakers or headphones to finish joining.")
                    outputSelection
                case .submitted: Text("Joining Music Assistant…")
                }
                if joinPrompt != .submitted {
                    Button("Cancel", role: .cancel) { cancelJoin(); dismissPairing() }
                }
            } else {
                if let message = joinError ?? (actions.snapshot?.serverPlaybackFailed == true ? actions.snapshot?.serverJoinStatus : nil) {
                    Label(message, systemImage: "info.circle").textSelection(.enabled)
                }
                Button("Join Music Assistant") {
                    if readStatus == "ready", choice == nil, endpoint != nil, keys.isEmpty || addingServer {
                        startListenerPairing()
                    } else {
                        store.requestListenerJoin()
                        saveAddress()
                    }
                }
                    .buttonStyle(.borderedProminent)
            }
        }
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
