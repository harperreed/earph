// ABOUTME: Presents ordinary native forms for explicit Engine connection, queue, output, and transport actions.
// ABOUTME: Keeps each playback and safety decision separate from local draft edits.
import AppKit
import ImageIO
import SwiftUI
import UniformTypeIdentifiers

struct ConnectView: View {
    @ObservedObject var store: ControllerStore
    let actions: NativeActions
    @State private var showMusicAssistant = false
    @State private var confirmShutdown = false
    @State private var shutdownBasis: NativeSnapshot?
    var body: some View {
        Form {
            Section("Local Engine") {
                Text(actions.snapshot?.flag("connected") == true ? "Connected to the local Engine." : "Start the Engine or connect to an Engine already running.")
                HStack {
                    Button("Start Engine") { actions.send("launch", fields: ["runtime": .string(store.runtime), "executable": .string(store.executable)]) }
                    Button("Connect") { actions.send("attach", fields: ["runtime": .string(store.runtime)]) }
                }.disabled(actions.flag("attached") || actions.flag("busy"))
                HStack {
                    Button("Refresh") { actions.send("refresh") }.disabled(!actions.flag("attached"))
                    Button("Disconnect") { actions.send("disconnect") }.disabled(!actions.flag("attached"))
                }
                Text("Closing Earph leaves the Engine running.")
                DisclosureGroup("Advanced") {
                    TextField("Runtime directory", text: $store.runtime).accessibilityIdentifier("runtime-directory")
                    TextField("Engine executable", text: $store.executable).accessibilityIdentifier("owner-executable")
                    Button("Choose Engine…") { store.chooseEngine() }
                    Text("The runtime path must be absolute, private, and at most 60 UTF-8 bytes.")
                    ExactObservation("Host observation", value: actions.value("host"))
                }
            }
            DisclosureGroup("Music Assistant setup", isExpanded: $showMusicAssistant) {
                if showMusicAssistant { PairedServerSetup(store: store, actions: actions) }
            }
            Section("Shared Engine") {
                Button("Stop Engine and Quit…") { shutdownBasis = actions.snapshot; confirmShutdown = true }.disabled(!actions.flag("connected"))
            }
        }
        .formStyle(.grouped)
        .confirmationDialog("Stop the shared Engine?", isPresented: $confirmShutdown) {
            Button("Stop Engine and Quit", role: .destructive) { store.shutdownAndQuit(captured: shutdownBasis) }
            Button("Cancel", role: .cancel) {}
        } message: { Text("This stops playback for every connected controller.") }
    }
}

struct QueueView: View {
    @ObservedObject var store: ControllerStore
    let actions: NativeActions
    @State private var takeover = false
    @State private var seek = "0"
    var rows: [QueueRow] {
        let statuses = actions.value("queue_status_labels")
        let tags = actions.value("queue_track_labels")
        return actions.value("queue")["entries"].array.compactMap { QueueRow($0, statuses: statuses, tags: tags) }
    }
    var selected: String? {
        guard !actions.flag("queue_stale") else { return nil }
        if let intent = store.trackSelection, intent.owner == actions.snapshot?.state["owner_id"] { return intent.entryID }
        return actions.snapshot?.state["active_entry_id"].string ?? actions.value("queue")["selected"].string
    }
    var body: some View {
        VStack(alignment: .leading) {
            if let snapshot = actions.snapshot, snapshot.hasServerQueue {
                ServerQueueControls(snapshot: snapshot, submit: actions.sendServerCommand)
                Text("Local queue").font(.headline)
            }
            HStack {
                Button("Add Folder…") { store.chooseFolder() }.disabled(!actions.flag("queue_edit_available"))
                if let snapshot = actions.snapshot, !snapshot.hasServerQueue {
                    ServerJoinButton(snapshot: snapshot) { kind in actions.send(kind) }
                }
                Spacer()
                let count = actions.value("queue")["total"].uint ?? 0
                Text(count == 1 ? "1 track" : "\(count) tracks")
            }
            if let status = actions.snapshot?.serverJoinStatus {
                Text(status).textSelection(.enabled)
            }
            let cover = actions.value("queue_cover")
            if let active = actions.snapshot?.state["active_entry_id"].string,
               actions.snapshot?.state["source"].string == "local_file",
               !actions.flag("queue_stale"), cover["entry_id"].string == active {
                let track = rows.first { $0.id == active }
                LocalAlbumCover(thumbnail: cover, title: track?.name, artist: track?.artist).equatable()
            }
            if rows.isEmpty {
                ContentUnavailableView("Open some music", systemImage: "music.note",
                                       description: Text(actions.snapshot?.hasServerQueue == true
                                                         ? "Drop local files or folders here, or choose Open."
                                                         : "Drop files or folders here, or choose Open. Press Play when you’re ready."))
            } else {
                Table(rows, selection: Binding(get: { selected }, set: { id in
                    store.selectTrack(id, owner: actions.snapshot?.state["owner_id"] ?? .null)
                })) {
                    TableColumn("Track", value: \.name)
                    TableColumn("Artist", value: \.artist)
                    TableColumn("Status", value: \.status)
                }.frame(minHeight: 220)
                .disabled(!actions.flag("queue_edit_available"))
            }
            HStack {
                Button("Move Up") { move(-1) }.disabled(!canMove(-1))
                Button("Move Down") { move(1) }.disabled(!canMove(1))
                Button("Remove") {
                    if let selected { actions.command("queue_edit", method: "queue.remove", fields: ["id": .string(selected)]) }
                }.disabled(selected == nil || !actions.flag("queue_edit_available"))
                Button("Clear Selection") { store.selectTrack(nil, owner: actions.snapshot?.state["owner_id"] ?? .null) }
                    .disabled(!actions.flag("queue_edit_available"))
            }
            if actions.flag("queue_stale") { Text("Waiting for a current queue observation.").foregroundStyle(.secondary) }
            DisclosureGroup("Advanced Transport") {
                VStack(alignment: .leading) {
                    HStack {
                        Button("Prepare Engine Selection") { actions.send("start_local", fields: ["takeover": .bool(takeover)]) }
                            .disabled(!actions.flag("queue_edit_available") || actions.value("queue")["selected"] == .null)
                        if let snapshot = actions.snapshot, snapshot.hasServerQueue {
                            ServerPlaybackButton(snapshot: snapshot, pause: false, submit: actions.sendServerCommand)
                        } else {
                            Button("Resume") { actions.command("control_edit", method: "sessions.resume") }
                                .disabled(!actions.flag("control_edit_available"))
                        }
                        Button("Refresh") { actions.send("refresh") }.disabled(!actions.flag("attached"))
                    }
                    if actions.snapshot?.hasServerQueue == true {
                        Text("To switch to local music, allow takeover and prepare the retained Engine selection. Playback starts muted.")
                    } else {
                        Text("Prepare uses the retained Engine selection shown below and leaves audio muted. Use Play for the highlighted track.")
                    }
                    LabeledContent("Engine selection", value: rows.first { $0.id == actions.value("queue")["selected"].string }?.name ?? "None")
                    Toggle("Allow takeover of the retained session", isOn: $takeover)
                    if actions.snapshot?.hasServerQueue != true {
                        let unit = actions.snapshot?.localSeekUnit
                        HStack {
                            TextField(unit?.label ?? "Source position", text: $seek)
                            Button("Seek") {
                                store.perform {
                                    guard let unit else { return }
                                    let position = try wholeNumber(seek, name: unit.label)
                                    actions.send("control_edit", fields: ["command": unit.command(position)])
                                }
                            }.disabled(!actions.flag("control_edit_available") || unit == nil)
                        }
                        ExactObservation("Seek bounds", value: actions.value("flags")["seek_bounds"])
                    }
                    ExactObservation("Playback observations", value: actions.snapshot?.state ?? .null)
                    ExactObservation("Queue details", value: actions.value("queue"))
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
        }.padding()
        .dropDestination(for: URL.self, isEnabled: actions.flag("connected")) { urls, _ in
            store.appendFiles(urls)
        }
        .onAppear {
            takeover = store.drafts["queue"]?["takeover"].bool ?? false
            seek = store.drafts["queue"]?["seek"].string ?? "0"
        }
        .onDisappear {
            var saved = store.drafts["queue"]?.object ?? [:]
            saved["takeover"] = .bool(takeover); saved["seek"] = .string(seek)
            store.drafts["queue"] = .object(saved)
        }
    }
    private func canMove(_ delta: Int) -> Bool {
        guard actions.flag("queue_edit_available"), let index = rows.firstIndex(where: { $0.id == selected }) else { return false }
        return index + delta >= 0 && index + delta < Int(actions.value("queue")["total"].uint ?? 0)
    }
    private func move(_ delta: Int) {
        guard let selected, let index = rows.firstIndex(where: { $0.id == selected }), canMove(delta) else { return }
        actions.command("queue_edit", method: "queue.reorder", fields: ["id": .string(selected), "new_index": .uint(UInt64(index + delta))])
    }
}

struct ServerJoinButton: View {
    let snapshot: NativeSnapshot
    let submit: (String) -> Void

    var body: some View {
        Button(snapshot.serverPlaybackFailed ? "Retry Connection" : "Join configured Sendspin server") { submit("join_sendspin") }
            .disabled(!snapshot.flag("join_sendspin_available"))
    }
}

struct ServerPlaybackButton: View {
    let snapshot: NativeSnapshot
    let pause: Bool
    let submit: (JSONValue) -> Void

    var body: some View {
        let command = snapshot.serverQueueCommand(pause ? .pause : .play)
        Button {
            if let command { submit(command) }
        } label: {
            Label(pause ? "Pause on server" : "Play on server", systemImage: pause ? "pause.fill" : "play.fill")
        }.disabled(command == nil)
    }
}

struct ServerQueueControls: View {
    let snapshot: NativeSnapshot
    let submit: (JSONValue) -> Void
    @State private var position = "0"

    var body: some View {
        let next = snapshot.serverQueueCommand(.next)
        let seek = UInt64(position).flatMap { snapshot.serverQueueCommand(.seek($0)) }
        GroupBox("Server queue") {
            HStack {
                Button("Next") { if let next { submit(next) } }
                    .disabled(next == nil)
                TextField("Position (ms)", text: $position)
                    .disabled(snapshot.serverQueueCommand(.seek(0)) == nil)
                Button("Seek") { if let seek { submit(seek) } }
                    .disabled(seek == nil)
            }
        }
    }
}

func localCoverImage(_ cover: JSONValue) -> CGImage? {
    let maxBytes = 256 * 1024
    if let encoded = cover["detail_png"].string, encoded.utf8.count <= 4 * ((maxBytes + 2) / 3),
       let data = Data(base64Encoded: encoded), data.count <= maxBytes,
       let source = CGImageSourceCreateWithData(data as CFData, nil),
       CGImageSourceGetType(source) as String? == UTType.png.identifier,
       CGImageSourceGetCount(source) == 1, CGImageSourceGetStatus(source) == .statusComplete,
       let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
       let width = properties[kCGImagePropertyPixelWidth] as? Int, (1...680).contains(width),
       let height = properties[kCGImagePropertyPixelHeight] as? Int, (1...680).contains(height),
       let image = CGImageSourceCreateImageAtIndex(source, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary),
       CGImageSourceGetStatusAtIndex(source, 0) == .statusComplete {
        return image
    }
    return coverThumbnailImage(cover)
}

func coverThumbnailImage(_ thumbnail: JSONValue) -> CGImage? {
    guard let w = thumbnail["width"].uint, (1...96).contains(w),
          let h = thumbnail["height"].uint, (1...96).contains(h),
          let rgba = thumbnail["rgba"].string else { return nil }
    let width = Int(w), height = Int(h)
    let byteCount = width * height * 4
    guard rgba.utf8.count == 4 * ((byteCount + 2) / 3),
          let bytes = Data(base64Encoded: rgba), bytes.count == byteCount,
          let provider = CGDataProvider(data: bytes as CFData),
          let space = CGColorSpace(name: CGColorSpace.sRGB) else { return nil }
    return CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32,
                   bytesPerRow: width * 4, space: space,
                   bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                   provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
}

private struct LocalAlbumCover: View, Equatable {
    let thumbnail: JSONValue
    let title: String?
    let artist: String?

    var body: some View {
        if let image = localCoverImage(thumbnail) {
            HStack(spacing: 12) {
                Image(image, scale: 1, label: Text("Album cover"))
                    .resizable().scaledToFit().frame(width: 72, height: 72)
                VStack(alignment: .leading) {
                    if let title { Text(title).font(.headline) }
                    if let artist, !artist.isEmpty { Text(artist).foregroundStyle(.secondary) }
                }
            }
        }
    }
}

struct QueueRow: Identifiable {
    let id: String
    let name: String
    let artist: String
    let album: String
    let kind: String
    let status: String
    let failed: Bool
    let durationSeconds: UInt64?
    var duration: String? { durationSeconds.map(playbackClock) }

    func matchesPlaylistFilter(_ query: String) -> Bool {
        query.isEmpty || [name, artist, album, kind].contains { $0.localizedStandardContains(query) }
    }
    init?(_ value: JSONValue, statuses: JSONValue, tags: JSONValue) {
        guard let id = value["id"].string, let path = value["path"].string else { return nil }
        self.id = id
        let file = URL(fileURLWithPath: path)
        self.name = tags[id]["title"].string ?? file.lastPathComponent
        self.album = tags[id]["album"].string ?? ""
        self.kind = file.pathExtension.uppercased()
        self.artist = tags[id]["artist"].string ?? ""
        let preparation = value["status"]
        failed = preparation["state"].string == "failed"
        status = statuses[id].string ?? (failed ? "Couldn’t play this track" : "Unknown")
        let dsd = preparation["state"].string == "dsd_ready"
        if dsd || preparation["state"].string == "ready",
           let total = preparation[dsd ? "total_source_bits" : "total_frames"].uint,
           let rate = preparation["format"][dsd ? "bit_rate_hz" : "sample_rate_hz"].uint, rate > 0 {
            durationSeconds = total / rate
        } else { durationSeconds = nil }
    }
}

struct OutputView: View {
    @ObservedObject var store: ControllerStore
    let actions: NativeActions
    @State private var backend = "core_audio"
    @State private var endpoint = ""
    @State private var route = "system"
    @State private var device = "mac-output"
    @State private var profile = "listening"
    @State private var geometry = OutputGeometryDraft()
    @State private var mode = "software"
    @State private var fidelity = "compatible_conversion"
    @State private var level = "-30000"
    @State private var ramp = "64"
    @State private var softwareCap = "-20000"
    @State private var hardwareCap = ""
    @State private var inventoryRequested = false
    var state: JSONValue { actions.snapshot?.state ?? .null }
    var devices: [JSONValue] { actions.value("discovery")["observation"]["devices"].array }
    var body: some View {
        Form {
            Section("Output") {
                HStack {
                    Picker("Device", selection: $endpoint) {
                        Text("Choose an output").tag("")
                        ForEach(devices, id: \.self) { item in
                            Text(item["display_name"].string ?? item["endpoint"].text).tag(item["endpoint"].string ?? "")
                        }
                    }
                    Button("Refresh Devices") { actions.send("discover", fields: ["backend": .string(backend), "endpoint": .null]) }
                        .disabled(!actions.flag("control_edit_available"))
                }
                Button("Select Output") { selectOutput() }.disabled(!actions.flag("control_edit_available") || endpoint.isEmpty)
                Text("Selected output: \(selectedDeviceName)")
                Text(state["output_consented"].bool ? "Audio output approved." : "Approve the selected output to allow sound.")
                Button("Approve Audio Output") { currentOutput("output.consent") }
                    .disabled(!actions.flag("control_edit_available") || state["output"] == .null || state["output_consented"].bool)
            }
            Section("Volume") { PlaybackVolumeControl(store: store) }
            DisclosureGroup("Advanced Output and Safety") {
                TextField("Level (millidecibels)", text: $level)
                Text("−30000 means −30 dB. This draft changes no Engine setting until you choose Set Level.")
                Button("Set Level") {
                    store.perform {
                        actions.command("control_edit", method: "volume.set", fields: ["millidecibels": .int(try signedNumber(level, name: "Level")), "ramp_frames": .uint(try wholeNumber(ramp, name: "Ramp frames"))])
                    }
                }.disabled(!actions.flag("control_edit_available"))
                Text("Observed level: \(state["software_gain_db"].text) dB · exact zero: \(state["software_gain_zero"].bool ? "Yes" : "No")")
                Picker("Backend", selection: $backend) { Text("Core Audio").tag("core_audio"); Text("ALSA").tag("alsa") }
                Picker("Route", selection: $route) { Text("System").tag("system"); Text("Direct Hardware").tag("direct_hardware") }
                TextField("Endpoint", text: $endpoint)
                HStack {
                    Button("Inspect Endpoint") { actions.send("discover", fields: ["backend": .string(backend), "endpoint": .string(endpoint)]) }
                    Button("Arm Current Fixed Output") { currentOutput("volume.arm_fixed") }.disabled(state["output"]["volume_mode"].string != "fixed")
                }.disabled(!actions.flag("control_edit_available"))
                if let arming = actions.snapshot?.fixedOutputArming {
                    Button("Read Fixed Arming") { actions.command("diagnostic_action", method: "volume.fixed_arming.get", fields: [:]) }
                        .disabled(!actions.flag("diagnostic_read_available"))
                    Text(arming)
                }
                TextField("Configured Device ID", text: $device)
                TextField("Configured Profile ID", text: $profile)
                TextField("Period frames", text: $geometry.period)
                TextField("Buffer frames", text: $geometry.buffer)
                Picker("Volume mode", selection: $mode) { Text("Software").tag("software"); Text("Fixed").tag("fixed") }
                FidelityPicker(value: $fidelity)
                TextField("Ramp frames", text: $ramp)
                TextField("Software cap (millidecibels)", text: $softwareCap)
                TextField("Hardware cap (optional millidecibels)", text: $hardwareCap)
                Button("Set Independent Caps") {
                    store.perform {
                        actions.command("control_edit", method: "volume.caps.set", fields: ["software_millidecibels": .int(try signedNumber(softwareCap, name: "Software cap")), "hardware_millidecibels": hardwareCap.isEmpty ? .null : .int(try signedNumber(hardwareCap, name: "Hardware cap"))])
                    }
                }.disabled(!actions.flag("control_edit_available"))
                Text("Hardware volume is unsupported.")
                ExactObservation("Device Inventory", value: actions.value("discovery"))
                ExactObservation("Device Inspection", value: actions.value("inspection"))
                ExactObservation("Actual State", value: state)
            }
        }.formStyle(.grouped)
        .onAppear {
            if let saved = store.drafts["output"] {
                backend = saved["backend"].string ?? backend; endpoint = saved["endpoint"].string ?? endpoint
                route = saved["route"].string ?? route; device = saved["device"].string ?? device
                profile = saved["profile"].string ?? profile; geometry.period = saved["period"].string ?? geometry.period
                geometry.buffer = saved["buffer"].string ?? geometry.buffer; mode = saved["mode"].string ?? mode
                fidelity = saved["fidelity"].string ?? fidelity; level = saved["level"].string ?? level
                ramp = saved["ramp"].string ?? ramp; softwareCap = saved["software_cap"].string ?? softwareCap
                hardwareCap = saved["hardware_cap"].string ?? hardwareCap
            }
            loadDevicesIfNeeded()
        }
        .onChange(of: actions.flag("control_edit_available")) { _, ready in if ready { loadDevicesIfNeeded() } }
        .onChange(of: actions.snapshot?.state["owner_id"]) { _, _ in inventoryRequested = false; loadDevicesIfNeeded() }
        .onDisappear {
            store.drafts["output"] = .object(["backend": .string(backend), "endpoint": .string(endpoint), "route": .string(route), "device": .string(device), "profile": .string(profile), "period": .string(geometry.period), "buffer": .string(geometry.buffer), "mode": .string(mode), "fidelity": .string(fidelity), "level": .string(level), "ramp": .string(ramp), "software_cap": .string(softwareCap), "hardware_cap": .string(hardwareCap)])
        }
    }
    private var selectedDeviceName: String {
        let selected = state["output"]["endpoint"].string
        return devices.first { $0["endpoint"].string == selected }?["display_name"].string ?? selected ?? "None"
    }
    private func loadDevicesIfNeeded() {
        guard !inventoryRequested, actions.flag("control_edit_available"), actions.value("discovery") == .null else { return }
        inventoryRequested = actions.send("discover", fields: ["backend": .string(backend), "endpoint": .null])
    }
    private func currentOutput(_ method: String) {
        actions.command("control_edit", method: method, fields: ["device_id": state["output"]["device_id"], "profile_id": state["output"]["profile_id"]])
    }
    private func selectOutput() {
        store.perform {
            let output: JSONValue = .object(try geometry.fields().merging([
                "backend": .string(backend), "route": .string(route), "endpoint": .string(endpoint),
                "device_id": .string(device), "profile_id": .string(profile), "volume_mode": .string(mode), "fidelity": .string(fidelity)
            ]) { _, value in value })
            actions.command("control_edit", method: "output.select", fields: ["output": output])
        }
    }
}

struct FidelityPicker: View {
    @Binding var value: String
    var body: some View {
        Picker("Fidelity", selection: $value) {
            Text("Compatible Conversion").tag("compatible_conversion")
            Text("Strict Preservation").tag("strict_preservation")
            Text("Expert Override").tag("expert_override")
        }
    }
}
