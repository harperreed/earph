// ABOUTME: Presents Music Assistant playback, receiver controls, and Core Audio outputs.
// ABOUTME: Sends listener actions against the owner snapshot that supplied the visible controls.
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
    private var outputPresentation: Binding<Bool> {
        Binding(get: { store.listenerOutputPresented }, set: { store.listenerOutputPresented = $0 })
    }
    @State private var showSignal = false

    private var store: ControllerStore { actions.store }
    private var snapshot: NativeSnapshot? { actions.snapshot }
    private var state: JSONValue { snapshot?.state ?? .null }

    @State private var artwork: ListenerArtwork?
    @State private var showQueue = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorSchemeContrast) private var contrast
    private var coverKey: ListenerCoverKey? { ListenerCoverKey(snapshot) }
    private var current: ListenerArtwork? { artwork?.key == coverKey ? artwork : nil }
    private var palette: ListenerPalette { coverKey == nil ? .neutral : artwork?.palette ?? .neutral }
    private var playing: Bool { snapshot?.listenerServerStreaming == true }
    private var joined: Bool { actions.flag("connected") && snapshot?.hasServerQueue == true }
    private var track: JSONValue { playing ? state["sendspin_now_playing"] : .null }
    private var upstream: JSONValue { joined ? state["sendspin_playback"]["upstream"] : .null }

    var body: some View {
        GeometryReader { space in
            let block = min(360, max(320, space.size.height - space.size.width))
            let height = max(0, space.size.height - block)
            VStack(spacing: 0) {
                hero(width: space.size.width, height: height).frame(maxWidth: .infinity).frame(height: height)
                    .overlay(alignment: .top) { titleBar }
                    .overlay(alignment: .bottom) { notices.background(palette.pop.color) }
                controls(block, width: space.size.width)
            }
        }
        .ignoresSafeArea(.container, edges: .top)
        .foregroundStyle(palette.text.color)
        .tint(palette.accent.color)
        .background(palette.ground.color)
        .preferredColorScheme(.dark)
        .background { ListenerMusicAssistant(store: store, presentation: joinPresentation) }
        .task(id: coverKey) {
            guard let key = coverKey, let snapshot else { artwork = nil; return }
            let result = await ListenerArtworkCache.shared.load(key, cover: snapshot.root["sendspin_cover"])
            guard !Task.isCancelled else { return }
            withAnimation(reduceMotion ? nil : .easeInOut(duration: 0.6)) { artwork = result }
        }
    }

    @ViewBuilder private func hero(width: CGFloat, height: CGFloat) -> some View {
        if let current {
            // In a short window the square can scroll independently. Keep transport and volume pinned.
            ScrollView(.vertical) {
                Image(current.image, scale: 1, label: Text("Album artwork"))
                    .resizable().interpolation(.high).scaledToFit()
                    .frame(width: width, height: width)
            }
            .defaultScrollAnchor(.center)
            .scrollDisabled(height >= width)
            .scrollIndicators(.hidden)
        } else if playing {
            let title = track["album"].trackText ?? track["title"].trackText ?? "Music Assistant"
            ZStack {
                palette.surface.color
                Text(String(title.prefix(1))).font(.system(size: 196, weight: .bold, design: .serif))
                    .foregroundStyle(palette.accent.color)
                Text(title.uppercased()).font(.system(size: 11, weight: .semibold)).tracking(2)
                    .lineLimit(1).padding(24).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading)
            }.accessibilityHidden(true)
        } else {
            VStack(spacing: 16) {
                Image(systemName: "dot.radiowaves.left.and.right").font(.system(size: 52, weight: .light))
                    .foregroundStyle(palette.accent.color).accessibilityHidden(true)
                if joined {
                    if state["sendspin_playback"]["phase"].string == "awaiting_stream" {
                        Text("Select Earph in Music Assistant and play a track.")
                    } else { Text(snapshot?.listenerConnectionLabel ?? "Music Assistant") }
                } else {
                    ListenerJoinSourceRow(actions: actions, presentation: joinPresentation, leave: stopSession)
                        .frame(maxWidth: 290)
                }
            }.padding(24).frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(palette.surface.color)
        }
    }

    private var titleBar: some View {
        let live = joined && ["streaming", "awaiting_stream"].contains(state["sendspin_playback"]["phase"].string ?? "")
        let address = snapshot?.root["paired_setup"]["owned_target"]["server"].string
        let host = address.flatMap { URLComponents(string: $0)?.host }
        let solid = reduceTransparency || contrast == .increased
        return HStack(spacing: 6) {
            Spacer(minLength: 78)
            Menu {
                Text(snapshot?.listenerConnectionLabel ?? "Disconnected")
                if joined {
                    Button("Leave Music Assistant", action: stopSession).accessibilityIdentifier("listener-stop")
                    if let command = snapshot?.serverQueueCommand(.stop) {
                        Button("Stop on server") { actions.sendServerCommand(command) }.accessibilityIdentifier("listener-server-stop")
                    }
                    Divider()
                }
                Button("Music Assistant Settings…") { store.musicAssistantPresented = true }
            } label: {
                HStack(spacing: 7) {
                    Circle().fill(live ? Color.green : palette.tertiary.color).frame(width: 7, height: 7)
                    Text(host.map { "Music Assistant · " + $0 } ?? "Music Assistant").lineLimit(1).truncationMode(.tail)
                    Image(systemName: "chevron.up.chevron.down").font(.system(size: 10))
                }
                .font(.system(size: 12, weight: .medium)).padding(.horizontal, 12).frame(height: 32)
                .background(palette.text.color.opacity(0.12), in: Capsule())
                .frame(height: 44).contentShape(Rectangle())
            }
            .menuStyle(.button).menuIndicator(.hidden).buttonStyle(.plain)
            .accessibilityIdentifier("listener-server").accessibilityValue(snapshot?.listenerConnectionLabel ?? "Disconnected")
            Button { showQueue.toggle() } label: {
                Image(systemName: "list.bullet").frame(width: 44, height: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityLabel("Music Assistant queue").help("Music Assistant queue")
            .popover(isPresented: $showQueue) {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Music Assistant queue").font(.headline)
                    if playing { titles }
                    Text("View and edit the full queue in Music Assistant.").foregroundStyle(.secondary)
                }.padding(20).frame(width: 300, alignment: .leading)
            }
        }.padding(.trailing, 12).frame(height: 52)
            .background {
                if !solid { ListenerTitleMaterial() }
                palette.ground.color.opacity(solid ? 1 : 0.55)
            }
    }

    private var status: String {
        if snapshot?.hasServerQueue == true {
            if !actions.flag("connected") { return "Player disconnected" }
            switch state["sendspin_playback"]["phase"].string {
            case "awaiting_stream": return "Waiting for music"
            case "reconnecting": return "Reconnecting to Music Assistant…"
            case "closed": return "Server session ended"
            default: return "Connecting to Music Assistant…"
            }
        }
        return "Music Assistant"
    }

    private var titles: some View {
        let title = playing ? track["title"].trackText ?? "Server playback" : status
        return VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.system(size: 24, weight: .bold)).help(title)
            if let artist = track["artist"].trackText {
                Text(artist).font(.system(size: 16)).foregroundStyle(palette.secondary.color).help(artist)
            }
            if let album = track["album"].trackText {
                Text(album).font(.system(size: 14)).foregroundStyle(palette.tertiary.color).help(album)
            }
            if !playing {
                Text(joined ? "Music Assistant" : "Sendspin receiver").font(.system(size: 16)).foregroundStyle(palette.secondary.color)
            }
        }.lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
    }

    private func controls(_ height: CGFloat, width: CGFloat) -> some View {
        let gap = (height - 240) / 6
        return VStack(alignment: .leading, spacing: 0) {
            ListenerTimeline(actions: actions, palette: palette)
            titles.frame(height: 76, alignment: .leading).padding(.top, gap)
            quality(width).padding(.top, gap - 6)
            playbackButtons.padding(.top, gap - 2)
            volumeButtons.padding(.top, gap - 6)
        }
        .padding(.top, gap).padding(.horizontal, 24)
        .frame(height: height, alignment: .top)
    }

    private func chip<Content: View>(selected: Bool = false, @ViewBuilder _ content: () -> Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: 8)
        return HStack(spacing: 6, content: content)
            .font(.system(size: 12, weight: .medium)).lineLimit(1).padding(.horizontal, 10).frame(height: 32)
            .background(selected ? palette.accent.color.opacity(0.18) : palette.surface.color, in: shape)
            .overlay(shape.stroke(selected ? palette.accent.color : palette.border.color, lineWidth: selected ? 1 : 0.5))
    }

    private func quality(_ width: CGFloat) -> some View {
        let reading = ListenerReadings(snapshot)
        return HStack(spacing: 8) {
            Button { showSignal.toggle() } label: {
                chip(selected: showSignal) {
                    Image(systemName: "waveform")
                    Text(reading.format ?? "Signal").monospacedDigit()
                    Image(systemName: showSignal ? "chevron.down" : "chevron.up").font(.system(size: 9))
                }.frame(height: 44).contentShape(Rectangle())
            }.buttonStyle(.plain).accessibilityIdentifier("listener-signal")
                .accessibilityLabel("Signal quality, \(reading.spokenFormat ?? "no live stream"). Show details.")
                .popover(isPresented: $showSignal, attachmentAnchor: .rect(.bounds), arrowEdge: .bottom) {
                    ListenerInspector(actions: actions, palette: palette).frame(width: min(432, width - 24))
                }
            chip {
                if reading.clipped { Image(systemName: "exclamationmark.triangle") }
                Text(reading.status).foregroundStyle(palette.accent.color)
            }
            if let error = reading.timingError {
                chip {
                    Image(systemName: "clock")
                    Text(error).font(.system(size: 12, design: .monospaced))
                }.foregroundStyle(palette.secondary.color).help("Scheduling error since the latest stream anchor")
                    .accessibilityElement(children: .ignore).accessibilityLabel("Scheduling error \(error)")
            }
        }
    }

    private var playbackButtons: some View {
        let pause = playing && state["transport"].string == "playing"
        let offers = upstream["commands"].array
        let shuffled = upstream["shuffle"].bool
        let turnOff = shuffled || (upstream["shuffle"] == .null && offers.contains(.string("unshuffle"))
                                   && !offers.contains(.string("shuffle")))
        let repeatMode = upstream["repeat"].string
        let repeated = repeatMode == "one" || repeatMode == "all"
        return HStack(spacing: 20) {
            transportButton(turnOff ? .unshuffle : .shuffle, title: turnOff ? "Turn shuffle off" : "Shuffle",
                            icon: "shuffle", identifier: "listener-shuffle", active: shuffled)
            transportButton(.previous, title: "Previous track", icon: "backward.end.fill", identifier: "listener-previous")
                .keyboardShortcut(.leftArrow, modifiers: .command)
            transportButton(pause ? .pause : .play, title: pause ? "Pause" : "Play",
                            icon: pause ? "pause.fill" : "play.fill", identifier: "listener-play", primary: true)
                .keyboardShortcut(.space, modifiers: [])
            transportButton(.next, title: "Next track", icon: "forward.end.fill", identifier: "listener-next")
                .keyboardShortcut(.rightArrow, modifiers: .command)
            Menu {
                repeatChoice(.repeatOff, "Off", selected: repeatMode == "off")
                repeatChoice(.repeatAll, "Repeat all", selected: repeatMode == "all")
                repeatChoice(.repeatOne, "Repeat one", selected: repeatMode == "one")
            } label: {
                Image(systemName: repeatMode == "one" ? "repeat.1" : "repeat")
                    .font(.system(size: 17)).foregroundStyle(repeated ? palette.accent.color : palette.tertiary.color)
                    .frame(width: 44, height: 44).contentShape(Rectangle())
            }.menuStyle(.button).menuIndicator(.hidden).buttonStyle(.plain)
                .disabled(!joined || ![ServerQueueCommand.repeatOff, .repeatOne, .repeatAll].contains { snapshot?.serverQueueCommand($0) != nil })
                .accessibilityLabel("Repeat").accessibilityValue(repeatMode ?? "Not reported")
                .accessibilityIdentifier("listener-repeat")
        }.frame(maxWidth: .infinity)
    }

    private func repeatChoice(_ action: ServerQueueCommand, _ name: String, selected: Bool) -> some View {
        let command = snapshot?.serverQueueCommand(action)
        return Button {
            if let command { actions.sendServerCommand(command) }
        } label: {
            if selected { Label(name, systemImage: "checkmark") } else { Text(name) }
        }.disabled(command == nil || selected)
    }

    private func transportButton(_ action: ServerQueueCommand, title: String, icon: String, identifier: String,
                                 primary: Bool = false, active: Bool = false) -> some View {
        let command = joined ? snapshot?.serverQueueCommand(action) : nil
        let size: CGFloat = primary ? 56 : 44
        return Button {
            if let command { actions.sendServerCommand(command) }
        } label: {
            Image(systemName: icon).font(.system(size: primary ? 20 : 17, weight: .medium))
                .foregroundStyle(primary ? palette.onAccent.color : (active ? palette.accent.color : palette.text.color))
                .frame(width: size, height: size)
                .background { if primary { Circle().fill(palette.accent.color) } }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain).disabled(command == nil).accessibilityLabel(title).accessibilityIdentifier(identifier)
        .help(command == nil ? "\(title) is unavailable from Music Assistant" : title)
    }

    private var volumeButtons: some View {
        let output = snapshot?.listenerOutputName ?? "Output"
        let volume = PlaybackVolume(snapshot: snapshot)
        let unavailable = state["source"] != .null && snapshot?.hasServerQueue != true
        return HStack(spacing: 10) {
            EarphMuteButton(actions: actions).labelStyle(.iconOnly).buttonStyle(.plain)
                .frame(width: 44, height: 44).padding(.leading, -14).accessibilityIdentifier("listener-mute")
                .disabled(unavailable)
            if let db = volume.decibels, let cap = volume.maximumDecibels, cap > -120, db <= cap {
                PlaybackVolumeControl(store: store, sliderOnly: true).disabled(unavailable)
                    .frame(maxWidth: .infinity)
                Image(systemName: "speaker.wave.3").accessibilityHidden(true)
            } else {
                Text("Volume unavailable").lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
            }
            Rectangle().fill(palette.border.color).frame(width: 1, height: 20)
            Button { store.listenerOutputPresented.toggle() } label: {
                chip {
                    Image(systemName: "hifispeaker")
                    Text(output).truncationMode(.middle)
                    Image(systemName: "chevron.up.chevron.down").font(.system(size: 10))
                }.frame(maxWidth: 140).frame(height: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain).help(output).accessibilityLabel("Output").accessibilityValue(output)
            .accessibilityIdentifier("listener-output")
            .popover(isPresented: outputPresentation) { ListenerOutputPicker(actions: actions) }
        }
        .font(.system(size: 12)).foregroundStyle(palette.secondary.color)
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
private extension JSONValue {
    var trackText: String? {
        guard let value = string, value.contains(where: { !$0.isWhitespace }) else { return nil }
        return value
    }
}
