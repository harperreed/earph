// ABOUTME: Exercises numeric Sendspin addresses and restores routes from isolated Mac preferences.
// ABOUTME: Checks that one runtime, keychain or server cannot borrow another server's address.
import Foundation

@main
struct MusicAssistantSettingsTests {
    static func main() {
        let suite = "earph-setup-test-" + UUID().uuidString
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let settings = MusicAssistantSettings(defaults: defaults)
        let runtime = "/private/tmp/earph-a"
        let keychain = "/private/tmp/fixture.keychain-db"
        precondition(settings.keychain(for: runtime).hasSuffix("/Library/Keychains/login.keychain-db"))
        settings.useKeychain(keychain, runtime: runtime)
        let ip = "192.168.4.12"
        precondition(ServerAddress(ip)?.endpoint == "ws://192.168.4.12:8927/sendspin")
        precondition(ServerAddress(" 192.168.4.12:9001 ")?.endpoint == "ws://192.168.4.12:9001/sendspin")
        precondition(ServerAddress("fd12::1")?.endpoint == "ws://[fd12::1]:8927/sendspin")
        precondition(ServerAddress("[fd12::1]:9001")?.endpoint == "ws://[fd12::1]:9001/sendspin")
        for invalid in ["", "server", "192.168.4.12:", "192.168.4.12:0", "192.168.4.12:65536",
                        "192.168.4.12/sendspin", "token@192.168.4.12", "[broken]:99", "192.168.4.12:23?secret"] {
            precondition(ServerAddress(invalid) == nil)
        }
        settings.save(ServerAddress(ip)!, runtime: runtime, keychain: keychain, identity: "first")
        settings.save(ServerAddress("192.168.4.21:9001")!, runtime: runtime, keychain: keychain, identity: "second")
        let reopened = MusicAssistantSettings(defaults: UserDefaults(suiteName: suite)!)
        precondition(!settings.prefersMute(for: runtime))
        settings.setPrefersMute(true, for: runtime)
        precondition(reopened.prefersMute(for: runtime))
        precondition(!reopened.prefersMute(for: "/other"))
        reopened.setPrefersMute(false, for: runtime)
        precondition(!settings.prefersMute(for: runtime))
        settings.preserveSwitchGain(-70, runtime: runtime)
        settings.preserveSwitchGain(-40, runtime: runtime)
        precondition(reopened.switchGainCeiling(for: runtime) == -70)
        precondition(reopened.switchGainCeiling(for: "/other") == nil)
        reopened.setPrefersMute(false, for: runtime)
        precondition(settings.switchGainCeiling(for: runtime) == nil)
        precondition(reopened.preferredServer(in: ["first", "second"], runtime: runtime, keychain: keychain) == "second")
        precondition(reopened.preferredServer(in: ["first", "third"], runtime: runtime, keychain: keychain) == nil)
        precondition(reopened.preferredServer(in: ["first", "second"], runtime: "/other", keychain: keychain) == nil)
        precondition(reopened.preferredServer(in: ["first", "second"], runtime: runtime, keychain: "/other") == nil)
        precondition(reopened.keychain(for: runtime) == keychain)
        precondition(reopened.address(runtime: runtime, keychain: keychain, identity: "first") == ip)
        precondition(reopened.address(runtime: runtime, keychain: keychain, identity: "second") == "192.168.4.21:9001")
        precondition(reopened.address(runtime: runtime, keychain: keychain, identity: "unknown") == nil)
        precondition(reopened.address(runtime: runtime, keychain: "/other", identity: "first") == nil)
        precondition(reopened.address(runtime: "/other", keychain: keychain, identity: "first") == nil)
        print("PASS IP and optional port, login keychain default, saved server isolation and restore")
    }
}
