// ABOUTME: Builds a Sendspin endpoint from a numeric address and an optional port.
// ABOUTME: Remembers public routes separately from the credentials held by macOS.
import Foundation
import Network

struct ServerAddress {
    let input: String
    let endpoint: String

    init?(_ text: String) {
        let input = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !input.contains("%") else { return nil }
        var host = input
        var portText: Substring?
        if input.hasPrefix("[") {
            guard let end = input.firstIndex(of: "]") else { return nil }
            host = String(input[input.index(after: input.startIndex)..<end])
            guard IPv6Address(host) != nil else { return nil }
            let suffix = input[input.index(after: end)...]
            if !suffix.isEmpty {
                guard suffix.first == ":" else { return nil }
                portText = suffix.dropFirst()
            }
        } else if input.filter({ $0 == ":" }).count == 1, let colon = input.firstIndex(of: ":") {
            host = String(input[..<colon])
            portText = input[input.index(after: colon)...]
        }
        let port: UInt16
        if let portText {
            guard !portText.isEmpty, portText.utf8.allSatisfy({ (48...57).contains($0) }),
                  let number = UInt16(portText), number > 0 else { return nil }
            port = number
        } else {
            port = 8927
        }
        let authority: String
        if IPv4Address(host) != nil { authority = host }
        else if IPv6Address(host) != nil { authority = "[\(host)]" }
        else { return nil }
        self.input = input
        endpoint = "ws://\(authority):\(port)/sendspin"
    }
}

struct MusicAssistantSettings {
    var defaults = UserDefaults.standard

    func keychain(for runtime: String) -> String {
        let paths = defaults.dictionary(forKey: "MusicAssistantKeychains") as? [String: String]
        return paths?[runtime] ?? FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Keychains/login.keychain-db").path
    }

    func useKeychain(_ path: String, runtime: String) {
        var paths = defaults.dictionary(forKey: "MusicAssistantKeychains") as? [String: String] ?? [:]
        paths[runtime] = path
        defaults.set(paths, forKey: "MusicAssistantKeychains")
    }

    func prefersMute(for runtime: String) -> Bool {
        defaults.stringArray(forKey: "ListenerMutedRuntimes")?.contains(runtime) == true
    }

    func setPrefersMute(_ muted: Bool, for runtime: String) {
        var runtimes = Set(defaults.stringArray(forKey: "ListenerMutedRuntimes") ?? [])
        if muted { runtimes.insert(runtime) } else { runtimes.remove(runtime) }
        defaults.set(runtimes.sorted(), forKey: "ListenerMutedRuntimes")
        if !muted { clearSwitchGain(for: runtime) }
    }

    private var switchGains: [String: Double] {
        defaults.dictionary(forKey: "ListenerSwitchGainCeilings") as? [String: Double] ?? [:]
    }

    func switchGainCeiling(for runtime: String) -> Double? { switchGains[runtime] }

    func preserveSwitchGain(_ gain: Double, runtime: String) {
        var gains = switchGains
        gains[runtime] = min(gains[runtime] ?? gain, gain)
        defaults.set(gains, forKey: "ListenerSwitchGainCeilings")
    }

    func clearSwitchGain(for runtime: String) {
        var gains = switchGains
        guard gains.removeValue(forKey: runtime) != nil else { return }
        defaults.set(gains, forKey: "ListenerSwitchGainCeilings")
    }

    private typealias Routes = [String: [String: [String: String]]]
    private var routes: Routes { defaults.dictionary(forKey: "MusicAssistantRoutes") as? Routes ?? [:] }

    func address(runtime: String, keychain: String, identity: String) -> String? {
        routes[runtime]?[keychain]?[identity]
    }

    private var preferredServers: [String: [String: String]] {
        defaults.dictionary(forKey: "MusicAssistantPreferredServers") as? [String: [String: String]] ?? [:]
    }

    func preferredServer(in paired: [String], runtime: String, keychain: String) -> String? {
        guard let saved = preferredServers[runtime]?[keychain], paired.contains(saved) else { return nil }
        return saved
    }

    func rememberServer(_ identity: String, runtime: String, keychain: String) {
        var preferred = preferredServers
        preferred[runtime, default: [:]][keychain] = identity
        defaults.set(preferred, forKey: "MusicAssistantPreferredServers")
    }

    func save(_ address: ServerAddress, runtime: String, keychain: String, identity: String) {
        var updated = routes
        updated[runtime, default: [:]][keychain, default: [:]][identity] = address.input
        defaults.set(updated, forKey: "MusicAssistantRoutes")
        rememberServer(identity, runtime: runtime, keychain: keychain)
    }
}
