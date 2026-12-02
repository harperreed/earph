// ABOUTME: Reads immutable Rust presentations without losing integer identities or exact receipt text.
// ABOUTME: Builds local actions with the captured Rust basis used by the visible controls.
import Foundation

enum JSONValue: Codable, Equatable, Hashable, Sendable {
    case object([String: JSONValue]), array([JSONValue]), string(String)
    case uint(UInt64), int(Int64), double(Double), bool(Bool), null

    init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer()
        if value.decodeNil() { self = .null }
        else if let result = try? value.decode(Bool.self) { self = .bool(result) }
        else if let result = try? value.decode(UInt64.self) { self = .uint(result) }
        else if let result = try? value.decode(Int64.self) { self = .int(result) }
        else if let result = try? value.decode(Double.self) { self = .double(result) }
        else if let result = try? value.decode(String.self) { self = .string(result) }
        else if let result = try? value.decode([JSONValue].self) { self = .array(result) }
        else { self = .object(try value.decode([String: JSONValue].self)) }
    }

    func encode(to encoder: Encoder) throws {
        var value = encoder.singleValueContainer()
        switch self {
        case .object(let item): try value.encode(item)
        case .array(let item): try value.encode(item)
        case .string(let item): try value.encode(item)
        case .uint(let item): try value.encode(item)
        case .int(let item): try value.encode(item)
        case .double(let item): try value.encode(item)
        case .bool(let item): try value.encode(item)
        case .null: try value.encodeNil()
        }
    }

    subscript(_ key: String) -> JSONValue {
        guard case .object(let fields) = self else { return .null }
        return fields[key] ?? .null
    }
    var object: [String: JSONValue]? { if case .object(let value) = self { return value }; return nil }
    var array: [JSONValue] { if case .array(let value) = self { return value }; return [] }
    var string: String? { if case .string(let value) = self { return value }; return nil }
    var uint: UInt64? { if case .uint(let value) = self { return value }; return nil }
    var bool: Bool { if case .bool(let value) = self { return value }; return false }
    var text: String {
        switch self {
        case .null: return "Unknown"
        case .string(let value): return value
        default: return encoded(pretty: true)
        }
    }
    func encoded(pretty: Bool = false) -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = pretty ? [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes] : [.sortedKeys, .withoutEscapingSlashes]
        // Every case contains a valid JSON value. Nonfinite user input is rejected before construction.
        return String(decoding: try! encoder.encode(self), as: UTF8.self)
    }
}

struct SignalPathFormats {
    let source: String
    let destination: String
    let client: String
    let device: String

    init(_ read: JSONValue) {
        let report = read["report"]
        let observed = report["observed"]
        source = Self.describe(observed["playback_format"])
        destination = Self.describe(report["resolved"]["native_output_format"])
        client = Self.describe(observed["backend"]["client_format"])
        device = Self.describe(observed["backend"]["device_format"])
    }

    static func reportsClipping(_ read: JSONValue) -> Bool {
        read["report"]["observed"]["protective_alteration"].string == "saturated"
    }

    static func describe(_ format: JSONValue, compact: Bool = false) -> String {
        guard format["sample_rate_hz"] != .null, let representation = format["representation"].string else { return "Unknown" }
        let layout: String
        switch format["channels"] {
        case .string("mono"), .uint(1): layout = "Mono"
        case .string("stereo"), .uint(2): layout = "Stereo"
        case .uint(let count): layout = "\(count) channels"
        default: return "Unknown"
        }
        let sample: String
        switch representation {
        case "signed16": sample = "Signed 16-bit"
        case "signed24": sample = "Signed 24-bit"
        case "signed32": sample = "Signed 32-bit"
        case "float32": sample = "Float32"
        case "float64": sample = "Float64"
        default: sample = "Unknown representation"
        }
        if compact, let hz = Double(format["sample_rate_hz"].text), hz.isFinite, hz > 0 {
            let rate = (hz / 1000).formatted(.number.precision(.fractionLength(0...3)))
            return "\(rate) kHz · \(sample) · \(layout)"
        }
        return "\(format["sample_rate_hz"].text) Hz · \(layout) · \(sample)"
    }
}

struct SendspinSignalFormats {
    let original: String
    let received: String
    let output: String

    init?(state: JSONValue, read: JSONValue, compact: Bool = false) {
        let binding = read["binding"]
        let observation = state["sendspin_playback"]
        guard read["report"]["requested"]["source"].string == "sendspin", state["source"].string == "sendspin",
              state["owner_id"].string != nil, state["session_id"].string != nil,
              ["owner_id", "zone_id", "session_id", "epochs", "device_epoch", "graph_epoch", "revision"]
                .allSatisfy({ state[$0] != .null && state[$0] == binding[$0] }),
              ["playing", "buffering", "draining"].contains(state["transport"].string ?? ""),
              let phase = observation["phase"].string,
              ["preparing", "awaiting_stream", "streaming"].contains(phase) else { return nil }
        let declared = observation["original_format"]["format"]
        if let rate = declared["sample_rate_hz"].uint, let channels = declared["channels"].uint,
           let bits = declared["bits_per_sample"].uint {
            original = "\(rate) Hz · \(channels) channels · \(bits)-bit"
        } else { original = "Unknown" }
        received = phase == "streaming" ? SignalPathFormats.describe(observation["received_format"]["format"], compact: compact) : "Unknown"
        output = SignalPathFormats.describe(observation["output_format"]["format"], compact: compact)
    }
}

struct CompiledSignalPath {
    struct Node {
        let title: String
        let details: [String]

        init(_ node: JSONValue, stage: JSONValue? = nil) {
            let prefix = stage.map { "Stage \($0.text) · Node " } ?? ""
            title = prefix + "\(node["alias"].text) · \(CompiledSignalPath.label(node["kind"]))"
            var rows = [SignalPathFormats.describe(node["format"])]
            if stage != nil {
                rows.append("Latency from stage input: \(node["path_latency_frames"].text) frames at \(node["format"]["sample_rate_hz"].text) Hz")
            } else {
                rows.append("Path latency: \(node["path_latency_frames"].text) frames")
            }
            if case .bool(let bypass) = node["bypass"] {
                rows.append("Bypass: \(bypass ? "on" : "off")")
            }
            if node["gain_linear"] != .null { rows.append("Linear gain: \(node["gain_linear"].text)") }
            let version = node["implementation_version"].string ?? CompiledSignalPath.label(node["implementation_unavailable_reason"])
            rows.append("Implementation: \(version)")
            details = rows
        }
    }

    let nodes: [Node]
    let nodeStatus: String?
    let conversions: [String]
    let conversionStatus: String?
    let rateStages: [String]

    init(_ resolved: JSONValue) {
        let timing = resolved["timing"]
        rateStages = timing["kind"].string == "streaming" ? timing["stages"].array.map(Self.rateStage) : []
        if case .array(let items) = resolved["compiled_nodes"], !items.isEmpty {
            nodes = items.map { Node($0) }
            nodeStatus = nil
        } else if timing["kind"].string == "streaming", timing["stages"].array.contains(where: { !$0["nodes"].array.isEmpty }) {
            nodes = timing["stages"].array.flatMap { stage in
                stage["nodes"].array.map { Node($0, stage: stage["alias"]) }
            }
            nodeStatus = nil
        } else {
            nodes = []
            nodeStatus = Self.label(resolved["nodes_unavailable_reason"])
        }
        if case .array(let items) = resolved["conversions"] {
            conversions = items.map { item in
                var fields = [Self.label(item["kind"]), Self.label(item["reason"])]
                if item["dither"] != .null { fields.append("Dither: \(Self.label(item["dither"]))") }
                return fields.joined(separator: " · ")
            }
            conversionStatus = items.isEmpty ? "No conversions" : nil
        } else {
            conversions = []
            conversionStatus = "Unknown"
        }
    }

    private static func rateStage(_ stage: JSONValue) -> String {
        let title = "Stage \(stage["alias"].text)"
        let input = SignalPathFormats.describe(stage["input_format"])
        let output = SignalPathFormats.describe(stage["output_format"])
        switch stage["kind"].string {
        case "same_rate_island":
            let formats = input == output ? input : "\(input) → \(output)"
            guard let latency = stage["latency_frames"].uint, let tail = stage["tail_frames"].uint else {
                return "\(title) processes \(formats)\nStage timing unknown"
            }
            return "\(title) processes \(formats)\nStage latency \(latency) frames · Tail \(tail) frames"
        case "src":
            let timing = stage["truncated_library_output_delay_frames"].uint.map {
                "Converter delay \($0) output frames (truncated)"
            } ?? "Converter delay unknown"
            let implementation = stage["implementation_version"].string.map { "\nAlgorithm version: \($0)" } ?? ""
            return "\(title) resamples \(input) → \(output)\n\(timing)\(implementation)"
        default: return "\(title) format and timing unknown"
        }
    }

    private static func label(_ field: JSONValue) -> String {
        guard let value = field.string else { return "Unknown" }
        switch value {
        case "peq": return "PEQ"
        case "src": return "SRC"
        default: return value.prefix(1).uppercased() + value.dropFirst().replacingOccurrences(of: "_", with: " ")
        }
    }
}

enum LocalSeekUnit {
    case pcmFrames, dsdBits

    var label: String { self == .pcmFrames ? "Source frame" : "Source bits per channel" }

    func command(_ position: UInt64) -> JSONValue {
        switch self {
        case .pcmFrames: return .object(["method": .string("sessions.seek"), "position_frames": .uint(position)])
        case .dsdBits: return .object(["method": .string("transport.seek_dsd"), "position_bits": .uint(position)])
        }
    }
}

enum ServerQueueCommand {
    case play, pause, previous, next, stop, seek(UInt64)
}

struct QueuePresentation: Sendable {
    let owner: JSONValue
    let zone: JSONValue
    let queue: JSONValue
    let trackLabels: JSONValue
    let statusLabels: JSONValue
    let cover: JSONValue
}

struct ListenerJoinOutputApproval {
    let name: String
    let runtime: String
    let owner: String
    let output: JSONValue
    let policy: JSONValue
    let localPolicy: JSONValue
    let deviceEpoch: JSONValue

    func matches(_ snapshot: NativeSnapshot) -> Bool {
        let state = snapshot.state
        return snapshot.flag("connected") && snapshot.root["runtime"].string == runtime
            && state["owner_id"].string == owner && state["device_epoch"] == deviceEpoch
            && state["output"].encoded().utf8.elementsEqual(output.encoded().utf8)
            && state["volume_policy"] == policy && state["local_volume_policy"] == localPolicy
            && state["session_id"] == .null && state["source"] == .null && state["error"] == .null
            && ["idle", "paused"].contains(state["transport"].string ?? "")
    }
}

struct NativeCoverDetail {
    let id: UInt64
    let png: String?
}

struct NativeSnapshot: Sendable {
    private(set) var root: JSONValue
    init(json: String) throws {
        let root = try JSONDecoder().decode(JSONValue.self, from: Data(json.utf8))
        guard root["version"].uint == 1, root["flags"].object != nil else {
            throw PresentationError.invalidSnapshot
        }
        self.root = root
    }
    mutating func resolveCover(_ cached: inout NativeCoverDetail?, read: (UInt64) -> String?) {
        let key = hasServerQueue ? "sendspin_cover" : "queue_cover"
        guard flag("connected"), !flag("ready_to_close"), var fields = root.object,
              var cover = fields[key]?.object, let id = cover["detail_id"]?.uint else {
            cached = nil
            return
        }
        if cached?.id != id { cached = NativeCoverDetail(id: id, png: read(id)) }
        guard let png = cached?.png else { return }
        cover["detail_png"] = .string(png)
        fields[key] = .object(cover)
        root = .object(fields)
    }
    var state: JSONValue { root["state"] }
    func flag(_ name: String) -> Bool { root["flags"][name].bool }
    var unconfirmedPause: JSONValue? {
        guard flag("attached") else { return nil }
        return root["receipts"].array.first {
            $0["method"].string == "sessions.pause" && $0["presentation"].string == "uncertain"
                && $0["owner_changed"] == .bool(false) && $0["request_id"].string != nil
        }
    }

    func queueForDisplay(previous: QueuePresentation?) -> QueuePresentation? {
        let connected = flag("connected")
        guard connected || unconfirmedPause != nil else { return nil }
        if !connected || flag("queue_stale") {
            guard let previous, previous.owner != .null, previous.zone != .null,
                  previous.owner == state["owner_id"], previous.zone == state["zone_id"] else { return nil }
            return previous
        }
        guard root["queue"] != .null else { return nil }
        return QueuePresentation(owner: state["owner_id"], zone: state["zone_id"], queue: root["queue"],
                                trackLabels: root["queue_track_labels"], statusLabels: root["queue_status_labels"],
                                cover: root["queue_cover"])
    }

    var fixedOutputArming: String? {
        guard state["output"]["volume_mode"].string == "fixed" else { return nil }
        switch root["diagnostics"]["fixed_arming"].string {
        case "armed": return "The owner last reported this fixed output as armed."
        case "unarmed": return "The owner last reported this fixed output as unarmed."
        default: return "Fixed output arming is unknown."
        }
    }
    var showsPlaybackProgress: Bool {
        guard flag("connected") else { return flag("busy") }
        return flag("play_local_pending") || ["preparing", "buffering", "reconfiguring"].contains(state["transport"].string ?? "")
    }
    var localSeekUnit: LocalSeekUnit? {
        let bounds = root["flags"]["seek_bounds"]
        if bounds["total_source_bits"].uint != nil { return .dsdBits }
        if bounds["total_frames"].uint != nil { return .pcmFrames }
        return nil
    }
    var hasServerQueue: Bool { state["source"].string == "sendspin" }
    var serverPlaybackFailed: Bool {
        flag("connected") && state["transport"].string == "failed" && state["source"] == .null
            && state["session_id"] == .null
            && (state["sendspin_playback"]["phase"].string == "closed" || state["sendspin_retry_ready"].bool)
    }
    private var serverJoinReceipt: JSONValue? {
        guard flag("connected"),
              let receipt = root["receipts"].array.last(where: { $0["method"].string == "sources.sendspin.start" }),
              !receipt["owner_changed"].bool else { return nil }
        return receipt
    }
    var serverJoinPending: Bool {
        guard state["source"] == .null, state["session_id"] == .null,
              let receipt = serverJoinReceipt else { return false }
        switch receipt["presentation"].string {
        case "queued": return receipt["in_flight"].bool
        case "accepted":
            // An accepted Join sets the source in its revision. Later idle reads have already left it.
            guard let accepted = receipt["outcome"]["revision"].uint, let observed = state["revision"].uint else { return false }
            return observed < accepted
        default: return false
        }
    }
    var serverJoinStatus: String? {
        if serverPlaybackFailed {
            let playback = state["sendspin_playback"]
            if playback == .null { return "Ready to retry with the selected output." }
            let code = state["error"].string
            let message: String
            switch playback["failure_stage"].string {
            case "output_prepare":
                message = "The selected audio output is unavailable. Reconnect it or choose a different output."
            case "credential_load_timeout":
                message = "Reading the saved pairing timed out. Refresh paired servers and try again."
            case "credential_load":
                message = "Earph couldn’t load the saved pairing. Refresh paired servers to check access."
            default:
                switch playback["last_end"].string {
                case "unpaired": message = "Music Assistant removed this pairing. Open More options and pair again with this server."
                case "upgrade_refused", "upgrade_failed":
                    let http = playback["last_end_code"].uint.map { " (HTTP \($0))" } ?? ""
                    message = "Couldn’t open the server connection\(http). Check the server address and port."
                case "connect_failed", "lost", "deadline", "peer_closed":
                    message = "The connection to Music Assistant ended. Check that the server is reachable and try again."
                default:
                    message = code == "DEVICE_UNAVAILABLE"
                        ? "Earph couldn’t start playback. Check the selected device in Output, then try again."
                        : "Earph couldn’t start Music Assistant playback."
                }
            }
            return message + (code.map { " (\($0))" } ?? "")
        }
        guard let receipt = serverJoinReceipt, let status = receipt["presentation"].string else { return nil }
        switch status {
        case "queued", "accepted": return "Join request pending"
        case "uncertain": return "Join outcome unknown. Check Requests."
        case "failed", "rejected", "owner_error", "cancelled":
            let detail = receipt["outcome"]["error"]["message"].string ?? receipt["failure"]["detail"].string
            let label = status == "owner_error" ? "failed" : status
            return "Join \(label)" + (detail.map { ": " + $0 } ?? "")
        default: return nil
        }
    }
    func pausesPlayback(selectedEntry: JSONValue, selectionOwner: JSONValue) -> Bool {
        guard !hasServerQueue, state["transport"].string == "playing", !state["muted"].bool else { return false }
        guard selectedEntry != .null else { return true }
        return selectionOwner == state["owner_id"] && selectedEntry == state["active_entry_id"]
    }
    func serverQueueCommand(_ command: ServerQueueCommand) -> JSONValue? {
        let offer = state["sendspin_playback"]["upstream"]
        guard flag("control_edit_available"), hasServerQueue,
              state["session_id"].string != nil, offer["controller"].bool else { return nil }
        var payload = ["method": JSONValue.string("sources.sendspin.command")]
        switch command {
        case .play: payload["command"] = .string("play")
        case .pause: payload["command"] = .string("pause")
        case .previous: payload["command"] = .string("previous")
        case .stop: payload["command"] = .string("stop")
        case .next: payload["command"] = .string("next")
        case .seek(let position):
            guard let maximum = offer["seek_max_ms"].uint, position <= maximum else { return nil }
            payload["command"] = .string("seek")
            payload["position_ms"] = .uint(position)
        }
        guard let name = payload["command"], offer["commands"].array.contains(name) else { return nil }
        return .object(payload)
    }
    func action(_ kind: String, fields: [String: JSONValue] = [:]) -> JSONValue {
        var fields = fields
        fields["version"] = .uint(1)
        fields["kind"] = .string(kind)
        let basisKinds = ["control_edit", "start_local", "play_local", "join_sendspin", "join_music_assistant", "stop_local_for_join", "set_volume", "begin_volume_gesture", "profile_action", "diagnostic_action", "preview_correction", "graph_load_profile", "profile_draft_load", "graph_add_fir", "review_diagnostic_preview", "mark_package_object_reviewed", "package_acknowledgments", "export_reviewed_package", "read_package_object", "restart_paired", "stop_idle_for_setup", "shutdown_and_quit"]
        if kind == "queue_edit" { fields["basis_token"] = root["queue_basis_token"] }
        else if basisKinds.contains(kind) { fields["basis_token"] = root["basis_token"] }
        return .object(fields)
    }
}

struct PlaybackSelection: Equatable {
    enum Phase: Equatable { case selected, queued(UUID), preparing(UUID) }
    let entryID: String?
    let owner: JSONValue
    var phase: Phase = .selected
    var entryToPlay: JSONValue { phase == .selected ? entryID.map(JSONValue.string) ?? .null : .null }

    func observing(_ snapshot: NativeSnapshot, completionID: UUID? = nil) -> PlaybackSelection? {
        guard snapshot.state["owner_id"] == owner else { return completionID == nil ? nil : self }
        let page = snapshot.root["queue"]
        if phase == .selected, let entryID, case .array(let entries) = page["entries"],
           page["offset"].uint == 0, page["total"].uint == UInt64(entries.count),
           snapshot.flag("connected"), !snapshot.flag("queue_stale"), !entries.contains(where: { $0["id"].string == entryID }) {
            return nil
        }
        var next = self
        if let completionID {
            guard case .queued(let expected) = phase, completionID == expected else { return self }
            if snapshot.root["action_error"] != .null { next.phase = .selected }
            else if snapshot.flag("play_local_pending") { next.phase = .preparing(completionID) }
            else { return nil }
            return next
        }
        if case .preparing = phase, !snapshot.flag("play_local_pending") {
            if snapshot.root["action_error"] == .null { return nil }
            next.phase = .selected
        }
        return next
    }
    func failed(completionID: UUID) -> PlaybackSelection {
        var next = self
        switch phase {
        case .queued(let expected), .preparing(let expected):
            if expected == completionID { next.phase = .selected }
        case .selected: break
        }
        return next
    }
}

func playbackClock(_ seconds: UInt64) -> String {
    if seconds >= 3_600 {
        return String(format: "%llu:%02llu:%02llu", seconds / 3_600, (seconds / 60) % 60, seconds % 60)
    }
    return String(format: "%llu:%02llu", seconds / 60, seconds % 60)
}

struct PlaybackVolume {
    let decibels: Double?
    let maximumDecibels: Double?
    init(snapshot: NativeSnapshot?) {
        decibels = Self.level(snapshot?.state["software_gain_db"] ?? .null)
        maximumDecibels = Self.level(snapshot?.state["volume_policy"]["software_cap_db"] ?? .null)
            .map { ($0 * 1000).rounded(.down) / 1000 }
    }
    private static func level(_ value: JSONValue) -> Double? {
        let number: Double
        switch value {
        case .double(let value): number = value
        case .int(let value): number = Double(value)
        case .uint(let value): number = Double(value)
        default: return nil
        }
        return number.isFinite && (-120...0).contains(number) ? number : nil
    }
    static func command(decibels: Double, rampFrames: UInt64) throws -> [String: JSONValue] {
        guard decibels.isFinite, (-120...0).contains(decibels), rampFrames <= UInt64(UInt32.max) else {
            throw DraftError.invalid("Choose a volume between −120 and 0 dB.")
        }
        return ["millidecibels": .int(Int64((decibels * 1000).rounded(.down))), "ramp_frames": .uint(rampFrames)]
    }
}

enum PresentationError: Error { case invalidSnapshot }

struct OutputGeometryDraft {
    var period = "64"
    var buffer = "4096"

    func fields() throws -> [String: JSONValue] {
        ["period_frames": .uint(try wholeNumber(period, name: "Period")),
         "buffer_frames": .uint(try wholeNumber(buffer, name: "Buffer"))]
    }
}

enum DraftError: LocalizedError {
    case invalid(String)
    var errorDescription: String? { if case .invalid(let message) = self { return message }; return nil }
}
func wholeNumber(_ text: String, name: String) throws -> UInt64 {
    guard let value = UInt64(text) else { throw DraftError.invalid("\(name) must be a nonnegative whole number.") }
    return value
}
