// ABOUTME: Shares output level, mute, and snapshot-bound actions across Mac windows.
// ABOUTME: Applies each volume gesture against the observed output.
import SwiftUI

struct EarphMuteButton: View {
    let actions: NativeActions

    var body: some View {
        let state = actions.snapshot?.state ?? .null
        let preparingServer = state["source"].string == "sendspin" && state["transport"].string == "preparing"
        let preparingJoin = (actions.store.listenerJoinRequest != nil || preparingServer) && !state["listener_muted"].bool
            && !actions.store.listenerPrefersMute
        let muted = state["muted"].bool && !preparingJoin
        Button {
            actions.store.setListenerMute(!muted, captured: actions.snapshot)
        } label: {
            Label(muted ? "Unmute" : "Mute", systemImage: muted ? "speaker.slash" : "speaker.wave.2")
        }
        .disabled(!actions.flag("attached") || (muted && (!actions.flag("control_edit_available")
                  || preparingServer || state["session_id"] == .null || !state["output_consented"].bool)))
        .help(muted ? "Unmute Earph’s output" : "Mute Earph’s output")
    }
}

struct PlaybackVolumeControl: View {
    @ObservedObject var store: ControllerStore
    var showsLevel = false
    var inlineLevel = false
    @State private var draft: Double?
    private struct Gesture {
        let id: String
        let ramp: UInt64
    }
    @State private var gesture: Gesture?
    var body: some View {
        let volume = PlaybackVolume(snapshot: store.snapshot)
        if let level = volume.decibels, let maximum = volume.maximumDecibels, maximum > -120, level <= maximum {
            let binding = Binding(get: { draft ?? level }, set: { draft = $0 })
            let silent = draft == nil && store.snapshot?.state["software_gain_zero"].bool == true
            let levelText = silent ? "Silent" : "\((draft ?? level).formatted()) dB"
            let spokenLevel = silent ? "Silent" : "\((draft ?? level).formatted()) decibels"
            Group {
                if showsLevel {
                    let slider = Slider(value: Binding(get: { draft ?? level }, set: { proposed in
                        draft = min(maximum, (proposed * 2).rounded() / 2)
                    }), in: -120...maximum, label: { Text("Volume") }, onEditingChanged: volumeEditingChanged)
                        .labelsHidden().accessibilityLabel("Volume").accessibilityValue(spokenLevel)
                        .accessibilityIdentifier("listener-volume")
                    if inlineLevel {
                        HStack(spacing: 5) {
                            slider.frame(width: 84)
                            Text(levelText).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                                .fixedSize().accessibilityHidden(true)
                        }
                    } else {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack { Text("Volume"); Spacer(); Text(levelText).monospacedDigit() }
                                .font(.callout).foregroundStyle(.secondary).accessibilityHidden(true)
                            slider
                        }.frame(width: 112)
                    }
                } else {
                    Slider(value: binding, in: -120...maximum, step: 0.5,
                           label: { Text("Volume") }, onEditingChanged: volumeEditingChanged)
                        .frame(width: 160)
                        .accessibilityValue(spokenLevel)
                }
            }
                .disabled(!store.flag("volume_edit_available"))
                .onDisappear { cancelGesture() }
                .help(levelText)
        }
    }
    private func volumeEditingChanged(_ editing: Bool) {
        if editing {
            guard let basis = store.snapshot, let ramp = basis.state["gain_ramp_frames"].uint else { return }
            let id = UUID().uuidString
            if store.send("begin_volume_gesture", fields: ["gesture_id": .string(id)], captured: basis) {
                gesture = Gesture(id: id, ramp: ramp)
            }
            return
        }
        guard let gesture, let draft else { cancelGesture(); return }
        store.perform {
            var fields = try PlaybackVolume.command(decibels: draft, rampFrames: gesture.ramp)
            fields["gesture_id"] = .string(gesture.id)
            if store.send("finish_volume_gesture", fields: fields) { self.gesture = nil }
        }
        cancelGesture()
    }
    private func cancelGesture() {
        if let gesture {
            store.send("cancel_volume_gesture", fields: ["gesture_id": .string(gesture.id)])
        }
        gesture = nil
        draft = nil
    }
}

@MainActor
struct NativeActions {
    let store: ControllerStore
    let snapshot: NativeSnapshot?
    func value(_ key: String) -> JSONValue { snapshot?.root[key] ?? .null }
    func flag(_ key: String) -> Bool { snapshot?.flag(key) ?? false }
    @discardableResult
    func send(_ kind: String, fields: [String: JSONValue] = [:]) -> Bool { store.send(kind, fields: fields, captured: snapshot) }
    func sendServerCommand(_ command: JSONValue) {
        send("control_edit", fields: ["command": command])
    }
    @discardableResult
    func command(_ kind: String, method: String, fields: [String: JSONValue] = [:]) -> Bool {
        var payload = fields
        payload["method"] = .string(method)
        return send(kind, fields: ["command": .object(payload)])
    }
}
