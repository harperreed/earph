// ABOUTME: Binds signal and meter readings to the live Music Assistant stream.
// ABOUTME: Rechecks track identity and the server's seek range before submitting a drag.
import Foundation

struct ListenerMeter {
    let bands, rms, peak: [Int]

    init?(_ value: JSONValue) {
        func levels(_ key: String, count: Int) -> [Int]? {
            let values = value[key].array
            guard values.count == count else { return nil }
            var result = [Int]()
            for sample in values {
                switch sample {
                case .int(let db) where (-120...0).contains(db): result.append(Int(db))
                case .uint(0): result.append(0)
                default: return nil
                }
            }
            return result
        }
        guard let bands = levels("bands_dbfs", count: 40), let rms = levels("rms_dbfs", count: 2),
            let peak = levels("peak_dbfs", count: 2)
        else { return nil }
        self.bands = bands
        self.rms = rms
        self.peak = peak
    }
}

struct ListenerReadings {
    let format, output, timingError, drift: String?
    let original, spokenFormat: String?
    private let meterData: JSONValue
    var meter: ListenerMeter? { ListenerMeter(meterData) }
    let underruns, lateChunks: UInt64?
    let status, server: String
    let clipped, resampled: Bool

    init(_ snapshot: NativeSnapshot?) {
        let streaming = snapshot?.listenerServerStreaming == true
        let playback = streaming ? snapshot?.state["sendspin_playback"] ?? .null : .null
        let timing = playback["timing"]
        let received = playback["received_format"]["format"]
        let sent = playback["output_format"]["format"]
        let input = Self.pcm(received)
        format = input?.short
        spokenFormat = input?.spoken
        output = Self.pcm(sent)?.short
        let declared = playback["original_format"]["format"]
        if let rate = declared["sample_rate_hz"].uint, let bits = declared["bits_per_sample"].uint {
            original = "\(bits)-bit · \((Double(rate) / 1000).formatted()) kHz"
        } else {
            original = nil
        }
        timingError = timing["anchored"].bool ? Self.milliseconds(timing["last_error_us"]) : nil
        drift = timing["anchored"].bool ? Self.milliseconds(timing["drift_error_us"]) : nil
        underruns = timing["underruns"].uint
        lateChunks = timing["late_chunks"].uint
        meterData = playback["meter"]
        if playback["server_muted"].bool {
            server = "Muted"
        } else if let volume = playback["server_volume"].uint {
            server = "Volume \(volume)%"
        } else {
            server = "Music Assistant"
        }
        clipped = streaming && SendspinSignalFormats.clipped(snapshot?.state ?? .null)
        let inputRate = received["sample_rate_hz"].uint
        let outputRate = sent["sample_rate_hz"].uint
        resampled = inputRate != nil && outputRate != nil && inputRate != outputRate
        if !streaming {
            status = snapshot?.listenerConnectionLabel ?? "Disconnected"
        } else if snapshot?.state["muted"].bool == true {
            status = "Muted in Earph"
        } else if playback["server_muted"].bool {
            status = "Server muted"
        } else if clipped {
            status = "Clipping"
        } else if resampled {
            status = "Resampled"
        } else if inputRate != nil && outputRate != nil {
            status = "Rate match"
        } else {
            status = "Sendspin"
        }
    }

    private static func milliseconds(_ value: JSONValue) -> String? {
        let us: Double
        switch value {
        case .int(let n): us = Double(n)
        case .uint(let n): us = Double(n)
        default: return nil
        }
        return (us < 0 ? "−" : "") + (abs(us) / 1000).formatted(.number.precision(.fractionLength(1...3))) + " ms"
    }

    private static func pcm(_ format: JSONValue) -> (short: String, spoken: String)? {
        guard let rate = format["sample_rate_hz"].uint, rate > 0,
            let kind = format["representation"].string,
            let bits = ["signed16": "16", "signed24": "24", "signed32": "32", "float32": "F32", "float64": "F64"][kind]
        else { return nil }
        let khz = (Double(rate) / 1000).formatted()
        let depth = bits.hasPrefix("F") ? "\(bits.dropFirst())-bit float" : "\(bits)-bit"
        return ("PCM \(bits)/\(khz)", "PCM, \(depth), \(khz) kilohertz")
    }
}

struct ListenerSeek: Equatable {
    private let identity: [JSONValue]
    private let duration: UInt64

    init?(_ snapshot: NativeSnapshot?) {
        guard let snapshot, snapshot.listenerServerStreaming, snapshot.serverQueueCommand(.seek(0)) != nil else {
            return nil
        }
        let state = snapshot.state
        let track = state["sendspin_now_playing"]
        guard state["revision"].uint != nil, let length = track["duration_ms"].uint, length > 0,
            track["position_ms"].uint != nil
        else { return nil }
        duration = length
        identity = [
            state["owner_id"], state["session_id"], state["epochs"], state["revision"], track["title"], track["artist"],
            track["album"],
        ]
    }

    func command(at fraction: Double, in latest: NativeSnapshot?) -> JSONValue? {
        guard (0...1).contains(fraction), ListenerSeek(latest) == self,
            let position = UInt64(exactly: (Double(duration) * fraction).rounded())
        else { return nil }
        return latest?.serverQueueCommand(.seek(position))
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
