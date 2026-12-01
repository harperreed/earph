// ABOUTME: Opens the SwiftUI listening window and provides native file and folder commands.
// ABOUTME: Keeps the listener's runtime separate from other Earph apps across launches.
import AppKit
import Combine
import SwiftUI

@main
struct EarphNativeApp: App {
    @NSApplicationDelegateAdaptor(ListenerApplicationDelegate.self) private var delegate
    var body: some Scene {
        Window("Earph Native", id: "listener") {
            ListenerView(store: delegate.store).frame(minWidth: 420, minHeight: 380)
        }
        .defaultSize(width: 900, height: 580)
        .commands { ListenerCommands(store: delegate.store) }
        Window("Music Assistant", id: "music-assistant") {
            ListenerMusicAssistant(store: delegate.store).frame(minWidth: 410, minHeight: 340)
        }
        .defaultLaunchBehavior(.suppressed)
        .defaultSize(width: 540, height: 420)
        Window("Diagnostic Report", id: "diagnostics") {
            ListenerDiagnostics(store: delegate.store)
                .frame(minWidth: 580, minHeight: 440)
        }
        .defaultLaunchBehavior(.suppressed)
        .defaultSize(width: 760, height: 640)
    }
}

private struct ListenerMusicAssistant: View {
    @ObservedObject var store: ControllerStore
    @Environment(\.dismissWindow) private var dismissWindow
    @State private var choosingOutput = false
    var body: some View {
        let actions = NativeActions(store: store, snapshot: store.snapshot)
        Form {
            PairedServerSetup(store: store, actions: actions, outputSelection: AnyView(
                LabeledContent("Output") {
                    if let name = store.snapshot?.listenerOutputName {
                        Text(name).lineLimit(1).truncationMode(.middle).help(name)
                    }
                    Button("Choose Output…") { choosingOutput = true }
                        .popover(isPresented: $choosingOutput) { ListenerOutputPicker(actions: actions) }
                }
            ), listenerJoin: true, onJoined: { dismissWindow(id: "music-assistant") })
            if let error = store.error ?? store.value("action_error").string,
               error != store.value("paired_setup")["read_error"].string {
                Label(error, systemImage: "exclamationmark.triangle").textSelection(.enabled)
            }
        }.formStyle(.grouped)
    }
}

private struct ListenerDiagnostics: View {
    @ObservedObject var store: ControllerStore
    var body: some View {
        VStack(alignment: .leading) {
            if let message = store.error ?? store.value("action_error").string {
                Label(message, systemImage: "exclamationmark.triangle")
                    .textSelection(.enabled).padding(.horizontal).padding(.top, 8)
            }
            ScrollView {
                DiagnosticExportView(store: store, actions: NativeActions(store: store, snapshot: store.snapshot)).padding()
            }
        }
    }
}

private struct ListenerCommands: Commands {
    @Environment(\.openWindow) private var openWindow
    @ObservedObject var store: ControllerStore
    var body: some Commands {
        CommandGroup(after: .newItem) {
            Button("Open Audio Files…") { store.chooseFiles() }
                .keyboardShortcut("o", modifiers: .command)
                .disabled(!store.flag("queue_edit_available") || store.snapshot?.hasServerQueue == true)
            Button("Open Folder…") { store.chooseFolder() }
                .keyboardShortcut("o", modifiers: [.command, .shift])
                .disabled(!store.flag("queue_edit_available") || store.snapshot?.hasServerQueue == true)
            Divider()
            if store.snapshot?.hasServerQueue != true {
                let route = store.snapshot?.namedJoinOutput
                Button(route.map { "Join Music Assistant on " + $0.name } ?? "Join Music Assistant") {
                    store.requestListenerJoin(output: route)
                    openWindow(id: "music-assistant")
                }
            }
            Button("Music Assistant Settings…") { openWindow(id: "music-assistant") }
            Button("Export Diagnostic Report…") { openWindow(id: "diagnostics") }
        }
    }
}

@MainActor
private final class ListenerApplicationDelegate: EarphApplicationDelegate {
    private var outputStartup = ListenerOutputStartup()
    private var startupSubscription: AnyCancellable?

    override func applicationDidFinishLaunching(_ notification: Notification) {
        if ProcessInfo.processInfo.environment["EARPH_RUNTIME"] == nil {
            store.runtime = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".earph-native").path
        }
        startupSubscription = store.$snapshot.receive(on: DispatchQueue.main).sink { [weak self] _ in
            guard let self else { return }
            outputStartup.update(store: store)
            if outputStartup.finished { startupSubscription = nil }
        }
        super.applicationDidFinishLaunching(notification)
    }
}
