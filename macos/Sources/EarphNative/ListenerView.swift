// ABOUTME: Presents Music Assistant playback, receiver controls, and Core Audio outputs.
// ABOUTME: Sends listener actions against the owner snapshot that supplied the visible controls.
import CoreImage
import SwiftUI

struct ListenerView: View {
    @ObservedObject var store: ControllerStore

    var body: some View {
        ListenerPanel(actions: NativeActions(store: store, snapshot: store.snapshot))
    }
}

struct ListenerPanel: View {
    let actions: NativeActions
    @StateObject private var joinPresentation = ListenerJoinPresentation()
    @State private var inspectorVisible = true
    @State private var sidebarVisibility: NavigationSplitViewVisibility = .all
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorSchemeContrast) private var contrast
    private var outputPresentation: Binding<Bool> {
        Binding(get: { store.listenerOutputPresented }, set: { store.listenerOutputPresented = $0 })
    }
    @State private var showSignal = false

    private var store: ControllerStore { actions.store }
    private var snapshot: NativeSnapshot? { actions.snapshot }
    private var state: JSONValue { snapshot?.state ?? .null }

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
                                listeningContent(compact: false)
                                if inspectorVisible {
                                    Divider()
                                    ListenerInspector(actions: actions)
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
                        Divider()
                        listeningContent(compact: true)
                        Divider()
                        musicAssistantRow.padding(.horizontal, 12).padding(.vertical, 6)
                    }.ignoresSafeArea(.container, edges: .top)
                }
                notices
            }
        }
        .frame(minWidth: 400, minHeight: 380)
        .background { ListenerMusicAssistant(store: store, presentation: joinPresentation) }
        .onChange(of: store.listenerJoinRequest) { _, request in
            if request != nil { sidebarVisibility = .all }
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
            if let error = store.error ?? actions.value("action_error").string ?? actions.value("observation_error").string {
                Divider()
                HStack(alignment: .firstTextBaseline) {
                    Text(error).font(.callout).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    Button("Dismiss") { store.dismissError() }
                }.padding(.horizontal, 16).padding(.vertical, 8)
            }
        }
    }

    private func listeningContent(compact: Bool) -> some View {
        VStack(spacing: 14) {
            GeometryReader { area in
                if let snapshot, snapshot.hasServerQueue {
                    let featured = area.size.height >= 285
                    let coverSize = min(340, area.size.width - 12, area.size.height - 140)
                    ListenerServerNowPlaying(snapshot: snapshot, featured: featured, artworkSize: featured ? max(80, coverSize) : 62)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    ContentUnavailableView {
                        Label("Music Assistant receiver", systemImage: "hifispeaker")
                    } description: {
                        Text(store.listenerJoinRequest != nil ? (joinPresentation.status ?? "Joining Music Assistant…")
                             : "Join Music Assistant to play music on this Mac.")
                    }.frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            if compact { compactTransport }
        }
        .padding(compact ? 14 : 28)
        .frame(maxWidth: 600).frame(maxWidth: .infinity, maxHeight: .infinity)
        .background {
            ListenerArtworkBackdrop(cover: snapshot?.listenerServerCover ?? .null,
                                   reduceTransparency: reduceTransparency, contrast: contrast)
                .equatable().allowsHitTesting(false).accessibilityHidden(true)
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
        }.disabled(state["source"] != .null && snapshot?.hasServerQueue != true)
    }

    private var playbackButtons: some View {
        let playing = snapshot?.hasServerQueue == true && state["transport"].string == "playing"
        return ControlGroup {
            transportButton(.previous, title: "Previous track", icon: "backward.end.fill", identifier: "listener-previous")
            transportButton(playing ? .pause : .play, title: playing ? "Pause" : "Play",
                            icon: playing ? "pause.fill" : "play.fill", identifier: "listener-play")
                .keyboardShortcut(.space, modifiers: [])
            transportButton(.next, title: "Next track", icon: "forward.end.fill", identifier: "listener-next")
            transportButton(.stop, title: "Stop on server", icon: "stop.fill", identifier: "listener-server-stop")
        }.labelStyle(.iconOnly).controlSize(.regular).fixedSize()
    }

    private func transportButton(_ action: ServerQueueCommand, title: String, icon: String, identifier: String) -> some View {
        let command = snapshot?.flag("connected") == true ? snapshot?.serverQueueCommand(action) : nil
        return Button(title, systemImage: icon) {
            if let command { actions.sendServerCommand(command) }
        }.disabled(command == nil).accessibilityIdentifier(identifier)
    }

    private func stopSession() {
        guard snapshot?.hasServerQueue == true, actions.flag("connected"), state["owner_id"] != .null, let latest = store.snapshot,
              latest.flag("connected"), latest.state["owner_id"] == state["owner_id"],
              latest.state["session_id"] == state["session_id"], latest.state["source"] == state["source"] else {
            store.error = "The playing session changed. Check the current track and try again."
            return
        }
        actions.send("stop")
    }
}

private extension NativeSnapshot {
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
        let title = track["title"].trackText ?? "Server playback"
        return VStack(spacing: 16) {
            ListenerRecordHeader(cover: snapshot.listenerServerCover, featured: featured, size: artworkSize) {
                Text(title)
                    .font(.title2.weight(.semibold)).lineLimit(2)
                    .help(title)
                if let artist = track["artist"].trackText { Text(artist).lineLimit(1).help(artist) }
                if let album = track["album"].trackText {
                    Text(album).font(.callout).foregroundStyle(.secondary).lineLimit(1).help(album)
                }
                if state["muted"].bool {
                    Label("Muted in Earph", systemImage: "speaker.slash.fill").font(.callout).foregroundStyle(.secondary)
                } else if track["title"].trackText != nil {
                    Text("Music Assistant").font(.caption).foregroundStyle(.secondary)
                }
            }
            if let timeline = PlaybackTimeline(snapshot) { ListenerTimeline(timeline: timeline) }
        }.frame(maxWidth: .infinity)
    }
}

private struct ListenerRecordHeader<Details: View>: View {
    let cover: JSONValue
    let featured: Bool
    let size: CGFloat
    @ViewBuilder let details: () -> Details

    var body: some View {
        let layout = featured ? AnyLayout(VStackLayout(alignment: .center, spacing: 16))
                              : AnyLayout(HStackLayout(alignment: .center, spacing: 14))
        layout {
            ListenerArtwork(thumbnail: cover, size: size).equatable()
            VStack(alignment: featured ? .center : .leading, spacing: 4, content: details)
                .multilineTextAlignment(featured ? .center : .leading)
                .frame(maxWidth: .infinity, alignment: featured ? .center : .leading)
        }
    }
}

private struct ListenerArtwork: View, Equatable {
    let thumbnail: JSONValue
    let size: CGFloat

    var body: some View {
        Group {
            if let image = albumCoverImage(thumbnail) {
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
            if snapshot?.hasServerQueue == true {
                Text("Leave Music Assistant to change the output.").font(.callout).foregroundStyle(.secondary)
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
                                    .buttonStyle(.plain).disabled(snapshot?.canChooseListenerOutput != true)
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

extension NativeSnapshot {
    var listenerConnectionLabel: String {
        guard flag("connected") else { return "Disconnected" }
        guard hasServerQueue else {
            if serverPlaybackFailed { return "Connection closed" }
            return serverJoinPending ? "Joining…" : "Ready"
        }
        switch state["sendspin_playback"]["phase"].string {
        case "awaiting_stream": return "Waiting for music"
        case "streaming": return state["muted"].bool ? "Muted in Earph" : "Streaming"
        case "reconnecting": return "Reconnecting…"
        case "closed": return "Connection closed"
        default: return "Joining…"
        }
    }
}

private extension ListenerPanel {
    var sidebar: some View {
        VStack(spacing: 0) {
            List {
                Section("Source") {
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
                                .buttonStyle(.plain).disabled(snapshot?.canChooseListenerOutput != true)
                                .help(device.name).accessibilityIdentifier("listener-device-" + device.id)
                        }
                    }
                    if snapshot?.hasServerQueue == true {
                        Text("Leave Music Assistant to change the output.").font(.caption).foregroundStyle(.secondary)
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
            Button("Signal", systemImage: "waveform.path") { showSignal.toggle() }
                .accessibilityIdentifier("listener-signal")
                .popover(isPresented: $showSignal) { ListenerInspector(actions: actions).frame(width: 330, height: 360) }
        }.buttonStyle(.borderless).padding(.horizontal, 14).frame(height: 32)
    }

    func header(wide: Bool) -> some View {
        HStack(spacing: wide ? 14 : 8) {
            if wide {
                VStack(alignment: .leading, spacing: 1) {
                    Text("Now Playing").font(.headline)
                    Text("Music Assistant")
                        .font(.caption).foregroundStyle(.secondary)
                }.fixedSize()
            }
            playbackButtons
            trackWell(wide: wide)
            volumeButtons.fixedSize()
            Button("Show or hide inspector", systemImage: "sidebar.right") { inspectorVisible.toggle() }
                .labelStyle(.iconOnly).accessibilityValue(inspectorVisible ? "Shown" : "Hidden")
                .accessibilityIdentifier("listener-inspector-toggle")
        }
        .buttonStyle(.borderless).padding(.horizontal, wide ? 15 : 10).frame(height: 53)
    }

    var currentFormat: String? {
        guard snapshot?.listenerServerStreaming == true else { return nil }
        let format = state["sendspin_playback"]["received_format"]["format"]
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
        return "Server \(bits)/\((Double(rate) / 1000).formatted())"
    }

    func trackWell(wide: Bool) -> some View {
        let remote = snapshot?.listenerServerStreaming == true ? state["sendspin_now_playing"] : JSONValue.null
        let title = store.listenerJoinRequest != nil ? (joinPresentation.status ?? "Joining Music Assistant…")
            : remote["title"].trackText ?? snapshot?.listenerConnectionLabel ?? "Music Assistant"
        let cover = snapshot?.listenerServerCover ?? .null
        let subtitle = [remote["artist"].trackText, remote["album"].trackText].compactMap { $0 }.joined(separator: " — ")
        let timeline = PlaybackTimeline(snapshot)
        return HStack(spacing: 7) {
            ListenerArtwork(thumbnail: cover, size: 30).equatable()
            VStack(alignment: .leading, spacing: 0) {
                Text(title).font(.callout.weight(.semibold)).lineLimit(1)
                if !subtitle.isEmpty { Text(subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(1) }
                if let fraction = timeline?.fraction {
                    ProgressView(value: fraction).controlSize(.mini).accessibilityLabel("Track progress")
                }
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 6) {
                    if let elapsed = timeline?.elapsed { Text(elapsed).font(.caption.monospacedDigit()).foregroundStyle(.secondary) }
                    if let format = currentFormat {
                        Text(format).font(.caption2.weight(.medium)).monospacedDigit()
                            .padding(.horizontal, 4).padding(.vertical, 2)
                            .background(.quaternary, in: RoundedRectangle(cornerRadius: 3))
                    }
                    if wide, let remaining = timeline?.remaining {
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

private extension JSONValue {
    var trackText: String? {
        guard let value = string, value.contains(where: { !$0.isWhitespace }) else { return nil }
        return value
    }
}
