// ABOUTME: Chooses a public server identity from an explicitly selected local keychain.
// ABOUTME: Keeps the address and choice in the window and separates launch from Join.
import AppKit
import SwiftUI

struct PairedServerSetup: View {
    @ObservedObject var store: ControllerStore
    let actions: NativeActions
    @State private var keychain: URL?
    @State private var address = ""
    @State private var selected: String?
    @State private var listedKeychain: URL?
    @State private var listedRuntime: String?
    @State private var readID: String?
    var body: some View {
        Section {
            DisclosureGroup("First-time Music Assistant pairing") {
                FirstPairingInstructions(
                    client: Bundle.main.executableURL?.deletingLastPathComponent().appendingPathComponent("earph"),
                    runtime: store.runtime, keychain: keychain
                )
            }
        }
        Section("Use a paired Music Assistant server") {
            Button("Choose existing keychain…") {
                let panel = NSOpenPanel()
                panel.canChooseDirectories = false
                panel.allowsMultipleSelection = false
                panel.prompt = "Use Keychain"
                panel.directoryURL = FileManager.default.urls(for: .libraryDirectory, in: .userDomainMask)
                    .first?.appendingPathComponent("Keychains", isDirectory: true)
                if panel.runModal() == .OK {
                    keychain = panel.url
                    selected = nil
                    listedKeychain = nil
                }
            }
            if let keychain {
                Text(keychain.lastPathComponent)
                Button("Read paired servers") {
                    listedKeychain = keychain
                    listedRuntime = store.runtime
                    selected = nil
                    let id = UUID().uuidString
                    readID = id
                    actions.send("read_paired", fields: ["read_id": .string(id), "runtime": .string(store.runtime), "keychain": .string(keychain.path)])
                }.disabled(actions.value("paired_setup")["reading"].bool)
            }
            let keys = readID != nil && actions.value("paired_setup")["read_id"].string == readID && listedKeychain == keychain && listedRuntime == store.runtime
                ? actions.value("paired_setup")["servers"].array.compactMap(\.string) : []
            let choice = keys.count == 1 ? keys.first : selected.flatMap { keys.contains($0) ? $0 : nil }
            if keys.count == 1, let choice {
                Text("One paired server found.")
                DisclosureGroup("Public server identity") {
                    Text(choice).font(.system(.body, design: .monospaced)).textSelection(.enabled)
                }
            } else if keys.count > 1 {
                Picker("Paired server", selection: $selected) {
                    Text("Choose a stored identity").tag(Optional<String>.none)
                    ForEach(keys, id: \.self) { Text($0).tag(Optional($0)) }
                }
            }
            TextField("Server address (ws://IP:PORT/PATH)", text: $address)
            if actions.value("paired_setup")["can_stop"].bool {
                Button("Stop this idle Engine for setup") {
                    actions.send("stop_idle_for_setup")
                }
            } else if actions.flag("attached") {
                Text("An Engine is running. Starting with a different server requires a new Engine.")
            }
            Button("Start Engine with paired server") {
                guard let keychain, let choice else { return }
                actions.send("launch_paired", fields: ["runtime": .string(store.runtime), "keychain": .string(keychain.path),
                    "server": .string(address), "server_key": .string(choice)])
            }.disabled(choice == nil || address.isEmpty || actions.flag("attached") || actions.flag("busy"))
            if actions.value("paired_setup")["configured"].bool {
                Text("The Engine is configured. Choose an output and use Join configured Sendspin server to connect.")
            }
        }
    }
}

struct FirstPairingInstructions: View {
    let client: URL?
    let runtime: String
    let keychain: URL?

    private func shellPath(_ path: String) -> String? {
        guard path.hasPrefix("/"), path.rangeOfCharacter(from: .controlCharacters) == nil else { return nil }
        return "'" + path.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let keychain {
                if let client = client.flatMap({ shellPath($0.path) }),
                   let runtime = shellPath(runtime), let store = shellPath(keychain.path) {
                    let command = "\(client) --runtime \(runtime) \\\n  --credential-store \(store) \\\n  sendspin"
                    Text("Open Terminal. Run each command in order with the keychain you selected.")
                    Text("Create a player identity once. If Earph says it already exists, continue with the next command.")
                    Text(verbatim: "\(command) init").font(.body.monospaced()).textSelection(.enabled)
                    Text("Show the player’s permanent secret token in your private terminal.")
                    Text(verbatim: "\(command) token").font(.body.monospaced()).textSelection(.enabled)
                    Text("Replace SERVER-IP with your Music Assistant server’s numeric IP address. Use its own port and path if they differ.")
                    Text(verbatim: "\(command) pair --server 'ws://SERVER-IP:8927/sendspin'").font(.body.monospaced()).textSelection(.enabled)
                    Text("While pair waits, enter the permanent secret token only in Music Assistant’s player setup.")
                    Text("When the terminal reports paired, choose Read paired servers below and select that server.")
                } else {
                    Text("Use the packaged Earph app and an absolute runtime and keychain path to see the commands.")
                }
            } else {
                Text("Choose an existing unlocked keychain below. If you use your login keychain, choose login.keychain-db in your Library/Keychains folder. Earph will show commands for the file you select.")
            }
        }
        .lineLimit(nil)
    }
}
