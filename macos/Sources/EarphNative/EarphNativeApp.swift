// ABOUTME: Opens the Music Assistant receiver and starts its saved pairing workflow.
// ABOUTME: Keeps the listener's runtime separate from other Earph apps across launches.
import AppKit
import SwiftUI

@main
struct EarphNativeApp: App {
    @NSApplicationDelegateAdaptor(ListenerApplicationDelegate.self) private var delegate
    var body: some Scene {
        Window("Earph Native", id: "listener") {
            ListenerView(store: delegate.store).frame(minWidth: 380, maxWidth: 640, minHeight: 700)
        }
        .windowStyle(.hiddenTitleBar)
        .windowResizability(.contentSize)
        .defaultSize(width: 480, height: 840)
        .commands { ListenerCommands(store: delegate.store) }
    }
}

private struct ListenerCommands: Commands {
    @Environment(\.openWindow) private var openWindow
    @ObservedObject var store: ControllerStore
    var body: some Commands {
        CommandGroup(after: .newItem) {
            Button("Choose Output…") {
                openWindow(id: "listener")
                store.listenerOutputPresented = true
            }
            Button("Music Assistant Settings…") {
                store.musicAssistantPresented = true
                openWindow(id: "listener")
            }
        }
    }
}

@MainActor
private final class ListenerApplicationDelegate: EarphApplicationDelegate {
    override func applicationDidFinishLaunching(_ notification: Notification) {
        if ProcessInfo.processInfo.environment["EARPH_RUNTIME"] == nil {
            store.runtime = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".earph-native").path
        }
        store.requestListenerJoin()
    }
}
