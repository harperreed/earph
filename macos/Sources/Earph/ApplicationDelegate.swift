// ABOUTME: Connects a native Earph window to its engine when the application launches.
// ABOUTME: Waits for the controller's bounded shutdown before AppKit terminates the app.
import AppKit

@MainActor
class EarphApplicationDelegate: NSObject, NSApplicationDelegate {
    let store = ControllerStore()
    private var terminationPending = false
    func applicationDidFinishLaunching(_ notification: Notification) {
        store.connectAutomatically()
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        if store.flag("ready_to_close") { return .terminateNow }
        if !terminationPending {
            terminationPending = true
            store.close { sender.reply(toApplicationShouldTerminate: true) }
        }
        return .terminateLater
    }
}
