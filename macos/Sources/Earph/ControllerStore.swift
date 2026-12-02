// ABOUTME: Serializes every Rust controller call and publishes coalesced immutable native presentations.
// ABOUTME: Bounds pending actions and releases the controller off the main thread after cleanup.
import AppKit
import Combine
import Foundation

@MainActor
final class ControllerStore: ObservableObject {
    private(set) var displayedQueue: QueuePresentation?
    @Published private(set) var snapshot: NativeSnapshot?
    @Published var error: String?
    private(set) var listenerJoinOutput: ListenerJoinOutputApproval?
    @Published var musicAssistantPresented = false
    @Published var listenerOutputPresented = false
    @Published private(set) var listenerJoinRequest: UUID? {
        didSet { if listenerJoinRequest == nil { listenerJoinOutput = nil } }
    }
    @Published var runtime: String {
        didSet { if oldValue != runtime { listenerJoinRequest = nil } }
    }
    private var joinSteps: [UUID: CheckedContinuation<Void, Error>] = [:]
    private var pendingListenerUnmute: (runtime: String, owner: JSONValue, session: JSONValue, revision: UInt64)?
    var listenerPrefersMute: Bool { MusicAssistantSettings().prefersMute(for: runtime) }

    func requestListenerJoin(output: ListenerJoinOutputApproval? = nil) {
        guard !closing, listenerJoinRequest == nil else { return }
        if let output, snapshot.map(output.matches) != true {
            error = "The selected output changed. Check Output and choose Join again."
            return
        }
        listenerJoinOutput = output
        listenerJoinRequest = UUID()
    }

    func finishListenerJoin(_ id: UUID) {
        if listenerJoinRequest == id { listenerJoinRequest = nil }
    }

    func setListenerMute(_ muted: Bool, captured: NativeSnapshot?) {
        guard let captured, captured.flag("attached"),
              captured.state["owner_id"] != .null,
              snapshot?.state["owner_id"] == captured.state["owner_id"] else { return }
        let admitted = muted ? send("mute", captured: captured)
            : send("control_edit", fields: ["command": .object(["method": .string("mute.set"), "muted": .bool(false)])],
                   captured: captured)
        guard admitted else { return }
        if muted {
            pendingListenerUnmute = nil
            MusicAssistantSettings().setPrefersMute(true, for: runtime)
        } else if let revision = captured.state["revision"].uint {
            pendingListenerUnmute = (runtime, captured.state["owner_id"], captured.state["session_id"], revision)
        }
    }

    func sendJoinStep(_ kind: String, fields: [String: JSONValue] = [:], captured: NativeSnapshot) async throws {
        try Task.checkCancellation()
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            let id = UUID()
            if send(kind, fields: fields, captured: captured, submissionID: id) {
                joinSteps[id] = continuation
            } else {
                continuation.resume(throwing: DraftError.invalid(error ?? "Earph is closing."))
            }
        }
    }
    @Published var executable: String
    @Published var graphText = ""
    @Published private(set) var profileDraftLoadCount: UInt64 = 0
    @Published private(set) var trackSelection: PlaybackSelection?
    private(set) var loadedProfileDraft: JSONValue = .null
    private var driver: ControllerDriver!
    private var closing = false
    private var shutdownRequested = false
    private var reconnectAfterDisconnect = false
    private var closeCallbacks: [() -> Void] = []
    private var pendingFiles: [URL] = []
    private var pendingFileOwner: JSONValue = .null
    private var activeAppend: (method: String, path: String)?
    private var activeFileRequestIDs: Set<String> = []
    private var filePendingObserved = false
    private var canonicalGraph: String?
    var drafts: [String: JSONValue] = [:]
    private struct CorrectionSubmission {
        let id: UUID
        let draft: JSONValue
        var accepted = false
    }
    @Published private var correctionSubmission: CorrectionSubmission?
    var correctionPreviewDraft: JSONValue? { correctionSubmission?.draft }
    func cancelCorrectionPreview() {
        correctionSubmission = nil
        send("invalidate_correction")
    }
    @discardableResult
    func submitCorrectionPreview(_ request: JSONValue, draft: JSONValue, captured: NativeSnapshot?) -> Bool {
        let id = UUID()
        guard send("preview_correction", fields: ["request": request], captured: captured, submissionID: id) else {
            correctionSubmission = nil
            return false
        }
        correctionSubmission = CorrectionSubmission(id: id, draft: draft)
        return true
    }
    func canUseCorrectionPreview(_ draft: JSONValue, displayed: NativeSnapshot?) -> Bool {
        guard let submission = correctionSubmission, submission.accepted, submission.draft == draft,
              !graphDirty, flag("control_edit_available"), flag("correction_preview_current"),
              displayed?.flag("control_edit_available") == true, displayed?.flag("correction_preview_current") == true,
              let shown = displayed?.root["local_review"]["correction_preview"], shown != .null else { return false }
        return shown == value("local_review")["correction_preview"]
    }
    var graphDirty: Bool { graphText != canonicalGraph }

    init() {
        if let selected = getenv("EARPH_RUNTIME") {
            runtime = String(validatingCString: selected) ?? ""
        } else {
            runtime = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".earph").path
        }
        executable = Bundle.main.executableURL?.deletingLastPathComponent().appendingPathComponent("earph-engine").path ?? ""
        driver = ControllerDriver { [weak self] snapshot, error, completed in self?.adopt(snapshot, error: error, completed: completed) }
    }
    func value(_ key: String) -> JSONValue { snapshot?.root[key] ?? .null }
    func flag(_ key: String) -> Bool { snapshot?.flag(key) ?? false }

    func connectAutomatically() {
        guard !closing, !flag("attached"), !flag("busy") else { return }
        if CommandLine.arguments.contains("--attach-only")
            || ["owned_running", "attached_existing"].contains(value("host")["kind"].string ?? "") {
            send("attach", fields: ["runtime": .string(runtime)])
        } else {
            send("launch", fields: ["runtime": .string(runtime), "executable": .string(executable)])
        }
    }
    func reconnect() {
        guard !closing, !flag("connected"), !flag("busy"), !reconnectAfterDisconnect else { return }
        if flag("attached") {
            reconnectAfterDisconnect = send("disconnect")
        } else {
            connectAutomatically()
        }
    }
    func selectTrack(_ id: String?, owner: JSONValue) {
        guard owner != .null else { return }
        if let id, snapshot?.state["owner_id"] == owner,
           snapshot?.state["active_entry_id"].string == id,
           snapshot?.state["transport"].string == "playing", snapshot?.state["muted"].bool == false {
            trackSelection = nil
        } else { trackSelection = PlaybackSelection(entryID: id, owner: owner) }
    }
    func play(captured: NativeSnapshot?) {
        let selected = trackSelection?.entryToPlay ?? .null
        if let selection = trackSelection, selection.phase != .selected {
            error = "Playback is already being prepared."
            return
        }
        if selected != .null, trackSelection?.owner != captured?.state["owner_id"] {
            error = "The audio player changed. Select the track again."
            return
        }
        let submissionID = UUID()
        if send("play_local", fields: ["takeover": .bool(false), "entry_id": selected], captured: captured, submissionID: submissionID),
           var selection = trackSelection {
            selection.phase = .queued(submissionID)
            trackSelection = selection
        }
    }

    @discardableResult
    func send(_ kind: String, fields: [String: JSONValue] = [:], captured: NativeSnapshot? = nil, submissionID: UUID? = nil) -> Bool {
        guard !closing else { return false }
        let action = (captured ?? snapshot)?.action(kind, fields: fields) ?? .object(fields.merging(["version": .uint(1), "kind": .string(kind)]) { _, value in value })
        if kind == "stop" { listenerJoinRequest = nil }
        let admitted = driver.send(action, safety: kind == "mute" || kind == "stop", submissionID: submissionID)
        if !admitted { error = "Too many pending actions. Wait for the current requests to finish." }
        return admitted
    }
    @discardableResult
    func command(_ kind: String, method: String, fields: [String: JSONValue] = [:]) -> Bool {
        var command = fields
        command["method"] = .string(method)
        return send(kind, fields: ["command": .object(command)])
    }
    func perform(_ operation: () throws -> Void) {
        do { try operation() } catch { self.error = error.localizedDescription }
    }
    func dismissError() {
        error = nil
        if value("error") != .null { send("refresh") }
    }
    func close(completion: @escaping () -> Void) {
        listenerJoinRequest = nil
        if flag("ready_to_close") { closing = true; completion(); return }
        closeCallbacks.append(completion)
        guard !closing else { return }
        closing = true
        pendingFiles.removeAll()
        // Quit stops playback: Rust shuts the attached Engine down before it reports ready_to_close.
        driver.close(.object(["version": .uint(1), "kind": .string("quit")]))
    }
    func shutdownAndQuit(captured: NativeSnapshot? = nil) {
        guard !closing else { return }
        pendingFiles.removeAll()
        if send("shutdown_and_quit", captured: captured) {
            listenerJoinRequest = nil
            shutdownRequested = true
        }
    }
    private func adopt(_ snapshot: NativeSnapshot?, error: String?, completed: [NativeCompletion]) {
        let completedKinds = completed.compactMap { completion -> String? in
            guard case .snapshot = completion.outcome else { return nil }
            return completion.kind
        }
        if let error {
            self.error = error; pendingFiles.removeAll(); finishFileAppend()
        }
        if let snapshot {
            if self.snapshot?.state["owner_id"] != snapshot.state["owner_id"] {
                trackSelection = nil
            }
            if let pending = pendingListenerUnmute {
                let state = snapshot.state
                if runtime != pending.runtime || state["owner_id"] != pending.owner || state["session_id"] != pending.session {
                    pendingListenerUnmute = nil
                } else if (state["revision"].uint ?? 0) > pending.revision && !state["muted"].bool && !state["listener_muted"].bool {
                    MusicAssistantSettings().setPrefersMute(false, for: runtime)
                    pendingListenerUnmute = nil
                }
            }
            displayedQueue = snapshot.queueForDisplay(previous: displayedQueue)
            self.snapshot = snapshot
            if let graph = snapshot.root["local_draft"]["graph_json"].string, graph != canonicalGraph {
                canonicalGraph = graph
                graphText = graph
            }
            if completedKinds.contains(where: { ["graph_accept_json", "graph_reset", "graph_restore", "graph_load_profile", "profile_draft_reset"].contains($0) }), snapshot.root["local_draft"]["graph_error"] == .null {
                graphText = canonicalGraph ?? ""
            }
        }
        for completion in completed {
            guard let id = completion.submissionID, let step = joinSteps.removeValue(forKey: id) else { continue }
            switch completion.outcome {
            case .failed(let message): step.resume(throwing: DraftError.invalid(message))
            case .snapshot(let result):
                if let message = result.root["action_error"].string {
                    step.resume(throwing: DraftError.invalid(message))
                } else { step.resume() }
            }
        }
        for completion in completed where completion.kind == "preview_correction" {
            guard let current = correctionSubmission, completion.submissionID == current.id else { continue }
            // A successful submission clears the previous capture before the new file worker can finish.
            if case .snapshot(let started) = completion.outcome, started.root["action_error"] == .null,
               started.flag("local_correction_pending"), started.root["local_review"]["correction_preview"] == .null {
                correctionSubmission?.accepted = true
            } else {
                correctionSubmission = nil
            }
        }
        for completion in completed where completion.kind == "play_local" {
            guard let submissionID = completion.submissionID else { continue }
            switch completion.outcome {
            case .snapshot(let snapshot): trackSelection = trackSelection?.observing(snapshot, completionID: submissionID)
            case .failed: trackSelection = trackSelection?.failed(completionID: submissionID)
            }
        }
        if let snapshot { trackSelection = trackSelection?.observing(snapshot) }
        for completion in completed {
            guard case .snapshot(let completedSnapshot) = completion.outcome,
                  completedSnapshot.root["error"] == .null else { continue }
            if completion.kind == "profile_draft_load" {
                loadedProfileDraft = completedSnapshot.root["local_draft"]
                profileDraftLoadCount &+= 1
            } else if completion.kind == "profile_draft_reset" {
                loadedProfileDraft = .null
            }
        }
        if reconnectAfterDisconnect {
            if completed.contains(where: { $0.kind == "disconnect" }), flag("attached") {
                reconnectAfterDisconnect = false
            } else if !flag("attached"), !flag("busy") {
                reconnectAfterDisconnect = false
                connectAutomatically()
            }
        }
        if closing && flag("ready_to_close") {
            let callbacks = closeCallbacks
            closeCallbacks.removeAll()
            callbacks.forEach { $0() }
            return
        }
        if shutdownRequested && flag("ready_to_close") {
            shutdownRequested = false
            NSApplication.shared.terminate(nil)
            return
        }
        if let activeAppend {
            if completedKinds.contains("queue_edit") || flag("queue_edit_pending") { filePendingObserved = true }
            if filePendingObserved {
                let receipt = value("receipts").array.last {
                    $0["method"].string == activeAppend.method && $0["command"]["path"].string == activeAppend.path
                        && $0["request_id"].string.map { !activeFileRequestIDs.contains($0) } == true
                }
                let status = receipt?["presentation"].string ?? ""
                if receipt?["owner_changed"].bool == true || ["rejected", "failed", "cancelled", "owner_error", "uncertain"].contains(status) {
                    failFileBatch(receipt)
                } else if flag("queue_edit_available") {
                    if status == "applied", receipt?["in_flight"].bool == false { finishFileAppend() }
                    else { failFileBatch(receipt) }
                }
            }
        }
        appendNextFile()
    }
    private func finishFileAppend() {
        activeAppend = nil
        filePendingObserved = false
        activeFileRequestIDs.removeAll()
    }
    private func failFileBatch(_ receipt: JSONValue?) {
        pendingFiles.removeAll()
        error = value("error").string ?? receipt?["outcome"]["error"]["message"].string
            ?? receipt?["failure"]["detail"].string ?? error
            ?? "The Engine did not confirm the selected file. Review Requests and Receipts before continuing."
        finishFileAppend()
    }
    private func appendNextFile() {
        guard !closing, activeAppend == nil, !pendingFiles.isEmpty, flag("queue_edit_available") else { return }
        guard snapshot?.state["owner_id"] == pendingFileOwner else {
            pendingFiles.removeAll()
            error = "The Engine changed while adding files. Choose the remaining files again."
            return
        }
        let url = pendingFiles.removeFirst()
        let isFolder = url.hasDirectoryPath || (try? url.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true
        let method = isFolder ? "queue.append_directory" : "queue.append"
        activeAppend = (method, url.path)
        activeFileRequestIDs = Set(value("receipts").array.compactMap { $0["request_id"].string })
        filePendingObserved = false
        if !command("queue_edit", method: method, fields: ["path": .string(url.path)]) {
            pendingFiles.insert(url, at: 0)
            finishFileAppend()
        }
    }
    func appendFiles(_ urls: [URL]) {
        guard flag("connected"), let owner = snapshot?.state["owner_id"], owner != .null else {
            error = "Connect to an Engine before adding files."
            return
        }
        guard pendingFiles.count + urls.count <= 1024 else {
            error = "Choose at most 1024 pending files at once."
            return
        }
        guard urls.allSatisfy({ $0.isFileURL && [nil, "", "localhost"].contains($0.host?.lowercased()) && $0.path.hasPrefix("/") }) else {
            error = "Choose local files or folders to add to Music."
            return
        }
        if pendingFiles.isEmpty && activeAppend == nil { pendingFileOwner = owner }
        guard pendingFileOwner == owner else {
            error = "The Engine changed during this file batch. Finish or reconnect before adding more files."
            return
        }
        pendingFiles.append(contentsOf: urls)
        appendNextFile()
    }
    func chooseFiles() {
        let owner = snapshot?.state["owner_id"]
        let panel = NSOpenPanel()
        panel.title = "Add Audio Files"
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = true
        panel.begin { [weak self] response in
            guard response == .OK, let self else { return }
            guard self.snapshot?.state["owner_id"] == owner else { self.error = "The Engine changed while choosing files. Choose the files again."; return }
            self.appendFiles(panel.urls)
        }
    }
    func chooseFolder() {
        let owner = snapshot?.state["owner_id"]
        choosePath(directory: true) { [weak self] path in
            guard let self else { return }
            guard self.snapshot?.state["owner_id"] == owner else { self.error = "The Engine changed while choosing a folder. Choose the folder again."; return }
            self.command("queue_edit", method: "queue.append_directory", fields: ["path": .string(path)])
        }
    }
    func chooseEngine() { choosePath(directory: false) { [weak self] path in self?.executable = path } }
    func choosePath(directory: Bool, completion: @escaping (String) -> Void) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = !directory
        panel.canChooseDirectories = directory
        panel.allowsMultipleSelection = false
        panel.begin { response in
            if response == .OK, let url = panel.url { completion(url.path) }
        }
    }
}

private struct NativeCompletion: Sendable {
    enum Outcome: Sendable { case snapshot(NativeSnapshot), failed(String) }
    let kind: String
    let submissionID: UUID?
    let outcome: Outcome
}

private final class ControllerDriver: @unchecked Sendable {
    private let queue = DispatchQueue(label: "org.earph.native-controller")
    private let lock = NSLock()
    private var controller: NativeController?
    private var coverDetail: NativeCoverDetail?
    private var ordinaryPending = 0
    private var safetyPending = 0
    private var closeRequested = false
    private var latest: NativeSnapshot?
    private var latestError: String?
    private var publicationPending = false
    private var completedActions: [NativeCompletion] = []
    private let deliver: @MainActor @Sendable (NativeSnapshot?, String?, [NativeCompletion]) -> Void

    init(deliver: @escaping @MainActor @Sendable (NativeSnapshot?, String?, [NativeCompletion]) -> Void) {
        self.deliver = deliver
        queue.async { [self] in controller = NativeController(); tick() }
    }
    func send(_ action: JSONValue, safety: Bool, submissionID: UUID?) -> Bool {
        lock.lock()
        let admitted = !closeRequested && (safety ? safetyPending < 2 : ordinaryPending < 16)
        if admitted {
            if safety { safetyPending += 1 } else { ordinaryPending += 1 }
        }
        lock.unlock()
        guard admitted else { return false }
        queue.async { [self] in
            call(action, submissionID: submissionID)
            lock.lock()
            if safety { safetyPending -= 1 } else { ordinaryPending -= 1 }
            lock.unlock()
        }
        return true
    }
    func close(_ action: JSONValue) {
        lock.lock()
        let alreadyClosing = closeRequested
        closeRequested = true
        lock.unlock()
        guard !alreadyClosing else { return }
        queue.async { [self] in call(action) }
    }
    private func call(_ action: JSONValue, submissionID: UUID? = nil) {
        guard let controller else {
            publish(nil, completed: NativeCompletion(kind: action["kind"].string ?? "", submissionID: submissionID,
                                                     outcome: .failed("The player closed.")))
            return
        }
        do {
            let snapshot = try makeSnapshot(controller.send(actionJson: action.encoded()), controller: controller)
            publish(snapshot, completed: NativeCompletion(kind: action["kind"].string ?? "", submissionID: submissionID, outcome: .snapshot(snapshot)))
        }
        catch {
            publish(nil, error: error.localizedDescription,
                    completed: NativeCompletion(kind: action["kind"].string ?? "", submissionID: submissionID, outcome: .failed(error.localizedDescription)))
        }
    }
    private func makeSnapshot(_ json: String, controller: NativeController) throws -> NativeSnapshot {
        var result = try NativeSnapshot(json: json)
        result.resolveCover(&coverDetail) { try? controller.coverDetail(id: $0) }
        return result
    }
    private func tick() {
        guard let controller else { return }
        do {
            let snapshot = try makeSnapshot(controller.tick(), controller: controller)
            if snapshot.flag("ready_to_close") {
                self.controller = nil
                lock.lock(); closeRequested = true; lock.unlock()
                publish(snapshot)
                return
            }
            publish(snapshot)
            let interval = Double(snapshot.root["tick_interval_ms"].uint ?? 250) / 1000
            queue.asyncAfter(deadline: .now() + interval) { [self] in tick() }
        } catch {
            publish(nil, error: error.localizedDescription)
            queue.asyncAfter(deadline: .now() + 0.25) { [self] in tick() }
        }
    }
    private func publish(_ snapshot: NativeSnapshot?, error: String? = nil, completed: NativeCompletion? = nil) {
        lock.lock()
        if let snapshot { latest = snapshot }
        if let error { latestError = error }
        if let completed { completedActions.append(completed) }
        let schedule = !publicationPending
        publicationPending = true
        lock.unlock()
        guard schedule else { return }
        DispatchQueue.main.async { [self] in
            lock.lock()
            let snapshot = latest
            let error = latestError
            let completed = completedActions
            completedActions.removeAll()
            latestError = nil
            publicationPending = false
            lock.unlock()
            deliver(snapshot, error, completed)
        }
    }
}
