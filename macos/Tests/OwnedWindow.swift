// ABOUTME: Clicks controls in a test-owned window using local AppKit events.
// ABOUTME: Delivers the release to the same window without posting system-wide input.
import AppKit

private enum OwnedWindowError: Error { case missingMouseEvents }

@MainActor
func clickOwnedWindow(_ window: NSWindow, at point: NSPoint) throws {
    let events = [NSEvent.EventType.leftMouseDown, .leftMouseUp].compactMap { type in
        NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                           windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)
    }
    guard events.count == 2 else { throw OwnedWindowError.missingMouseEvents }
    NSApplication.shared.postEvent(events[1], atStart: true)
    window.sendEvent(events[0])
    if let release = NSApplication.shared.nextEvent(matching: .leftMouseUp, until: .distantPast, inMode: .default, dequeue: true),
       release.windowNumber == window.windowNumber { window.sendEvent(release) }
    RunLoop.current.run(until: Date().addingTimeInterval(0.1))
}
