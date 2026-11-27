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
        .defaultSize(width: 520, height: 560)
        .commands { ListenerCommands(store: delegate.store) }
    }
}

private struct ListenerCommands: Commands {
    @ObservedObject var store: ControllerStore
    var body: some Commands {
        CommandGroup(after: .newItem) {
            Button("Open Audio Files…") { store.chooseFiles() }
                .keyboardShortcut("o", modifiers: .command)
                .disabled(!store.flag("queue_edit_available"))
            Button("Open Folder…") { store.chooseFolder() }
                .keyboardShortcut("o", modifiers: [.command, .shift])
                .disabled(!store.flag("queue_edit_available"))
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
