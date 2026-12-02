// ABOUTME: Presents local music, transport controls and an output picker in one native window.
// ABOUTME: Sends listener actions against the owner snapshot that supplied the visible controls.
import CoreImage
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
    @StateObject private var joinPresentation = ListenerJoinPresentation()
    @State private var page: ListeningPage = .playlist
    @State private var inspectorVisible = true
    @State private var sidebarVisibility: NavigationSplitViewVisibility = .all
    @State private var filter = ""
    @State private var filterVisible = false
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorSchemeContrast) private var contrast
    private var outputPresentation: Binding<Bool> {
        Binding(get: { store.listenerOutputPresented }, set: { store.listenerOutputPresented = $0 })
    }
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
        GeometryReader { space in
            VStack(alignment: .leading, spacing: 0) {
                if space.size.width >= 740 {
                    NavigationSplitView(columnVisibility: $sidebarVisibility) {
                        sidebar
                            .navigationSplitViewColumnWidth(min: 198, ideal: space.size.width >= 1100 ? 232 : 198, max: 248)
                    } detail: {
                        VStack(spacing: 0) {
                            header(wide: space.size.width >= 1100)
                                .popover(isPresented: outputPresentation, attachmentAnchor: .point(.leading)) {
                                    ListenerOutputPicker(actions: actions)
                                }
                            Divider()
                            HStack(spacing: 0) {
                                listeningContent(compact: false, height: space.size.height)
                                if inspectorVisible {
                                    Divider()
                                    ListenerInspector(actions: actions) {
                                        if !rows.isEmpty && page == .playlist { nowPlaying(featured: true, artworkSize: space.size.width >= 1100 ? 232 : 174, inInspector: true) }
                                    }
                                    .frame(width: space.size.width >= 1100 ? 264 : 204)
                                }
                            }
                        }
                        // Let the controls share the title bar while the sidebar holds the window buttons.
                        .ignoresSafeArea(.container, edges: sidebarVisibility == .detailOnly ? [] : .top)
                    }.navigationSplitViewStyle(.balanced)
                } else {
                    VStack(spacing: 0) {
                        compactHeader.padding(.leading, space.safeAreaInsets.top > 0 ? 74 : 0)
                        if filterVisible && !joined { filterField.padding(.horizontal, 14).padding(.bottom, 6) }
                        Divider()
                        listeningContent(compact: true, height: space.size.height)
                        Divider()
                        musicAssistantRow.padding(.horizontal, 12).padding(.vertical, 6)
                    }.ignoresSafeArea(.container, edges: .top)
                }
                notices
            }
        }
        .frame(minWidth: 400, minHeight: 380)
        .sheet(isPresented: $showProfiles) { ListenerProfiles(store: store) }
        .background { ListenerMusicAssistant(store: store, presentation: joinPresentation) }
        .onChange(of: store.listenerJoinRequest) { _, request in
            if request != nil { sidebarVisibility = .all }
        }
        .onChange(of: snapshot?.hasServerQueue) { _, joined in
            if joined == true { filterVisible = false; filter = "" }
        }
        .dropDestination(for: URL.self, isEnabled: snapshot?.hasServerQueue != true && actions.flag("queue_edit_available")) { urls, _ in
            store.appendFiles(urls)
        }
    }

    private var notices: some View {
        VStack(alignment: .leading, spacing: 0) {
            if snapshot?.serverJoinPending == true {
                Divider()
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text("Joining Music Assistant…")
                }.font(.callout).padding(.horizontal, 16).padding(.vertical, 8)
            } else if let snapshot, snapshot.serverPlaybackFailed, let reason = snapshot.serverJoinStatus {
                Divider()
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Label("Server playback unavailable", systemImage: "exclamationmark.triangle")
                            .fontWeight(.semibold)
                        Spacer(minLength: 6)
                        Button("Review Connection") { store.musicAssistantPresented = true }
                            .help("Open Music Assistant connection settings")
                    }
                    Text(actions.value("output_recovery").string ?? reason)
                        .foregroundStyle(.secondary).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                }.font(.callout).padding(.horizontal, 16).padding(.vertical, 8)
            } else if actions.flag("connected"), let guidance = actions.value("output_recovery").string {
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
                    }.disabled(pause["in_flight"].bool).accessibilityIdentifier("listener-check-pause")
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
    }

    @ViewBuilder private func listeningContent(compact: Bool, height: CGFloat) -> some View {
        if let snapshot, snapshot.hasServerQueue {
            VStack(spacing: 14) {
                GeometryReader { area in
                    let featured = area.size.height >= 285
                    let coverSize = min(340, area.size.width - 12, area.size.height - 140)
                    ListenerServerNowPlaying(snapshot: snapshot, featured: featured, artworkSize: featured ? max(80, coverSize) : 62)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
                if !snapshot.flag("connected"), !snapshot.flag("busy") { Button("Reconnect") { store.reconnect() } }
                if compact { compactTransport }
            }
            .padding(compact ? 14 : 28)
            .frame(maxWidth: 600).frame(maxWidth: .infinity, maxHeight: .infinity)
            .background { ListenerArtworkBackdrop(cover: snapshot.listenerServerCover,
                reduceTransparency: reduceTransparency, contrast: contrast).equatable().allowsHitTesting(false).accessibilityHidden(true) }
        } else if !actions.flag("connected") && rows.isEmpty {
            ContentUnavailableView {
                Label(snapshot == nil || actions.flag("busy") ? "Connecting to Earph…" : "Player disconnected", systemImage: "hifispeaker")
            } actions: {
                if snapshot != nil && !actions.flag("busy") { Button("Reconnect") { store.reconnect() } }
            }.frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if queueReady && rows.isEmpty && state["source"] == .null && state["session_id"] == .null
                    && state["error"] == .null && actions.value("output_recovery") == .null {
            ContentUnavailableView {
                Label("Add music", systemImage: "music.note.list")
            } description: { Text("Drop audio files or a folder here.") } actions: {
                HStack { addFilesButton.buttonStyle(.borderedProminent); addFolderButton }
            }.frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if compact {
            VStack(spacing: 0) {
                VStack(spacing: 7) {
                    nowPlaying(featured: false, artworkSize: height < 460 ? 44 : 64)
                    ListenerTimeline(store: store)
                    compactTransport
                }.padding(.horizontal, 16).padding(.vertical, 8)
                Divider()
                playlistContent(compact: true, filter: filter)
            }
        } else if page == .nowPlaying {
            nowPlaying(featured: true, artworkSize: min(300, max(100, height - 275)))
                .padding(18).frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            playlistContent(compact: false, filter: filter)
        }
    }

    private func nowPlaying(featured: Bool, artworkSize: CGFloat, inInspector: Bool = false) -> some View {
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
        let title = remoteTitle ?? track?.name ?? fallback
        return ListenerRecordHeader(cover: showArtwork ? thumbnail : .null, featured: featured, size: artworkSize, inInspector: inInspector) {
            Text(title).font(featured && !inInspector ? .title3.weight(.semibold) : .headline)
                .lineLimit(2).help(title)
            if let artist = track?.artist, !artist.isEmpty {
                Text(artist).font(.callout).foregroundStyle(.secondary).lineLimit(1).help(artist)
            }
            if let album = track?.album, !album.isEmpty {
                Text(album).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            if !actions.flag("connected") {
                Text(snapshot == nil || actions.flag("busy") ? "Connecting…" : "Not connected")
                    .font(.callout).foregroundStyle(.secondary)
                if snapshot != nil, !actions.flag("busy") {
                    Button("Reconnect") { store.reconnect() }
                }
            } else if let status = actions.value("playback_action_status").string {
                Text(status).font(.callout).foregroundStyle(.secondary).lineLimit(2)
            }
        }
    }

    private var compactTransport: some View {
        HStack(spacing: 8) {
            playbackButtons
            Spacer(minLength: 4)
            volumeButtons
        }
    }

    private var volumeButtons: some View {
        HStack(spacing: 3) {
            EarphMuteButton(actions: actions).labelStyle(.iconOnly).buttonStyle(.borderless).accessibilityIdentifier("listener-mute")
            PlaybackVolumeControl(store: store, showsLevel: true, inlineLevel: true)
        }
    }

    private var playbackButtons: some View {
        let joined = snapshot?.hasServerQueue == true
        let paused = joined ? state["transport"].string == "playing" : pausedByButton
        return ControlGroup {
            Button("Previous track", systemImage: "backward.end.fill") {
                if joined, let command = snapshot?.serverQueueCommand(.previous) { actions.sendServerCommand(command) }
                else if !joined { skip(-1) }
            }.disabled(joined ? snapshot?.serverQueueCommand(.previous) == nil : neighbor(-1) == nil)
                .accessibilityIdentifier("listener-previous")
            Button(paused ? "Pause" : "Play", systemImage: paused ? "pause.fill" : "play.fill") {
                if joined, let command = snapshot?.serverQueueCommand(paused ? .pause : .play) { actions.sendServerCommand(command) }
                else if !joined { playOrPause() }
            }
            .disabled(joined ? snapshot?.serverQueueCommand(paused ? .pause : .play) == nil : !canPlay)
            .keyboardShortcut(.space, modifiers: []).accessibilityIdentifier("listener-play")
            Button("Next track", systemImage: "forward.end.fill") {
                if joined, let command = snapshot?.serverQueueCommand(.next) { actions.sendServerCommand(command) }
                else if !joined { skip(1) }
            }.disabled(joined ? snapshot?.serverQueueCommand(.next) == nil : neighbor(1) == nil)
                .accessibilityIdentifier("listener-next")
            if joined {
                Button("Stop on server", systemImage: "stop.fill") {
                    if let command = snapshot?.serverQueueCommand(.stop) { actions.sendServerCommand(command) }
                }.disabled(snapshot?.serverQueueCommand(.stop) == nil)
                    .accessibilityIdentifier("listener-server-stop")
            } else {
                Button("Stop", systemImage: "stop.fill") { stopSession() }
                    .disabled(!canStopSession).accessibilityIdentifier("listener-stop")
            }
        }.labelStyle(.iconOnly).controlSize(.regular).fixedSize()
    }

    private var canStopSession: Bool {
        actions.flag("connected") && (state["session_id"] != .null || state["source"] != .null || actions.value("output_recovery") != .null)
    }

    private func stopSession() {
        guard canStopSession, state["owner_id"] != .null, let latest = store.snapshot,
              latest.flag("connected"), latest.state["owner_id"] == state["owner_id"],
              latest.state["session_id"] == state["session_id"], latest.state["source"] == state["source"] else {
            store.error = "The playing session changed. Check the current track and try again."
            return
        }
        actions.send("stop")
    }

    private var addFilesButton: some View {
        Button("Add files…", systemImage: "plus") { store.chooseFiles() }
            .disabled(!actions.flag("queue_edit_available"))
    }

    private var addFolderButton: some View {
        Button("Add folder…", systemImage: "folder.badge.plus") { store.chooseFolder() }
            .disabled(!actions.flag("queue_edit_available"))
    }

    func playlistContent(compact: Bool, filter: String) -> some View {
        let all = rows
        let query = filter.trimmingCharacters(in: .whitespacesAndNewlines)
        let visible = all.filter { $0.matchesPlaylistFilter(query) }
        let summary = playlistSummary(all, visibleCount: query.isEmpty ? nil : visible.count)
        let offset = Int(clamping: display?.queue["offset"].uint ?? 0)
        let numbers = Dictionary(uniqueKeysWithValues: all.enumerated().map { ($0.element.id, offset + $0.offset + 1) })
        // Filtering is a display choice. A hidden selected track must never be removed by Delete.
        let visibleSelection = visible.first { $0.id == selection }?.id
        let binding = Binding<String?>(get: { visibleSelection }, set: { id in
            if let id { select(id) } else if visibleSelection != nil { select(nil) }
        })
        return VStack(alignment: .leading, spacing: 0) {
            if compact {
                HStack(alignment: .firstTextBaseline) {
                    Text("Playlist").font(.headline)
                    if let summary {
                        Text(summary).font(.caption.monospacedDigit()).foregroundStyle(.secondary).lineLimit(1)
                    }
                    Spacer()
                    playlistButtons(visibleSelection)
                }
                .padding(.horizontal, 12).padding(.vertical, 5)
                Divider()
            }
            Group {
                if all.isEmpty {
                    ContentUnavailableView {
                        Label(actions.flag("queue_stale") && display == nil ? "Refreshing playlist…" : "Add music",
                              systemImage: "music.note.list")
                    } description: {
                        Text("Drop audio files or a folder here.")
                    } actions: {
                        HStack { addFilesButton; addFolderButton }
                    }
                } else if visible.isEmpty {
                    ContentUnavailableView.search(text: query)
                } else if compact {
                    List(visible, selection: binding) { row in
                        HStack(spacing: 8) {
                            trackMarker(row, number: numbers[row.id])
                            VStack(alignment: .leading, spacing: 1) {
                                trackTitle(row)
                                Text(row.failed ? row.status : row.artist)
                                    .font(.caption).foregroundStyle(.secondary)
                                    .lineLimit(1, reservesSpace: true)
                            }
                            Spacer(minLength: 4)
                            trackTime(row)
                        }
                        .frame(minHeight: 32).tag(row.id)
                    }.listStyle(.inset)
                } else {
                    GeometryReader { space in
                        Table(visible, selection: binding) {
                            TableColumn("") { row in trackMarker(row, number: nil) }.width(24)
                            TableColumn("#") { row in
                                if let number = numbers[row.id] {
                                    Text("\(number)").monospacedDigit().foregroundStyle(.secondary)
                                }
                            }.width(26)
                            TableColumn("Title") { row in
                                trackTitle(row).frame(minHeight: 24)
                            }.width(min: 80, ideal: 200)
                            if space.size.width >= 330 {
                                TableColumn("Artist") { row in Text(row.artist).lineLimit(1) }.width(min: 62, ideal: 125)
                            }
                            if space.size.width >= 560 {
                                TableColumn("Album") { row in Text(row.album).lineLimit(1) }.width(min: 65, ideal: 130)
                            }
                            if space.size.width >= 420 {
                                TableColumn("Kind") { row in Text(row.kind).lineLimit(1) }.width(44)
                            }
                            TableColumn("Time") { row in trackTime(row) }.width(48).alignment(.trailing)
                        }
                        // AppKit can reenter its table delegate when a filter restores several rows at once.
                        // Keep native row updates for playback; start a new result table for an edited query.
                        .id(query)
                        .alternatingRowBackgrounds(.enabled)
                    }
                }
            }
            .contextMenu(forSelectionType: String.self) { ids in
                if let id = ids.first, visible.contains(where: { $0.id == id }) {
                    Button("Play") { playTrack(id) }.disabled(!canStartTrack)
                    Button("Remove from Playlist") { remove(id) }.disabled(!actions.flag("queue_edit_available"))
                }
            } primaryAction: { ids in
                if let id = ids.first { playTrack(id) }
            }
            .onDeleteCommand(perform: actions.flag("queue_edit_available") && visibleSelection != nil ? {
                if let visibleSelection { remove(visibleSelection) }
            } : nil)
            .accessibilityLabel("Playlist")

            if !compact {
                Divider()
                HStack(spacing: 8) {
                    playlistButtons(visibleSelection)
                    Spacer(minLength: 4)
                    if let summary { Text(summary).lineLimit(1) }
                    Spacer(minLength: 4)
                    if let activeID, let entry = display?.queue["entries"].array.first(where: { $0["id"].string == activeID }),
                       entry["status"]["format"]["sample_rate_hz"].uint != nil {
                        Text(SignalPathFormats.describe(entry["status"]["format"], compact: true)).lineLimit(1)
                    }
                }
                .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                .padding(.horizontal, 10).padding(.vertical, 5)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(.background)
    }

    private func playlistSummary(_ tracks: [QueueRow], visibleCount: Int?) -> String? {
        guard let total = display?.queue["total"].uint else { return nil }
        if let visibleCount { return "\(visibleCount) of \(total) tracks" }
        let count = total == 1 ? "1 track" : "\(total) tracks"
        guard total == UInt64(tracks.count), let seconds = playlistDuration(tracks) else { return count }
        return count + " · " + playbackClock(seconds)
    }

    private func playlistDuration(_ tracks: [QueueRow]) -> UInt64? {
        guard !tracks.isEmpty else { return nil }
        var seconds: UInt64 = 0
        for row in tracks {
            guard let duration = row.durationSeconds else { return nil }
            let (sum, overflow) = seconds.addingReportingOverflow(duration)
            guard !overflow else { return nil }
            seconds = sum
        }
        return seconds
    }

    private func isActive(_ row: QueueRow) -> Bool { activeID == row.id && state["source"].string == "local_file" }

    @ViewBuilder private func trackMarker(_ row: QueueRow, number: Int?) -> some View {
        if isActive(row) {
            Image(systemName: "waveform").foregroundStyle(.tint)
                .frame(width: 24).accessibilityLabel("Now playing")
        } else if row.failed {
            Image(systemName: "exclamationmark.circle").frame(width: 24)
                .help(row.status).accessibilityLabel(row.status)
        } else if let number {
            Text("\(number)").font(.caption.monospacedDigit()).foregroundStyle(.secondary).frame(width: 24)
        }
    }

    private func trackTitle(_ row: QueueRow) -> some View {
        Text(row.name).fontWeight(isActive(row) ? .semibold : .regular)
            .lineLimit(1).help(row.failed ? row.name + " · " + row.status : row.name)
    }

    private func trackTime(_ row: QueueRow) -> some View {
        Text(row.duration ?? "—").monospacedDigit().foregroundStyle(.secondary)
            .accessibilityLabel(row.duration.map { "Duration " + $0 } ?? "Duration unknown")
    }

    private func playlistButtons(_ visibleSelection: String?) -> some View {
        HStack(spacing: 5) {
            addFilesButton.help("Add files to the playlist")
            Button("Remove track", systemImage: "minus") { if let visibleSelection { remove(visibleSelection) } }
                .disabled(!actions.flag("queue_edit_available") || visibleSelection == nil)
                .accessibilityIdentifier("listener-remove-track")
                .help("Remove the selected track from this playlist")
            Divider().frame(height: 14)
            addFolderButton.help("Add a folder to the playlist")
        }.labelStyle(.iconOnly).controlSize(.small)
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
        else if needsOutput { store.listenerOutputPresented = true }
        else { store.play(captured: snapshot) }
    }
    private func playTrack(_ id: String) {
        guard canStartTrack, rows.contains(where: { $0.id == id }) else { return }
        select(id)
        if needsOutput { store.listenerOutputPresented = true } else { store.play(captured: snapshot) }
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

private extension NativeSnapshot {
    var listenerServerStreaming: Bool {
        flag("connected") && hasServerQueue && state["session_id"].string != nil
            && state["sendspin_playback"]["phase"].string == "streaming"
    }
    var listenerServerCover: JSONValue {
        listenerServerStreaming && state["sendspin_cover_id"] != .null ? root["sendspin_cover"] : .null
    }
}

struct ListenerArtworkBackdrop: View, Equatable {
    let cover: JSONValue
    let reduceTransparency: Bool
    let contrast: ColorSchemeContrast
    private static let renderer = CIContext(options: [.useSoftwareRenderer: true])

    private var blurredCover: CGImage? {
        guard let cover = coverThumbnailImage(cover) else { return nil }
        let source = CIImage(cgImage: cover)
        let sigma = Double(min(cover.width, cover.height)) * 0.20
        let blurred = source.clampedToExtent().applyingGaussianBlur(sigma: sigma)
        return Self.renderer.createCGImage(blurred, from: source.extent)
    }

    var body: some View {
        Color(nsColor: .windowBackgroundColor)
            .background {
                if reduceTransparency { Color.black }
            }
            .overlay {
                if contrast == .standard, let image = blurredCover {
                    GeometryReader { space in
                        Image(decorative: image, scale: 1).resizable().interpolation(.high).scaledToFill()
                            .frame(width: space.size.width, height: space.size.height)
                            .clipped()
                            .opacity(0.44)
                    }
                }
            }
    }
}

private struct ListenerServerNowPlaying: View {
    let snapshot: NativeSnapshot
    let featured: Bool
    let artworkSize: CGFloat

    var body: some View {
        let state = snapshot.state
        let connected = snapshot.flag("connected")
        let phase = state["sendspin_playback"]["phase"].string
        if snapshot.listenerServerStreaming {
            playingRecord
        } else {
            let status = switch (connected, phase) {
            case (false, _): "Player disconnected"
            case (_, "awaiting_stream"): "Waiting for music"
            case (_, "reconnecting"): "Reconnecting to Music Assistant…"
            case (_, "closed"): "Server session ended"
            default: "Connecting to Music Assistant…"
            }
            VStack(spacing: 8) {
                if connected && phase != "awaiting_stream" && phase != "closed" {
                    ProgressView().controlSize(.small)
                }
                Text(status).font(.title2.weight(.semibold))
                if connected && phase == "awaiting_stream" {
                    Text("Select Earph in Music Assistant and play a track.").foregroundStyle(.secondary)
                }
            }
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
        }
    }

    private var playingRecord: some View {
        let state = snapshot.state
        let track = state["sendspin_now_playing"]
        let title = track["title"].string ?? "Server playback"
        return VStack(spacing: 16) {
            ListenerRecordHeader(cover: snapshot.listenerServerCover, featured: featured, size: artworkSize) {
                Text(title)
                    .font(.title2.weight(.semibold)).lineLimit(2)
                    .help(title)
                if let artist = track["artist"].string { Text(artist).lineLimit(1).help(artist) }
                if let album = track["album"].string {
                    Text(album).font(.callout).foregroundStyle(.secondary).lineLimit(1).help(album)
                }
                if state["muted"].bool {
                    Label("Muted in Earph", systemImage: "speaker.slash.fill").font(.callout).foregroundStyle(.secondary)
                } else if track["title"].string != nil {
                    Text("Music Assistant").font(.caption).foregroundStyle(.secondary)
                }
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
        }.frame(maxWidth: .infinity)
    }
}

private struct ListenerRecordHeader<Details: View>: View {
    let cover: JSONValue
    let featured: Bool
    let size: CGFloat
    var inInspector = false
    @ViewBuilder let details: () -> Details

    var body: some View {
        let centered = featured && !inInspector
        let layout = featured ? AnyLayout(VStackLayout(alignment: centered ? .center : .leading, spacing: inInspector ? 10 : 16))
                              : AnyLayout(HStackLayout(alignment: .center, spacing: 14))
        layout {
            ListenerArtwork(thumbnail: cover, size: size).equatable()
            VStack(alignment: centered ? .center : .leading, spacing: 4, content: details)
                .multilineTextAlignment(centered ? .center : .leading)
                .frame(maxWidth: .infinity, alignment: centered ? .center : .leading)
        }
    }
}

private struct ListenerArtwork: View, Equatable {
    let thumbnail: JSONValue
    let size: CGFloat

    var body: some View {
        Group {
            if let image = localCoverImage(thumbnail) {
                Image(image, scale: 1, label: Text("Album artwork")).resizable().interpolation(.high).scaledToFit()
            } else {
                ZStack {
                    Rectangle().fill(Color(nsColor: .underPageBackgroundColor))
                    Image(systemName: "opticaldisc").resizable().scaledToFit()
                        .foregroundStyle(.tertiary).padding(size * 0.14)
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
                Text("Listening Profiles").font(.title3.weight(.semibold))
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }.padding(.horizontal, 20).padding(.vertical, 14)
            Divider()
            ProfilesView(store: store, actions: actions).padding(.horizontal, 8)
        }
        .frame(minWidth: 640, idealWidth: 720, minHeight: 460, idealHeight: 560)
        .onAppear {
            if actions.flag("control_edit_available") { actions.listProfiles(offset: 0) }
        }
    }
}

struct ListenerOutputPicker: View {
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
            if let outputs = snapshot?.listenerOutputs, !outputs.isEmpty {
                Divider()
                ScrollView {
                    VStack(alignment: .leading, spacing: 2) {
                        ForEach(outputs, id: \.identity) { device in
                            let current = snapshot?.isSelectedListenerOutput(device) == true
                            let row = HStack {
                                Text(device.name).lineLimit(2).multilineTextAlignment(.leading)
                                Spacer(minLength: 8)
                                if current { Image(systemName: "checkmark").foregroundStyle(.tint) }
                            }
                            .padding(.horizontal, 6).padding(.vertical, 6)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .contentShape(Rectangle())
                            if current {
                                row.accessibilityElement(children: .combine).accessibilityAddTraits(.isSelected)
                            } else {
                                Button { actions.chooseListenerOutput(device) } label: { row }
                                    .buttonStyle(.plain).disabled(!actions.flag("control_edit_available"))
                                    .accessibilityIdentifier("listener-device-" + device.id)
                            }
                        }
                    }
                }.frame(height: min(CGFloat(outputs.count) * 44, 176))
            }
        }.padding(16).frame(width: 310)
        .task(id: snapshot?.canDiscoverListenerOutputs == true ? snapshot?.state["owner_id"].string : nil) {
            guard snapshot?.canDiscoverListenerOutputs == true, let owner = snapshot?.state["owner_id"].string,
                  owner != scannedOwner, actions.discoverListenerOutputs() else { return }
            scannedOwner = owner
        }
        .onDisappear { scannedOwner = nil }
    }
}

private enum ListeningPage: String, CaseIterable {
    case nowPlaying = "Now Playing"
    case playlist = "Playlist"
}

extension NativeSnapshot {
    var listenerConnectionLabel: String {
        guard flag("connected") else { return "Disconnected" }
        switch state["sendspin_playback"]["phase"].string {
        case "awaiting_stream": return "Waiting for music"
        case "streaming": return state["muted"].bool ? "Muted in Earph" : "Streaming"
        case "reconnecting": return "Reconnecting…"
        case "closed": return "Connection closed"
        default: return hasServerQueue || serverJoinPending ? "Joining…" : "Ready"
        }
    }
}

private extension ListenerPanel {
    var joined: Bool { snapshot?.hasServerQueue == true }

    var sidebar: some View {
        VStack(spacing: 0) {
            List(selection: Binding<ListeningPage?>(
                get: { joined ? .nowPlaying : page }, set: { if let choice = $0 { page = choice } }
            )) {
                Section("Listen") {
                    Label("Now Playing", systemImage: "play.circle").tag(ListeningPage.nowPlaying)
                    if !joined {
                        Label("Playlist", systemImage: "music.note.list").badge(rows.count).tag(ListeningPage.playlist)
                    }
                }
                Section("Sources") {
                    HStack {
                        Label("This Mac", systemImage: "laptopcomputer")
                        Spacer(minLength: 4)
                        if state["source"].string == "local_file", state["transport"].string == "playing" {
                            Image(systemName: "waveform").foregroundStyle(.tint).accessibilityLabel("Playing")
                        }
                    }
                    musicAssistantRow
                }
                Section {
                    ForEach(snapshot?.listenerOutputs ?? [], id: \.identity) { device in
                        let selected = snapshot?.isSelectedListenerOutput(device) == true
                        let row = HStack {
                            Label(device.name, systemImage: "hifispeaker").lineLimit(1)
                            Spacer(minLength: 4)
                            if selected { Image(systemName: "checkmark").foregroundStyle(.tint) }
                        }.contentShape(Rectangle())
                        if selected {
                            row.accessibilityElement(children: .combine).accessibilityAddTraits(.isSelected)
                        } else {
                            Button { actions.chooseListenerOutput(device) } label: { row }
                                .buttonStyle(.plain).disabled(!actions.flag("control_edit_available"))
                                .help(device.name).accessibilityIdentifier("listener-device-" + device.id)
                        }
                    }
                    if snapshot?.listenerOutputs.isEmpty != false { Text(snapshot?.listenerOutputName ?? "No outputs listed").font(.callout).foregroundStyle(.secondary).lineLimit(1) }
                } header: {
                    HStack {
                        Button("Output") { store.listenerOutputPresented.toggle() }
                            .buttonStyle(.plain).accessibilityIdentifier("listener-output")
                            .help("Choose audio output")
                        Spacer()
                        Button("Refresh outputs", systemImage: "arrow.clockwise") { actions.discoverListenerOutputs() }
                            .labelStyle(.iconOnly).buttonStyle(.borderless)
                            .disabled(snapshot?.canDiscoverListenerOutputs != true)
                    }
                }
                Section("Processing") {
                    Button { showProfiles = true } label: {
                        HStack {
                            Label("Profiles", systemImage: "slider.horizontal.3")
                            Spacer(minLength: 2)
                            Text(state["configured_profile"]["id"].string ?? "None")
                                .foregroundStyle(.secondary).lineLimit(1)
                        }
                    }.buttonStyle(.plain).disabled(!actions.flag("control_edit_available"))
                        .accessibilityIdentifier("listener-profiles")
                }
            }
            .listStyle(.sidebar)
            HStack(spacing: 6) {
                Image(systemName: actions.flag("connected") ? "circle.fill" : "circle")
                    .font(.system(size: 7)).foregroundStyle(actions.flag("connected") ? Color.green : Color.secondary)
                Text(actions.flag("connected") ? "Engine running" : "Engine disconnected").font(.caption)
                Spacer()
            }.foregroundStyle(.secondary).padding(12)
        }
    }

    var outputButton: some View {
        Button { store.listenerOutputPresented.toggle() } label: {
            Label(snapshot?.listenerOutputName ?? "Choose Output…", systemImage: "hifispeaker")
                .lineLimit(1).truncationMode(.middle)
        }.accessibilityLabel("Output").accessibilityIdentifier("listener-output")
            .help(snapshot?.listenerOutputName ?? "Choose audio output")
            .popover(isPresented: outputPresentation) { ListenerOutputPicker(actions: actions) }
    }

    var musicAssistantRow: some View {
        ListenerJoinSourceRow(actions: actions, presentation: joinPresentation, leave: stopSession)
    }

    var compactHeader: some View {
        HStack(spacing: 10) {
            outputButton
            Spacer(minLength: 4)
            if !joined && !rows.isEmpty {
                Button("Filter playlist", systemImage: "line.3.horizontal.decrease.circle") {
                    filterVisible.toggle()
                    if !filterVisible { filter = "" }
                }.labelStyle(.iconOnly)
            }
            Button("Profiles", systemImage: "slider.horizontal.3") { showProfiles = true }
                .labelStyle(.iconOnly).disabled(!actions.flag("control_edit_available"))
                .accessibilityIdentifier("listener-profiles")
            Button("Signal", systemImage: "waveform.path") { showSignal.toggle() }
                .accessibilityIdentifier("listener-signal")
                .popover(isPresented: $showSignal) { ListenerSignal(actions: actions) }
        }.buttonStyle(.borderless).padding(.horizontal, 14).frame(height: 32)
    }

    func header(wide: Bool) -> some View {
        HStack(spacing: wide ? 14 : 8) {
            if wide {
                VStack(alignment: .leading, spacing: 1) {
                    Text(joined ? "Now Playing" : page.rawValue).font(.headline)
                    Text(joined ? "Music Assistant" : "\(rows.count) tracks")
                        .font(.caption).foregroundStyle(.secondary)
                }.fixedSize()
            }
            playbackButtons
            if filterVisible && !joined && !wide {
                filterField
            } else {
                trackWell(wide: wide)
            }
            volumeButtons.fixedSize()
            if !joined && page == .playlist {
                if wide { filterField.frame(width: 110) }
                else {
                    Button("Filter playlist", systemImage: "line.3.horizontal.decrease.circle") {
                        filterVisible.toggle()
                        if !filterVisible { filter = "" }
                    }.labelStyle(.iconOnly)
                }
            }
            Button("Show or hide inspector", systemImage: "sidebar.right") { inspectorVisible.toggle() }
                .labelStyle(.iconOnly).accessibilityValue(inspectorVisible ? "Shown" : "Hidden")
                .accessibilityIdentifier("listener-inspector-toggle")
        }
        .buttonStyle(.borderless).padding(.horizontal, wide ? 15 : 10).frame(height: 53)
    }

    var filterField: some View {
        TextField("Filter", text: $filter).textFieldStyle(.roundedBorder).accessibilityLabel("Filter playlist")
            .accessibilityIdentifier("listener-filter")
    }

    var currentFormat: String? {
        let format: JSONValue
        let kind: String
        if joined {
            guard snapshot?.listenerServerStreaming == true else { return nil }
            format = state["sendspin_playback"]["received_format"]["format"]
            kind = "Server"
        } else {
            guard let activeID, let entry = display?.queue["entries"].array.first(where: { $0["id"].string == activeID }),
                  let path = entry["path"].string else { return nil }
            format = entry["status"]["format"]
            kind = URL(fileURLWithPath: path).pathExtension.uppercased()
        }
        guard let rate = format["sample_rate_hz"].uint, rate > 0 else { return nil }
        let bits: String
        switch format["representation"].string {
        case "signed16": bits = "16"
        case "signed24": bits = "24"
        case "signed32": bits = "32"
        case "float32": bits = "F32"
        case "float64": bits = "F64"
        default: return nil
        }
        return "\(kind) \(bits)/\((Double(rate) / 1000).formatted())"
    }

    func trackWell(wide: Bool) -> some View {
        let row = rows.first { $0.id == (activeID ?? selection) }
        let remote = snapshot?.listenerServerStreaming == true ? state["sendspin_now_playing"] : JSONValue.null
        let trackTitle = joined ? remote["title"].string : row?.name
        let title = store.listenerJoinRequest != nil ? (joinPresentation.status ?? "Joining Music Assistant…") :
            (joined && snapshot?.listenerServerStreaming != true ? snapshot?.listenerConnectionLabel : trackTitle) ?? "Not playing"
        let cover = joined ? snapshot?.listenerServerCover ?? .null :
            (activeID != nil && display?.cover["entry_id"].string == activeID ? display?.cover ?? .null : .null)
        let artist = joined ? remote["artist"].string : row?.artist
        let album = joined ? remote["album"].string : row?.album
        let subtitle = [artist, album].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " — ")
        let timeline = joined ? nil : PlaybackTimeline(snapshot, display: display)
        let elapsed = joined ? remote["position_ms"].uint.map { playbackClock($0 / 1000) } : timeline?.elapsed
        let remaining: String?
        if joined, let duration = remote["duration_ms"].uint, let position = remote["position_ms"].uint {
            remaining = playbackClock((duration - min(duration, position)) / 1000)
        } else {
            remaining = timeline?.remaining
        }
        return HStack(spacing: 7) {
            ListenerArtwork(thumbnail: cover, size: 30).equatable()
            VStack(alignment: .leading, spacing: 0) {
                Text(title).font(.callout.weight(.semibold)).lineLimit(1)
                if !subtitle.isEmpty { Text(subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(1) }
                if joined {
                    if let ms = remote["position_ms"].uint, let duration = remote["duration_ms"].uint, duration > 0 {
                        ProgressView(value: Double(min(duration,ms)), total: Double(duration)).controlSize(.mini)
                    }
                } else {
                    ListenerTimeline(store: store, inToolbar: true)
                }
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 6) {
                    if let elapsed { Text(elapsed).font(.caption.monospacedDigit()).foregroundStyle(.secondary) }
                    if let format = currentFormat {
                        Text(format).font(.caption2.weight(.medium)).monospacedDigit()
                            .padding(.horizontal, 4).padding(.vertical, 2)
                            .background(.quaternary, in: RoundedRectangle(cornerRadius: 3))
                    }
                    if wide, let remaining {
                        Text("−" + remaining).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    }
                }.fixedSize()
                Color.clear.frame(width: 0, height: 0)
            }
        }.padding(.horizontal, 6).padding(.vertical, 3)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 7))
    }
}
