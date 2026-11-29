// ABOUTME: Presents local music, transport controls and an output picker in one native window.
// ABOUTME: Sends listener actions against the owner snapshot that supplied the visible controls.
import SwiftUI

struct ListenerView: View {
    @ObservedObject var store: ControllerStore

    var body: some View {
        ListenerPanel(actions: NativeActions(store: store, snapshot: store.snapshot), retainedQueue: store.displayedQueue)
    }
}

struct ListenerPanel: View {
    let actions: NativeActions
    var retainedQueue: QueuePresentation?
    @State private var showOutput = false
    @State private var showSignal = false
    @State private var showProfiles = false

    private var store: ControllerStore { actions.store }
    private var snapshot: NativeSnapshot? { actions.snapshot }
    private var state: JSONValue { snapshot?.state ?? .null }
    private var queueReady: Bool { actions.flag("connected") && !actions.flag("queue_stale") }
    private var display: QueuePresentation? { snapshot?.queueForDisplay(previous: retainedQueue) }
    private var rows: [QueueRow] {
        guard let display else { return [] }
        return display.queue["entries"].array.compactMap { QueueRow($0, statuses: display.statusLabels, tags: display.trackLabels) }
    }
    private var selection: String? {
        if let track = store.trackSelection, track.owner == state["owner_id"] { return track.entryID }
        return display?.queue["selected"].string ?? state["active_entry_id"].string
    }
    private var activeID: String? { state["active_entry_id"].string }
    private var pausedByButton: Bool {
        snapshot?.pausesPlayback(selectedEntry: store.trackSelection?.entryToPlay ?? .null,
                                 selectionOwner: store.trackSelection?.owner ?? .null) ?? false
    }
    private var needsOutput: Bool { actions.flag("connected") && !state["output_consented"].bool }
    private var canPlay: Bool {
        if pausedByButton { return actions.flag("control_edit_available") }
        return actions.flag("play_local_available") || (needsOutput && !rows.isEmpty)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if snapshot?.hasServerQueue == true { Spacer(minLength: 0) }
            VStack(alignment: .leading, spacing: 14) {
                if let snapshot, snapshot.hasServerQueue {
                    ListenerServerNowPlaying(snapshot: snapshot)
                    if !snapshot.flag("connected"), !snapshot.flag("busy") {
                        Button("Reconnect") { store.reconnect() }
                    }
                } else {
                    nowPlaying
                    ListenerTimeline(store: store)
                }
                transport
            }.padding(20)

            if snapshot?.hasServerQueue == true {
                Spacer(minLength: 0)
            } else {
                Divider()
                playlist
            }
            Divider()
            HStack(spacing: 12) {
                Button { showOutput.toggle() } label: { Label("Output", systemImage: "hifispeaker") }
                    .accessibilityIdentifier("listener-output")
                    .popover(isPresented: $showOutput) { ListenerOutputPicker(actions: actions) }
                if actions.flag("connected") {
                    Text(snapshot?.listenerOutputName ?? "No output selected")
                        .font(.callout).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                }
                Spacer()
                Button("Profiles", systemImage: "slider.horizontal.3") { showProfiles = true }
                    .disabled(!actions.flag("control_edit_available"))
                    .help("Listening profiles and correction filters")
                    .sheet(isPresented: $showProfiles) { ListenerProfiles(store: store) }
                Button { showSignal.toggle() } label: { Label("Signal", systemImage: "waveform.path") }
                    .popover(isPresented: $showSignal) { ListenerSignal(actions: actions) }
            }.padding(.horizontal, 16).padding(.vertical, 10)
            if actions.flag("connected"), let guidance = actions.value("output_recovery").string {
                Divider()
                Label(guidance, systemImage: "speaker.badge.exclamationmark")
                    .font(.callout).textSelection(.enabled).padding(.horizontal, 16).padding(.vertical, 8)
            }
            if actions.flag("connected"), let pause = snapshot?.unconfirmedPause {
                Divider()
                HStack(alignment: .firstTextBaseline) {
                    Text("Earph couldn’t confirm Pause.").font(.callout)
                    Spacer()
                    Button("Check Pause") {
                        actions.send("reconcile", fields: ["request_id": pause["request_id"]])
                    }.disabled(pause["in_flight"].bool)
                }.padding(.horizontal, 16).padding(.vertical, 8)
            }
            if let error = store.error ?? actions.value("action_error").string ?? actions.value("observation_error").string {
                Divider()
                HStack(alignment: .firstTextBaseline) {
                    Text(error).font(.callout).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    Button("Dismiss") { store.dismissError() }
                }.padding(.horizontal, 16).padding(.vertical, 8)
            }
        }
        .frame(minWidth: 420, minHeight: 380)
        .dropDestination(for: URL.self, isEnabled: snapshot?.hasServerQueue != true && actions.flag("queue_edit_available")) { urls, _ in
            store.appendFiles(urls)
        }
    }

    private var nowPlaying: some View {
        let remoteTitle: String? = switch state["source"].string {
        case "http_flac": "Network stream"
        default: nil
        }
        let id = activeID ?? selection
        let track = remoteTitle == nil ? (id == nil ? rows.first : rows.first { $0.id == id }) : nil
        let fallback = actions.flag("connected") && actions.flag("queue_stale") ? "Refreshing track…" : "Nothing playing"
        let thumbnail = display?.cover ?? .null
        let showArtwork = state["source"].string == "local_file" && activeID != nil
            && thumbnail["entry_id"].string == activeID
        return HStack(spacing: 16) {
            ListenerArtwork(thumbnail: showArtwork ? thumbnail : .null).equatable()
            VStack(alignment: .leading, spacing: 5) {
                Text(actions.flag("connected") ? (actions.value("playback_action_status").string ?? "Now Playing") : (snapshot == nil || actions.flag("busy") ? "Connecting…" : "Not connected"))
                    .font(.caption.weight(.medium)).foregroundStyle(.secondary)
                Text(remoteTitle ?? track?.name ?? fallback)
                    .font(.title2.weight(.semibold)).lineLimit(2)
                if let artist = track?.artist, !artist.isEmpty {
                    Text(artist).font(.body).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            Spacer(minLength: 0)
            if snapshot != nil, !actions.flag("connected"), !actions.flag("busy") {
                Button("Reconnect") { store.reconnect() }
            }
        }
    }

    private var transport: some View {
        HStack(spacing: 8) {
            if let snapshot, snapshot.hasServerQueue {
                let pause = state["transport"].string == "playing"
                if snapshot.serverQueueCommand(pause ? .pause : .play) != nil {
                    ServerPlaybackButton(snapshot: snapshot, pause: pause, submit: actions.sendServerCommand)
                }
                if let next = snapshot.serverQueueCommand(.next) {
                    Button("Next", systemImage: "forward.end.fill") { actions.sendServerCommand(next) }
                }
            } else {
                Button("Previous track", systemImage: "backward.end.fill") { skip(-1) }
                    .labelStyle(.iconOnly).help("Previous track").disabled(neighbor(-1) == nil)
                Button { playOrPause() } label: {
                    Label(pausedByButton ? "Pause" : "Play", systemImage: pausedByButton ? "pause.fill" : "play.fill")
                        .frame(minWidth: 52)
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.space, modifiers: []).disabled(!canPlay)
                .accessibilityIdentifier("listener-play")
                Button("Next track", systemImage: "forward.end.fill") { skip(1) }
                    .labelStyle(.iconOnly).help("Next track").disabled(neighbor(1) == nil)
                    .accessibilityIdentifier("listener-next")
            }
            if actions.flag("attached"), state["session_id"] != .null || state["source"] != .null || actions.value("output_recovery") != .null {
                Button(snapshot?.hasServerQueue == true ? "Leave" : "Stop") {
                    guard actions.flag("connected"), state["owner_id"] != .null, let latest = store.snapshot,
                          latest.flag("connected"), latest.state["owner_id"] == state["owner_id"],
                          latest.state["session_id"] == state["session_id"], latest.state["source"] == state["source"] else {
                        store.error = "The playing session changed. Check the current track and try again."
                        return
                    }
                    actions.send("stop")
                }
                .disabled(!actions.flag("connected"))
                .help(snapshot?.hasServerQueue == true ? "Leave the server session" : "Stop playback")
                .accessibilityIdentifier("listener-stop")
            }
            Spacer()
            if snapshot?.hasServerQueue == true { EarphMuteButton(actions: actions) }
            PlaybackVolumeControl(store: store)
        }
    }

    private var playlist: some View {
        VStack(spacing: 0) {
            HStack {
                Text("Playlist").font(.headline)
                Spacer()
                Button("Remove track") { if let selection { remove(selection) } }
                    .disabled(!actions.flag("queue_edit_available") || !rows.contains { $0.id == selection })
                    .help("Remove the selected track from this playlist")
                Button("Add files…", systemImage: "plus") { store.chooseFiles() }
                    .disabled(!actions.flag("queue_edit_available"))
                Button("Add folder…", systemImage: "folder.badge.plus") { store.chooseFolder() }
                    .disabled(!actions.flag("queue_edit_available"))
            }
                .padding(.horizontal, 16).padding(.vertical, 10)
            if rows.isEmpty {
                VStack(spacing: 7) {
                    Image(systemName: "music.note.list").font(.title2)
                    Text(actions.flag("queue_stale") && display == nil ? "Refreshing playlist…" : "Drop music files or a folder here")
                        .font(.callout)
                }.foregroundStyle(.secondary).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                List(rows, selection: Binding(get: { selection }, set: { select($0) })) { row in
                    HStack(spacing: 10) {
                        if activeID == row.id && state["source"].string == "local_file" {
                            Image(systemName: "waveform").foregroundStyle(.tint).accessibilityLabel("Current track")
                        }
                        VStack(alignment: .leading, spacing: 2) {
                            Text(row.name).lineLimit(1)
                            if row.failed {
                                Label(row.status, systemImage: "exclamationmark.circle")
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                        }
                        Spacer()
                        if !row.artist.isEmpty { Text(row.artist).foregroundStyle(.secondary).lineLimit(1) }
                        if let duration = row.duration {
                            Text(duration).monospacedDigit().foregroundStyle(.secondary)
                                .accessibilityLabel("Duration \(duration)")
                        }
                    }.tag(row.id)
                }
                .listStyle(.inset)
                .contextMenu(forSelectionType: String.self) { ids in
                    if let id = ids.first {
                        Button("Play") { playTrack(id) }.disabled(!canStartTrack)
                        Button("Remove from Playlist") { remove(id) }.disabled(!actions.flag("queue_edit_available"))
                    }
                } primaryAction: { ids in
                    if let id = ids.first { playTrack(id) }
                }
                .onDeleteCommand(perform: actions.flag("queue_edit_available") && selection != nil ? {
                    if let id = selection { remove(id) }
                } : nil)
                .accessibilityLabel("Playlist")
            }
        }.frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var canStartTrack: Bool { queueReady && (actions.flag("play_local_available") || needsOutput) }
    private func remove(_ id: String) {
        guard actions.flag("queue_edit_available"), rows.contains(where: { $0.id == id }) else { return }
        actions.command("queue_edit", method: "queue.remove", fields: ["id": .string(id)])
    }
    private func select(_ id: String?) {
        guard queueReady else { return }
        store.selectTrack(id, owner: state["owner_id"])
    }
    private func playOrPause() {
        if pausedByButton { actions.command("control_edit", method: "sessions.pause") }
        else if needsOutput { showOutput = true }
        else { store.play(captured: snapshot) }
    }
    private func playTrack(_ id: String) {
        guard canStartTrack, rows.contains(where: { $0.id == id }) else { return }
        select(id)
        if needsOutput { showOutput = true } else { store.play(captured: snapshot) }
    }
    func neighbor(_ offset: Int) -> QueueRow? {
        let queue = rows
        let activeLocal = state["source"].string == "local_file" ? activeID : nil
        let current = activeLocal ?? selection ?? queue.first?.id
        guard canStartTrack, let index = queue.firstIndex(where: { $0.id == current }),
              queue.indices.contains(index + offset) else { return nil }
        return queue[index + offset]
    }
    private func skip(_ offset: Int) { if let target = neighbor(offset) { playTrack(target.id) } }
}

private struct ListenerServerNowPlaying: View {
    let snapshot: NativeSnapshot

    var body: some View {
        let state = snapshot.state
        let connected = snapshot.flag("connected")
        let phase = state["sendspin_playback"]["phase"].string
        let live = connected && state["session_id"].string != nil && ["awaiting_stream", "streaming"].contains(phase)
        let track = live ? state["sendspin_now_playing"] : .null
        let cover = live && state["sendspin_cover_id"] != .null ? snapshot.root["sendspin_cover"] : .null
        let fallback = switch (connected, phase) {
        case (false, _): "Player disconnected"
        case (_, "awaiting_stream"): "Waiting for music"
        case (_, "streaming"): "Server playback"
        case (_, "reconnecting"): "Reconnecting to server…"
        case (_, "closed"): "Server session ended"
        default: "Connecting to server…"
        }
        VStack(spacing: 8) {
            ListenerArtwork(thumbnail: cover, size: 126).equatable()
            Text(track["title"].string ?? fallback)
                .font(.title2.weight(.semibold)).lineLimit(2)
            if let artist = track["artist"].string { Text(artist).lineLimit(1) }
            if let album = track["album"].string { Text(album).font(.callout).foregroundStyle(.secondary).lineLimit(1) }
            if live, state["muted"].bool {
                Label("Muted in Earph", systemImage: "speaker.slash.fill").font(.caption).foregroundStyle(.secondary)
            }
            if let position = track["position_ms"].uint {
                let duration = track["duration_ms"].uint
                HStack {
                    Text(playbackClock(position / 1000)).accessibilityLabel("Elapsed \(playbackClock(position / 1000))")
                    if let duration, duration > 0 {
                        ProgressView(value: Double(min(position, duration)), total: Double(duration))
                            .progressViewStyle(.linear).accessibilityLabel("Track progress")
                        Text(playbackClock(duration / 1000)).accessibilityLabel("Duration \(playbackClock(duration / 1000))")
                    }
                }.font(.caption.monospacedDigit()).foregroundStyle(.secondary).padding(.top, 6)
            }
        }.frame(maxWidth: .infinity).multilineTextAlignment(.center)
    }
}

private struct ListenerArtwork: View, Equatable {
    let thumbnail: JSONValue
    var size: CGFloat = 82

    var body: some View {
        Group {
            if let image = localCoverImage(thumbnail) {
                Image(image, scale: 1, label: Text("Album artwork")).resizable().scaledToFit()
            } else {
                ZStack {
                    Rectangle().fill(.quaternary)
                    Image(systemName: "music.note").font(.system(size: 30, weight: .light)).foregroundStyle(.secondary)
                }.accessibilityHidden(true)
            }
        }.frame(width: size, height: size).clipShape(RoundedRectangle(cornerRadius: 8))
    }
}

private struct ListenerProfiles: View {
    @ObservedObject var store: ControllerStore
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let actions = NativeActions(store: store, snapshot: store.snapshot)
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text("Listening Profiles").font(.headline)
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }.padding()
            Divider()
            ProfilesView(store: store, actions: actions)
        }
        .frame(minWidth: 640, idealWidth: 720, minHeight: 460, idealHeight: 560)
        .onAppear {
            if actions.flag("control_edit_available") { actions.listProfiles(offset: 0) }
        }
    }
}

private struct ListenerOutputPicker: View {
    let actions: NativeActions
    @State private var scannedOwner: String?
    private var snapshot: NativeSnapshot? { actions.snapshot }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Audio Output").font(.headline)
                Spacer()
                Button("Refresh", systemImage: "arrow.clockwise") { actions.discoverListenerOutputs() }
                    .disabled(snapshot?.canDiscoverListenerOutputs != true)
            }
            if let notice = actions.store.error ?? actions.value("action_error").string ?? snapshot?.listenerOutputNotice {
                Text(notice).font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(snapshot?.listenerOutputs ?? [], id: \.identity) { device in
                        let output = snapshot?.state["output"]
                        let current = output?["backend"].string == "core_audio" && output?["route"].string == "system"
                            && output?["volume_mode"].string == "software" && device.matches(endpoint: output?["endpoint"].string)
                            && snapshot?.state["output_consented"].bool == true
                        Button { actions.chooseListenerOutput(device) } label: {
                            HStack {
                                Text(device.name).lineLimit(2)
                                Spacer()
                                if current { Image(systemName: "checkmark").accessibilityLabel("Selected") }
                            }.padding(.vertical, 4).frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .disabled(current || !actions.flag("control_edit_available"))
                        .accessibilityIdentifier("listener-device-" + device.id)
                    }
                }
            }.frame(maxHeight: 180)
        }.padding(16).frame(width: 310)
        .task(id: snapshot?.canDiscoverListenerOutputs == true ? snapshot?.state["owner_id"].string : nil) {
            guard snapshot?.canDiscoverListenerOutputs == true, let owner = snapshot?.state["owner_id"].string,
                  owner != scannedOwner, actions.discoverListenerOutputs() else { return }
            scannedOwner = owner
        }
        .onDisappear { scannedOwner = nil }
    }
}
